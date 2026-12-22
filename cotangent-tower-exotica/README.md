# `cotangent-tower-exotica`

An experimental repository built by weakening the connectivity and Noetherian finiteness commitments of classical cotangent-complex deformation theory (Illusie 1971; Lurie 2017) over non-Noetherian characteristic-$2$ algebras with non-well-founded ($\omega$-branching) derivation chains.

## Structure

- `docs/01-axioms.md` through `docs/08-open.md`: Axioms, non-vacuity witness, lemmas, theorems, construction, situating, obstructions, and open problems.
- `src/cotangent_exotica/`: Exact $\mathbb{F}_2$ symbolic engine, rewriter, canonicalizer, pushforward/transport evaluator, and dual invariants.
- `instrument/`: Command-line syzygy-defect and lifting obstruction analyzer (`syzygy_instrument.py`).
- `certs/T-01/` and `certs/T-02/`: Self-verifying witness/verifier pairs (`verify.py` exits `0` on valid certificates).
- `tests/`: Unit, property, exhaustive, differential, and adversarial test suites.
