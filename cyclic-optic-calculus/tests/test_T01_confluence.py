from cyclic_optic.canonical import canonical_form
from cyclic_optic.rewrite import normalize_residual
from cyclic_optic.terms import BOT_SYMBOL, ResAtom, ResLoop, ResSeq


def test_t01_unique_normal_form():
    expr = ResSeq(ResLoop(3, ResAtom("a")), ResAtom("e"))
    tr1 = normalize_residual(expr, horizon=2)
    tr2 = normalize_residual(expr, horizon=2)
    assert tr1.final_term == tr2.final_term == ResAtom(BOT_SYMBOL)
    assert canonical_form(expr, horizon=2) == BOT_SYMBOL
