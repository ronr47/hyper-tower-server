from cyclic_optic.invariants import check_non_interference_v1
from cyclic_optic.terms import Channel, CyclicOptic, ResAtom, StringDiagram


def test_t02_sanitized_sec_passes():
    d = StringDiagram(
        nodes=(
            CyclicOptic("src", ResAtom("a"), channel=Channel.SEC, sanitized=True),
            CyclicOptic("snk", ResAtom("e"), channel=Channel.PUB, sanitized=False),
        ),
        edges=(("src", "snk"),),
        sinks=("snk",),
    )
    ok, violations = check_non_interference_v1(d, horizon=2)
    assert ok
    assert violations == []
