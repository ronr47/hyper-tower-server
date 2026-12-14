use std::collections::BTreeSet;

/// Mutations keep every weight within `-MAX_WEIGHT_MILLI..=MAX_WEIGHT_MILLI`.
pub const MAX_WEIGHT_MILLI: i32 = 1000;

/// Deterministic 64-bit SplitMix64 PRNG so topology mutations are reproducible
/// across platforms and threads without global state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn next_index(&mut self, upper_exclusive: usize) -> usize {
        if upper_exclusive == 0 {
            return 0;
        }
        (self.next_u64() as usize) % upper_exclusive
    }
}

/// Directed weighted edge with canonical ordering (`from`, `to`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub weight_milli: i32,
}

/// Canonical graph topology genome: `BTreeSet` keeps edges deterministically sorted
/// and deduplicated by `(from, to, weight_milli)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopologyGenome {
    pub node_count: usize,
    pub edges: BTreeSet<Edge>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopologyError {
    ZeroNodes,
    NodeOutOfBounds { node: usize, node_count: usize },
    SelfLoopForbidden { node: usize },
    MaxEdgesReached { max_edges: usize },
}

impl TopologyGenome {
    pub fn new(node_count: usize) -> Result<Self, TopologyError> {
        if node_count == 0 {
            return Err(TopologyError::ZeroNodes);
        }
        Ok(Self {
            node_count,
            edges: BTreeSet::new(),
        })
    }

    pub fn add_edge(
        &mut self,
        from: usize,
        to: usize,
        weight_milli: i32,
    ) -> Result<bool, TopologyError> {
        if from >= self.node_count {
            return Err(TopologyError::NodeOutOfBounds {
                node: from,
                node_count: self.node_count,
            });
        }
        if to >= self.node_count {
            return Err(TopologyError::NodeOutOfBounds {
                node: to,
                node_count: self.node_count,
            });
        }
        if from == to {
            return Err(TopologyError::SelfLoopForbidden { node: from });
        }
        let max_edges = self.node_count.saturating_mul(self.node_count.saturating_sub(1));
        // Replacing an edge does not grow the graph, so the limit only applies to new ones.
        let replaces = self.edges.iter().any(|e| e.from == from && e.to == to);
        if !replaces && self.edges.len() >= max_edges {
            return Err(TopologyError::MaxEdgesReached { max_edges });
        }
        self.edges.retain(|e| !(e.from == from && e.to == to));
        Ok(self.edges.insert(Edge {
            from,
            to,
            weight_milli,
        }))
    }

    pub fn remove_edge(&mut self, from: usize, to: usize) -> bool {
        let before = self.edges.len();
        self.edges.retain(|e| !(e.from == from && e.to == to));
        self.edges.len() < before
    }

    /// Deterministic structural hash (FNV-1a 64-bit) over sorted canonical edges.
    pub fn structural_hash(&self) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for b in self.node_count.to_le_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for edge in &self.edges {
            for b in edge
                .from
                .to_le_bytes()
                .iter()
                .chain(edge.to.to_le_bytes().iter())
                .chain(edge.weight_milli.to_le_bytes().iter())
            {
                hash ^= *b as u64;
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        hash
    }
}

/// Applies a single deterministic topology mutation (add, perturb weight, or remove edge).
pub fn mutate_topology(
    genome: &TopologyGenome,
    rng: &mut SplitMix64,
) -> Result<TopologyGenome, TopologyError> {
    let mut next = genome.clone();
    if next.node_count < 2 {
        return Ok(next);
    }

    let op = rng.next_index(3);
    match op {
        0 => {
            let from = rng.next_index(next.node_count);
            let mut to = rng.next_index(next.node_count - 1);
            if to >= from {
                to += 1;
            }
            let delta = (rng.next_u64() % 2001) as i32 - 1000;
            let _ = next.add_edge(from, to, delta)?;
        }
        1 => {
            if let Some(existing) = next.edges.iter().nth(rng.next_index(next.edges.len())).copied()
            {
                let delta = (rng.next_u64() % 401) as i32 - 200;
                let updated_weight = existing.weight_milli.saturating_add(delta).clamp(-MAX_WEIGHT_MILLI, MAX_WEIGHT_MILLI);
                let _ = next.add_edge(existing.from, existing.to, updated_weight)?;
            }
        }
        _ => {
            if let Some(existing) = next.edges.iter().nth(rng.next_index(next.edges.len())).copied()
            {
                let _ = next.remove_edge(existing.from, existing.to);
            }
        }
    }

    Ok(next)
}

/// Evaluates a simple structural fitness score (edge balance + diversity of endpoints).
pub fn score_topology(genome: &TopologyGenome) -> i64 {
    let mut distinct_endpoints = BTreeSet::new();
    let mut weight_sum: i64 = 0;
    for edge in &genome.edges {
        distinct_endpoints.insert(edge.from);
        distinct_endpoints.insert(edge.to);
        weight_sum += edge.weight_milli as i64;
    }
    let coverage_bonus = (distinct_endpoints.len() as i64) * 250;
    let sparsity_penalty = (genome.edges.len() as i64) * 25;
    coverage_bonus + (weight_sum / 10) - sparsity_penalty
}

/// The highest score a graph of this size can have: every node reached, and every possible edge
/// present at full weight. An edge costs 25 and earns at most 100, so more edges are always better.
///
/// This is a bound, not a promise: evolution accepts one mutation at a time and can settle below it.
pub fn score_ceiling(node_count: usize) -> i64 {
    if node_count < 2 {
        return 0;
    }
    let n = node_count as i64;
    n * 250 + n * (n - 1) * (i64::from(MAX_WEIGHT_MILLI) / 10 - 25)
}

/// Runs one generation and returns the winner, or `None` if no candidate beat `best`.
///
/// The outcome depends only on the arguments, so any generation of a run can be recomputed.
/// `mode` decides between equal scores, for every candidate as it is compared.
pub fn evolve_generation(
    best: &TopologyGenome,
    seed: u64,
    candidates_per_gen: usize,
    generation: u64,
    mode: TieBreakMode,
) -> Result<Option<TopologyGenome>, TopologyError> {
    let mut winner: Option<TopologyGenome> = None;
    let mut top_score = score_topology(best);

    for cand in 0..candidates_per_gen.max(1) {
        let mixed_seed = seed
            ^ generation.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (cand as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mut rng = SplitMix64::new(mixed_seed);
        let candidate = mutate_topology(best, &mut rng)?;
        let score = score_topology(&candidate);

        let leader = winner.as_ref().unwrap_or(best);
        if prefers_candidate(&candidate, score, leader, top_score, mode) {
            top_score = score;
            winner = Some(candidate);
        }
    }

    Ok(winner)
}

/// Runs a deterministic evolutionary loop for `generations` steps, keeping the highest-scoring
/// topology at each step with tie-breaking by `structural_hash()` (ruleset 1).
pub fn evolve_topology(
    initial: TopologyGenome,
    seed: u64,
    candidates_per_gen: usize,
    generations: usize,
) -> Result<TopologyGenome, TopologyError> {
    let mut best = initial;
    for generation in 0..generations {
        if let Some(winner) = evolve_generation(&best, seed, candidates_per_gen, generation as u64, TieBreakMode::ScoreOnly)? {
            best = winner;
        }
    }
    Ok(best)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TieBreakMode {
    #[default]
    ScoreOnly,
    TotalWeightFirst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ruleset {
    V1Legacy,
    V2WeightFirst,
}

impl Ruleset {
    pub const fn number(self) -> u32 {
        match self {
            Self::V1Legacy => 1,
            Self::V2WeightFirst => 2,
        }
    }

    pub fn from_number(n: u32) -> Result<Self, String> {
        match n {
            1 => Ok(Self::V1Legacy),
            2 => Ok(Self::V2WeightFirst),
            other => Err(format!(
                "unsupported ruleset version: {other} (expected 1 or 2)"
            )),
        }
    }

    pub const fn tie_break_mode(self) -> TieBreakMode {
        match self {
            Self::V1Legacy => TieBreakMode::ScoreOnly,
            Self::V2WeightFirst => TieBreakMode::TotalWeightFirst,
        }
    }
}

pub fn total_weight_milli(genome: &TopologyGenome) -> i64 {
    // Widen to i64 before summing so individual i32 milli-weights do not overflow early.
    genome.edges.iter().map(|e| e.weight_milli as i64).sum()
}

pub fn prefers_candidate(
    candidate: &TopologyGenome,
    candidate_score: i64,
    leader: &TopologyGenome,
    leader_score: i64,
    mode: TieBreakMode,
) -> bool {
    if candidate_score != leader_score {
        return candidate_score > leader_score;
    }
    match mode {
        TieBreakMode::ScoreOnly => candidate.structural_hash() > leader.structural_hash(),
        TieBreakMode::TotalWeightFirst => {
            let cw = total_weight_milli(candidate);
            let lw = total_weight_milli(leader);
            if cw != lw {
                cw > lw
            } else {
                // Keep structural_hash() as the final deterministic tie-breaker.
                candidate.structural_hash() > leader.structural_hash()
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub seed: u64,
    pub generations: u64,
    pub final_score: i64,
    pub final_hash: u64,
    // None represents receipts created before versioned --rules existed (ruleset 1).
    pub ruleset: Option<u32>,
}

impl Receipt {
    pub fn effective_ruleset(&self) -> Result<Ruleset, String> {
        match self.ruleset {
            None => Ok(Ruleset::V1Legacy),
            Some(v) => Ruleset::from_number(v),
        }
    }
}

pub fn resolve_verify_ruleset(
    receipt: &Receipt,
    cli_ruleset: Option<u32>,
) -> Result<Ruleset, String> {
    let receipt_ruleset = receipt.effective_ruleset()?;
    if let Some(requested) = cli_ruleset {
        let requested_ruleset = Ruleset::from_number(requested)?;
        if requested_ruleset != receipt_ruleset {
            return Err(format!(
                "ruleset mismatch: receipt records ruleset {}, got --rules {}",
                receipt_ruleset.number(),
                requested_ruleset.number()
            ));
        }
    }
    Ok(receipt_ruleset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evolution_is_bit_for_bit_deterministic() {
        let mut g1 = TopologyGenome::new(6).unwrap();
        g1.add_edge(0, 1, 500).unwrap();
        g1.add_edge(1, 2, -250).unwrap();

        let out_a = evolve_topology(g1.clone(), 0x5EED_2026, 8, 12).unwrap();
        let out_b = evolve_topology(g1, 0x5EED_2026, 8, 12).unwrap();

        assert_eq!(out_a, out_b);
        assert_eq!(out_a.structural_hash(), out_b.structural_hash());
    }

    #[test]
    fn rejects_invalid_node_and_self_loop() {
        let mut g = TopologyGenome::new(3).unwrap();
        assert_eq!(
            g.add_edge(0, 0, 10),
            Err(TopologyError::SelfLoopForbidden { node: 0 })
        );
        assert_eq!(
            g.add_edge(0, 3, 10),
            Err(TopologyError::NodeOutOfBounds {
                node: 3,
                node_count: 3
            })
        );
    }

    fn complete_graph(node_count: usize) -> TopologyGenome {
        let mut g = TopologyGenome::new(node_count).unwrap();
        for from in 0..node_count {
            for to in (0..node_count).filter(|&to| to != from) {
                g.add_edge(from, to, 0).unwrap();
            }
        }
        assert_eq!(g.edges.len(), node_count * (node_count - 1));
        g
    }

    #[test]
    fn full_graph_still_accepts_weight_changes() {
        let mut g = complete_graph(3);
        assert_eq!(g.add_edge(0, 1, 500), Ok(true));
        assert_eq!(g.edges.len(), 6);
        let weights: Vec<i32> = g
            .edges
            .iter()
            .filter(|e| (e.from, e.to) == (0, 1))
            .map(|e| e.weight_milli)
            .collect();
        assert_eq!(weights, [500]);
    }

    #[test]
    fn evolution_from_a_full_graph_does_not_abort() {
        for seed in 0..32 {
            let out = evolve_topology(complete_graph(3), seed, 8, 12);
            assert!(out.is_ok(), "seed {seed}: {out:?}");
        }
    }

    /// Hashes recorded before `evolve_generation` was split out of `evolve_topology`.
    /// If one changes, every published replay command stops matching.
    #[test]
    fn trajectories_match_the_recorded_hashes() {
        for (nodes, seed, candidates, generations, hash) in [
            (6, 0x5EED_2026, 8, 12, 0xcbb5_95b3_f7df_8187),
            (12, 0x5EED_2026, 8, 500, 0x1be9_d180_6e19_0be3),
            (3, 7, 1, 2000, 0x3933_f1f1_55b2_4fa2),
            (2, 1, 4, 3000, 0x7ae7_43e3_c9d8_50df),
        ] {
            let start = TopologyGenome::new(nodes).unwrap();
            let out = evolve_topology(start, seed, candidates, generations).unwrap();
            assert_eq!(out.structural_hash(), hash, "{nodes} nodes, seed {seed:#x}");
        }
    }

    fn evolve_until(nodes: usize, seed: u64, limit: u64, mode: TieBreakMode) -> (u64, TopologyGenome) {
        let mut best = TopologyGenome::new(nodes).unwrap();
        for generation in 0..limit {
            if score_topology(&best) == score_ceiling(nodes) {
                return (generation, best);
            }
            if let Some(winner) = evolve_generation(&best, seed, 8, generation, mode).unwrap() {
                best = winner;
            }
        }
        (limit, best)
    }

    /// The run that gets stuck one point below the maximum under ruleset 1.
    #[test]
    fn weight_first_reaches_the_maximum_where_score_only_stalls() {
        let (stopped, best) = evolve_until(12, 0x5EED_2026, 20_000, TieBreakMode::ScoreOnly);
        assert_eq!((stopped, score_topology(&best)), (20_000, score_ceiling(12) - 1));
        let (stopped, best) = evolve_until(12, 0x5EED_2026, 20_000, TieBreakMode::TotalWeightFirst);
        assert_eq!((stopped, score_topology(&best)), (1242, score_ceiling(12)));
        for seed in 0..20 {
            let (_, best) = evolve_until(6, seed, 20_000, TieBreakMode::TotalWeightFirst);
            assert_eq!(score_topology(&best), score_ceiling(6), "seed {seed}");
        }
    }

    #[test]
    fn ties_prefer_weight_and_then_the_hash() {
        let graph = |weight| {
            let mut g = TopologyGenome::new(2).unwrap();
            g.add_edge(0, 1, weight).unwrap();
            g
        };
        let (light, heavy) = (graph(991), graph(999));
        let score = score_topology(&light);
        assert_eq!(score, score_topology(&heavy));
        let wins = |a, b, mode| prefers_candidate(a, score, b, score, mode);
        assert!(wins(&heavy, &light, TieBreakMode::TotalWeightFirst));
        assert!(!wins(&light, &heavy, TieBreakMode::TotalWeightFirst));
        let by_hash = heavy.structural_hash() > light.structural_hash();
        assert_eq!(wins(&heavy, &light, TieBreakMode::ScoreOnly), by_hash);
        for mode in [TieBreakMode::ScoreOnly, TieBreakMode::TotalWeightFirst] {
            assert!(!wins(&heavy, &heavy, mode));
            assert!(prefers_candidate(&light, score + 1, &heavy, score, mode));
        }
    }

    #[test]
    fn receipts_keep_their_ruleset() {
        let receipt = |ruleset| Receipt { seed: 1, generations: 2, final_score: 3, final_hash: 4, ruleset };
        assert_eq!(resolve_verify_ruleset(&receipt(None), None), Ok(Ruleset::V1Legacy));
        assert_eq!(resolve_verify_ruleset(&receipt(None), Some(1)), Ok(Ruleset::V1Legacy));
        assert_eq!(resolve_verify_ruleset(&receipt(Some(2)), None), Ok(Ruleset::V2WeightFirst));
        assert!(resolve_verify_ruleset(&receipt(None), Some(2)).is_err());
        assert!(resolve_verify_ruleset(&receipt(Some(2)), Some(1)).is_err());
        assert!(resolve_verify_ruleset(&receipt(Some(3)), None).is_err());
    }

    #[test]
    fn ceiling_is_the_score_of_a_full_graph_at_full_weight() {
        for nodes in 1..8 {
            let mut g = TopologyGenome::new(nodes).unwrap();
            for from in 0..nodes {
                for to in (0..nodes).filter(|&to| to != from) {
                    g.add_edge(from, to, MAX_WEIGHT_MILLI).unwrap();
                }
            }
            assert_eq!(score_topology(&g), score_ceiling(nodes));
        }
    }
}
