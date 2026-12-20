"""Deterministic rewriting engine for cyclic residual terms."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Dict, List, Optional, Tuple

from .terms import (
    BOT_SYMBOL,
    DEFAULT_MAGMA_TABLE,
    ResAtom,
    ResLoop,
    ResSeq,
    ResTerm,
)


@dataclass(frozen=True)
class RewriteTrace:
    steps: Tuple[str, ...]
    final_term: ResTerm


def _is_bot(term: ResTerm) -> bool:
    return isinstance(term, ResAtom) and term.name == BOT_SYMBOL


def rewrite_step(
    term: ResTerm,
    horizon: int = 2,
    magma: Optional[Dict[Tuple[str, str], str]] = None,
    step_budget: int = 10_000,
) -> Tuple[ResTerm, Optional[str]]:
    """Perform a single deterministic rewrite step (R1, R2, R3).

    Returns (new_term, rule_applied_or_None).
    """
    if horizon < 1:
        raise ValueError("horizon must be >= 1")
    if step_budget <= 0:
        raise ValueError("step_budget must be positive")

    table = magma if magma is not None else DEFAULT_MAGMA_TABLE

    if isinstance(term, ResLoop):
        if term.step_index > horizon:
            return ResAtom(BOT_SYMBOL), f"R2:loop_horizon({term.step_index}>{horizon}->BOT)"
        if _is_bot(term.body):
            return ResAtom(BOT_SYMBOL), "R1:loop_bot_absorb"
        new_body, rule = rewrite_step(term.body, horizon=horizon, magma=table, step_budget=step_budget - 1)
        if rule is not None:
            return ResLoop(term.step_index, new_body), rule
        return term, None

    if isinstance(term, ResSeq):
        if _is_bot(term.left) or _is_bot(term.right):
            return ResAtom(BOT_SYMBOL), "R1:seq_bot_absorb"
        if isinstance(term.left, ResAtom) and isinstance(term.right, ResAtom):
            pair = (term.left.name, term.right.name)
            if pair in table:
                target = table[pair]
                return ResAtom(target), f"R3:magma({pair[0]}*{pair[1]}->{target})"
        new_left, l_rule = rewrite_step(term.left, horizon=horizon, magma=table, step_budget=step_budget - 1)
        if l_rule is not None:
            return ResSeq(new_left, term.right), l_rule
        new_right, r_rule = rewrite_step(term.right, horizon=horizon, magma=table, step_budget=step_budget - 1)
        if r_rule is not None:
            return ResSeq(term.left, new_right), r_rule
        return term, None

    return term, None


def normalize_residual(
    term: ResTerm,
    horizon: int = 2,
    magma: Optional[Dict[Tuple[str, str], str]] = None,
    max_steps: int = 10_000,
) -> RewriteTrace:
    """Normalize a residual term to its unique fixed point under R1-R3."""
    table = magma if magma is not None else DEFAULT_MAGMA_TABLE
    current = term
    applied: List[str] = []

    for _ in range(max_steps):
        nxt, rule = rewrite_step(current, horizon=horizon, magma=table, step_budget=max_steps)
        if rule is None:
            return RewriteTrace(steps=tuple(applied), final_term=current)
        applied.append(rule)
        current = nxt

    return RewriteTrace(steps=tuple(applied), final_term=current)
