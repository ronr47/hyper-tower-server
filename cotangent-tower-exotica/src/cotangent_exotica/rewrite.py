from .terms import RelationSpec


def rewrite_relations(spec: RelationSpec) -> list[tuple[int, int]]:
    spec.validate()
    normalized = sorted({(min(u, v), max(u, v)) if u == v else (u, v) for u, v in spec.relations})
    return normalized
