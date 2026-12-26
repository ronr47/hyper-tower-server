"""L11 adversarial review tribunal: five non-author reviews, then the A06 assessment.

Each review is a separate inference request bound to (task, baseline, candidate, reviewer). The
deterministic gates are re-run first; a finding fails the round no matter how the models vote.
"""

from __future__ import annotations

from typing import Any, Dict

from . import prompts
from .gates import candidate_findings, review_receipt
from .models import ALL_AGENTS, AgentId, ReviewRecord, Verdict
from .review import evaluate_reviews, parse_review


class TribunalRejected(Exception):
    def __init__(self, objections: list) -> None:
        super().__init__("; ".join(objections))
        self.objections = objections


def exec_evidence(p: Any) -> Dict[str, str]:
    return {k: v for k, v in p.evidence.items() if k.startswith(("build_", "test_"))}


def review(p: Any) -> None:
    t = p.t
    findings = candidate_findings(p.e.settings.repo_root, t.target_paths, t.candidate_files and
                                  p.txn.read_staged(t.candidate_files))
    if findings:
        t.security_findings = findings
        raise TribunalRejected([f"deterministic gate (not overridable by votes): {f}" for f in findings])
    diff = p.tool("inspect_diff").stdout
    p.evidence["diff"] = diff
    for reviewer in ALL_AGENTS:
        if reviewer == AgentId(t.author):
            continue
        obj = p.ask(reviewer, prompts.review_prompt(prompts.ROLE_FOCUS[reviewer.value], t.title, prompts.requirement(t),
                                                    diff, exec_evidence(p)))
        verdict, objections, ev = parse_review(None if "_malformed" in obj else obj)
        rec = ReviewRecord(t.task_id, t.baseline_hash, t.candidate_hash, reviewer, verdict, ev, objections)
        t.reviews.append(rec)
        p.e.ledger.append("review_vote", {**rec.__dict__, "reviewer": reviewer.value, "verdict": verdict.value,
                                          "receipt": review_receipt(rec), "transaction_id": t.transaction_id})
    executed = bool(t.build_evidence.get("exit_code") == 0 and t.test_evidence.get("exit_code") == 0)
    ok, why, active = evaluate_reviews(t.reviews, AgentId(t.author), t.baseline_hash, t.candidate_hash,
                                       execution_checks_passed=executed)
    p.e.store.save(t)
    if not ok:
        raise TribunalRejected([why] + [f"{r.reviewer.value}: {o}" for r in active if r.verdict != Verdict.PASS
                                        for o in r.material_objections])


def assess(p: Any) -> None:
    t = p.t
    verdicts = [f"{r.reviewer.value}={r.verdict.value}" for r in t.reviews if r.candidate_hash == t.candidate_hash]
    obj = p.ask(AgentId.ASSESSOR, prompts.assess_prompt(t.title, prompts.requirement(t), p.plan, p.evidence.get("diff", ""),
                                                        verdicts, exec_evidence(p)))
    verdict, objections, _ = parse_review(None if "_malformed" in obj else obj)
    t.artifacts["assessment"] = {"verdict": verdict.value, "objections": objections,
                                 "candidate_hash": t.candidate_hash}
    if verdict != Verdict.PASS:
        raise TribunalRejected([f"A06_ASSESSOR {verdict.value}: {'; '.join(objections)}"])
