#[derive(Clone, Copy, Debug)]
pub struct ActiveInferenceState {
    pub mu: f64,
    pub precision: f64,
    pub free_energy: f64,
    pub valence: f64,
    pub arousal: f64,
    pub curiosity: f64,
}

impl ActiveInferenceState {
    pub fn new(mu: f64, precision: f64) -> Self {
        Self {
            mu,
            precision,
            free_energy: 0.0,
            valence: 0.0,
            arousal: 0.2,
            curiosity: 0.8,
        }
    }

    pub fn step(&mut self, obs: f64, dt: f64) {
        let g_mu = self.mu.tanh();
        let err = obs - g_mu;
        let eps = self.precision * err;
        self.free_energy = 0.5 * eps * err + 0.05 * self.mu * self.mu;
        let d_mu = eps * (1.0 - g_mu * g_mu) - 0.1 * self.mu;
        self.mu += dt * d_mu;
        self.curiosity = (self.curiosity + 0.15 * (eps.abs() - 0.25)).clamp(-1.0, 1.0);
        self.arousal = (self.arousal + 0.10 * (eps.abs() - 0.20)).clamp(-1.0, 1.0);
        self.valence = (self.valence + 0.12 * (0.40 - self.free_energy)).clamp(-1.0, 1.0);
    }

    pub fn expected_free_energy(&self, candidate_obs: f64) -> f64 {
        let predicted_obs = self.mu.tanh();
        let risk = (candidate_obs - predicted_obs).powi(2);
        let ambiguity = 1.0 / (1.0 + self.precision.max(1e-6));
        risk + ambiguity - self.curiosity
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_inference_reduces_error_toward_observation() {
        let mut s = ActiveInferenceState::new(0.0, 1.5);
        for _ in 0..120 {
            s.step(0.6, 0.03);
        }
        assert!((s.mu.tanh() - 0.6).abs() < 0.25);
    }

    #[test]
    fn step_descends_free_energy_for_small_dt() {
        let mut s = ActiveInferenceState::new(1.0, 1.5);
        let obs = 1.0_f64.tanh() + 0.1;
        let dt = 0.03;
        s.step(obs, dt);
        let e0 = s.free_energy;
        s.step(obs, dt);
        assert!(
            s.free_energy <= e0,
            "free energy increased: {e0} -> {}",
            s.free_energy
        );
    }

    #[test]
    fn expected_free_energy_prefers_candidates_near_belief() {
        let s = ActiveInferenceState::new(0.3, 1.0);
        assert!(s.expected_free_energy(0.3) < s.expected_free_energy(1.5));
    }
}
