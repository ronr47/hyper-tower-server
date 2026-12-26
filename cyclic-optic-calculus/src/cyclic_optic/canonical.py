"""Canonical string-diagram and residual normalizer."""

from __future__ import annotations

from typing import Dict, Optional, Tuple

from .rewrite import normalize_residual
from .terms import CyclicOptic, ResAtom, ResLoop, ResSeq, ResTerm, StringDiagram


def term_to_sexpr(term: ResTerm) -> str:
    if isinstance(term, ResAtom):
        return term.name
    if isinstance(term, ResLoop):
        return f"(loop {term.step_index} {term_to_sexpr(term.body)})"
    assert isinstance(term, ResSeq)
    return f"(seq {term_to_sexpr(term.left)} {term_to_sexpr(term.right)})"


def canonical_form(
    term: ResTerm,
    horizon: int = 2,
    magma: Optional[Dict[Tuple[str, str], str]] = None,
) -> str:
    """Return canonical string representation of normalized residual term."""
    nf = normalize_residual(term, horizon=horizon, magma=magma).final_term
    return term_to_sexpr(nf)


def canonical_diagram_key(
    diagram: StringDiagram,
    horizon: int = 2,
    magma: Optional[Dict[Tuple[str, str], str]] = None,
) -> str:
    """Produce a deterministic canonical key for a cyclic string diagram."""
    node_parts = []
    for n in sorted(diagram.nodes, key=lambda item: item.cell_id):
        nf_str = canonical_form(n.residual, horizon=horizon, magma=magma)
        san = "1" if n.sanitized else "0"
        node_parts.append(f"{n.cell_id}:{n.channel.value}:san={san}:w={n.weight}:{nf_str}")
    edges_str = ",".join(f"{u}->{v}" for u, v in sorted(diagram.edges))
    sinks_str = ",".join(sorted(diagram.sinks))
    return f"NODES[{';'.join(node_parts)}]|EDGES[{edges_str}]|SINKS[{sinks_str}]"
