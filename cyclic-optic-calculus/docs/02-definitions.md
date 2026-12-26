# Definitions and Non-Vacuity Model

## Non-Vacuity Model (Constructed Before Further Theory)

Consider the 4-element residual magma $R_0 = \{e, a, b, \bot\}$ with horizon bound $K = 2$, where $\bot$ absorbs all products ($x \star \bot = \bot \star x = \bot$) and the non-absorbant multiplication table on $\{e, a, b\}$ is:

| $\star$ | $e$ | $a$ | $b$ | $\bot$ |
| :--- | :---: | :---: | :---: | :---: |
| **$e$** | $e$ | $a$ | $b$ | $\bot$ |
| **$a$** | $a$ | $b$ | $a$ | $\bot$ |
| **$b$** | $b$ | $a$ | $\bot$ | $\bot$ |
| **$\bot$** | $\bot$ | $\bot$ | $\bot$ | $\bot$ |

Non-associativity is witnessed immediately by:
$$(a \star a) \star b = b \star b = \bot, \qquad \text{whereas} \qquad a \star (a \star b) = a \star a = b.$$
Thus $(a \star a) \star b \neq a \star (a \star b)$, proving the model is genuinely non-associative and non-vacuous.

## Definition D-01 (Residual Expression Tree)
A residual expression $t \in \mathsf{ResExpr}$ is defined inductively by:
$$t ::= r \in R \;\mid\; \mathsf{seq}(t_1, t_2) \;\mid\; \mathsf{loop}_k(t_1)$$
where $\mathsf{seq}(t_1, t_2)$ denotes ordered composition (not assumed associative) and $\mathsf{loop}_k(t_1)$ denotes a cycle iteration of index $k \in \mathbb{N}$.

## Definition D-02 (String-Diagram Term over Cyclic Optics)
A cyclic string diagram $D$ is a finite composition of cyclic optic cells $\langle f, t, g \rangle$ with channel annotations $\chi \in \{\mathsf{Pub}, \mathsf{Sec}\}$ and explicit join/fork ports, represented in canonical parenthesized-spine form $\mathsf{NF}(D)$.

## Definition D-03 (Rewrite Relation $\to_{\mathcal{R}, K}$)
Given horizon $K \ge 1$, the rewrite relation $\to_{\mathcal{R}, K}$ on $\mathsf{ResExpr}$ consists of:
- **R1 (Absorption):** $\mathsf{seq}(\bot, t) \to \bot$, $\mathsf{seq}(t, \bot) \to \bot$, and $\mathsf{loop}_k(\bot) \to \bot$.
- **R2 (Cycle-Horizon Truncation):** $\mathsf{loop}_k(t) \to \bot$ whenever $k > K$.
- **R3 (Magma Evaluation):** $\mathsf{seq}(r_1, r_2) \to \mathsf{eval}_{\star}(r_1, r_2)$ for leaf residuals $r_1, r_2 \in R$.
- **R4 (Left-Biased Spine Normalization):** $\mathsf{seq}(\mathsf{seq}(u, v), w)$ is re-bracketed only when the inner subterm is already irreducible and a canonical left-spine ordering rule applies, without assuming $(u \star v) \star w = u \star (v \star w)$ semantically unless equal in $\mathsf{eval}_{\star}$.

## Definition D-04 (Cycle-Depth Index)
For $t \in \mathsf{ResExpr}$, define $\mathsf{cdepth}(t) \in \mathbb{N}$ by:
$$\mathsf{cdepth}(r) = 0, \qquad \mathsf{cdepth}(\mathsf{seq}(t_1, t_2)) = \max(\mathsf{cdepth}(t_1), \mathsf{cdepth}(t_2)), \qquad \mathsf{cdepth}(\mathsf{loop}_k(t_1)) = k + \mathsf{cdepth}(t_1).$$

## Definition D-05 (Non-Interference Flow)
A node $v$ in diagram $D$ has taint $\tau(v) \subseteq \{\mathsf{Sec}\}$. If a $\mathsf{Sec}$-tagged residual enters a cycle or sequential chain without passing through $\mathsf{San}$ or collapsing to $\bot$, $\tau$ propagates forward; a $\mathsf{Pub}$ sink with $\mathsf{Sec} \in \tau(\text{sink})$ violates $\mathsf{NI}(D)$.

## Definition D-06 (Separating Cycle-Absorption Invariant)
For a residual magma and rewrite system, define $\mathsf{AbsRank}(t)$ as the smallest number of $\to_{\mathcal{R}, K}$ steps reaching $\bot$ (or $\infty$ if $\bot$ is unreachable).
