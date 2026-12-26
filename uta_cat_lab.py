#!/usr/bin/env python3
"""Partial monoidal categorification & associator defect locus for UTAAlgebra."""
from __future__ import annotations

import itertools
import json
import sys
from collections import Counter
from typing import Dict, List

from uta_lab import (
    LaurentSeries,
    Undefined,
    UTAAlgebra,
    Vec2,
    enumerate_carrier,
    eval_ast,
    parse_expr,
)


def classify_associator_locus(
    alg: UTAAlgebra,
    min_v: int = 1,
    max_v: int = 2,
    sample_limit: int = 3,
) -> Dict[str, object]:
    """Classify every triple (a, b, c) in the bounded carrier by associator status."""
    carrier = enumerate_carrier(alg.p, min_v, max_v)
    ast_lhs = parse_expr("(a * b) * c")
    ast_rhs = parse_expr("a * (b * c)")

    counts: Counter[str] = Counter()
    samples: Dict[str, List[Dict[str, str]]] = {
        "defined_unequal": [],
        "domain_mismatch": [],
    }

    for a, b, c in itertools.product(carrier, repeat=3):
        env = {"a": a, "b": b, "c": c}
        lhs = eval_ast(ast_lhs, alg, env)
        rhs = eval_ast(ast_rhs, alg, env)
        l_undef = isinstance(lhs, Undefined)
        r_undef = isinstance(rhs, Undefined)

        if l_undef and r_undef:
            key = "both_undefined"
        elif l_undef != r_undef:
            key = "domain_mismatch"
        elif lhs == rhs:
            key = "defined_equal"
        else:
            key = "defined_unequal"

        counts[key] += 1
        if key in samples and len(samples[key]) < sample_limit:
            samples[key].append(
                {
                    "a": str(a),
                    "b": str(b),
                    "c": str(c),
                    "lhs": str(lhs),
                    "rhs": str(rhs),
                }
            )

    total = len(carrier) ** 3
    return {
        "algebra": alg.name,
        "p": alg.p,
        "tau": alg.tau,
        "delta": alg.delta,
        "r": alg.r,
        "carrier_size": len(carrier),
        "triples_tested": total,
        "locus_counts": dict(counts),
        "defect_fraction": {
            k: f"{counts[k]}/{total}"
            for k in ("defined_unequal", "domain_mismatch", "defined_equal", "both_undefined")
        },
        "samples": samples,
    }


def main() -> int:
    def model_star(u: Vec2, v: Vec2) -> Vec2:
        c1 = (u.x * v.y).shift(-2)
        c2 = ((u.x * v.y) + (u.y * v.x)).shift(-2)
        return Vec2(c1, c2)

    alg = UTAAlgebra(p=2, tau=3, delta=1, r=1, op_fn=model_star, name="F2((t))^2_SkewUTA")
    report = classify_associator_locus(alg, min_v=1, max_v=2, sample_limit=3)
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
