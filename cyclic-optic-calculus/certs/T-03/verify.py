#!/usr/bin/env python3
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "src"))
sys.path.insert(0, str(ROOT / "instrument"))

from cyclic_optic.invariants import absorption_rank_v1
from instrument.optic_norm import parse_res_term


def main() -> int:
    data = json.loads((Path(__file__).parent / "witness.json").read_text(encoding="utf-8"))
    term = parse_res_term(data["term"])
    r_low = absorption_rank_v1(term, horizon=int(data["horizon_low"]))
    r_high = absorption_rank_v1(term, horizon=int(data["horizon_high"]))
    assert r_low == data["expected_rank_low"]
    assert r_high == data["expected_rank_high"]
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
