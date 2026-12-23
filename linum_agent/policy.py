"""Fail-closed filesystem scope policy for every path a model or operator names."""

from __future__ import annotations

from pathlib import Path, PurePosixPath
from typing import Iterable, List, Tuple

MAX_PATH_LEN = 4096
MAX_FILE_BYTES = 512 * 1024
SKIP_DIRS = frozenset({".git", "target", "node_modules", "__pycache__", ".venv", ".claude"})
# Never writable by agents, even inside scope.
PROTECTED_PARTS = frozenset({".git", ".claude", ".ht-agent"})
PROTECTED_NAMES = frozenset({".env", "credentials.json", "settings.local.json", ".bastion.seal"})


class ScopeViolation(PermissionError):
    pass


def _clean_rel(raw: str) -> PurePosixPath:
    if not isinstance(raw, str) or not raw or len(raw) > MAX_PATH_LEN or "\x00" in raw:
        raise ScopeViolation(f"invalid path argument: {raw!r}"[:200])
    p = PurePosixPath(raw)
    if p.is_absolute():
        raise ScopeViolation(f"absolute paths are not accepted: {raw}")
    if any(part == ".." for part in p.parts):
        raise ScopeViolation(f"parent traversal is not accepted: {raw}")
    return p


def resolve_in_repo(repo_root: Path, raw: str) -> Path:
    """Resolve a repo-relative path; symlinks that leave the repo are rejected."""
    rel = _clean_rel(raw)
    root = repo_root.resolve()
    target = (root / rel).resolve()
    if target != root and root not in target.parents:
        raise ScopeViolation(f"path escapes repository root: {raw}")
    return target


def check_write_scope(repo_root: Path, raw: str, scope: Iterable[str]) -> Path:
    """A writable path must lie inside one declared scope entry and not be protected."""
    target = resolve_in_repo(repo_root, raw)
    rel = target.relative_to(repo_root.resolve())
    if any(part in PROTECTED_PARTS for part in rel.parts) or rel.name in PROTECTED_NAMES:
        raise ScopeViolation(f"protected path: {raw}")
    allowed: List[Path] = [resolve_in_repo(repo_root, s) for s in scope]
    if not allowed:
        raise ScopeViolation("task declares no writable scope")
    if not any(target == a or a in target.parents for a in allowed):
        raise ScopeViolation(f"path outside declared scope: {raw}")
    return target


def iter_repo_files(root: Path, limit: int = 400) -> Tuple[List[str], bool]:
    """List repo-relative files, skipping build/VCS dirs; returns (files, truncated)."""
    out: List[str] = []
    stack = [root]
    while stack:
        d = stack.pop()
        try:
            entries = sorted(d.iterdir(), key=lambda p: p.name)
        except OSError:
            continue
        for p in entries:
            if p.is_symlink():
                continue
            if p.is_dir():
                if p.name not in SKIP_DIRS:
                    stack.append(p)
            elif p.is_file():
                out.append(str(p.relative_to(root)))
                if len(out) >= limit:
                    return sorted(out), True
    return sorted(out), False
