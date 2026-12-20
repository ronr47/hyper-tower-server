# MANIFEST — `cyclic-optic-calculus`

| Path | Purpose | ID |
| :--- | :--- | :--- |
| `MANIFEST.md` | Repository file index and theorem-to-artifact map | `[infra]` |
| `README.md` | Overview of non-unital non-associative cyclic optic calculus and CLI | `[infra]` |
| `docs/01-axioms.md` | Formal axioms of weakening monoidal coherence to cyclic absorbant magmas | `A-01..A-05` |
| `docs/02-definitions.md` | Definitions, non-vacuity finite model, and residual-cycle carrier | `D-01..D-06` |
| `docs/03-lemmas.md` | Lemmas on absorbant collapse, cycle-bound normalization, and non-interference | `L-01..L-04` |
| `docs/04-theorems.md` | Main theorems on cycle-bounded confluence, non-interference, and obstruction | `T-01..T-03` |
| `docs/05-construction.md` | String-diagram normalizer construction, consistency proof, and invariants | `T-01..T-02` |
| `docs/06-situating.md` | Comparison with Riley (2018) and Boisseau–Roman (2022) via separating invariant | `T-01..T-03` |
| `docs/07-obstructions.md` | Impossibility results for unbounded cycles without absorption or rank cap | `T-03` |
| `docs/08-open.md` | Open problems and next ladder rungs (`INTERNALIZE`, `RELATIVIZE`) | `[infra]` |
| `proofs/lean/CyclicOptic.lean` | Lean 4 machine-checked fragment for absorbant normalizer and cycle bound | `T-01` |
| `src/cyclic_optic/__init__.py` | Package exports for cyclic optic terms, rewriter, canonicalizer, and verifier | `[infra]` |
| `src/cyclic_optic/terms.py` | Exact algebraic types for non-associative residuals, cyclic optics, and strings | `D-01..D-04` |
| `src/cyclic_optic/rewrite.py` | Deterministic rewriting engine with cycle-cap and absorption rules | `T-01` |
| `src/cyclic_optic/canonical.py` | String-diagram normalizer and canonical form builder | `T-01` |
| `src/cyclic_optic/evaluator.py` | Exact rational/integer symbolic evaluator and interval-bounded transport | `T-02` |
| `src/cyclic_optic/invariants.py` | Dual-implemented invariants: cycle-depth index and non-interference mask | `T-01..T-03` |
| `src/cyclic_optic/errors.py` | Typed error taxonomy for non-confluent, non-interfering, or over-budget terms | `[infra]` |
| `instrument/optic_norm.py` | String-diagram normalizer & non-interference instrument API | `T-01..T-02` |
| `instrument/cli.py` | Command-line interface for `optic_norm` | `T-01..T-02` |
| `instrument/README.md` | Instrument signature, contracts, complexity, and usage guide | `T-01..T-02` |
| `tests/test_axioms.py` | Property and unit checks for axioms `A-01` through `A-05` | `A-01..A-05` |
| `tests/test_T01_confluence.py` | Tests for cycle-bounded confluence and canonical normalization | `T-01` |
| `tests/test_T02_noninterference.py` | Tests for non-interference certificates and symbolic transport | `T-02` |
| `tests/test_T03_obstruction.py` | Tests for obstruction witnesses on unbounded non-absorptive cycles | `T-03` |
| `tests/property/test_optic_props.py` | Hypothesis property tests over cyclic optic terms | `T-01..T-02` |
| `tests/exhaustive/test_small_magmas.py` | Exhaustive enumeration up to magma order $N = 5$ | `T-01..T-03` |
| `tests/differential/test_dual_invariants.py` | Differential oracle comparing dual invariant implementations | `T-01..T-02` |
| `tests/adversarial/test_walls.py` | Adversarial inputs, smallest counterexamples, and instrument wall tests | `T-01..T-03` |
| `certs/T-01/witness.json` | Witness certificate for cycle-bounded normal form and confluence | `T-01` |
| `certs/T-01/verify.py` | Standalone verifier for `T-01` witness (exits 0 on valid proof) | `T-01` |
| `certs/T-02/witness.json` | Witness certificate for channel non-interference across cyclic optic | `T-02` |
| `certs/T-02/verify.py` | Standalone verifier for `T-02` witness (exits 0 on valid proof) | `T-02` |
| `certs/T-03/witness.json` | Witness certificate for obstruction under unabsorbed cycle of length 3 | `T-03` |
| `certs/T-03/verify.py` | Standalone verifier for `T-03` witness (exits 0 on valid proof) | `T-03` |
| `bench/run_bench.py` | Timing and complexity harness across residual chain lengths | `T-01..T-02` |
| `artifacts/20261221_optic_norm.log` | Worked run log on non-trivial foreign input | `T-01..T-02` |
