import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1].parent
sys.path.insert(0, str(ROOT / "src"))

from cotangent_exotica.invariants import diff_invariants
from cotangent_exotica.terms import RelationSpec


def test_dual_invariants_agree():
    spec = RelationSpec(prime=7, generators=4, relations=((0, 3), (3, 0), (1, 2)), nilpotency=3)
    agree, a, b = diff_invariants(spec)
    assert agree and a == b == 3
