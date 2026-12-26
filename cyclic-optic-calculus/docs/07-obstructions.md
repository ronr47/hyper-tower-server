# Obstructions and Impossibility Bounds

1. **Horizon-Truncation Loss (`T-03`):** Setting horizon $K$ too small truncates valid cyclic iterations of depth $> K$ to $\bot$. Any application requiring exact tracking of cycles of length $> K$ without absorption cannot use a small fixed $K$ without losing information.
2. **Non-Associative Equivalence Gap:** Because $a \star (a \star b) \neq (a \star a) \star b$ in $R_0$, the engine does not equate arbitrarily re-bracketed residual trees unless their evaluated magma values or rewrite normal forms coincide.
3. **Static vs. Dynamic Taint:** Static non-interference (`CheckNI`) is sound for structural flow (**T-02**), but cannot observe runtime values that are only dynamically sanitized inside opaque external functions.
