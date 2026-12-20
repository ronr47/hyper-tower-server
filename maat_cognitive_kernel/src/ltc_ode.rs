#[allow(dead_code)] #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum TernaryWeight { Neg = -1, Zero = 0, Pos = 1 }
pub struct LtcCell { pub x: f64, pub tau: f64, pub leak_reversal: f64 }
impl LtcCell {
    pub fn integrate(&mut self, input: f64, weight: TernaryWeight, dt: f64) {
        let w = match weight { TernaryWeight::Neg => -1.0, TernaryWeight::Zero => 0.0, TernaryWeight::Pos => 1.0 };
        let f = 1.0 / (1.0 + (-(w * input + self.x)).exp());
        self.x += dt * (-(1.0 / self.tau + f) * self.x + f * self.leak_reversal);
    }
}
#[cfg(test)] mod tests { use super::*; #[test] fn ltc_remains_bounded() {
    let mut c = LtcCell { x: 0.0, tau: 1.2, leak_reversal: 0.5 };
    for _ in 0..200 { c.integrate(1.5, TernaryWeight::Pos, 0.02); }
    assert!(c.x.is_finite() && c.x.abs() < 2.0);
} }
