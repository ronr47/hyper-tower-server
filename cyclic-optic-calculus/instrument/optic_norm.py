"""String-diagram normalizer and non-interference instrument."""

from __future__ import annotations

import json
from typing import Any, Dict, List

from cyclic_optic.canonical import canonical_diagram_key, canonical_form
from cyclic_optic.invariants import absorption_rank_v1, check_non_interference_v1
from cyclic_optic.rewrite import normalize_residual
from cyclic_optic.terms import (
    Channel,
    CyclicOptic,
    ResAtom,
    ResLoop,
    ResSeq,
    ResTerm,
    StringDiagram,
)


def parse_res_term(payload: Dict[str, Any]) -> ResTerm:
    kind = payload.get("kind")
    if kind == "atom":
        return ResAtom(str(payload["name"]))
    if kind == "seq":
        return ResSeq(parse_res_term(payload["left"]), parse_res_term(payload["right"]))
    if kind == "loop":
        return ResLoop(int(payload["step_index"]), parse_res_term(payload["body"]))
    raise ValueError(f"Unknown residual kind: {kind!r}")


def parse_diagram(spec: Dict[str, Any]) -> StringDiagram:
    nodes: List[CyclicOptic] = []
    for raw in spec.get("nodes", []):
        ch = Channel(raw.get("channel", "Pub"))
        nodes.append(
            CyclicOptic(
                cell_id=str(raw["id"]),
                residual=parse_res_term(raw["residual"]),
                channel=ch,
                sanitized=bool(raw.get("sanitized", False)),
                weight=int(raw.get("weight", 1)),
            )
        )
    edges = tuple((str(e[0]), str(e[1])) for e in spec.get("edges", []))
    sinks = tuple(str(s) for s in spec.get("sinks", []))
    return StringDiagram(nodes=tuple(nodes), edges=edges, sinks=sinks)


def analyze_diagram(spec: Dict[str, Any], horizon: int = 2) -> Dict[str, Any]:
    """Normalize a cyclic string diagram and evaluate non-interference.

    Preconditions:
      - `spec` is a dict with `nodes`, `edges`, `sinks` describing a finite diagram.
      - `horizon >= 1` is the cycle-wrap horizon bound.
    Postconditions:
      - Returns a deterministic JSON-serializable report containing normalized terms,
        canonical diagram key, absorption ranks, and non-interference status.
    Raises:
      - ValueError on malformed residual nodes or invalid horizon.
    Complexity:
      - O(|V| * |S|^2 * horizon + |E|) where |V| is node count and |S| is term size.
    """
    if horizon < 1:
        raise ValueError("horizon must be >= 1")

    diagram = parse_diagram(spec)
    normalized_nodes: Dict[str, Dict[str, Any]] = {}
    for n in diagram.nodes:
        trace = normalize_residual(n.residual, horizon=horizon)
        normalized_nodes[n.cell_id] = {
            "normal_form": canonical_form(n.residual, horizon=horizon),
            "steps": list(trace.steps),
            "absorption_rank": absorption_rank_v1(n.residual, horizon=horizon),
        }

    ni_ok, violations = check_non_interference_v1(diagram, horizon=horizon)
    return {
        "horizon": horizon,
        "canonical_key": canonical_diagram_key(diagram, horizon=horizon),
        "non_interference_pass": ni_ok,
        "violations": violations,
        "nodes": normalized_nodes,
    }


def analyze_json_str(raw_json: str, horizon: int = 2) -> str:
    data = json.loads(raw_json)
    return json.dumps(analyze_diagram(data, horizon=horizon), indent=2, sort_keys=True)
