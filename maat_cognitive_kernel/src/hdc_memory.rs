pub const HDC_DIMS: usize = 10_000;
pub struct TritVec { pub trits: Vec<i8> }
impl TritVec {
    pub fn seeded(seed: u64) -> Self {
        let mut state = seed.wrapping_add(0x9E3779B97F4A7C15);
        let mut trits = Vec::with_capacity(HDC_DIMS);
        for _ in 0..HDC_DIMS {
            state ^= state << 13; state ^= state >> 7; state ^= state << 17;
            let t = match state % 3 { 0 => -1i8, 1 => 0i8, _ => 1i8 };
            trits.push(t);
        }
        Self { trits }
    }
    pub fn bind(&self, other: &Self) -> Self {
        let trits = self.trits.iter().zip(other.trits.iter()).map(|(a, b)| (a * b).clamp(-1, 1)).collect();
        Self { trits }
    }
    pub fn cosine_sim(&self, other: &Self) -> f64 {
        let (mut dot, mut na, mut nb) = (0i64, 0i64, 0i64);
        for (a, b) in self.trits.iter().zip(other.trits.iter()) {
            let (av, bv) = (*a as i64, *b as i64);
            dot += av * bv; na += av * av; nb += bv * bv;
        }
        if na == 0 || nb == 0 { return 0.0; }
        (dot as f64) / ((na as f64).sqrt() * (nb as f64).sqrt())
    }
}
#[cfg(test)] mod tests { use super::*; #[test] fn hdc_binding_is_quasi_orthogonal() {
    let a = TritVec::seeded(11); let b = TritVec::seeded(29); let ab = a.bind(&b);
    assert!(ab.cosine_sim(&a).abs() < 0.05);
} }
