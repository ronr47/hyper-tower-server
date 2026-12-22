# Obstructions (`O-01`)

Applying `OBSTRUCT` to our own construction yields three structural walls:

1. **Unbounded index blowup**: Without capping generator index $i < N$ and derivation depth $d \le D$, repeated application of $\delta_\infty(x_i) = x_{i+1} + x_i x_{i+1}$ generates an infinite chain of distinct indices and syzygy pairs $\binom{n}{2}$, so naive unpruned expansion does not terminate on infinite inputs.
2. **Non-well-foundedness undecidability**: Arbitrary non-well-founded chains over unbounded $\mathbb{F}_2$ polynomials lack a uniform finite-state decision procedure once both unbounded derivation depth and unbounded index rank are allowed simultaneously.
3. **Truncation loss**: Any finite-depth truncation $\tau_{\le k}$ strictly loses information at depth $k + 1$; therefore the instrument reports `UNCHECKABLE` or `RISK` when depth exceeds the configured budget rather than fabricating a false `OK`.
