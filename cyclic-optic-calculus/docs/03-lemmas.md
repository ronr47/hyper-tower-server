# Lemmas on Cyclic Residual Rewriting and Non-Interference

## Lemma L-01 (Termination of $\to_{\mathcal{R}, K}$)
For any finite $K \ge 1$ and any residual expression $t \in \mathsf{ResExpr}$, every reduction sequence starting at $t$ under $\to_{\mathcal{R}, K}$ terminates in finitely many steps.

*Proof.* Assign to each $t \in \mathsf{ResExpr}$ the lexicographic measure $\mu(t) = (\mathsf{size}(t), \mathsf{cdepth}(t), \mathsf{unfolded}(t)) \in \mathbb{N}^3$, where $\mathsf{size}(t)$ is the number of AST nodes and $\mathsf{unfolded}(t)$ counts $\mathsf{loop}_k$ nodes with $k \le K$ not yet reduced.
- **R1** strictly decreases $\mathsf{size}(t)$ (replacing a composite node with leaf $\bot$).
- **R2** strictly decreases $\mathsf{size}(t)$ (replacing $\mathsf{loop}_k(t_1)$ for $k > K$ with $\bot$).
- **R3** strictly decreases $\mathsf{size}(t)$ (replacing $\mathsf{seq}(r_1, r_2)$ with leaf $\mathsf{eval}_{\star}(r_1, r_2)$).
- **R4** preserves $\mathsf{size}(t)$ and strictly reduces $\mathsf{unfolded}(t)$ or reorders toward canonical left-spine form under a well-founded measure bounded by AST size.
Since $(\mathbb{N}^3, <_{\text{lex}})$ is well-founded, no infinite reduction chain exists. $\blacksquare$

## Lemma L-02 (Local Confluence on Ground Residual Terms)
On ground residual terms over a deterministic magma $(R, \star, \bot)$ with fixed horizon $K$, any critical overlap between **R1**, **R2**, **R3**, and **R4** joins to a common reduct in $\mathsf{ResExpr}$.

*Proof.* Suppose two rules apply to subterms of $t$. If one rule rewrites a subterm containing $\bot$, **R1** forces both branches to $\bot$ (when propagating to root) or to a common absorbant subterm. If $\mathsf{loop}_k$ has $k > K$, **R2** collapses it to $\bot$, and any parallel rewrite inside its body is discarded upon absorption. Because $\mathsf{eval}_{\star}$ is a total function on $R \times R$, **R3** produces a unique element of $R$. Thus every critical pair has a common join. $\blacksquare$

## Lemma L-03 (Monotonicity of Non-Interference Under Absorption)
If a $\mathsf{Sec}$-tainted branch reduces to $\bot$ via **R1** or **R2** before reaching any $\mathsf{Pub}$ output port, that branch contributes zero $\mathsf{Sec}$ flow to the output.

*Proof.* By **A-01** and **A-04**, $\bot$ is a sink state carrying no residual payload across non-$\bot$ output edges; any $\mathsf{Sec}$ taint confined strictly to a subterm rewritten to $\bot$ cannot reach a $\mathsf{Pub}$ sink. $\blacksquare$

## Lemma L-04 (Separating Invariant Against Classical Monoidal Optics)
In a classical monoidal category $(\mathcal{C}, \otimes, I)$ with unit $I$, every morphism $f : A \to B$ has a trivial unit-residual form $\langle f, I, \text{id}_B \rangle$ with no cycle horizon $K$ and no $\bot$ sink. In contrast, under **A-01**–**A-02**, a cyclic term $\mathsf{loop}_{K+1}(a)$ has $\mathsf{AbsRank}(\mathsf{loop}_{K+1}(a)) = 1$ (one step to $\bot$), whereas any non-absorbing element $e$ has $\mathsf{AbsRank}(e) = \infty$.
