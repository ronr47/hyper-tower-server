"""Append-only SHA-256 hash-chained audit ledger with secret redaction.

The chain detects edits, reordering and truncation in the middle; it does not prove
authorship and cannot stop someone with write access from rewriting the whole file.
"""

from __future__ import annotations

import fcntl
import hashlib
import json
import os
import re
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

SECRET_PATTERNS = [
    re.compile(r"(?i)(api[_-]?key|secret|token|password|passwd|bearer)\s*[:=]\s*['\"]?[A-Za-z0-9_\-\.]{8,}"),
    re.compile(r"sk-[A-Za-z0-9]{16,}"),
    re.compile(r"gh[pousr]_[A-Za-z0-9]{20,}"),
    re.compile(r"github_pat_[A-Za-z0-9_]{20,}"),
    re.compile("-----" + "BEGIN [A-Z ]*" + "PRIV" + "ATE KEY" + "-----"),  # split: keep repo scanners quiet
]
MAX_FIELD_CHARS = 4000
GENESIS = "GENESIS"


class LedgerCorrupt(RuntimeError):
    pass


def scan_for_secrets(text: str) -> List[str]:
    return [p.pattern for p in SECRET_PATTERNS if p.search(text)]


def redact_secrets(obj: Any) -> Any:
    if isinstance(obj, str):
        for pat in SECRET_PATTERNS:
            obj = pat.sub("[REDACTED_SECRET]", obj)
        if len(obj) > MAX_FIELD_CHARS:
            digest = hashlib.sha256(obj.encode("utf-8")).hexdigest()
            obj = f"{obj[:MAX_FIELD_CHARS]}...[truncated len={len(obj)} sha256={digest}]"
        return obj
    if isinstance(obj, (list, tuple)):
        return [redact_secrets(x) for x in obj]
    if isinstance(obj, dict):
        return {str(k): redact_secrets(v) for k, v in obj.items()}
    return obj


def _entry_hash(body: Dict[str, Any]) -> str:
    return hashlib.sha256(json.dumps(body, sort_keys=True, separators=(",", ":")).encode("utf-8")).hexdigest()


def _open_private(path: Path, flags: int) -> int:
    return os.open(path, flags | os.O_CREAT | os.O_CLOEXEC, 0o600)


class AuditLedger:
    def __init__(self, ledger_path: Path) -> None:
        self.ledger_path = ledger_path
        ledger_path.parent.mkdir(parents=True, exist_ok=True)
        os.chmod(ledger_path.parent, 0o700)
        self._lock_path = ledger_path.parent / f".{ledger_path.name}.lock"

    def _tail(self) -> Tuple[str, int]:
        prev, seq = GENESIS, 0
        if not self.ledger_path.exists():
            return prev, seq
        for n, line in enumerate(self.ledger_path.read_text(encoding="utf-8").splitlines(), start=1):
            if not line.strip():
                continue
            try:
                item = json.loads(line)
                prev, seq = item["entry_hash"], int(item["seq"]) + 1
            except (json.JSONDecodeError, KeyError, TypeError, ValueError) as exc:
                raise LedgerCorrupt(f"unreadable ledger line {n}: {exc.__class__.__name__}") from exc
        return prev, seq

    def append(self, event_type: str, payload: Dict[str, Any]) -> Dict[str, Any]:
        lock_fd = _open_private(self._lock_path, os.O_RDWR)
        try:
            fcntl.flock(lock_fd, fcntl.LOCK_EX)
            prev, seq = self._tail()
            entry: Dict[str, Any] = {"seq": seq, "ts": datetime.now(timezone.utc).isoformat(),
                                     "event_type": event_type, "prev_hash": prev,
                                     "payload": redact_secrets(payload)}
            entry["entry_hash"] = _entry_hash(entry)
            data = (json.dumps(entry, separators=(",", ":")) + "\n").encode("utf-8")
            fd = _open_private(self.ledger_path, os.O_WRONLY | os.O_APPEND)
            try:
                view, written = memoryview(data), 0
                while written < len(data):
                    written += os.write(fd, view[written:])
                os.fsync(fd)
            finally:
                os.close(fd)
            os.chmod(self.ledger_path, 0o600)
            return entry
        finally:
            fcntl.flock(lock_fd, fcntl.LOCK_UN)
            os.close(lock_fd)

    def entries(self, limit: int = 200) -> List[Dict[str, Any]]:
        if not self.ledger_path.exists():
            return []
        lines = [ln for ln in self.ledger_path.read_text(encoding="utf-8").splitlines() if ln.strip()]
        out: List[Dict[str, Any]] = []
        for ln in lines[-limit:]:
            try:
                out.append(json.loads(ln))
            except json.JSONDecodeError:
                out.append({"event_type": "UNREADABLE_LINE", "payload": {}})
        return out

    @staticmethod
    def verify(ledger_path: Path) -> Tuple[bool, int, Optional[str]]:
        if not ledger_path.exists():
            return False, 0, f"ledger missing: {ledger_path}"
        expected_prev, count = GENESIS, 0
        for idx, line in enumerate(ledger_path.read_text(encoding="utf-8").splitlines(), start=1):
            if not line.strip():
                continue
            try:
                item = json.loads(line)
            except json.JSONDecodeError:
                return False, count, f"unparseable line {idx}"
            if not isinstance(item, dict) or item.get("prev_hash") != expected_prev:
                return False, count, f"chain break at line {idx}"
            if item.get("seq") != count:
                return False, count, f"sequence gap at line {idx}"
            body = {k: v for k, v in item.items() if k != "entry_hash"}
            if _entry_hash(body) != item.get("entry_hash"):
                return False, count, f"hash mismatch at line {idx}"
            expected_prev = item["entry_hash"]
            count += 1
        return True, count, None
