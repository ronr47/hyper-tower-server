# Construction: String-Diagram Normalizer and Invariant Engine

## Architecture of the Construction
1. **Terms (`src/cyclic_optic/terms.py`):** Immutable algebraic data structures for `ResAtom`, `ResSeq`, `ResLoop`, `CyclicOptic`, and `StringDiagram`, using exact `fractions.Fraction` for weights/bounds.
2. **Rewriter (`src/cyclic_optic/rewrite.py`):** Applies **R1** (absorption), **R2** (horizon $K$ truncation), **R3** (magma lookup), and **R4** (canonical spine step) with step-by-step trace logging.
3. **Canonicalizer (`src/cyclic_optic/canonical.py`):** Computes the unique normal form $\mathsf{nf}_{\mathcal{R}, K}(t)$ and a canonical string serialization for string diagrams.
4. **Evaluator (`src/cyclic_optic/evaluator.py`):** Evaluates exact rational scores and encloses floating-point throughput/latency metrics in `[lower, upper]` intervals (`[l, u]` with `l <= u`).
5. **Invariants (`src/cyclic_optic/invariants.py`):** Implements two independent algorithms for both cycle-depth/absorption rank and non-interference reachability, enabling differential testing.

## Consistency Proof Sketch
Every rewrite step preserves well-typedness of residual terms over $R$ and respects the finite horizon $K$. Because $\bot$ is an absorbing element in $R$ (**A-01**) and **R2** maps `ResLoop(k, _)` with `k > K` to `ResAtom("_BOT_")`, no rule introduces non-terminating loops. By **Theorem T-01**, the canonicalizer terminates with a unique normal form.
