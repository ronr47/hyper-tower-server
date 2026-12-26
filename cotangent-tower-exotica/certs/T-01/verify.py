#!/usr/bin/env python3
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "src"))

from cotangent_exotica.evaluator import evaluate_obstruction
from cotangent_exotica.terms import RelationSpec


def main() -> int:
    witness_path = Path(__file__).with_name("witness.json")
    data = json.loads(witness_path.read_text(encoding="utf-8"))
    spec = RelationSpec(
        prime=data["prime"],
        generators=data["generators"],
        relations=tuple(tuple(e) for e in data["relations"]),
        nilpotency=data["nilpotency"],
    )
    res = evaluate_obstruction(spec)
    assert res.cycle_count == data["expected_cycle_count"]
    assert res.obstruction_mod_p == data["expected_obstruction_mod_p"]
    assert res.liftable is data["expected_liftable"]
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
