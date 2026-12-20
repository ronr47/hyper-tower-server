#[derive(Clone, Copy, Debug)]
pub struct FreeEnergyState { pub mu: f64, pub precision: f64, pub tau: f64 }
impl FreeEnergyState {
    pub fn step(&mut self, obs: f64, dt: f64) -> (f64, f64) {
        let err = obs - self.mu;
        let eps = self.precision * err;
        let grad_f = -eps + 0.08 * self.mu;
        self.mu += dt * (-grad_f / self.tau);
        let fe = 0.5 * self.precision * err * err + 0.5 * self.mu * self.mu;
        (eps, fe)
    }
}
#[cfg(test)] mod tests { use super::*; #[test] fn free_energy_converges_on_constant_obs() {
    let mut s = FreeEnergyState { mu: 0.0, precision: 1.6, tau: 1.25 };
    let (_, init_fe) = s.step(1.0, 0.05); let mut last_fe = init_fe;
    for _ in 0..79 { let (_, fe) = s.step(1.0, 0.05); last_fe = fe; } assert!(last_fe < init_fe + 1e-6);
    assert!((s.mu - 0.92).abs() < 0.25);
} }
