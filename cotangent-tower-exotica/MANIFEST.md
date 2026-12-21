# MANIFEST

| Path | Purpose | Id |
| --- | --- | --- |
| `MANIFEST.md` | File inventory and verification index | `[infra]` |
| `README.md` | Project overview and command entrypoints | `[infra]` |
| `docs/01-axioms.md` | Weakened cotangent-exotica axiom system | `[infra]` |
| `docs/02-definitions.md` | Non-well-founded carriers and non-vacuity model | `[infra]` |
| `docs/03-lemmas.md` | Rewriting confluence and obstruction lemmas | `L-01` |
| `docs/04-theorems.md` | Main obstruction witness theorem | `T-01` |
| `docs/05-construction.md` | Explicit cyclic algebra and invariant evaluation | `T-01` |
| `docs/06-situating.md` | Incomparability proof against classical cotangent theory | `T-01` |
| `docs/07-obstructions.md` | Non-lifting obstructions in characteristic $p$ | `T-01` |
| `docs/08-open.md` | Open problems and next ladder rung | `[infra]` |
| `proofs/lean/Exotica.lean` | Lean 4 fragment for cycle obstruction invariants | `T-01` |
| `src/cotangent_exotica/__init__.py` | Package exports | `[infra]` |
| `src/cotangent_exotica/errors.py` | Domain error taxonomy | `[infra]` |
| `src/cotangent_exotica/terms.py` | Cyclic non-Noetherian $\mathbb{F}_p$ algebra terms | `T-01` |
| `src/cotangent_exotica/rewrite.py` | Confluence-checked rewriting engine | `T-01` |
| `src/cotangent_exotica/canonical.py` | Canonical normalizer for cyclic presentations | `T-01` |
| `src/cotangent_exotica/evaluator.py` | Exact symbolic differential and obstruction evaluator | `T-01` |
| `src/cotangent_exotica/invariants.py` | Dual invariant implementations and differential check | `T-01` |
| `instrument/obstruction_oracle.py` | Foreign-input obstruction and cycle witness CLI oracle | `T-01` |
| `instrument/cli.py` | CLI wrapper for the obstruction oracle | `T-01` |
| `instrument/README.md` | Instrument contract and worked run notes | `T-01` |
| `tests/test_axiom.py` | Property and axiom conformance tests | `T-01` |
| `tests/property/test_props.py` | Hypothesis-style invariant tests | `T-01` |
| `tests/exhaustive/test_small_n.py` | Exhaustive enumeration up to $N=5$ | `T-01` |
| `tests/differential/test_diff.py` | Dual invariant differential tests | `T-01` |
| `tests/adversarial/test_adv.py` | Counterexample and boundary tests | `T-01` |
| `certs/T-01/witness.json` | Witness payload for `T-01` | `T-01` |
| `certs/T-01/verify.py` | Deterministic verifier for `T-01` | `T-01` |
| `bench/run_bench.py` | Timing and complexity harness | `[infra]` |
| `artifacts/20261221_oracle.log` | Worked run log on foreign input | `T-01` |
| `tests/test_T01_cert.py` | Pytest wrapper asserting `certs/T-01/verify.py` exits 0 | `T-01` |
| `docs/09-bimodules.md` | Double-category bimodule formulation and `T-02` statement | `T-02` |
| `src/cotangent_exotica/bimodule.py` | Bimodule obstruction evaluator for characteristic-2 cycles | `T-02` |
| `certs/T-02/witness.json` | Witness payload for `T-02` | `T-02` |
| `certs/T-02/verify.py` | Deterministic verifier for `T-02` | `T-02` |
| `tests/test_T02_char2_syzygy.py` | Pytest suite for `T-02` and certificate verification | `T-02` |
| `artifacts/20261221_lean_check.log` | Lean 4 toolchain availability log | T-02 |
| `tests/test_lean_check_artifact.py` | Pytest guard for Lean 4 toolchain status artifact | `T-02` |
