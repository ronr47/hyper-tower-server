"""L01 Operator Intent Compiler: deterministic prompt-to-contract validation."""

from __future__ import annotations

import hashlib
import json
import re
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath
from typing import Iterable, List, Optional, Tuple

from .policy import PROTECTED_PARTS, ScopeViolation, read_denial, resolve_in_repo

_FORBIDDEN_PARTS = frozenset({
    ".git", ".env", ".ssh", ".aws", "configuration_keys", "__pycache__", "target", "node_modules",
})
# Inferred scope: whole whitespace-delimited tokens containing "/" (so "../x" and ".git/x" keep their
# leading dots and are rejected, not silently rewritten); surrounding quotes/punctuation are stripped
# and URLs are never treated as paths.
_TOKEN_STRIP_LEAD = "\"'`([<{"
_TOKEN_STRIP_TRAIL = "\"'`)]>},;:!?."
_PATH_CHARS_RE = re.compile(r"^[A-Za-z0-9_./-]+$")


class IntentValidationError(ValueError):
    """Raised when an operator prompt cannot compile to a safe IntentContract."""


@dataclass(frozen=True)
class IntentContract:
    task_title: str
    goal: str
    scope_paths: Tuple[str, ...] = ()
    acceptance_criteria: Tuple[str, ...] = ()
    max_repairs: int = 2
    max_tokens_per_call: Optional[int] = None  # None: per-role budgets apply; set: caps every role
    scope_inferred: bool = False
    unresolved_mentions: Tuple[str, ...] = ()
    contract_hash: str = field(init=False)

    def __post_init__(self) -> None:
        canonical = json.dumps(
            {
                "task_title": self.task_title,
                "goal": self.goal,
                "scope_paths": list(self.scope_paths),
                "acceptance_criteria": list(self.acceptance_criteria),
                "max_repairs": self.max_repairs,
                "max_tokens_per_call": self.max_tokens_per_call,
            },
            sort_keys=True,
            separators=(",", ":"),
        ).encode("utf-8")
        object.__setattr__(self, "contract_hash", hashlib.sha256(canonical).hexdigest())

    def to_dict(self) -> dict:
        return {
            "task_title": self.task_title,
            "goal": self.goal,
            "scope_paths": list(self.scope_paths),
            "acceptance_criteria": list(self.acceptance_criteria),
            "max_repairs": self.max_repairs,
            "max_tokens_per_call": self.max_tokens_per_call,
            "scope_inferred": self.scope_inferred,
            "unresolved_mentions": list(self.unresolved_mentions),
            "contract_hash": self.contract_hash,
        }


def _normalize_scope(paths: Iterable[str]) -> Tuple[str, ...]:
    cleaned: list[str] = []
    seen: set[str] = set()
    for raw in paths:
        s = raw.strip().replace("\\", "/")
        if not s:
            continue
        if "\x00" in s or s.startswith("/"):
            raise IntentValidationError(f"forbidden scope path: {s!r}")
        p = PurePosixPath(s)
        if ".." in p.parts:
            raise IntentValidationError(f"path traversal in scope: {s!r}")
        if any(part in _FORBIDDEN_PARTS or part in PROTECTED_PARTS or part.startswith(".env") for part in p.parts):
            raise IntentValidationError(f"restricted scope path: {s!r}")
        why = read_denial(p)
        if why:
            raise IntentValidationError(f"restricted scope path ({why}): {s!r}")
        norm = p.as_posix()
        if norm not in seen:
            seen.add(norm)
            cleaned.append(norm)
    return tuple(sorted(cleaned))


def compile_intent(
    task_title: str,
    prompt: str,
    *,
    explicit_scope: Iterable[str] = (),
    acceptance_criteria: Iterable[str] = (),
    max_repairs: int = 2,
    max_tokens_per_call: Optional[int] = None,
    repo_root: Optional[Path] = None,
) -> IntentContract:
    """Compile an operator request into a hashed contract. An explicit scope wins; otherwise paths
    named in the prompt are inferred. With repo_root, inferred paths must exist in the repository
    (others are reported as unresolved_mentions, never added to scope). An empty scope is rejected."""
    title = task_title.strip()
    goal = prompt.strip()
    if not title or len(title) > 120:
        raise IntentValidationError("task_title must be 1..120 characters")
    if not goal or len(goal) > 8000:
        raise IntentValidationError("prompt must be 1..8000 characters")
    if "\x00" in title or "\x00" in goal:
        raise IntentValidationError("NUL byte rejected in intent")
    if not (0 <= max_repairs <= 5):
        raise IntentValidationError("max_repairs must be in 0..5")
    if max_tokens_per_call is not None and not (16 <= max_tokens_per_call <= 4096):
        raise IntentValidationError("max_tokens_per_call must be in 16..4096")

    raw_scope = [s for s in explicit_scope if s.strip()]
    inferred, unresolved = not raw_scope, ()
    if inferred:
        raw_scope, unresolved = _infer_scope(goal, repo_root)
    scope = _normalize_scope(raw_scope) if raw_scope else ()
    if not scope:
        raise IntentValidationError("no writable scope: pass an explicit scope or name existing repo paths "
                                    "in the prompt" + (f" (unresolved: {', '.join(unresolved)})" if unresolved else ""))

    criteria = tuple(c.strip() for c in acceptance_criteria if c.strip())
    if not criteria:
        criteria = ("All authorized build/test checks pass", "5 non-author PASS verdicts")

    return IntentContract(
        task_title=title,
        goal=goal,
        scope_paths=scope,
        acceptance_criteria=criteria,
        max_repairs=max_repairs,
        max_tokens_per_call=max_tokens_per_call,
        scope_inferred=inferred,
        unresolved_mentions=tuple(unresolved),
    )


_BARE_FILE_RE = re.compile(r"^[A-Za-z0-9_-][A-Za-z0-9_.-]*\.[A-Za-z0-9]+$")


def _path_tokens(goal: str) -> Tuple[List[str], List[str]]:
    """(slash paths, bare file names). Bare names are only used when they exist in the repo."""
    paths: List[str] = []
    bare: List[str] = []
    for tok in goal.split():
        tok = tok.lstrip(_TOKEN_STRIP_LEAD).rstrip(_TOKEN_STRIP_TRAIL)
        if "://" in tok or not _PATH_CHARS_RE.match(tok):
            continue
        if "/" in tok:
            paths.append(tok)
        elif _BARE_FILE_RE.match(tok):
            bare.append(tok)
    return paths, bare


def _infer_scope(goal: str, repo_root: Optional[Path]) -> Tuple[List[str], Tuple[str, ...]]:
    tokens, bare = _path_tokens(goal)
    if repo_root is None:
        return tokens, ()
    found: List[str] = [b for b in bare if (repo_root / b).is_file() and not (repo_root / b).is_symlink()]
    missing: List[str] = []
    for tok in tokens:
        if tok.startswith("/") or ".." in PurePosixPath(tok).parts:
            found.append(tok)  # keep: _normalize_scope rejects it loudly
            continue
        try:
            exists = resolve_in_repo(repo_root, tok).exists()
        except ScopeViolation:
            exists = True  # escaping symlink etc.: let normalisation/policy reject it
        (found if exists else missing).append(tok)
    return found, tuple(missing)
