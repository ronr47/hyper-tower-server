"""Candidate generation and validation (A02 + L07 + L11 gates).

The ENGINEER's files[] go through propose_patch (scope policy, expected base sha256, size), are staged,
hashed into candidate_hash (a changed candidate invalidates reviews and execution evidence) and must
pass the deterministic gates before any snapshot, build, test or vote happens.
"""

from __future__ import annotations

from typing import Any, Dict, List, Optional

from . import gates, prompts
from .flow import Repair, Stop
from .models import AgentId, TaskState
from .review import stale_reviews
from .txn import digest_map


def propose(p: Any, files: Dict[str, Optional[str]], objections: List[str]) -> None:
    t = p.t
    obj = p.ask(AgentId.ENGINEER, prompts.implement_prompt(t.title, prompts.requirement(t), p.plan, files,
                                                           objections), max_tokens=3000)
    proposed = obj.get("files")
    if not isinstance(proposed, list) or not proposed:
        raise Repair(["A02_ENGINEER response malformed: no files[] array"])
    p.tools.candidate = {}
    for item in proposed:
        if not isinstance(item, dict):
            raise Repair(["files[] entry is not an object"])
        extra = {}
        if t.baseline_files.get(str(item.get("path"))):
            extra["expected_sha256"] = t.baseline_files[str(item.get("path"))]
        r = p.tool("propose_patch", path=item.get("path"), content=item.get("content"), **extra)
        if not r.ok:
            if r.blocked_reason == "source_hash_mismatch":
                raise Stop(TaskState.BLOCKED, r.stderr)
            raise Repair([f"patch rejected: {r.stderr}"])
    set_candidate(p)
    findings = gates.candidate_findings(p.e.settings.repo_root, t.target_paths, p.tools.candidate)
    t.security_findings = findings
    if findings:
        p.e.ledger.append("security_gate", {"task_id": t.task_id, "candidate": t.candidate_hash,
                                            "findings": findings})
        raise Repair([f"deterministic gate (not overridable by votes): {f}" for f in findings])


def set_candidate(p: Any) -> None:
    t = p.t
    staged = p.txn.stage(p.tools.candidate)
    new_hash = digest_map(dict(staged), t.baseline_hash)
    if new_hash != t.candidate_hash and t.reviews:
        stale = stale_reviews(t.reviews, t.baseline_hash, new_hash)
        p.e.ledger.append("reviews_invalidated", {"task_id": t.task_id, "count": len(stale),
                                                  "old_candidate": t.candidate_hash, "new_candidate": new_hash})
        t.reviews = []
    if new_hash != t.candidate_hash:
        t.build_evidence, t.test_evidence, t.candidate_manifest_hash = {}, {}, ""
    t.candidate_files, t.candidate_hash = dict(staged), new_hash
