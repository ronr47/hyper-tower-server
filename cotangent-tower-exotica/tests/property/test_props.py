import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1].parent
sys.path.insert(0, str(ROOT / "src"))

from cotangent_exotica.canonical import canonicalize
from cotangent_exotica.terms import RelationSpec


def test_canonical_idempotent_on_sample():
    spec = RelationSpec(prime=5, generators=3, relations=((2, 1), (1, 2), (0, 1)), nilpotency=2)
    c1 = canonicalize(spec)
    spec2 = RelationSpec(prime=c1[0], generators=c1[1], relations=c1[3], nilpotency=c1[2])
    assert canonicalize(spec2) == c1
