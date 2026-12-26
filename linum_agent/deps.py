"""Read-only dependency inspection over the manifests the read policy allows.

Supported: Cargo.toml, pyproject.toml, requirements*.txt, package.json, go.mod. Output is one
line per declared dependency: <manifest>\t<ecosystem>\t<section>\t<name>\t<spec>.
"""

from __future__ import annotations

import json
import re
import tomllib
from pathlib import Path
from typing import Any, Iterable, List, Tuple

from .policy import MAX_FILE_BYTES, iter_repo_files

MAX_MANIFESTS = 200
MAX_LINES = 2000
_REQ = re.compile(r"^\s*([A-Za-z0-9][A-Za-z0-9._-]*)\s*(\[[^\]]*\])?\s*([^;#]*)")
_GO_REQ = re.compile(r"^\s*([^\s()]+)\s+(v[^\s]+)")


def _spec(v: Any) -> str:
    if isinstance(v, str):
        return v
    if isinstance(v, dict):
        keys = ("version", "path", "git", "branch", "tag", "rev", "workspace", "optional")
        return ",".join(f"{k}={v[k]}" for k in keys if k in v) or "{table}"
    return str(v)


def _cargo(doc: dict) -> Iterable[Tuple[str, str, str]]:
    for sec in ("dependencies", "dev-dependencies", "build-dependencies"):
        for name, v in (doc.get(sec) or {}).items():
            yield sec, name, _spec(v)
    for name, v in ((doc.get("workspace") or {}).get("dependencies") or {}).items():
        yield "workspace.dependencies", name, _spec(v)


def _pyproject(doc: dict) -> Iterable[Tuple[str, str, str]]:
    proj = doc.get("project") or {}
    groups = [("dependencies", proj.get("dependencies") or [])]
    groups += [(f"optional.{k}", v) for k, v in (proj.get("optional-dependencies") or {}).items()]
    for sec, reqs in groups:
        for r in reqs:
            m = _REQ.match(r) if isinstance(r, str) else None
            if m:
                yield sec, m.group(1), m.group(3).strip() or "*"


def _parse(path: Path, rel: str) -> List[Tuple[str, str, str, str]]:
    name = path.name
    text = path.read_text(encoding="utf-8", errors="replace")
    if name == "Cargo.toml":
        return [("cargo", *row) for row in _cargo(tomllib.loads(text))]
    if name == "pyproject.toml":
        return [("python", *row) for row in _pyproject(tomllib.loads(text))]
    if name.startswith("requirements") and name.endswith(".txt"):
        out = []
        for line in text.splitlines():
            if line.strip().startswith(("#", "-")):
                continue
            m = _REQ.match(line)
            if m:
                out.append(("python", "requirements", m.group(1), m.group(3).strip() or "*"))
        return out
    if name == "package.json":
        doc = json.loads(text)
        return [("npm", sec, k, str(v)) for sec in ("dependencies", "devDependencies", "peerDependencies")
                for k, v in (doc.get(sec) or {}).items()]
    if name == "go.mod":
        out, in_block = [], False
        for line in text.splitlines():
            s = line.strip()
            if s.startswith("require ("):
                in_block = True
                continue
            if in_block and s == ")":
                in_block = False
                continue
            body = s[len("require "):] if s.startswith("require ") else (s if in_block else "")
            m = _GO_REQ.match(body) if body else None
            if m:
                out.append(("go", "require", m.group(1), m.group(2)))
        return out
    return []


def is_manifest(name: str) -> bool:
    return name in ("Cargo.toml", "pyproject.toml", "package.json", "go.mod") or \
        (name.startswith("requirements") and name.endswith(".txt"))


def inspect_dependencies(root: Path, rel_root: str = ".") -> Tuple[List[str], List[str]]:
    """Returns (rows, errors). Parse errors are reported per manifest, never swallowed."""
    files, _ = iter_repo_files(root, limit=50000)
    rows: List[str] = []
    errors: List[str] = []
    manifests = [f for f in files if is_manifest(Path(f).name)][:MAX_MANIFESTS]
    for rel in manifests:
        p = root / rel
        shown = rel if rel_root in (".", "") else f"{rel_root.rstrip('/')}/{rel}"
        if p.stat().st_size > MAX_FILE_BYTES:
            errors.append(f"{shown}: exceeds {MAX_FILE_BYTES} bytes")
            continue
        try:
            for eco, sec, name, spec in _parse(p, rel):
                rows.append(f"{shown}\t{eco}\t{sec}\t{name}\t{spec}")
        except (tomllib.TOMLDecodeError, json.JSONDecodeError, AttributeError, TypeError) as exc:
            errors.append(f"{shown}: {exc.__class__.__name__}: {exc}")
        if len(rows) >= MAX_LINES:
            rows.append("[truncated]")
            break
    return rows, errors
