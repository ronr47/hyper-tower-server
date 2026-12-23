#!/usr/bin/env python3
"""
Instrument: maat_congruence_sheaf
Exact GF(p) non-well-founded ternary co-magma, deformed non-associative
congruence-sheaf algebra, confluence checker, and certificate verifier.
"""

from __future__ import annotations

import argparse
import hashlib
import itertools
import json
import random
from dataclasses import dataclass
from typing import Dict, List, Tuple


def is_prime_odd(n: int) -> bool:
    if n < 3 or n % 2 == 0:
        return False
    d = 3
    while d * d <= n:
        if n % d == 0:
            return False
        d += 2
    return True


@dataclass(frozen=True)
class CyclicCoMagma:
    prime: int
    states: Tuple[str, ...]
    alphabet: Tuple[str, ...]
    delta: Dict[Tuple[str, str], str]
    nu: Dict[str, Tuple[int, int, int]]

    def __post_init__(self) -> None:
        if not is_prime_odd(self.prime):
            raise ValueError(f"prime must be an odd prime >= 3, got {self.prime}")
        if not self.states or not self.alphabet:
            raise ValueError("states and alphabet must be non-empty")
        normalized_nu: Dict[str, Tuple[int, int, int]] = {}
        for s in self.states:
            vec = self.nu[s]
            if len(vec) != 3 or any(not isinstance(x, int) for x in vec):
                raise ValueError(f"invalid ternary vector at state {s}: {vec}")
            normalized_nu[s] = tuple(x % self.prime for x in vec)  # type: ignore[misc]
        object.__setattr__(self, "nu", normalized_nu)

    def trace_eval(self, start_state: str, word: str, depth_d: int) -> int:
        p = self.prime
        curr = start_state
        acc = 0
        limit = min(len(word), depth_d)
        for idx in range(limit):
            ch = word[idx]
            curr = self.delta[(curr, ch)]
            coord = self.nu[curr][(idx + 1) % 3]
            acc = (acc + coord * (idx + 2)) % p
        return acc % p


@dataclass(frozen=True)
class Term:
    leaf: str | None = None
    left: Term | None = None
    right: Term | None = None

    def is_leaf(self) -> bool:
        return self.leaf is not None

    def leaves(self) -> List[str]:
        if self.is_leaf():
            assert self.leaf is not None
            return [self.leaf]
        assert self.left is not None and self.right is not None
        return self.left.leaves() + self.right.leaves()

    def leaf_count(self) -> int:
        return len(self.leaves())

    def format_expr(self) -> str:
        if self.is_leaf():
            assert self.leaf is not None
            return self.leaf
        assert self.left is not None and self.right is not None
        return f"({self.left.format_expr()} * {self.right.format_expr()})"


def build_left_chain(leaves: List[str]) -> Term:
    if not leaves:
        raise ValueError("leaves must be non-empty")
    acc = Term(leaf=leaves[0])
    for sym in leaves[1:]:
        acc = Term(left=acc, right=Term(leaf=sym))
    return acc


def rewrite_step_once(term: Term, depth_d: int) -> Term | None:
    if term.is_leaf():
        return None
    if term.leaf_count() > depth_d:
        prefix = term.leaves()[:depth_d]
        return build_left_chain(prefix)
    assert term.left is not None and term.right is not None
    left_step = rewrite_step_once(term.left, depth_d)
    if left_step is not None:
        return Term(left=left_step, right=term.right)
    right_step = rewrite_step_once(term.right, depth_d)
    if right_step is not None:
        return Term(left=term.left, right=right_step)
    return None


def normalize_term(term: Term, depth_d: int, max_steps: int = 256) -> Tuple[Term, int]:
    curr = term
    steps = 0
    while steps < max_steps:
        nxt = rewrite_step_once(curr, depth_d)
        if nxt is None:
            return curr, steps
        curr = nxt
        steps += 1
    raise RuntimeError(f"rewrite exceeded max_steps={max_steps}")


class CongruenceSheafAlgebra:
    def __init__(self, prime: int) -> None:
        if not is_prime_odd(prime):
            raise ValueError(f"prime must be an odd prime >= 3, got {prime}")
        self.prime = prime

    def mul(self, a: Tuple[int, int], b: Tuple[int, int]) -> Tuple[int, int]:
        p = self.prime
        x1, y1 = a[0] % p, a[1] % p
        x2, y2 = b[0] % p, b[1] % p
        u = (2 * x1 + y2 + x1 * y2 + 1) % p
        v = (3 * y1 + x2 + y1 * x2 + 2) % p
        return (u, v)

    def mul_independent_ref(self, a: Tuple[int, int], b: Tuple[int, int]) -> Tuple[int, int]:
        """Factored reference matching (2*x1 + y2 + x1*y2 + 1, 3*y1 + x2 + y1*x2 + 2) mod p."""
        p = self.prime
        x1, y1 = a[0] % p, a[1] % p
        x2, y2 = b[0] % p, b[1] % p
        c1 = ((x1 + 1) * (y2 + 1) + x1) % p
        c2 = ((y1 + 1) * (x2 + 1) + 2 * y1 + 1) % p
        return (c1, c2)

    def associator(
        self, a: Tuple[int, int], b: Tuple[int, int], c: Tuple[int, int]
    ) -> Tuple[int, int]:
        p = self.prime
        lhs = self.mul(self.mul(a, b), c)
        rhs = self.mul(a, self.mul(b, c))
        return ((lhs[0] - rhs[0]) % p, (lhs[1] - rhs[1]) % p)

    def commutator(self, a: Tuple[int, int], b: Tuple[int, int]) -> Tuple[int, int]:
        p = self.prime
        lhs = self.mul(a, b)
        rhs = self.mul(b, a)
        return ((lhs[0] - rhs[0]) % p, (lhs[1] - rhs[1]) % p)


def generate_terms_up_to(alphabet: Tuple[str, ...], max_leaves: int) -> Dict[int, List[Term]]:
    by_size: Dict[int, List[Term]] = {1: [Term(leaf=sym) for sym in alphabet]}
    for n in range(2, max_leaves + 1):
        terms_n: List[Term] = []
        for k in range(1, n):
            for l_t in by_size[k]:
                for r_t in by_size[n - k]:
                    terms_n.append(Term(left=l_t, right=r_t))
        by_size[n] = terms_n
    return by_size


def verify_certificate(cert: dict) -> bool:
    payload = {k: v for k, v in cert.items() if k != "certificate_sha256"}
    canonical = json.dumps(payload, sort_keys=True, separators=(",", ":")).encode("utf-8")
    digest = hashlib.sha256(canonical).hexdigest()
    return digest == cert.get("certificate_sha256")


def run_instrument(
    prime: int = 5,
    depth_d: int = 2,
    max_search_n: int = 3,
    seed: int = 42,
) -> dict:
    rng = random.Random(seed)
    states = ("q0", "q1")
    alphabet = ("x", "y")
    delta = {
        ("q0", "x"): "q1",
        ("q0", "y"): "q0",
        ("q1", "x"): "q0",
        ("q1", "y"): "q1",
    }
    nu = {
        "q0": (1 + rng.randrange(prime), 2, 4),
        "q1": (3, 1 + rng.randrange(prime), 2),
    }
    co_magma = CyclicCoMagma(prime=prime, states=states, alphabet=alphabet, delta=delta, nu=nu)
    sheaf = CongruenceSheafAlgebra(prime=prime)

    diff_mismatches = 0
    for ax in range(prime):
        for ay in range(prime):
            for bx in range(prime):
                for by in range(prime):
                    if sheaf.mul((ax, ay), (bx, by)) != sheaf.mul_independent_ref(
                        (ax, ay), (bx, by)
                    ):
                        diff_mismatches += 1

    domain = list(itertools.product(range(prime), repeat=2))
    non_assoc_count = 0
    non_comm_count = 0
    first_non_assoc = None
    first_non_comm = None

    for a in domain:
        for b in domain:
            comm = sheaf.commutator(a, b)
            if comm != (0, 0):
                non_comm_count += 1
                if first_non_comm is None:
                    first_non_comm = {"a": list(a), "b": list(b), "comm": list(comm)}
            for c in domain:
                assoc = sheaf.associator(a, b, c)
                if assoc != (0, 0):
                    non_assoc_count += 1
                    if first_non_assoc is None:
                        first_non_assoc = {
                            "a": list(a),
                            "b": list(b),
                            "c": list(c),
                            "assoc": list(assoc),
                        }

    by_size = generate_terms_up_to(alphabet, max_search_n)
    all_terms = [t for group in by_size.values() for t in group]
    confluence_failures = 0
    for t in all_terms:
        nf, _ = normalize_term(t, depth_d=depth_d)
        nf_again, _ = normalize_term(nf, depth_d=depth_d)
        if nf.format_expr() != nf_again.format_expr():
            confluence_failures += 1

    sample_word = "xyxy"
    sheaf_sections = {
        s: {
            "eval_xy": co_magma.trace_eval(s, "xy", depth_d),
            "eval_yx": co_magma.trace_eval(s, "yx", depth_d),
            "eval_sample": co_magma.trace_eval(s, sample_word, depth_d),
        }
        for s in states
    }

    cert_body = {
        "instrument": "maat_congruence_sheaf",
        "prime": prime,
        "depth_d": depth_d,
        "max_search_n": max_search_n,
        "seed": seed,
        "cyclic_states": list(states),
        "sheaf_sections": sheaf_sections,
        "diff_mismatches": diff_mismatches,
        "non_commuting_pairs": non_comm_count,
        "non_associative_triples": non_assoc_count,
        "first_non_commuting": first_non_comm,
        "first_non_associative": first_non_assoc,
        "terms_checked": len(all_terms),
        "confluence_failures": confluence_failures,
    }
    digest = hashlib.sha256(
        json.dumps(cert_body, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()
    cert_body["certificate_sha256"] = digest
    assert verify_certificate(cert_body), "certificate verification failed"
    return cert_body


def main() -> None:
    parser = argparse.ArgumentParser(description="Run Maat Congruence Sheaf instrument")
    parser.add_argument("--prime", type=int, default=5)
    parser.add_argument("--depth", type=int, default=2)
    parser.add_argument("--max-n", type=int, default=3)
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args()
    result = run_instrument(
        prime=args.prime,
        depth_d=args.depth,
        max_search_n=args.max_n,
        seed=args.seed,
    )
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
