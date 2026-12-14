use crate::entropy::WyRand;
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug)]
pub struct Coupling {
    pub neighbor: usize,
    pub weight: f64,
}

/// Keeps a mistyped index from asking for all of the memory.
const MAX_SPINS: usize = 1 << 24;

/// Sparse Transverse-Field Ising Hamiltonian: H = -sum J_ij s_i s_j - sum h_i s_i
pub struct IsingModel {
    pub num_spins: usize,
    pub num_edges: usize,
    pub fields: Vec<f64>,
    pub adj: Vec<Vec<Coupling>>,
}

impl IsingModel {
    /// Generates a frustrated anti-ferromagnetic spin-glass / Max-Cut benchmark landscape.
    pub fn frustrated_glass(num_spins: usize, degree: usize, seed: u64) -> Self {
        let mut rng = WyRand::new(seed);
        let mut fields = vec![0.0; num_spins];
        let mut adj: Vec<Vec<Coupling>> = vec![Vec::new(); num_spins];
        let mut edges = 0;

        for i in 0..num_spins {
            fields[i] = (rng.next_f64() - 0.5) * 0.25;
            for step in 1..=degree {
                let span = (num_spins / 4).max(1);
                let j = (i + step * 7 + (rng.next_u64() as usize % span)) % num_spins;
                if i != j && !adj[i].iter().any(|c| c.neighbor == j) {
                    let w = if rng.next_u64() & 1 == 0 { 1.0 } else { -1.0 };
                    adj[i].push(Coupling {
                        neighbor: j,
                        weight: w,
                    });
                    adj[j].push(Coupling {
                        neighbor: i,
                        weight: w,
                    });
                    edges += 1;
                }
            }
        }

        Self {
            num_spins,
            num_edges: edges,
            fields,
            adj,
        }
    }

    /// Parses `.ising` format:
    /// `e <i> <j> <weight>` or `h <i> <bias>`
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut max_idx = 0usize;
        let mut has_nodes = false;
        let mut raw_edges = Vec::new();
        let mut raw_fields = Vec::new();

        for (line_no, line) in text.lines().enumerate() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = l.split_whitespace().collect();
            match parts.as_slice() {
                ["e", i_s, j_s, w_s] => {
                    let i: usize = i_s
                        .parse()
                        .map_err(|_| format!("line {}: bad index", line_no + 1))?;
                    let j: usize = j_s
                        .parse()
                        .map_err(|_| format!("line {}: bad index", line_no + 1))?;
                    let w: f64 = w_s
                        .parse()
                        .ok()
                        .filter(|w: &f64| w.is_finite())
                        .ok_or_else(|| format!("line {}: bad weight", line_no + 1))?;
                    max_idx = max_idx.max(i).max(j);
                    has_nodes = true;
                    raw_edges.push((i, j, w));
                }
                ["h", i_s, b_s] => {
                    let i: usize = i_s
                        .parse()
                        .map_err(|_| format!("line {}: bad index", line_no + 1))?;
                    let b: f64 = b_s
                        .parse()
                        .ok()
                        .filter(|b: &f64| b.is_finite())
                        .ok_or_else(|| format!("line {}: bad bias", line_no + 1))?;
                    max_idx = max_idx.max(i);
                    has_nodes = true;
                    raw_fields.push((i, b));
                }
                _ => {
                    return Err(format!(
                        "line {}: expected 'e i j w' or 'h i b'",
                        line_no + 1
                    ))
                }
            }
        }

        if !has_nodes {
            return Err("ising definition contains zero spins".into());
        }

        if max_idx >= MAX_SPINS {
            return Err(format!(
                "spin {} is out of range (at most {})",
                max_idx,
                MAX_SPINS - 1
            ));
        }
        let n = max_idx + 1;
        let mut fields = vec![0.0; n];
        let mut adj = vec![Vec::new(); n];
        for (i, b) in raw_fields {
            fields[i] += b;
        }
        for (i, j, w) in &raw_edges {
            if i != j {
                adj[*i].push(Coupling {
                    neighbor: *j,
                    weight: *w,
                });
                adj[*j].push(Coupling {
                    neighbor: *i,
                    weight: *w,
                });
            }
        }

        Ok(Self {
            num_spins: n,
            num_edges: raw_edges.len(),
            fields,
            adj,
        })
    }

    pub fn from_file(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
        Self::parse(&text)
    }

    pub fn energy(&self, spins: &[i8]) -> f64 {
        let mut e = 0.0;
        for i in 0..self.num_spins {
            let si = spins[i] as f64;
            e -= self.fields[i] * si;
            for c in &self.adj[i] {
                if i < c.neighbor {
                    e -= c.weight * si * (spins[c.neighbor] as f64);
                }
            }
        }
        e
    }

    /// Flips single spins for as long as that lowers the energy.
    pub fn settle(&self, spins: &mut [i8]) {
        let mut improved = true;
        while improved {
            improved = false;
            for i in 0..self.num_spins {
                if self.flip_delta(spins, i) < -1e-9 {
                    spins[i] = -spins[i];
                    improved = true;
                }
            }
        }
    }

    /// Exact problem energy delta if spin `i` is flipped (`s_i -> -s_i`).
    #[inline(always)]
    pub fn flip_delta(&self, spins: &[i8], i: usize) -> f64 {
        let si = spins[i] as f64;
        let mut local_field = self.fields[i];
        for c in &self.adj[i] {
            local_field += c.weight * (spins[c.neighbor] as f64);
        }
        2.0 * si * local_field
    }
}
