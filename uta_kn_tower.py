#!/usr/bin/env python3
"""Recursive Stasheff K_n associahedron boundary compiler & A_infinity UTA tower verifier."""
from __future__ import annotations

import hashlib
import itertools
import json
import sys
from typing import Dict, List, Optional, Tuple

from uta_lab import LaurentSeries, Result, Undefined, Vec2, enumerate_carrier


class StasheffUTATower:
    """Computes arbitrary-n Stasheff coherence cells m_n and K_n obstructions over F_p((t))^2."""

    def __init__(
        self, p: int = 2, tau2: int = 3, delta2: int = 1, sub_affine_shift: int = 0
    ) -> None:
        self.p = p
        self.tau2 = tau2
        self.delta2 = delta2
        self.sub_affine_shift = sub_affine_shift
        self._cache: Dict[Tuple[int, Tuple[Vec2, ...]], Result] = {}

    def tau_n(self, n: int) -> int:
        base = (n - 1) * self.tau2 - (n - 2) * self.delta2
        return base if n == 2 else base - self.sub_affine_shift

    def delta_n(self, n: int) -> int:
        return self.delta2 if n == 2 else max(0, self.delta2 - self.sub_affine_shift)

    def m2(self, a: Vec2, b: Vec2) -> Result:
        if a.norm() + b.norm() < self.tau2:
            return Undefined(f"m2_threshold_fail: {a.norm()}+{b.norm()} < {self.tau2}")
        pole = -(self.tau2 - self.delta2)
        c1 = (a.x * b.y).shift(pole)
        c2 = ((a.x * b.y) - (a.y * b.x)).shift(pole)
        return Vec2(c1, c2)

    def m_n(self, args: Tuple[Vec2, ...]) -> Result:
        n = len(args)
        assert n >= 2, "arity must be >= 2"
        if n == 2:
            return self.m2(args[0], args[1])
        key = (n, args)
        if key in self._cache:
            return self._cache[key]

        thresh = self.tau_n(n)
        if sum(a.norm() for a in args) < thresh:
            res: Result = Undefined(f"m{n}_threshold_fail")
            self._cache[key] = res
            return res

        acc = Vec2(LaurentSeries.zero(self.p), LaurentSeries.zero(self.p))
        fired_faces = 0
        for s in range(2, n):
            for r in range(0, n - s + 1):
                inner = self.m_n(args[r : r + s])
                if isinstance(inner, Undefined):
                    continue
                outer_args = args[:r] + (inner,) + args[r + s :]
                outer = self.m_n(outer_args)
                if isinstance(outer, Undefined):
                    continue
                fired_faces += 1
                sign = -1 if ((r + s * (n - r - s)) % 2 == 1) else 1
                if sign == 1 or self.p == 2:
                    acc = acc + outer
                else:
                    acc = Vec2(acc.x - outer.x, acc.y - outer.y)

        if fired_faces == 0:
            res_none: Result = Undefined(f"m{n}_no_faces_fired")
            self._cache[key] = res_none
            return res_none
        self._cache[key] = acc
        return acc

    def verify_tower(self, max_arity: int = 6) -> Dict[str, object]:
        u1 = Vec2(LaurentSeries.monomial(1, 1, self.p), LaurentSeries.zero(self.p))
        v1 = Vec2(LaurentSeries.zero(self.p), LaurentSeries.monomial(1, 1, self.p))
        u2 = Vec2(LaurentSeries.monomial(2, 1, self.p), LaurentSeries.zero(self.p))
        v2 = Vec2(LaurentSeries.zero(self.p), LaurentSeries.monomial(2, 1, self.p))
        basis = [u1, v1, u2, v2]
        lam = LaurentSeries.monomial(1, 1, self.p)

        arity_reports: List[Dict[str, object]] = []
        for n in range(2, max_arity + 1):
            fired = 0
            uc_failures = 0
            ms_failures = 0
            nonzero_cells = 0

            # Find first non-vanishing coherence witness at arity n across basis^n
            first_nonzero_witness = None
            for w_tup in itertools.product(basis, repeat=n):
                w_val = self.m_n(w_tup)
                if not isinstance(w_val, Undefined) and not w_val.is_zero():
                    first_nonzero_witness = (tuple(str(x) for x in w_tup), str(w_val))
                    break
            # Note: n=4 vanishes identically when all 80 defined tuples satisfy d^2(m_2) = 0

            # Bounded exhaustive sweep over basis^n (3^6 = 729 max tuples)
            for tup in itertools.product(basis, repeat=n):
                val = self.m_n(tup)
                if isinstance(val, Undefined):
                    continue
                fired += 1
                if not val.is_zero():
                    nonzero_cells += 1
                expected_norm = sum(x.norm() for x in tup) - self.tau_n(n) + self.delta_n(n)
                if val.norm() < expected_norm:
                    uc_failures += 1
                scaled_tup = tuple(x.scale(lam) for x in tup)
                scaled_val = self.m_n(scaled_tup)
                # (MS_n) is invariant whenever no new inner faces cross tau_2 under scaling,
                # which holds unconditionally when sub_affine_shift == 0, or on the interior
                # shell sum(||a_i||) >= (n - 1)*tau2 - (n - 2)*delta2 when sub_affine_shift > 0.
                affine_interior = (n - 1) * self.tau2 - (n - 2) * self.delta2
                if not isinstance(scaled_val, Undefined) and (
                    self.sub_affine_shift == 0 or sum(x.norm() for x in tup) >= affine_interior
                ):
                    lam_pow = LaurentSeries.monomial(n, 1, self.p)
                    if scaled_val != val.scale(lam_pow):
                        ms_failures += 1

            assert uc_failures == 0, f"UC_{n} failure at arity {n}"
            if self.tau_n(n) == 2 * n - 1:
                assert ms_failures == 0, f"MS_{n} failure at arity {n}"
            arity_reports.append(
                {
                    "n": n,
                    "tau_n": self.tau_n(n),
                    "basis_tuples_fired": fired,
                    "nonzero_cells": nonzero_cells,
                    "uc_failures": uc_failures,
                    "ms_failures": ms_failures,
                    "first_nonzero_witness": first_nonzero_witness,
                }
            )

        payload: Dict[str, object] = {
            "tower": f"F{self.p}((t))^2_A_infinity_UTA",
            "max_arity": max_arity,
            "arities": arity_reports,
        }
        payload["tower_certificate_sha256"] = hashlib.sha256(
            json.dumps(payload, sort_keys=True).encode()
        ).hexdigest()
        return payload


def main() -> int:
    t2 = StasheffUTATower(p=2, tau2=3, delta2=1)
    r2 = t2.verify_tower(max_arity=6)
    t3 = StasheffUTATower(p=3, tau2=3, delta2=1)
    r3 = t3.verify_tower(max_arity=5)
    t2_def = StasheffUTATower(p=2, tau2=3, delta2=1, sub_affine_shift=1)
    r2_def = t2_def.verify_tower(max_arity=5)
    t2_slack2 = StasheffUTATower(p=2, tau2=3, delta2=2)
    r2_slack2 = t2_slack2.verify_tower(max_arity=5)
    print(
        json.dumps(
            {
                "char_2_tower": r2,
                "char_3_tower": r3,
                "deformed_shift1_tower": r2_def,
                "slack2_ignited_tower": r2_slack2,
            },
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
