from cyclic_optic.invariants import absorption_rank_v1, check_non_interference_v1
from cyclic_optic.rewrite import normalize_residual
from cyclic_optic.terms import BOT_SYMBOL, Channel, CyclicOptic, ResAtom, ResLoop, ResSeq, StringDiagram


def test_a01_bot_absorbs_non_associative():
    # (a * a) * b = b * b = _BOT_, whereas a * (a * b) = a * a = b
    left_assoc = ResSeq(ResSeq(ResAtom("a"), ResAtom("a")), ResAtom("b"))
    right_assoc = ResSeq(ResAtom("a"), ResSeq(ResAtom("a"), ResAtom("b")))

    nf_left = normalize_residual(left_assoc, horizon=2).final_term
    nf_right = normalize_residual(right_assoc, horizon=2).final_term

    assert nf_left == ResAtom(BOT_SYMBOL)
    assert nf_right == ResAtom("b")
    assert nf_left != nf_right


def test_a02_horizon_truncates_deep_loop():
    t = ResLoop(3, ResAtom("a"))
    nf = normalize_residual(t, horizon=2).final_term
    assert nf == ResAtom(BOT_SYMBOL)
    assert absorption_rank_v1(t, horizon=2) == 1


def test_a04_non_interference_blocks_unsanitized_sec_to_pub():
    d = StringDiagram(
        nodes=(
            CyclicOptic("n1", ResAtom("a"), channel=Channel.SEC, sanitized=False),
            CyclicOptic("n2", ResAtom("e"), channel=Channel.PUB, sanitized=False),
        ),
        edges=(("n1", "n2"),),
        sinks=("n2",),
    )
    ok, violations = check_non_interference_v1(d, horizon=2)
    assert not ok
    assert len(violations) == 1
