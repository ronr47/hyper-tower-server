#!/usr/bin/env python3
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "src"))

from cyclic_optic.canonical import canonical_form
from instrument.optic_norm import parse_res_term


def main() -> int:
    data = json.loads((Path(__file__).parent / "witness.json").read_text(encoding="utf-8"))
    term = parse_res_term(data["input_term"])
    nf = canonical_form(term, horizon=int(data["horizon"]))
    assert nf == data["expected_normal_form"], f"Mismatch: {nf} != {data['expected_normal_form']}"
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
