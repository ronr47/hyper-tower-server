"""L14 Portable Session Restoration Engine: checkpoint, export, import, and migration.

integrity_hash is an UNKEYED SHA-256 over the canonical, sanitized payload: it detects corruption and
accidental edits, not a deliberate re-hash by someone who can write the file. Imported bundles are
untrusted input and are validated for type, size and path safety before use.
"""

from __future__ import annotations

import hashlib
import json
import os
import tempfile
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, Iterable, Tuple

from .redact import sanitize_value, secret_key  # noqa: F401  (re-exported API)
from .session_validate import SessionError, _obj, _safe_rel, _str, _str_list, _str_map

SESSION_SCHEMA_VERSION = "linum.session.v1"

MAX_BUNDLE_BYTES = 4 * 1024 * 1024




def _canonical_json(obj: Any) -> str:
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True)


def _sha256_text(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


@dataclass(frozen=True)
class SessionBundle:
    schema_version: str
    created_at: str
    project_root_label: str
    architecture_summary: str
    file_paths: Tuple[str, ...] = ()
    verified_results: Tuple[str, ...] = ()
    unresolved_defects: Tuple[str, ...] = ()
    artifact_hashes: Dict[str, str] = field(default_factory=dict)
    task_state: Dict[str, Any] = field(default_factory=dict)
    pending_operations: Tuple[str, ...] = ()
    rejected_approaches: Tuple[str, ...] = ()
    operator_preferences: Dict[str, Any] = field(default_factory=dict)
    security_boundaries: Tuple[str, ...] = ()
    provider_hint: str = "unspecified"
    integrity_hash: str = field(init=False)

    def _payload(self) -> Dict[str, Any]:
        return {
            "schema_version": self.schema_version,
            "created_at": self.created_at,
            "project_root_label": sanitize_value(self.project_root_label),
            "architecture_summary": sanitize_value(self.architecture_summary),
            "file_paths": sanitize_value(sorted(set(self.file_paths))),
            "verified_results": sanitize_value(list(self.verified_results)),
            "unresolved_defects": sanitize_value(list(self.unresolved_defects)),
            "artifact_hashes": sanitize_value({k: v for k, v in sorted(self.artifact_hashes.items())}),
            "task_state": sanitize_value(self.task_state),
            "pending_operations": sanitize_value(list(self.pending_operations)),
            "rejected_approaches": sanitize_value(list(self.rejected_approaches)),
            "operator_preferences": sanitize_value(self.operator_preferences),
            "security_boundaries": sanitize_value(list(self.security_boundaries)),
            "provider_hint": sanitize_value(self.provider_hint),
        }

    def __post_init__(self) -> None:
        if self.schema_version != SESSION_SCHEMA_VERSION:
            raise SessionError(f"unsupported schema_version: {self.schema_version!r}")
        digest = _sha256_text(_canonical_json(self._payload()))
        object.__setattr__(self, "integrity_hash", digest)

    def to_dict(self) -> Dict[str, Any]:
        data = self._payload()
        data["integrity_hash"] = self.integrity_hash
        return data

    def migrate_provider(self, new_provider: str) -> "SessionBundle":
        """Return a new integrity-signed bundle targeting a different LLM provider."""
        target = new_provider.strip()
        if not target or "\x00" in target:
            raise SessionError("invalid target provider")
        return SessionBundle(
            schema_version=self.schema_version,
            created_at=datetime.now(timezone.utc).isoformat(),
            project_root_label=self.project_root_label,
            architecture_summary=self.architecture_summary,
            file_paths=self.file_paths,
            verified_results=self.verified_results,
            unresolved_defects=self.unresolved_defects,
            artifact_hashes=dict(self.artifact_hashes),
            task_state=dict(self.task_state),
            pending_operations=self.pending_operations,
            rejected_approaches=self.rejected_approaches,
            operator_preferences=dict(self.operator_preferences),
            security_boundaries=self.security_boundaries,
            provider_hint=target,
        )


def create_session_bundle(
    *,
    project_root_label: str,
    architecture_summary: str,
    file_paths: Iterable[str] = (),
    verified_results: Iterable[str] = (),
    unresolved_defects: Iterable[str] = (),
    artifact_hashes: Dict[str, str] | None = None,
    task_state: Dict[str, Any] | None = None,
    pending_operations: Iterable[str] = (),
    rejected_approaches: Iterable[str] = (),
    operator_preferences: Dict[str, Any] | None = None,
    security_boundaries: Iterable[str] = (),
    provider_hint: str = "unspecified",
) -> SessionBundle:
    return SessionBundle(
        schema_version=SESSION_SCHEMA_VERSION,
        created_at=datetime.now(timezone.utc).isoformat(),
        project_root_label=project_root_label.strip(),
        architecture_summary=architecture_summary,
        file_paths=tuple(file_paths),
        verified_results=tuple(verified_results),
        unresolved_defects=tuple(unresolved_defects),
        artifact_hashes=dict(artifact_hashes or {}),
        task_state=dict(task_state or {}),
        pending_operations=tuple(pending_operations),
        rejected_approaches=tuple(rejected_approaches),
        operator_preferences=dict(operator_preferences or {}),
        security_boundaries=tuple(security_boundaries),
        provider_hint=provider_hint,
    )


def export_session(bundle: SessionBundle, dest: Path) -> str:
    """Atomically write a sanitized session bundle with 0600 permissions."""
    dest = Path(dest)
    if not dest.parent.exists():
        dest.parent.mkdir(parents=True, mode=0o700)
    serialized = json.dumps(bundle.to_dict(), indent=2, sort_keys=True) + "\n"
    fd, tmp_name = tempfile.mkstemp(dir=dest.parent, prefix=".session-")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(serialized)
            fh.flush()
            os.fsync(fh.fileno())
        os.chmod(tmp_name, 0o600)
        os.replace(tmp_name, dest)
        dfd = os.open(dest.parent, os.O_RDONLY)
        try:
            os.fsync(dfd)
        finally:
            os.close(dfd)
    finally:
        if os.path.exists(tmp_name):
            os.unlink(tmp_name)
    return bundle.integrity_hash


def import_session(src: Path) -> SessionBundle:
    """Load and verify a session bundle, rejecting tampering or bad schema."""
    src = Path(src)
    if not src.is_file() or src.is_symlink():
        raise SessionError(f"invalid session file: {src}")
    if src.stat().st_size > MAX_BUNDLE_BYTES:
        raise SessionError(f"session file exceeds {MAX_BUNDLE_BYTES} bytes")
    try:
        raw = json.loads(src.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError) as exc:
        raise SessionError(f"cannot read session file: {exc}") from exc
    if not isinstance(raw, dict):
        raise SessionError("session payload must be a JSON object")
    expected = raw.get("integrity_hash")
    if not isinstance(expected, str) or len(expected) != 64:
        raise SessionError("missing or malformed integrity_hash")
    bundle = SessionBundle(
        schema_version=_str(raw, "schema_version"),
        created_at=_str(raw, "created_at"),
        project_root_label=_str(raw, "project_root_label"),
        architecture_summary=_str(raw, "architecture_summary"),
        file_paths=tuple(_safe_rel(p) for p in _str_list(raw, "file_paths")),
        verified_results=_str_list(raw, "verified_results"),
        unresolved_defects=_str_list(raw, "unresolved_defects"),
        artifact_hashes=_str_map(raw, "artifact_hashes"),
        task_state=_obj(raw, "task_state"),
        pending_operations=_str_list(raw, "pending_operations"),
        rejected_approaches=_str_list(raw, "rejected_approaches"),
        operator_preferences=_obj(raw, "operator_preferences"),
        security_boundaries=_str_list(raw, "security_boundaries"),
        provider_hint=_str(raw, "provider_hint", "unspecified"),
    )
    if bundle.integrity_hash != expected:
        raise SessionError("integrity_hash mismatch: session bundle tampered or corrupted")
    return bundle
