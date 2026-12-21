from .terms import RelationSpec


def canonicalize(spec: RelationSpec) -> tuple[int, int, int, tuple[tuple[int, int], ...]]:
    spec.validate()
    edges = tuple(sorted(set(spec.relations)))
    return (spec.prime, spec.generators, spec.nilpotency, edges)
