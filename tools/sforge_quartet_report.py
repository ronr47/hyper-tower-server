#!/usr/bin/env python3
"""Deterministic Sovereign Quartet gate & closure ledger (stdlib only)."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from dataclasses import asdict, dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional


@dataclass(frozen=True)
class GateCheck:
    name: str
    target: str
    status: str  # PASS | FAIL | WARN | SKIP
    evidence: str
    duration_ms: Optional[int] = None


def _ms(start: float) -> int:
    return max(0, int(round((time.monotonic() - start) * 1000.0)))


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def check_shield(repo: Path, expected_sha256: str) -> GateCheck:
    t0 = time.monotonic()
    target = repo / "bin/sovereign_shield"
    if not target.is_file():
        return GateCheck("SHIELD_SHA256", "bin/sovereign_shield", "WARN", "missing", _ms(t0))
    actual = _sha256_file(target)
    if actual == expected_sha256.lower():
        return GateCheck("SHIELD_SHA256", "bin/sovereign_shield", "PASS", actual[:12], _ms(t0))
    return GateCheck("SHIELD_SHA256", "bin/sovereign_shield", "FAIL", f"got:{actual[:12]}", _ms(t0))


def check_disk_sda() -> GateCheck:
    t0 = time.monotonic()
    if not Path("/dev/sda").exists():
        return GateCheck("DISK_SDA", "/dev/sda", "SKIP", "absent", _ms(t0))
    ro_path = Path("/sys/block/sda/ro")
    ro = ro_path.read_text(encoding="utf-8").strip() if ro_path.is_file() else "?"
    holders_dir = Path("/sys/block/sda/holders")
    holders = sorted(p.name for p in holders_dir.iterdir()) if holders_dir.is_dir() else []
    status = "PASS" if (ro == "1" and not holders) else "WARN"
    return GateCheck("DISK_SDA", "/dev/sda", status, f"RO={ro} holders={len(holders)}", _ms(t0))


def check_endpoint_models(models_url: str, expected_model: str) -> GateCheck:
    t0 = time.monotonic()
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    req = urllib.request.Request(models_url, headers={"Accept": "application/json"})
    try:
        with opener.open(req, timeout=2.0) as resp:
            payload = json.loads(resp.read(65536).decode("utf-8", errors="replace"))
    except (urllib.error.URLError, TimeoutError, OSError, json.JSONDecodeError) as exc:
        return GateCheck("LLM_ADMIT", models_url, "FAIL", exc.__class__.__name__, _ms(t0))

    entries = payload.get("data") or payload.get("models") or []
    ids = {
        str(item.get("id") or item.get("model") or item.get("name") or "")
        for item in entries
        if isinstance(item, dict)
    }
    if expected_model in ids:
        return GateCheck("LLM_ADMIT", models_url, "PASS", f"model:{expected_model}", _ms(t0))
    return GateCheck("LLM_ADMIT", models_url, "FAIL", f"missing:{expected_model}", _ms(t0))


def detect_branch(repo: Path) -> str:
    if not shutil.which("git"):
        return "no-git"
    proc = subprocess.run(
        ["git", "-C", str(repo), "rev-parse", "--abbrev-ref", "HEAD"],
        capture_output=True,
        text=True,
        timeout=2,
    )
    return proc.stdout.strip() if proc.returncode == 0 else "unknown"


def main() -> int:
    parser = argparse.ArgumentParser(description="Sovereign Quartet gate & closure report")
    parser.add_argument("--repo", type=Path, default=Path("/home/ron/src/linum/hyper-tower-server"))
    parser.add_argument(
        "--shield-sha256",
        default="d7f5321544de144f5e0257a4a6b8b39be90964287afa03d8f7c99aa27a5fd03f",
    )
    parser.add_argument("--models-url", default="http://127.0.0.1:9931/v1/models")
    parser.add_argument("--expected-model", default="local-model")
    parser.add_argument("--json", action="store_true", dest="as_json")
    args = parser.parse_args()

    ts = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%MZ")
    branch = detect_branch(args.repo)
    checks = [
        check_shield(args.repo, args.shield_sha256),
        check_disk_sda(),
        check_endpoint_models(args.models_url, args.expected_model),
    ]
    counts = {k: sum(1 for c in checks if c.status == k) for k in ("PASS", "FAIL", "WARN", "SKIP")}

    if args.as_json:
        report: Dict[str, Any] = {
            "ts": ts,
            "host": os.uname().nodename,
            "branch": branch,
            "repo": str(args.repo),
            "counts": counts,
            "checks": [asdict(c) for c in checks],
        }
        print(json.dumps(report, indent=2))
    else:
        print(f"HEADER host={os.uname().nodename} branch={branch} repo={args.repo} ts={ts}")
        for c in checks:
            dur = f"{c.duration_ms}ms" if c.duration_ms is not None else "na"
            print(f"GATE {c.name} status={c.status} dur={dur} target={c.target} evidence={c.evidence}")
        print(
            f"FOOTER pass={counts['PASS']} fail={counts['FAIL']} "
            f"warn={counts['WARN']} skip={counts['SKIP']}"
        )

    return 1 if counts["FAIL"] > 0 else 0


if __name__ == "__main__":
    raise SystemExit(main())
