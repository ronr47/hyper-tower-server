#!/usr/bin/env python3
"""1-WL partition-refinement canonicalizer with exact fallback certificate."""

from __future__ import annotations

import itertools
from dataclasses import dataclass
from typing import Dict, FrozenSet, List, Optional, Set, Tuple

Relation = FrozenSet[Tuple[int, int]]
Matrix = Tuple[Tuple[int, ...], ...]


def rel_to_matrix(n: int, rel: Relation) -> Matrix:
    return tuple(tuple(1 if (i, j) in rel else 0 for j in range(n)) for i in range(n))


def wl_refine_bipreorder(n: int, r1: Relation, r2: Relation) -> Tuple[int, ...]:
    """Deterministic 1-WL vertex coloring respecting both R1 and R2."""
    colors: Dict[int, Tuple[object, ...]] = {}
    for u in range(n):
        out1 = sum(1 for v in range(n) if (u, v) in r1)
        in1 = sum(1 for v in range(n) if (v, u) in r1)
        out2 = sum(1 for v in range(n) if (u, v) in r2)
        in2 = sum(1 for v in range(n) if (v, u) in r2)
        colors[u] = ((u, u) in r1, (u, u) in r2, out1, in1, out2, in2)

    def compress(mapping: Dict[int, Tuple[object, ...]]) -> List[int]:
        uniq = sorted(set(mapping.values()))
        rank = {val: i for i, val in enumerate(uniq)}
        return [rank[mapping[u]] for u in range(n)]

    labels = compress(colors)
    while True:
        nxt: Dict[int, Tuple[object, ...]] = {}
        for u in range(n):
            m1_out = tuple(sorted(labels[v] for v in range(n) if (u, v) in r1))
            m1_in = tuple(sorted(labels[v] for v in range(n) if (v, u) in r1))
            m2_out = tuple(sorted(labels[v] for v in range(n) if (u, v) in r2))
            m2_in = tuple(sorted(labels[v] for v in range(n) if (v, u) in r2))
            nxt[u] = (labels[u], m1_out, m1_in, m2_out, m2_in)
        new_labels = compress(nxt)
        if new_labels == labels:
            return tuple(new_labels)
        labels = new_labels


@dataclass(frozen=True)
class WLBiCertificate:
    n: int
    colors: Tuple[int, ...]
    exact_certificate: bool
    perms_tested: int
    canonical_pair: Tuple[Matrix, Matrix]


def canonicalize_bipreorder(
    n: int,
    r1: Relation,
    r2: Relation,
    max_exact_perms: int = 5040,
) -> WLBiCertificate:
    colors = wl_refine_bipreorder(n, r1, r2)
    cells: Dict[int, List[int]] = {}
    for u, c in enumerate(colors):
        cells.setdefault(c, []).append(u)

    ordered_cells = [cells[c] for c in sorted(cells.keys())]
    est_perms = 1
    for cell in ordered_cells:
        for k in range(2, len(cell) + 1):
            est_perms *= k

    if est_perms > max_exact_perms:
        return WLBiCertificate(
            n=n,
            colors=colors,
            exact_certificate=False,
            perms_tested=0,
            canonical_pair=(rel_to_matrix(n, r1), rel_to_matrix(n, r2)),
        )

    # perm_map[old_u] = new_idx
    cell_perms = [list(itertools.permutations(cell)) for cell in ordered_cells]
    best: Optional[Tuple[Matrix, Matrix]] = None
    tested = 0

    for choice in itertools.product(*cell_perms):
        tested += 1
        perm_map: Dict[int, int] = {}
        idx = 0
        for group in choice:
            for old_u in group:
                perm_map[old_u] = idx
                idx += 1
        p1 = frozenset((perm_map[a], perm_map[b]) for (a, b) in r1)
        p2 = frozenset((perm_map[a], perm_map[b]) for (a, b) in r2)
        cand = (rel_to_matrix(n, p1), rel_to_matrix(n, p2))
        if best is None or cand < best:
            best = cand

    assert best is not None
    return WLBiCertificate(
        n=n,
        colors=colors,
        exact_certificate=True,
        perms_tested=tested,
        canonical_pair=best,
    )


if __name__ == "__main__":
    n = 4
    r1 = frozenset({(0, 0), (1, 1), (2, 2), (3, 3), (0, 1), (2, 3)})
    r2_x = frozenset({(0, 0), (1, 1), (2, 2), (3, 3), (0, 2)})
    r2_y = frozenset({(0, 0), (1, 1), (2, 2), (3, 3), (0, 3)})
    cx = canonicalize_bipreorder(n, r1, r2_x)
    cy = canonicalize_bipreorder(n, r1, r2_y)
    assert cx.canonical_pair != cy.canonical_pair
    print("cx_exact=", cx.exact_certificate, "cy_exact=", cy.exact_certificate)
