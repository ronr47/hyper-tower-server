pub const HDC_DIM: usize = 10000;

#[derive(Clone, Debug)]
pub struct HolographicMemory {
    pub trits: Vec<i8>,
}

impl HolographicMemory {
    pub fn pseudo_random(seed: u64) -> Self {
        let mut x = if seed == 0 { 0x9E3779B97F4A7C15 } else { seed };
        let mut trits = Vec::with_capacity(HDC_DIM);
        for _ in 0..HDC_DIM {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let trit = match x % 3 {
                0 => -1i8,
                1 => 0i8,
                _ => 1i8,
            };
            trits.push(trit);
        }
        Self { trits }
    }

    pub fn bind(&self, other: &Self) -> Self {
        let trits = self
            .trits
            .iter()
            .zip(other.trits.iter())
            .map(|(a, b)| a * b)
            .collect();
        Self { trits }
    }

    pub fn cosine_similarity(&self, other: &Self) -> f64 {
        let mut dot = 0.0;
        let mut na = 0.0;
        let mut nb = 0.0;
        for (a, b) in self.trits.iter().zip(other.trits.iter()) {
            let fa = *a as f64;
            let fb = *b as f64;
            dot += fa * fb;
            na += fa * fa;
            nb += fb * fb;
        }
        if na == 0.0 || nb == 0.0 {
            0.0
        } else {
            dot / (na.sqrt() * nb.sqrt())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_unbind_self_inverse_on_ternary_vectors() {
        let key = HolographicMemory::pseudo_random(101);
        let val = HolographicMemory::pseudo_random(202);
        let bound = key.bind(&val);
        let recovered = bound.bind(&key);
        assert!(recovered.cosine_similarity(&val) > 0.60);
    }
}
