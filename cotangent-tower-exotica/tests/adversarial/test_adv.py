import sys
from pathlib import Path
import pytest

ROOT = Path(__file__).resolve().parents[1].parent
sys.path.insert(0, str(ROOT / "src"))

from cotangent_exotica.errors import ValidationError
from cotangent_exotica.terms import RelationSpec


def test_rejects_out_of_bound_generators():
    spec = RelationSpec(prime=3, generators=6, relations=(), nilpotency=2)
    with pytest.raises(ValidationError):
        spec.validate()
