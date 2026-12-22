# Lemmas (`L-01`)

## Lemma `L-01` (Characteristic-$2$ Cancellation and Local Confluence on Finite Fragments)

In any $\mathbb{F}_2$-algebra with $u + u = 0$ and $x_i^2 = 0$:

1. **Additive involution**: `add(t, t)` reduces in one step to `0` (`ZERO`).
2. **Square annihilation**: `mul(gen(i), gen(i))` reduces in one step to `0` (`ZERO`).
3. **Leibniz expansion**: `deriv(mul(u, v))` expands to `add(mul(deriv(u), v), mul(u, deriv(v)))`.

*Proof sketch*: Because the rewrite rules orient `add(u, u) -> 0`, `mul(x_i, x_i) -> 0`, and distribute `deriv` over `add` and `mul` with $\mathbb{F}_2$ signs ($+1 = -1$), every critical pair between `add(u, u) -> 0` and `deriv` or `mul` joins at `0` by $\mathbb{F}_2$-bilinearity. On any bounded generator set $\{x_0, \dots, x_{N-1}\}$ and derivation depth bound $D$, the rewrite system is terminating and locally confluent, hence confluent by Newman's lemma. $\blacksquare$
