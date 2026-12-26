from cyclic_optic.invariants import (
    absorption_rank_v1,
    absorption_rank_v2,
    check_non_interference_v1,
    check_non_interference_v2,
)
from cyclic_optic.terms import Channel, CyclicOptic, ResAtom, ResLoop, ResSeq, StringDiagram


def test_dual_absorption_rank_agrees():
    samples = [
        ResAtom("a"),
        ResSeq(ResAtom("b"), ResAtom("b")),
        ResLoop(3, ResAtom("a")),
        ResLoop(1, ResAtom("e")),
    ]
    for s in samples:
        assert absorption_rank_v1(s, horizon=2) == absorption_rank_v2(s, horizon=2)


def test_dual_non_interference_agrees():
    d = StringDiagram(
        nodes=(
            CyclicOptic("s", ResAtom("a"), channel=Channel.SEC, sanitized=False),
            CyclicOptic("p", ResAtom("e"), channel=Channel.PUB, sanitized=False),
        ),
        edges=(("s", "p"),),
        sinks=("p",),
    )
    ok1, v1 = check_non_interference_v1(d, horizon=2)
    ok2, v2 = check_non_interference_v2(d, horizon=2)
    assert ok1 == ok2 and len(v1) == len(v2)
