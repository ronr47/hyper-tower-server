# MANIFEST — cotangent-tower-exotica

| Path | Role | ID |
| :--- | :--- | :--- |
| `MANIFEST.md` | Canonical file inventory and proof-obligation index | `[infra]` |
| `README.md` | Repository overview, architecture, and verification guide | `[infra]` |
| `docs/01-axioms.md` | Weakened cotangent-tower axioms over non-Noetherian $\mathbb{F}_2$ carriers | `A-01` |
| `docs/02-definitions.md` | Non-vacuity witness, non-well-founded derivation chains, and syzygy algebra | `D-01` |
| `docs/03-lemmas.md` | Confluence, characteristic-$2$ squaring, and truncation-blindness lemmas | `L-01` |
| `docs/04-theorems.md` | Main syzygy-defect obstruction and non-trivial lift theorems | `T-01`, `T-02` |
| `docs/05-construction.md` | Canonical rewriter, evaluator, and exact invariant construction | `C-01` |
| `docs/06-situating.md` | Comparison against Illusie/Lurie cotangent deformation theory | `S-01` |
| `docs/07-obstructions.md` | `OBSTRUCT` impossibility bounds for finite truncation and decidability | `O-01` |
| `docs/08-open.md` | Open problems and next ladder rungs | `U-01` |
| `proofs/lean/SyzygyDefect.lean` | Lean 4 machine-checked fragment for characteristic-$2$ syzygy parity | `T-02` |
| `src/cotangent_exotica/__init__.py` | Package exports for the non-Noetherian syzygy calculus | `[infra]` |
| `src/cotangent_exotica/errors.py` | Domain error taxonomy for non-well-founded and non-Noetherian terms | `C-01` |
| `src/cotangent_exotica/terms.py` | Exact algebraic/tower AST over $\mathbb{F}_2$ and non-well-founded indices | `D-01` |
| `src/cotangent_exotica/rewrite.py` | Confluence-checked rewrite engine for syzygy and tower expressions | `L-01`, `T-01` |
| `src/cotangent_exotica/canonical.py` | Canonicalizer and normal-form equivalence checker | `C-01` |
| `src/cotangent_exotica/evaluator.py` | Exact symbolic evaluator, pushforward/transport, and interval bounds | `T-02`, `C-01` |
| `src/cotangent_exotica/invariants.py` | Dual syzygy-defect invariants and non-downgrading critic | `T-01`, `T-02` |
| `instrument/syzygy_instrument.py` | Syzygy-defect obstruction & lifting analyzer on arbitrary inputs | `T-01`, `T-02` |
| `instrument/cli.py` | CLI entrypoint for `syzygy_instrument.py` | `[infra]` |
| `instrument/README.md` | Instrument specification, signature, contracts, and complexity | `[infra]` |
| `tests/test_axiom.py` | Axiom validity and non-vacuity checks | `A-01` |
| `tests/test_T01_cert.py` | Certificate and confluence verification for `T-01` | `T-01` |
| `tests/test_T02_char2_syzygy.py` | Characteristic-$2$ syzygy-defect obstruction tests | `T-02` |
| `tests/test_lean_check_artifact.py` | Verification of Lean 4 artifact integrity and theorem statements | `T-02` |
| `tests/property/test_props.py` | Property-based tests over axioms, confluence, and invariants | `A-01`, `T-01`, `T-02` |
| `tests/exhaustive/test_small_n.py` | Exhaustive small-parameter search and counterexample hunter | `O-01` |
| `tests/differential/test_diff.py` | Dual-implementation differential tests for invariants and evaluator | `C-01`, `T-02` |
| `tests/adversarial/test_adv.py` | Adversarial stress tests on malformed/non-well-founded/foreign inputs | `O-01` |
| `certs/T-01/witness.json` | Witness artifact for theorem `T-01` | `T-01` |
| `certs/T-01/verify.py` | Standalone verifier for `certs/T-01/witness.json` | `T-01` |
| `certs/T-02/witness.json` | Witness artifact for theorem `T-02` | `T-02` |
| `certs/T-02/verify.py` | Standalone verifier for `certs/T-02/witness.json` | `T-02` |
| `bench/bench_tower.py` | Timing and complexity harness across tower depths | `O-01` |
| `artifacts/20261222_syzygy_instrument.log` | Worked run log on non-trivial and foreign inputs | `[infra]` |
