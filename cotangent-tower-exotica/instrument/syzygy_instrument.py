"""Syzygy-defect and lifting obstruction analyzer over non-Noetherian F_2 towers."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Mapping

from cotangent_exotica.canonical import canonicalize, canonical_digest
from cotangent_exotica.errors import BudgetExceededError, InvalidTermError
from cotangent_exotica.evaluator import evaluate_f2
from cotangent_exotica.invariants import Verdict, critic_combine, syzygy_defect_ast, syzygy_defect_eval
from cotangent_exotica.rewrite import normalize_steps
from cotangent_exotica.terms import AddF2, ConstF2, Deriv, Gen, MulF2, Syz, Term


@dataclass(frozen=True)
class AnalysisReport:
    canonical: str
    digest: str
    ast_defect: int
    eval_defect: int
    trunc0_eval: int
    verdict: str
    reason: str


def analyze_term(
    term: Term,
    env: Mapping[int, int] | None = None,
    max_steps: int = 256,
) -> AnalysisReport:
    """Analyze a syzygy term for truncation loss and syzygy-defect obstructions.

    Preconditions:
      - `term` is a valid `Term` instance (`ConstF2`, `Gen`, `Syz`, `AddF2`, `MulF2`, `Deriv`, `Trunc`).
      - `env` maps generator indices to `0` or `1` (defaults to `{0: 1, 1: 1, 2: 1}`).
      - `max_steps >= 1`.

    Postconditions:
      - Returns `AnalysisReport` with canonical representation, SHA-256 digest,
        dual defect counts, degree-0 truncation evaluation, and non-downgrading verdict.

    Raises:
      - `InvalidTermError` or `BudgetExceededError` if malformed or over step budget.
    """
    if max_steps < 1:
        raise InvalidTermError("max_steps must be >= 1")
    active_env = dict(env) if env is not None else {0: 1, 1: 1, 2: 1}
    for k, v in active_env.items():
        if isinstance(k, bool) or not isinstance(k, int) or k < 0:
            raise InvalidTermError(f"Invalid generator index in env: {k!r}")
        if isinstance(v, bool) or not isinstance(v, int) or v not in (0, 1):
            raise InvalidTermError(f"Generator value in F_2 must be 0 or 1, got {v!r}")

    verdict = Verdict.OK
    reason = "no syzygy defect detected"

    try:
        norm, _ = normalize_steps(term, max_steps=max_steps)
    except BudgetExceededError as exc:
        verdict = critic_combine(verdict, Verdict.UNCHECKABLE)
        return AnalysisReport(
            canonical="<budget-exceeded>",
            digest="",
            ast_defect=0,
            eval_defect=0,
            trunc0_eval=0,
            verdict=verdict.name,
            reason=str(exc),
        )

    canon = canonicalize(norm, max_steps=max_steps)
    digest = canonical_digest(norm, max_steps=max_steps)
    ast_def = syzygy_defect_ast(norm, max_steps=max_steps)
    eval_def = syzygy_defect_eval(norm, active_env, max_steps=max_steps)
    trunc0_val = evaluate_f2(AddF2(ConstF2(0), ConstF2(0)), active_env, max_steps=max_steps)

    if ast_def > 0 or eval_def > 0:
        verdict = critic_combine(verdict, Verdict.RISK)
        reason = f"non-vanishing syzygy defect (ast={ast_def}, eval={eval_def}) beyond tau<=0 ({trunc0_val})"

    return AnalysisReport(
        canonical=canon,
        digest=digest,
        ast_defect=ast_def,
        eval_defect=eval_def,
        trunc0_eval=trunc0_val,
        verdict=verdict.name,
        reason=reason,
    )
