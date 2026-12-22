"""Canonical representation and digest utilities for syzygy towers and AST terms."""

from __future__ import annotations

import hashlib
import json
from typing import Any, Union

from .terms import AddF2, ConstF2, Deriv, Gen, MulF2, RelationSpec, Syz, Term, Trunc

CanonicalPayload = Union[
    tuple[int, int, int, tuple[tuple[int, int], ...]],
    tuple[Any, ...],
]


def _term_to_tree(node: Term) -> tuple[Any, ...]:
    if isinstance(node, ConstF2):
        return ("const", node.value & 1)
    if isinstance(node, Gen):
        return ("gen", node.index)
    if isinstance(node, Syz):
        return ("syz", node.left_idx, node.right_idx)
    if isinstance(node, AddF2):
        left_t = _term_to_tree(node.left)
        right_t = _term_to_tree(node.right)
        a, b = sorted((left_t, right_t), key=repr)
        return ("add", a, b)
    if isinstance(node, MulF2):
        left_t = _term_to_tree(node.left)
        right_t = _term_to_tree(node.right)
        a, b = sorted((left_t, right_t), key=repr)
        return ("mul", a, b)
    if isinstance(node, Deriv):
        return ("deriv", node.order, _term_to_tree(node.body))
    if isinstance(node, Trunc):
        return ("trunc", node.max_order, _term_to_tree(node.body))
    raise TypeError(f"Unsupported term node: {type(node).__name__}")


def canonicalize(
    spec_or_term: Union[RelationSpec, Term],
    max_steps: int = 256,
) -> CanonicalPayload:
    if isinstance(spec_or_term, RelationSpec):
        spec_or_term.validate()
        edges = tuple(sorted(set(spec_or_term.relations)))
        return (
            spec_or_term.prime,
            spec_or_term.generators,
            spec_or_term.nilpotency,
            edges,
        )
    if max_steps < 1:
        raise ValueError("max_steps must be >= 1")
    return _term_to_tree(spec_or_term)


def canonical_digest(
    spec_or_term: Union[RelationSpec, Term],
    max_steps: int = 256,
) -> str:
    canon = canonicalize(spec_or_term, max_steps=max_steps)
    encoded = json.dumps(canon, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(encoded).hexdigest()
