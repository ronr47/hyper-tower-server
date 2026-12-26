# Construction (`C-01`)

The package `cotangent_exotica` implements exact $\mathbb{F}_2$ arithmetic without floating-point drift (any real/analytic estimate is wrapped in an explicit `[lo, hi]` interval bound):

- `terms.py`: Immutable AST nodes (`ConstF2`, `Gen`, `Syz`, `AddF2`, `MulF2`, `Deriv`, `Trunc`).
- `rewrite.py`: Stepwise and fixed-point rewriter implementing $\mathbb{F}_2$ cancellation, $x_i^2 = 0$, and Leibniz derivation expansion.
- `canonical.py`: Normalizer producing deterministic canonical strings and hash digests.
- `evaluator.py`: Exact $\mathbb{F}_2$ polynomial evaluator, directional pushforward/transport along derivation steps, and interval-bounded norm estimates.
- `invariants.py`: Dual syzygy-defect calculators (`syzygy_defect_ast` and `syzygy_defect_eval`) plus a non-downgrading critic ordering `OK < UNCHECKABLE < RISK < REFUSED`.
