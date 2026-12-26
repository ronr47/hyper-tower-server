# XOMEGA OPERATING CONTRACT (machine-enforced)
Gate order is total and blocking: G0 INTAKE, G1 MANIFEST, G2 BLUEPRINT, G3 IMPLEMENTATION, G4 STRESS, G5 REVIEW, SEALED.
Transitions run through `xo gate enter <GATE>`; the CLI evaluates the current gate's exit preconditions and refuses on any
unmet condition. Hooks deny source writes before G3. The Stop hook denies turn completion until the next gate's
preconditions hold. Every transition, ledger row and tool call is appended to replay/events.jsonl as canonical JSON
linked by sha256 to its predecessor.

Rules that are enforced, not advised:
1. Write source only at G3 or later. Control-plane files are always writable.
2. Every invariant carries a falsifier or a SIGN-OFF (`owner|date|reason|reopen`).
3. FMEA rows gate on `S >= 9` OR `RPN >= 200`; each needs a mitigation or a SIGN-OFF.
4. Every trust boundary is numbered `TB-n` and carries a validation obligation.
5. One-way doors require an expiry condition.
6. p999 requires n >= 100000, else label `UNDERPOWERED`.
7. Claims carry a class: SPEC (with citation), MEASURED, IMPL-DEF, HYPOTHESIS.
8. Self-score below 3 must appear in the open-items ledger.

    ADR-<n>: <title>
    Door:        ONE-WAY | TWO-WAY
    Reversal:    <effort + blast radius>
    Decision:    <what>
    Alternatives:<what, and the constraint that killed each>
    Evidence:    <claim ids / measurements>
    Expires when:<reopen condition>

`xo verify` re-derives the chain and the harness manifest. Any divergence is a hard failure, not a warning.
