use std::collections::BTreeSet;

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
                let updated_weight = existing.weight_milli.saturating_add(delta).clamp(-1000, 1000);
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

/// Runs a deterministic evolutionary loop for `generations` steps, keeping the highest-scoring
/// topology at each step with tie-breaking by `structural_hash()`.
pub fn evolve_topology(
    initial: TopologyGenome,
    seed: u64,
    candidates_per_gen: usize,
    generations: usize,
) -> Result<TopologyGenome, TopologyError> {
    let mut best = initial;
    let mut best_score = score_topology(&best);

    for generation in 0..generations {
        let mut gen_best = best.clone();
        let mut gen_best_score = best_score;

        for cand in 0..candidates_per_gen.max(1) {
            let mixed_seed = seed
                ^ ((generation as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                ^ ((cand as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9));
            let mut rng = SplitMix64::new(mixed_seed);
            let candidate = mutate_topology(&best, &mut rng)?;
            let candidate_score = score_topology(&candidate);

            let is_better = candidate_score > gen_best_score
                || (candidate_score == gen_best_score
                    && candidate.structural_hash() > gen_best.structural_hash());

            if is_better {
                gen_best = candidate;
                gen_best_score = candidate_score;
            }
        }

        best = gen_best;
        best_score = gen_best_score;
    }

    Ok(best)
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
}
