from .invariants import diff_invariants, obs_primary
from .terms import CarrierTerm, RelationSpec


def evaluate_obstruction(spec: RelationSpec) -> CarrierTerm:
    spec.validate()
    edges = set(spec.relations)
    cycles = sum(1 for (u, v) in edges if (v, u) in edges and u != v) // 2
    obs = obs_primary(spec)
    agree, _, _ = diff_invariants(spec)
    liftable = (cycles == 0) and (obs == 0) and agree
    return CarrierTerm(
        spec=spec,
        cycle_count=cycles,
        obstruction_mod_p=obs,
        liftable=liftable,
    )
