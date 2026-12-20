#!/usr/bin/env python3
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "src"))
sys.path.insert(0, str(ROOT / "instrument"))

from cyclic_optic.invariants import check_non_interference_v1
from instrument.optic_norm import parse_diagram


def main() -> int:
    data = json.loads((Path(__file__).parent / "witness.json").read_text(encoding="utf-8"))
    diag = parse_diagram(data["diagram"])
    ok, _ = check_non_interference_v1(diag, horizon=int(data["horizon"]))
    assert ok is bool(data["expected_pass"]), f"Expected {data['expected_pass']}, got {ok}"
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
