"""Typed tool dispatcher. Every agent/model-originated action goes through `dispatch`.

Arguments are schema-checked; paths pass the fail-closed scope policy; build/test/bench
commands come only from operator configuration and run only inside `specsh --exec`.
"""

from __future__ import annotations

import difflib
import hashlib
import re
from dataclasses import dataclass
from typing import Any, Callable, Dict, Optional, Tuple

from .deps import inspect_dependencies
from .ledger import scan_for_secrets
from .policy import (
    MAX_FILE_BYTES,
    ScopeViolation,
    check_write_scope,
    iter_repo_files,
    resolve_for_read,
)
from .txn import Transaction, sha256_file

SCHEMAS: Dict[str, Dict[str, Tuple[type, bool]]] = {
    "list_files": {"path": (str, False)},
    "read_file": {"path": (str, True)},
    "search_source": {"needle": (str, True)},
    "inspect_symbol": {"symbol": (str, True)},
    "propose_patch": {"path": (str, True), "content": (str, True), "expected_sha256": (str, False)},
    "apply_transaction_patch": {},
    "inspect_diff": {},
    "compile": {},
    "run_tests": {},
    "run_benchmark": {},
    "inspect_dependencies": {"path": (str, False)},
    "verify_snapshot": {},
    "rollback_transaction": {},
    "request_operator_approval": {"summary": (str, True)},
}
SEARCH_SUFFIXES = {".py", ".rs", ".c", ".h", ".toml", ".sh", ".md", ".go", ".ts"}


@dataclass
class ToolResult:
    tool: str
    ok: bool
    exit_code: int
    stdout: str
    stderr: str
    digest: str
    blocked_reason: str = ""


def _digest(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8", "replace")).hexdigest()


def _ok(tool: str, text: str) -> ToolResult:
    return ToolResult(tool, True, 0, text, "", _digest(text))


def _fail(tool: str, code: int, msg: str, reason: str) -> ToolResult:
    return ToolResult(tool, False, code, "", msg, _digest(msg), reason)


def validate_args(tool: str, args: Any) -> Optional[str]:
    if tool not in SCHEMAS:
        return f"unknown tool: {tool!r}"
    if not isinstance(args, dict):
        return "arguments must be an object"
    schema = SCHEMAS[tool]
    extra = set(args) - set(schema)
    if extra:
        return f"unexpected arguments: {sorted(extra)}"
    for name, (typ, required) in schema.items():
        if name not in args:
            if required:
                return f"missing required argument: {name}"
        elif not isinstance(args[name], typ) or (typ is str and not args[name].strip()):
            return f"argument {name} must be a non-empty {typ.__name__}"
    return None


class ToolDispatcher:
    """One dispatcher per task: bound to that task's scope, transaction and commands."""

    def __init__(self, txn: Transaction, branch: str, commands: Dict[str, str], exec_timeout_s: float,
                 approval_hook: Callable[[str], str]) -> None:
        self.txn = txn
        self.repo = txn.repo
        self.branch = branch
        self.commands = commands
        self.exec_timeout_s = exec_timeout_s
        self.approval_hook = approval_hook
        self.candidate: Dict[str, str] = {}
        self.baseline: Dict[str, Optional[str]] = {}

    def dispatch(self, tool: str, args: Any) -> ToolResult:
        err = validate_args(tool, args)
        if err:
            return _fail(str(tool), 2, err, "invalid_tool_args")
        try:
            return getattr(self, f"_t_{tool}")(**args)
        except ScopeViolation as exc:
            return _fail(tool, 13, str(exc), "unauthorized_path")
        except (OSError, ValueError, UnicodeError) as exc:
            return _fail(tool, 1, f"{exc.__class__.__name__}: {exc}", "tool_error")

    def _t_list_files(self, path: str = ".") -> ToolResult:
        files, truncated = iter_repo_files(resolve_for_read(self.repo, path))
        return _ok("list_files", "\n".join(files) + ("\n[truncated]" if truncated else ""))

    def _t_read_file(self, path: str) -> ToolResult:
        target = resolve_for_read(self.repo, path)
        if not target.is_file():
            return _fail("read_file", 1, f"not a file: {path}", "missing_file")
        if target.stat().st_size > MAX_FILE_BYTES:
            return _fail("read_file", 1, f"file exceeds {MAX_FILE_BYTES} bytes: {path}", "file_too_large")
        text = target.read_text(encoding="utf-8", errors="replace")
        if scan_for_secrets(text):
            return _fail("read_file", 13, f"read denied: secret-like content in {path}", "secret_content")
        return _ok("read_file", text)

    def _t_search_source(self, needle: str) -> ToolResult:
        files, _ = iter_repo_files(self.repo, limit=5000)
        hits = []
        for rel in files:
            p = self.repo / rel
            if p.suffix not in SEARCH_SUFFIXES or p.stat().st_size > MAX_FILE_BYTES:
                continue
            for n, line in enumerate(p.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                if needle in line and not scan_for_secrets(line):
                    hits.append(f"{rel}:{n}:{line[:200]}")
                    if len(hits) >= 200:
                        return _ok("search_source", "\n".join(hits) + "\n[truncated]")
        return _ok("search_source", "\n".join(hits))

    def _t_inspect_symbol(self, symbol: str) -> ToolResult:
        if not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,127}", symbol):
            return _fail("inspect_symbol", 2, "symbol must be an identifier", "invalid_tool_args")
        res = self._t_search_source(symbol)
        pat = re.compile(rf"\b(def|class|fn|struct|enum|trait|impl|type|const)\s+{symbol}\b")
        defs = [ln for ln in res.stdout.splitlines() if pat.search(ln)]
        return _ok("inspect_symbol", "\n".join(defs) or f"no definition found for {symbol}")

    def _t_propose_patch(self, path: str, content: str, expected_sha256: str = "") -> ToolResult:
        target = check_write_scope(self.repo, path, self.txn.scope)
        actual = sha256_file(target)
        if expected_sha256 and actual != expected_sha256:
            return _fail("propose_patch", 3, f"source hash mismatch for {path}: expected={expected_sha256} "
                                             f"actual={actual}", "source_hash_mismatch")
        if path in self.baseline and actual != self.baseline[path]:
            return _fail("propose_patch", 3, f"{path} changed since baseline", "source_hash_mismatch")
        if len(content.encode("utf-8")) > MAX_FILE_BYTES:
            return _fail("propose_patch", 2, f"content exceeds {MAX_FILE_BYTES} bytes", "invalid_tool_args")
        self.candidate[path] = content
        return _ok("propose_patch", f"staged {path} sha256={_digest(content)}")

    def _t_apply_transaction_patch(self) -> ToolResult:
        return self._sandbox("apply_transaction_patch", "")

    def _t_compile(self) -> ToolResult:
        return self._sandbox("compile", self.commands.get("build", ""), required=True)

    def _t_run_tests(self) -> ToolResult:
        return self._sandbox("run_tests", self.commands.get("test", ""), required=True)

    def _t_inspect_dependencies(self, path: str = ".") -> ToolResult:
        rows, errors = inspect_dependencies(resolve_for_read(self.repo, path), path)
        return ToolResult("inspect_dependencies", not errors, 0 if not errors else 1, "\n".join(rows),
                          "\n".join(errors), _digest("\n".join(rows)), "manifest_parse_error" if errors else "")

    def _t_run_benchmark(self) -> ToolResult:
        return self._sandbox("run_benchmark", self.commands.get("bench", ""), required=True)

    def _sandbox(self, tool: str, cmd: str, required: bool = False) -> ToolResult:
        if not self.candidate:
            return _fail(tool, 2, "no candidate patch staged", "no_candidate")
        if required and not cmd.strip():
            return _fail(tool, 78, f"no {tool} command configured by the operator", "command_not_configured")
        self.txn.stage(self.candidate)
        res = self.txn.run(self.branch, self.candidate, cmd, self.exec_timeout_s)
        reason = "" if res.ok else ("sandbox_unavailable" if not res.sandbox_ok else f"exit_{res.exit_code}")
        return ToolResult(tool, res.ok and res.sandbox_ok, res.exit_code, res.stdout, res.stderr,
                          _digest(res.stdout + res.stderr), reason)

    def _t_inspect_diff(self) -> ToolResult:
        chunks = []
        for rel, new in sorted(self.candidate.items()):
            p = self.repo / rel
            old = p.read_text(encoding="utf-8", errors="replace") if p.is_file() else ""
            chunks.extend(difflib.unified_diff(old.splitlines(True), new.splitlines(True), f"a/{rel}", f"b/{rel}"))
        return _ok("inspect_diff", "".join(chunks))

    def _t_verify_snapshot(self) -> ToolResult:
        ev = self.txn.snapshot_and_verify(self.baseline, self.txn.dir.parent.parent / "snapshots")
        text = f"image={ev.image} verified={ev.verified} detail={ev.detail}"
        return ToolResult("verify_snapshot", ev.verified, 0 if ev.verified else 1, text, "" if ev.verified else ev.detail,
                          _digest(text), "" if ev.verified else "snapshot_unverified")

    def _t_rollback_transaction(self) -> ToolResult:
        res, verified, detail = self.txn.rollback(self.branch, self.baseline)
        return ToolResult("rollback_transaction", verified, res.exit_code, detail, res.stderr, _digest(detail),
                          "" if verified else "rollback_unverified")

    def _t_request_operator_approval(self, summary: str) -> ToolResult:
        return _fail("request_operator_approval", 75, self.approval_hook(summary), "approval_pending")
