"""Deterministic rewrite engine over F_2 syzygy terms."""

from __future__ import annotations

from .errors import BudgetExceededError
from .terms import AddF2, ConstF2, Deriv, Gen, MulF2, Syz, Term, Trunc


def _ast_key(t: Term) -> tuple:
    if isinstance(t, ConstF2):
        return (0, t.value)
    if isinstance(t, Gen):
        return (1, t.index)
    if isinstance(t, Syz):
        return (2, t.left_idx, t.right_idx)
    if isinstance(t, Deriv):
        return (3, t.order, _ast_key(t.body))
    if isinstance(t, Trunc):
        return (4, t.max_order, _ast_key(t.body))
    if isinstance(t, MulF2):
        return (5, _ast_key(t.left), _ast_key(t.right))
    if isinstance(t, AddF2):
        return (6, _ast_key(t.left), _ast_key(t.right))
    return (99, str(t))


def step(term: Term) -> tuple[Term, bool]:
    """Perform one deterministic rewrite step. Returns (new_term, changed)."""
    if isinstance(term, Trunc):
        if (term.body.order if isinstance(term.body, Deriv) else 0) > term.max_order:
            return ConstF2(0), True
        if isinstance(term.body, ConstF2):
            return term.body, True
        sub, ch = step(term.body)
        if ch:
            return Trunc(sub, term.max_order), True
        return term.body, True

    if isinstance(term, Deriv):
        if term.order == 0:
            return term.body, True
        if isinstance(term.body, ConstF2):
            return ConstF2(0), True
        if isinstance(term.body, Gen):
            # Derivation along non-well-founded shift: d(x_i) = x_{i+1} + syz(i, i+1)
            shifted = AddF2(Gen(term.body.index + 1), Syz(term.body.index, term.body.index + 1))
            if term.order == 1:
                return shifted, True
            return Deriv(shifted, term.order - 1), True
        if isinstance(term.body, Syz):
            # Syzygy derivation yields zero in F_2 mod syzygy-annihilation
            if term.order == 1:
                return ConstF2(0), True
            return Deriv(ConstF2(0), term.order - 1), True
        if isinstance(term.body, AddF2):
            d_left = Deriv(term.body.left, term.order)
            d_right = Deriv(term.body.right, term.order)
            return AddF2(d_left, d_right), True
        if isinstance(term.body, MulF2):
            if term.order == 1:
                u, v = term.body.left, term.body.right
                return AddF2(MulF2(Deriv(u, 1), v), MulF2(u, Deriv(v, 1))), True
            return Deriv(Deriv(term.body, 1), term.order - 1), True

    if isinstance(term, MulF2):
        a, b = term.left, term.right
        if isinstance(a, ConstF2) and a.value == 0:
            return ConstF2(0), True
        if isinstance(b, ConstF2) and b.value == 0:
            return ConstF2(0), True
        if isinstance(a, ConstF2) and a.value == 1:
            return b, True
        if isinstance(b, ConstF2) and b.value == 1:
            return a, True
        if isinstance(a, Gen) and isinstance(b, Gen):
            if a.index == b.index:
                # Characteristic-2 square-zero on generators: x_i^2 = 0
                return ConstF2(0), True
            i, j = (a.index, b.index) if a.index < b.index else (b.index, a.index)
            return Syz(i, j), True
        if isinstance(a, AddF2):
            return AddF2(MulF2(a.left, b), MulF2(a.right, b)), True
        if isinstance(b, AddF2):
            return AddF2(MulF2(a, b.left), MulF2(a, b.right)), True
        na, ca = step(a)
        if ca:
            return MulF2(na, b), True
        nb, cb = step(b)
        if cb:
            return MulF2(a, nb), True
        if _ast_key(a) > _ast_key(b):
            return MulF2(b, a), True

    if isinstance(term, AddF2):
        a, b = term.left, term.right
        if isinstance(a, ConstF2) and a.value == 0:
            return b, True
        if isinstance(b, ConstF2) and b.value == 0:
            return a, True
        if a == b:
            # Characteristic-2 self-cancellation: u + u = 0
            return ConstF2(0), True
        if isinstance(a, ConstF2) and isinstance(b, ConstF2):
            return ConstF2((a.value + b.value) & 1), True
        na, ca = step(a)
        if ca:
            return AddF2(na, b), True
        nb, cb = step(b)
        if cb:
            return AddF2(a, nb), True
        if _ast_key(a) > _ast_key(b):
            return AddF2(b, a), True

    return term, False


def normalize_steps(term: Term, max_steps: int = 256) -> tuple[Term, int]:
    """Normalize term up to max_steps. Returns (normal_term, steps_taken)."""
    cur = term
    for s in range(max_steps):
        nxt, changed = step(cur)
        if not changed:
            return cur, s
        cur = nxt
    raise BudgetExceededError(f"Rewrite exceeded max_steps={max_steps}")
