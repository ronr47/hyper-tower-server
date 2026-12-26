import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1].parent
sys.path.insert(0, str(ROOT / "src"))

from cotangent_exotica.invariants import diff_invariants
from cotangent_exotica.terms import RelationSpec


def test_exhaustive_small_n():
    for n in range(1, 6):
        rels = tuple((i, (i + 1) % n) for i in range(n)) if n > 1 else ()
        spec = RelationSpec(prime=3, generators=n, relations=rels, nilpotency=2)
        agree, _, _ = diff_invariants(spec)
        assert agree
