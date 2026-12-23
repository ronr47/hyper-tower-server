"""Adversarial five-reviewer protocol bound to (task, baseline hash, candidate hash).

A single VETO blocks; any BLOCK prevents approval; the author's vote never counts;
reviews for any other candidate are stale and ignored; five PASS votes still need
successful independent execution checks.
"""

from __future__ import annotations

import hashlib
from typing import Any, Dict, List, Tuple

from .models import ALL_AGENTS, AgentId, ReviewRecord, Verdict


def compute_candidate_hash(files_and_contents: Dict[str, str]) -> str:
    h = hashlib.sha256()
    for path in sorted(files_and_contents):
        h.update(path.encode("utf-8") + b"\x00" + files_and_contents[path].encode("utf-8") + b"\n")
    return h.hexdigest()


def parse_review(obj: Any) -> Tuple[Verdict, List[str], List[str]]:
    """Map a reviewer's JSON object to a verdict; anything malformed is a BLOCK."""
    if not isinstance(obj, dict):
        return Verdict.BLOCK, ["malformed reviewer response: no JSON object"], []
    raw = obj.get("verdict")
    try:
        verdict = Verdict(str(raw).strip().upper())
    except ValueError:
        return Verdict.BLOCK, [f"malformed reviewer response: verdict={raw!r}"], []
    objections = [str(o)[:2000] for o in obj.get("objections", []) if str(o).strip()] \
        if isinstance(obj.get("objections"), list) else []
    evidence = [str(e)[:2000] for e in obj.get("evidence", [])] if isinstance(obj.get("evidence"), list) else []
    if verdict != Verdict.PASS and not objections:
        objections = [f"{verdict.value} without stated objection"]
    return verdict, objections, evidence


def stale_reviews(reviews: List[ReviewRecord], baseline_hash: str, candidate_hash: str) -> List[ReviewRecord]:
    return [r for r in reviews if r.baseline_hash != baseline_hash or r.candidate_hash != candidate_hash]


def evaluate_reviews(reviews: List[ReviewRecord], author: AgentId, baseline_hash: str, candidate_hash: str,
                     execution_checks_passed: bool) -> Tuple[bool, str, List[ReviewRecord]]:
    expected = [a for a in ALL_AGENTS if a != author]
    valid: Dict[AgentId, ReviewRecord] = {}
    for rev in reviews:
        if rev.reviewer == author:
            continue
        if rev.baseline_hash != baseline_hash or rev.candidate_hash != candidate_hash:
            continue
        valid[rev.reviewer] = rev
    active = [valid[r] for r in expected if r in valid]
    missing = [r.value for r in expected if r not in valid]
    if missing:
        return False, f"missing_reviewers:{','.join(missing)}", active
    for rev in active:
        if rev.verdict == Verdict.VETO:
            return False, f"veto_by:{rev.reviewer.value}", active
    for rev in active:
        if rev.verdict == Verdict.BLOCK:
            return False, f"block_by:{rev.reviewer.value}", active
    if not execution_checks_passed:
        return False, "execution_checks_not_passed", active
    return True, "APPROVED_5_OF_5_PASS", active
