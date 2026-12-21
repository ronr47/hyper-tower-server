from .terms import RelationSpec


def obs_primary(spec: RelationSpec) -> int:
    spec.validate()
    edges = set(spec.relations)
    locked = sum(1 for (u, v) in edges if (v, u) in edges and u != v) // 2
    return (locked * spec.nilpotency) % spec.prime


def obs_dual(spec: RelationSpec) -> int:
    spec.validate()
    adj: dict[int, set[int]] = {i: set() for i in range(spec.generators)}
    for u, v in spec.relations:
        adj[u].add(v)
    mutual_pairs = 0
    for u in range(spec.generators):
        for v in adj[u]:
            if u < v and u in adj[v]:
                mutual_pairs += 1
    return (mutual_pairs * spec.nilpotency) % spec.prime


def diff_invariants(spec: RelationSpec) -> tuple[bool, int, int]:
    a = obs_primary(spec)
    b = obs_dual(spec)
    return (a == b, a, b)
