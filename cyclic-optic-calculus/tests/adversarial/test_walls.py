import pytest

from cyclic_optic.rewrite import normalize_residual
from cyclic_optic.terms import BOT_SYMBOL, ResAtom, ResLoop, ResSeq
from instrument.optic_norm import analyze_diagram


def test_smallest_non_associative_counterexample():
    # Smallest witness in R_0: (a * a) * b != a * (a * b)
    lhs = normalize_residual(ResSeq(ResSeq(ResAtom("a"), ResAtom("a")), ResAtom("b")), horizon=2).final_term
    rhs = normalize_residual(ResSeq(ResAtom("a"), ResSeq(ResAtom("a"), ResAtom("b"))), horizon=2).final_term
    assert lhs == ResAtom(BOT_SYMBOL)
    assert rhs == ResAtom("b")


def test_instrument_wall_on_invalid_horizon():
    with pytest.raises(ValueError):
        analyze_diagram({"nodes": [], "edges": [], "sinks": []}, horizon=0)
