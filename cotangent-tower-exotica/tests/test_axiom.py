import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "src"))

from cotangent_exotica.evaluator import evaluate_obstruction
from cotangent_exotica.terms import RelationSpec


def test_cycle_blocks_lifting():
    spec = RelationSpec(prime=3, generators=2, relations=((0, 1), (1, 0)), nilpotency=2)
    res = evaluate_obstruction(spec)
    assert res.cycle_count == 1
    assert res.obstruction_mod_p == 2
    assert not res.liftable
