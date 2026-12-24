"""Tool contract (L07): the typed schemas, argument validation and result type shared by the dispatcher.

Unknown tools, non-object arguments, unexpected or missing arguments and wrong types are rejected
before any handler runs.
"""

from __future__ import annotations

import hashlib
from dataclasses import dataclass
from typing import Any, Dict, Optional, Tuple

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
