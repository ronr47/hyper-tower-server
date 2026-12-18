#!/usr/bin/env python3
"""Deterministic finite-topology manifested-space lab & certificate verifier."""

from __future__ import annotations

import hashlib
import itertools
import json
from dataclasses import dataclass
from typing import Dict, FrozenSet, Iterable, List, Optional, Set, Tuple

Subset = FrozenSet[str]


@dataclass(frozen=True)
class ManifestedSpace:
    carrier: Tuple[str, ...]
    topology: FrozenSet[Subset]
    digests: Dict[str, str]


def verify_topology_axioms(carrier: Iterable[str], topology: Iterable[Set[str] | Subset]) -> Tuple[bool, List[str]]:
    x_set: Subset = frozenset(carrier)
    t_set: Set[Subset] = {frozenset(u) for u in topology}
    errors: List[str] = []

    for u in t_set:
        if not u.issubset(x_set):
            errors.append(f"subset_outside_carrier:{sorted(u)}")

    if frozenset() not in t_set:
        errors.append("missing_emptyset")
    if x_set not in t_set:
        errors.append("missing_carrier")

    t_list = list(t_set)
    for u, v in itertools.combinations(t_list, 2):
        if (u & v) not in t_set:
            errors.append(f"closed_intersection_fail:{sorted(u)}&{sorted(v)}")
        if (u | v) not in t_set:
            errors.append(f"closed_union_fail:{sorted(u)}|{sorted(v)}")

    return (len(errors) == 0), errors


def alexandroff_topology_from_preorder(carrier: Iterable[str], edges: Iterable[Tuple[str, str]]) -> FrozenSet[Subset]:
    nodes = list(carrier)
    reach: Dict[str, Set[str]] = {n: {n} for n in nodes}
    for u, v in edges:
        reach.setdefault(u, {u}).add(v)

    changed = True
    while changed:
        changed = False
        for a in nodes:
            for b in list(reach[a]):
                for c in reach.get(b, ()):
                    if c not in reach[a]:
                        reach[a].add(c)
                        changed = True

    opens: Set[Subset] = {frozenset()}
    for r in range(1, len(nodes) + 1):
        for comb in itertools.combinations(nodes, r):
            s = set(comb)
            if all(reach[x].issubset(s) for x in s):
                opens.add(frozenset(s))
    opens.add(frozenset(nodes))
    return frozenset(opens)


def specialization_preorder(carrier: Iterable[str], topology: FrozenSet[Subset]) -> Dict[str, List[str]]:
    nodes = sorted(carrier)
    opens_containing: Dict[str, List[Subset]] = {x: [u for u in topology if x in u] for x in nodes}
    return {
        x: [y for y in nodes if all(u in opens_containing[y] for u in opens_containing[x])]
        for x in nodes
    }


def minimal_open_neighborhoods(carrier: Iterable[str], topology: FrozenSet[Subset]) -> Dict[str, Subset]:
    nodes = sorted(carrier)
    x_set = frozenset(nodes)
    nhood: Dict[str, Subset] = {}
    for x in nodes:
        containing = [u for u in topology if x in u]
        nhood[x] = frozenset.intersection(*containing) if containing else x_set
    return nhood


def nerve_euler_characteristic(support: List[str], nhoods: Dict[str, Subset], max_exact_k: int = 16) -> Optional[int]:
    k = len(support)
    if k == 0:
        return 0
    if k > max_exact_k:
        return None
    chi = 0
    for r in range(1, k + 1):
        sign = 1 if (r % 2 == 1) else -1
        for comb in itertools.combinations(support, r):
            if frozenset.intersection(*(nhoods[x] for x in comb)):
                chi += sign
    return chi


def build_comparison_certificate(m0: ManifestedSpace, m1: ManifestedSpace) -> Dict[str, object]:
    if m0.carrier != m1.carrier or m0.topology != m1.topology:
        raise ValueError("ManifestedSpaces must share identical carrier and topology")

    ok, errors = verify_topology_axioms(m0.carrier, m0.topology)
    order = specialization_preorder(m0.carrier, m0.topology)
    nhoods = minimal_open_neighborhoods(m0.carrier, m0.topology)

    mismatch = sorted(x for x in m0.carrier if m0.digests.get(x) != m1.digests.get(x))
    hull: Set[str] = set()
    for x in mismatch:
        hull |= set(nhoods[x])

    payload: Dict[str, object] = {
        "carrier": list(m0.carrier),
        "topology_size": len(m0.topology),
        "topology_valid": ok,
        "topology_errors": errors,
        "specialization_preorder": order,
        "mismatch_support": mismatch,
        "open_hull": sorted(hull),
        "upward_boundary_defect": sorted(hull - set(mismatch)),
        "nerve_euler_characteristic": nerve_euler_characteristic(mismatch, nhoods),
    }
    canonical = json.dumps(payload, sort_keys=True, separators=(",", ":")).encode("utf-8")
    payload["certificate_sha256"] = hashlib.sha256(canonical).hexdigest()
    return payload


def verify_certificate(cert: Dict[str, object]) -> bool:
    expected = cert.get("certificate_sha256")
    if not isinstance(expected, str):
        return False
    body = {k: v for k, v in cert.items() if k != "certificate_sha256"}
    canonical = json.dumps(body, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return hashlib.sha256(canonical).hexdigest() == expected


def main() -> None:
    carrier = ("r", "e", "b", "d")
    topo = alexandroff_topology_from_preorder(carrier, [("r", "e"), ("r", "b"), ("b", "d")])
    m0 = ManifestedSpace(carrier, topo, {"r": "h0", "e": "e0", "b": "b0", "d": "d0"})
    m1 = ManifestedSpace(carrier, topo, {"r": "h0", "e": "e0", "b": "b1", "d": "d0"})
    cert = build_comparison_certificate(m0, m1)
    assert verify_certificate(cert), "Certificate digest mismatch"
    print(json.dumps(cert, indent=2))


if __name__ == "__main__":
    main()
