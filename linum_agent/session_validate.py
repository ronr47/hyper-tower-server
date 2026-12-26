"""Type, size and path validation for imported session bundles (untrusted input)."""

from __future__ import annotations

from pathlib import Path
from typing import Any, Dict, Tuple

MAX_LIST_ITEMS = 5000


class SessionError(ValueError):
    """Raised when a session bundle fails validation, integrity, or safety checks."""


def _str(raw: Dict[str, Any], key: str, default: str = "") -> str:
    v = raw.get(key, default)
    if not isinstance(v, str):
        raise SessionError(f"{key} must be a string")
    return v


def _str_list(raw: Dict[str, Any], key: str) -> Tuple[str, ...]:
    v = raw.get(key) or []
    if not isinstance(v, list) or len(v) > MAX_LIST_ITEMS or not all(isinstance(x, str) for x in v):
        raise SessionError(f"{key} must be a list of at most {MAX_LIST_ITEMS} strings")
    return tuple(v)


def _str_map(raw: Dict[str, Any], key: str) -> Dict[str, str]:
    v = raw.get(key) or {}
    if not isinstance(v, dict) or len(v) > MAX_LIST_ITEMS or \
            not all(isinstance(k, str) and isinstance(x, str) for k, x in v.items()):
        raise SessionError(f"{key} must map strings to strings")
    return dict(v)


def _obj(raw: Dict[str, Any], key: str) -> Dict[str, Any]:
    v = raw.get(key) or {}
    if not isinstance(v, dict):
        raise SessionError(f"{key} must be an object")
    return dict(v)


def _safe_rel(path: str) -> str:
    p = Path(path)
    if not path or "\x00" in path or p.is_absolute() or ".." in p.parts:
        raise SessionError(f"unsafe file path in session: {path!r}")
    return path
