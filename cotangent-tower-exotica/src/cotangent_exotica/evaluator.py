"""Exact F_2 evaluator, pushforward/transport, and interval-bounded estimates."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Mapping

from .errors import InvalidTermError
from .rewrite import normalize_steps
from .terms import AddF2, ConstF2, Deriv, Gen, MulF2, RelationSpec, Syz, Term, Trunc


@dataclass(frozen=True)
class IntervalBound:
    """Explicit closed interval [lo, hi] for non-exact complexity/rate bounds."""

    lo: float
    hi: float

    def __post_init__(self) -> None:
        if self.lo > self.hi:
            raise InvalidTermError(f"Invalid interval [{self.lo}, {self.hi}]")


@dataclass(frozen=True)
class ObstructionResult:
    """Obstruction metrics for a RelationSpec over Z/pZ with nilpotency bound."""

    cycle_count: int
    obstruction_mod_p: int
    liftable: bool


def evaluate_f2(term: Term, env: Mapping[int, int], max_steps: int = 256) -> int:
    """Evaluate a normalized term in F_2 given generator assignments env[i] in {0, 1}."""
    norm, _ = normalize_steps(term, max_steps=max_steps)
    if isinstance(norm, ConstF2):
        return norm.value & 1
    if isinstance(norm, Gen):
        return int(env.get(norm.index, 0)) & 1
    if isinstance(norm, Syz):
        a = int(env.get(norm.left_idx, 0)) & 1
        b = int(env.get(norm.right_idx, 0)) & 1
        return (a & b) & 1
    if isinstance(norm, AddF2):
        return (evaluate_f2(norm.left, env, max_steps) + evaluate_f2(norm.right, env, max_steps)) & 1
    if isinstance(norm, MulF2):
        return (evaluate_f2(norm.left, env, max_steps) & evaluate_f2(norm.right, env, max_steps)) & 1
    if isinstance(norm, Deriv):
        return evaluate_f2(norm.body, env, max_steps) & 1
    if isinstance(norm, Trunc):
        return evaluate_f2(norm.body, env, max_steps) & 1
    return 0


def pushforward_deriv(term: Term, shift_steps: int = 1) -> Term:
    """Transport a term forward along derivation order shift_steps."""
    if isinstance(term, bool) or not isinstance(shift_steps, int) or shift_steps < 0:
        raise InvalidTermError(f"shift_steps must be non-negative int, got {shift_steps!r}")
    if shift_steps == 0:
        return term
    return Deriv(term, order=shift_steps)


def bounded_complexity_interval(num_terms: int) -> IntervalBound:
    """Interval bound [lo, hi] for normalized step count per term."""
    if num_terms < 0:
        raise InvalidTermError("num_terms must be non-negative")
    return IntervalBound(lo=float(num_terms) * 0.5, hi=float(num_terms) * 16.0)


def evaluate_obstruction(spec: RelationSpec) -> ObstructionResult:
    """Compute mutual-relation cycle count, mod-p obstruction, and liftability."""
    spec.validate()
    edges = set(spec.relations)
    cycle_count = sum(1 for (u, v) in edges if u < v and (v, u) in edges)
    obstruction_mod_p = (cycle_count * spec.nilpotency) % spec.prime
    liftable = (cycle_count == 0) and (obstruction_mod_p == 0)
    return ObstructionResult(
        cycle_count=cycle_count,
        obstruction_mod_p=obstruction_mod_p,
        liftable=liftable,
    )
