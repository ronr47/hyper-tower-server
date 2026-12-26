"""Fail-closed filesystem scope policy for every path a model or operator names."""

from __future__ import annotations

import re
from pathlib import Path, PurePosixPath
from typing import Iterable, List, Optional, Tuple

MAX_PATH_LEN = 4096
MAX_FILE_BYTES = 512 * 1024
MAX_DEPTH = 24
# Never descended into for discovery or context: VCS, other worktrees, caches, build output, keys.
SKIP_DIRS = frozenset({".git", ".claude", ".ht-agent", "target", "node_modules", "__pycache__", "dist",
                       "build", ".mypy_cache", ".pytest_cache", ".ruff_cache", ".cache", "configuration_keys",
                       ".gnupg", ".ssh"})
SKIP_DIR_PREFIXES = (".venv", "venv", "build-")
# Never writable by agents, even inside scope.
PROTECTED_PARTS = frozenset({".git", ".claude", ".ht-agent", "configuration_keys", ".ssh", ".gnupg"})
PROTECTED_NAMES = frozenset({".env", "credentials.json", "settings.local.json", ".bastion.seal"})
# Never readable by agents (and so never sent to a model): secrets and generated artifacts.
_DENY_NAME = re.compile(r"(?i)^(\.env(\..*)?|credentials(\.json)?|settings\.local\.json|\.bastion\.seal|"
                        r"id_(rsa|dsa|ecdsa|ed25519)(\.pub)?|known_hosts|authorized_keys|\.netrc|\.pgpass|"
                        r".*\.(pem|key|p12|pfx|jks|keystore|gpg|asc|kdbx)|.*secret.*|.*\.token)$")
_DENY_SUFFIX = frozenset({".pyc", ".pyo", ".o", ".a", ".so", ".dylib", ".dll", ".exe", ".img", ".ll",
                          ".bin", ".gguf", ".safetensors", ".iso", ".qcow2", ".rlib", ".rmeta"})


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


def _skip_dir(name: str) -> bool:
    return name in SKIP_DIRS or name.startswith(SKIP_DIR_PREFIXES)


def read_denial(rel: PurePosixPath) -> Optional[str]:
    """Why a repo-relative path must never be read into context, or None if it may be."""
    for part in rel.parts[:-1]:
        if _skip_dir(part):
            return f"excluded directory: {part}"
    name = rel.name
    if _skip_dir(name):
        return f"excluded directory: {name}"
    if _DENY_NAME.match(name):
        return f"credential or secret file: {name}"
    if PurePosixPath(name).suffix.lower() in _DENY_SUFFIX:
        return f"generated or binary artifact: {name}"
    return None


def resolve_for_read(repo_root: Path, raw: str) -> Path:
    """resolve_in_repo plus the read-deny policy (applied to the resolved, real path)."""
    target = resolve_in_repo(repo_root, raw)
    root = repo_root.resolve()
    if target != root:
        why = read_denial(PurePosixPath(target.relative_to(root).as_posix()))
        if why:
            raise ScopeViolation(f"read denied ({why}): {raw}")
    return target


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
    why = read_denial(PurePosixPath(rel.as_posix()))
    if why:
        raise ScopeViolation(f"protected path ({why}): {raw}")
    allowed: List[Path] = [resolve_in_repo(repo_root, s) for s in scope]
    if not allowed:
        raise ScopeViolation("task declares no writable scope")
    if not any(target == a or a in target.parents for a in allowed):
        raise ScopeViolation(f"path outside declared scope: {raw}")
    return target


def iter_repo_files(root: Path, limit: int = 400, max_depth: int = MAX_DEPTH) -> Tuple[List[str], bool]:
    """Bounded discovery: repo-relative files that the read policy allows, skipping symlinks,
    excluded directories and anything deeper than max_depth. Returns (files, truncated)."""
    out: List[str] = []
    truncated = False
    stack: List[Tuple[Path, int]] = [(root, 0)]
    while stack:
        d, depth = stack.pop()
        try:
            entries = sorted(d.iterdir(), key=lambda p: p.name)
        except OSError:
            continue
        for p in entries:
            if p.is_symlink():
                continue
            if p.is_dir():
                if _skip_dir(p.name):
                    continue
                if depth + 1 > max_depth:
                    truncated = True
                    continue
                stack.append((p, depth + 1))
            elif p.is_file():
                rel = p.relative_to(root)
                if read_denial(PurePosixPath(rel.as_posix())):
                    continue
                out.append(str(rel))
                if len(out) >= limit:
                    return sorted(out), True
    return sorted(out), truncated
