"""Dual implementations of invariants for differential testing."""

from __future__ import annotations

from typing import Dict, List, Optional, Set, Tuple

from .rewrite import normalize_residual
from .terms import BOT_SYMBOL, Channel, ResAtom, ResLoop, ResSeq, ResTerm, StringDiagram


def absorption_rank_v1(
    term: ResTerm,
    horizon: int = 2,
    magma: Optional[Dict[Tuple[str, str], str]] = None,
) -> Optional[int]:
    """Count rewrite steps until _BOT_ is reached; None if _BOT_ is never reached."""
    trace = normalize_residual(term, horizon=horizon, magma=magma)
    for idx, rule in enumerate(trace.steps, start=1):
        if rule.endswith("->BOT") or rule.endswith("_bot_absorb"):
            return idx
    if isinstance(trace.final_term, ResAtom) and trace.final_term.name == BOT_SYMBOL:
        return len(trace.steps)
    return None


def absorption_rank_v2(
    term: ResTerm,
    horizon: int = 2,
    magma: Optional[Dict[Tuple[str, str], str]] = None,
) -> Optional[int]:
    """Independent step-by-step simulator checking exact transition to _BOT_."""
    from .rewrite import rewrite_step

    table = magma
    cur = term
    steps = 0
    while True:
        if isinstance(cur, ResAtom) and cur.name == BOT_SYMBOL:
            return steps
        nxt, rule = rewrite_step(cur, horizon=horizon, magma=table)
        if rule is None:
            return None
        steps += 1
        cur = nxt


def check_non_interference_v1(
    diagram: StringDiagram,
    horizon: int = 2,
    magma: Optional[Dict[Tuple[str, str], str]] = None,
) -> Tuple[bool, List[str]]:
    """Forward-propagation taint analysis over active (non-absorbed) nodes."""
    node_map = {n.cell_id: n for n in diagram.nodes}
    active_sec: Set[str] = set()

    for n in diagram.nodes:
        nf = normalize_residual(n.residual, horizon=horizon, magma=magma).final_term
        is_bot = isinstance(nf, ResAtom) and nf.name == BOT_SYMBOL
        if n.channel == Channel.SEC and not n.sanitized and not is_bot:
            active_sec.add(n.cell_id)

    changed = True
    while changed:
        changed = False
        for src, dst in diagram.edges:
            if src in active_sec and dst in node_map:
                dst_node = node_map[dst]
                nf = normalize_residual(dst_node.residual, horizon=horizon, magma=magma).final_term
                is_bot = isinstance(nf, ResAtom) and nf.name == BOT_SYMBOL
                if not dst_node.sanitized and not is_bot and dst not in active_sec:
                    active_sec.add(dst)
                    changed = True

    violations: List[str] = []
    for sink_id in diagram.sinks:
        if sink_id in active_sec and sink_id in node_map and node_map[sink_id].channel == Channel.PUB:
            violations.append(f"SEC flow reaches PUB sink '{sink_id}'")

    return (len(violations) == 0), violations


def check_non_interference_v2(
    diagram: StringDiagram,
    horizon: int = 2,
    magma: Optional[Dict[Tuple[str, str], str]] = None,
) -> Tuple[bool, List[str]]:
    """Independent reverse-reachability check from PUB sinks to unsanitized SEC sources."""
    node_map = {n.cell_id: n for n in diagram.nodes}
    rev_adj: Dict[str, List[str]] = {cid: [] for cid in node_map}
    for src, dst in diagram.edges:
        if dst in rev_adj:
            rev_adj[dst].append(src)

    def _is_active(cid: str) -> bool:
        node = node_map[cid]
        if node.sanitized:
            return False
        nf = normalize_residual(node.residual, horizon=horizon, magma=magma).final_term
        return not (isinstance(nf, ResAtom) and nf.name == BOT_SYMBOL)

    violations: List[str] = []
    for sink_id in diagram.sinks:
        if sink_id not in node_map or node_map[sink_id].channel != Channel.PUB:
            continue
        if not _is_active(sink_id):
            continue
        visited: Set[str] = {sink_id}
        stack: List[str] = [sink_id]
        while stack:
            curr = stack.pop()
            curr_node = node_map[curr]
            if curr_node.channel == Channel.SEC and _is_active(curr):
                violations.append(f"SEC source '{curr}' reaches PUB sink '{sink_id}'")
                break
            for prev in rev_adj.get(curr, []):
                if prev not in visited and _is_active(prev):
                    visited.add(prev)
                    stack.append(prev)

    return (len(violations) == 0), violations
