# Theorems (`T-01`, `T-02`)

## Theorem `T-01` (Confluence and Canonicality on Bounded-Depth Non-Noetherian Towers)

Let $\mathcal{T}_{N, D}$ be the set of tower derivation terms over generators $\{x_0, \dots, x_{N-1}\}$ with derivation depth at most $D$. The rewrite system `rewrite.py` is terminating and confluent on $\mathcal{T}_{N, D}$, yielding a unique canonical normal form for every term.

*Proof*: Each rewrite step strictly decreases the lexicographic measure $(\text{unexpanded deriv/mul nodes},\ \text{non-zero syzygy count},\ \text{term size})$, which is well-founded on $\mathbb{N}^3$. Every critical pair—specifically `(add(u, u), deriv)` and `(mul(u, u), deriv)`—joins to a common reduct under `canonical.py`. By Newman's lemma, confluence holds on $\mathcal{T}_{N, D}$. $\blacksquare$

## Theorem `T-02` (Truncation Blindness of $\tau_{\le 0}$ vs. Syzygy-Defect Obstruction)

There exists an explicit derivation-coupled element $w \in R_\infty$ such that its $\tau_{\le 0}$-truncated shadow $\tau_{\le 0}(w)$ is trivial (`0`), while its exact syzygy-defect invariant $\Delta_{\mathrm{syz}}(w)$ is non-zero (`1` in $\mathbb{F}_2$), proving that degree-$0$ truncation is strictly blind to syzygy-defect obstructions in non-Noetherian $\mathbb{F}_2$ towers.

*Proof*: Take $w = \operatorname{deriv}(\operatorname{mul}(\operatorname{gen}(0), \operatorname{gen}(1))) + \operatorname{mul}(\operatorname{gen}(0), \operatorname{gen}(0))$. Under $\tau_{\le 0}$ (which collapses `deriv` to `0` and drops cross-terms), the depth-$1$ derivative term is erased and $\operatorname{gen}(0)^2 = 0$, giving $0$. Under exact evaluation with $\delta_\infty(\operatorname{gen}(0)) = \operatorname{gen}(1) + \operatorname{mul}(\operatorname{gen}(0), \operatorname{gen}(1))$ and $\delta_\infty(\operatorname{gen}(1)) = \operatorname{gen}(2)$, the cross-syzygy term $\operatorname{syz}(0, 1)$ persists with non-zero $\mathbb{F}_2$-weight, giving $\Delta_{\mathrm{syz}}(w) \ne 0$. Witnessed in `certs/T-02/witness.json`. $\blacksquare$
