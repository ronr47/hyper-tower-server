# `optic_norm` Instrument

## Signature
`analyze_diagram(spec: dict, horizon: int = 2) -> dict`
CLI: `python3 -m instrument.cli <input.json | -> [--horizon K]`

## Contracts & Complexity
- **Preconditions:** `horizon >= 1`; `spec` defines a finite cyclic string diagram with valid residual ASTs.
- **Postconditions:** Deterministic normalization under **R1–R3**, canonical diagram signature, and non-interference check (`PASS`/`FAIL`).
- **Raises:** `ValueError` or `json.JSONDecodeError` on malformed inputs.
- **Complexity:** $O(|V| \cdot |S|^2 \cdot K + |E|)$ on bounded-depth residual terms.
