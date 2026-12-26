from __future__ import annotations

from enum import IntEnum
from typing import Mapping

from .errors import BudgetExceededError, InvalidTermError
from .evaluator import evaluate_f2
from .rewrite import normalize_steps
from .terms import AddF2, ConstF2, Deriv, Gen, MulF2, RelationSpec, Syz, Term, Trunc


class Verdict(IntEnum):
    OK = 0
    RISK = 1
    UNCHECKABLE = 2


def critic_combine(current: Verdict, incoming: Verdict) -> Verdict:
    return Verdict(max(int(current), int(incoming)))


def syzygy_defect_ast(term: Term, max_steps: int = 256) -> int:
    norm, _ = normalize_steps(term, max_steps=max_steps)

    def _count(node: Term) -> int:
        if isinstance(node, (ConstF2, Gen)):
            return 0
        if isinstance(node, Syz):
            return 1
        if isinstance(node, (AddF2, MulF2)):
            return _count(node.left) + _count(node.right)
        if isinstance(node, Deriv):
            return node.order + _count(node.body)
        if isinstance(node, Trunc):
            return _count(node.body)
        raise InvalidTermError(f"Unsupported term node: {type(node).__name__}")

    return _count(norm)


def syzygy_defect_eval(
    term: Term,
    env: Mapping[int, int] | None = None,
    max_steps: int = 256,
) -> int:
    if max_steps < 1:
        raise BudgetExceededError("max_steps must be >= 1")
    val = evaluate_f2(term, env=env, max_steps=max_steps)
    ast_def = syzygy_defect_ast(term, max_steps=max_steps)
    return (ast_def + (val & 1)) if ast_def > 0 else (val & 1)


def obs_primary(spec: RelationSpec) -> int:
    spec.validate()
    edges = set(spec.relations)
    locked = sum(1 for (u, v) in edges if (v, u) in edges and u != v) // 2
    return (locked * spec.nilpotency) % spec.prime


def obs_dual(spec: RelationSpec) -> int:
    spec.validate()
    adj: dict[int, set[int]] = {i: set() for i in range(spec.generators)}
    for u, v in spec.relations:
        adj[u].add(v)
    mutual_pairs = 0
    for u in range(spec.generators):
        for v in adj[u]:
            if u < v and u in adj[v]:
                mutual_pairs += 1
    return (mutual_pairs * spec.nilpotency) % spec.prime


def diff_invariants(spec: RelationSpec) -> tuple[bool, int, int]:
    a = obs_primary(spec)
    b = obs_dual(spec)
    return (a == b, a, b)
