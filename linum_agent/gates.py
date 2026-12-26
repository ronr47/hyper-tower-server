"""Deterministic safety gates and the candidate manifest (L11/L12 support).

Gates run on the exact candidate bytes and cannot be overridden by any model vote: a finding blocks
review, assessment and promotion. The manifest binds every identity the brief requires into one
canonical SHA-256 so approval names exactly one candidate with exactly one body of evidence.
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
from typing import Any, Dict, Iterable, List

from .ledger import scan_for_secrets
from .policy import MAX_FILE_BYTES, ScopeViolation, check_write_scope

TOOL_PERMISSIONS = ("list_files", "read_file", "search_source", "inspect_symbol", "inspect_dependencies",
                    "propose_patch", "inspect_diff", "verify_snapshot", "compile:sandbox", "run_tests:sandbox",
                    "rollback_transaction", "request_operator_approval")


def candidate_findings(repo: Path, scope: Iterable[str], files: Dict[str, str]) -> List[str]:
    """Every reason the candidate must not proceed; empty means the deterministic gates pass."""
    out: List[str] = []
    scope = list(scope)
    if not files:
        out.append("empty candidate")
    for rel, content in sorted(files.items()):
        try:
            check_write_scope(repo, rel, scope)
        except ScopeViolation as exc:
            out.append(f"scope: {exc}")
        data = content.encode("utf-8", "replace")
        if len(data) > MAX_FILE_BYTES:
            out.append(f"size: {rel} is {len(data)} bytes > {MAX_FILE_BYTES}")
        if "\x00" in content:
            out.append(f"binary: {rel} contains NUL bytes")
        for pat in scan_for_secrets(content):
            out.append(f"secret: {rel} matches {pat[:40]}")
    return out


def evidence_digest(label: str, exit_code: int, output: str) -> Dict[str, Any]:
    return {"label": label, "exit_code": exit_code,
            "sha256": hashlib.sha256(output.encode("utf-8", "replace")).hexdigest(), "bytes": len(output)}


def review_receipt(review: Any) -> str:
    body = {"task_id": review.task_id, "baseline_hash": review.baseline_hash,
            "candidate_hash": review.candidate_hash, "reviewer": review.reviewer.value,
            "verdict": review.verdict.value, "evidence": list(review.observed_evidence),
            "objections": list(review.material_objections)}
    return hashlib.sha256(json.dumps(body, sort_keys=True).encode()).hexdigest()


def manifest(task: Any) -> Dict[str, Any]:
    return {"task_id": task.task_id, "contract_hash": task.contract_hash,
            "transaction_id": task.transaction_id, "baseline_hash": task.baseline_hash,
            "candidate_hash": task.candidate_hash, "snapshot_hash": task.snapshot_hash,
            "tool_permissions": list(task.tool_permissions), "build_evidence": task.build_evidence,
            "test_evidence": task.test_evidence,
            "review_receipts": sorted(review_receipt(r) for r in task.reviews
                                      if r.candidate_hash == task.candidate_hash)}


def manifest_hash(task: Any) -> str:
    return hashlib.sha256(json.dumps(manifest(task), sort_keys=True).encode()).hexdigest()


def manifest_problems(task: Any) -> List[str]:
    """Fail-closed completeness check before approval or promotion."""
    m = manifest(task)
    probs = [f"missing {k}" for k in ("contract_hash", "transaction_id", "baseline_hash", "candidate_hash",
                                       "snapshot_hash")
             if not m[k]]
    for k in ("build_evidence", "test_evidence"):
        ev = m[k]
        if not isinstance(ev, dict) or ev.get("exit_code") != 0:
            probs.append(f"{k} missing or not successful")
    if len(m["review_receipts"]) < 5:
        probs.append(f"only {len(m['review_receipts'])} review receipts bound to this candidate")
    return probs
