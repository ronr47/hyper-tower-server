"""Obstruction Oracle.

Signature: run_oracle(payload: dict, include_bimodule: bool = False) -> dict
Preconditions: payload has prime >= 2, generators in 1..=5, relations list of [u, v], nilpotency >= 2.
Postconditions: returns deterministic JSON-serializable verdict and obstruction invariant;
  when include_bimodule is True, includes bimod_obs_mod_p and char2_syzygy_blocked.
Raises: ValidationError on malformed input.
Complexity: O(|E| + N^2) exact integer arithmetic.
"""

from cotangent_exotica.bimodule import evaluate_bimodule_obstruction
from cotangent_exotica.evaluator import evaluate_obstruction
from cotangent_exotica.terms import RelationSpec


def run_oracle(payload: dict, include_bimodule: bool = False) -> dict:
    spec = RelationSpec(
        prime=int(payload["prime"]),
        generators=int(payload["generators"]),
        relations=tuple((int(u), int(v)) for u, v in payload["relations"]),
        nilpotency=int(payload["nilpotency"]),
    )
    term = evaluate_obstruction(spec)
    out = {
        "prime": spec.prime,
        "generators": spec.generators,
        "nilpotency": spec.nilpotency,
        "cycle_count": term.cycle_count,
        "obstruction_mod_p": term.obstruction_mod_p,
        "liftable": term.liftable,
    }
    if include_bimodule:
        bim = evaluate_bimodule_obstruction(spec)
        out["bimod_obs_mod_p"] = bim.bimod_obs_mod_p
        out["char2_syzygy_blocked"] = bim.char2_syzygy_blocked
    return out
