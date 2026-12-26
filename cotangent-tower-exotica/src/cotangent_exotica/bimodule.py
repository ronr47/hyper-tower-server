from dataclasses import dataclass
from .invariants import obs_primary
from .terms import RelationSpec


@dataclass(frozen=True)
class BimoduleObstruction:
    prime: int
    locked_cycles: int
    bimod_obs_mod_p: int
    char2_syzygy_blocked: bool


def evaluate_bimodule_obstruction(spec: RelationSpec) -> BimoduleObstruction:
    spec.validate()
    edges = set(spec.relations)
    locked = sum(1 for (u, v) in edges if (v, u) in edges and u != v) // 2
    base_obs = obs_primary(spec)
    char2_blocked = (spec.prime == 2) and (locked > 0) and ((spec.nilpotency % 2) == 1)
    if char2_blocked:
        bimod_obs = 1
    else:
        bimod_obs = (base_obs + locked) % spec.prime
    return BimoduleObstruction(
        prime=spec.prime,
        locked_cycles=locked,
        bimod_obs_mod_p=bimod_obs,
        char2_syzygy_blocked=char2_blocked,
    )
