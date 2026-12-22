# Definitions and Non-Vacuity Model (`D-01`)

## Non-Vacuity Model (Exhibited First)

Let $R_\infty = \mathbb{F}_2[x_0, x_1, x_2, \dots] / (x_i^2 : i \ge 0)$.
- $R_\infty$ is **non-Noetherian** because the ascending chain of ideals $I_k = (x_0, x_1, \dots, x_k)$ does not stabilize ($I_0 \subsetneq I_1 \subsetneq \cdots$).
- Characteristic is $2$: for any $a, b \in R_\infty$, $(a + b)^2 = a^2 + b^2$ and $2 \cdot 1 = 0$.
- Define a **non-well-founded derivation chain** $\delta_\infty$ by setting $\delta_\infty(x_i) = x_{i+1} + x_i x_{i+1}$ for $i \ge 0$, extended via the $\mathbb{F}_2$-Leibniz rule $\delta_\infty(uv) = \delta_\infty(u)v + u\delta_\infty(v)$ and quotiented by $x_i^2 = 0$. Because $\delta_\infty^k(x_0)$ introduces unbounded higher indices $x_k$ and non-terminating syzygy relations $x_i \cdot x_i = 0$ coupled across shifts, infinite backward/forward syzygy resolution forms a non-well-founded chain in the rewrite order.

## Formal Definitions (`D-01`)

1. **Syzygy Atom**: An expression of the form $\operatorname{syz}(i, j)$ for $i, j \in \mathbb{N}$ encoding the relation $x_i \cdot x_j$ in $R_\infty / (x_k^2)_{k \ge 0}$, ordered canonically by $(i, j)$ with $\operatorname{syz}(i, i) \equiv 0 \pmod 2$.
2. **Tower Derivation Term**: Built from constants (`0`, `1`), generators `gen(i)` ($i \in \mathbb{N}$), syzygy atoms `syz(i, j)`, $\mathbb{F}_2$-addition `add(u, v)`, multiplication `mul(u, v)`, and derivation `deriv(u)` of depth $d \in \mathbb{N}$.
3. **Truncation Projection $\tau_{\le k}$**: Maps any term of derivation depth greater than $k$ to the sentinel `TRUNC(k)`, recording that higher-depth syzygy information was dropped.
4. **Syzygy-Defect Class $\Delta_{\mathrm{syz}}$**: The exact $\mathbb{F}_2$-polynomial / syzygy-set residual measuring terms that vanish or become trivial under $\tau_{\le 0}$ while remaining non-zero in the full $\mathbb{F}_2$-syzygy algebra.
