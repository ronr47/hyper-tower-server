"""Complexity and timing harness over residual chain sizes."""

from __future__ import annotations

import json
import time
from pathlib import Path

from cyclic_optic.rewrite import normalize_residual
from cyclic_optic.terms import ResAtom, ResLoop, ResSeq, ResTerm


def build_chain(n: int) -> ResTerm:
    cur: ResTerm = ResAtom("a")
    for idx in range(1, n + 1):
        cur = ResSeq(cur, ResLoop(idx, ResAtom("b")))
    return cur


def main() -> None:
    results = []
    for n in [1, 2, 3, 4, 5]:
        t = build_chain(n)
        t0 = time.perf_counter()
        nf = normalize_residual(t, horizon=2).final_term
        dt_ms = (time.perf_counter() - t0) * 1000.0
        results.append({"n": n, "elapsed_ms": round(dt_ms, 4), "nf": str(nf)})
    out_path = Path("artifacts/20261221_bench.json")
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
