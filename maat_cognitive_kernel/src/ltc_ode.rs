#[derive(Clone, Debug)]
pub struct LtcNetwork {
    pub state: Vec<f64>,
    pub tau: f64,
    #[allow(dead_code)]
    pub leak: f64,
    pub ternary_weights: Vec<i8>,
    pub hebb_slow: Vec<f64>,
}

impl LtcNetwork {
    pub fn new(n: usize, tau: f64) -> Self {
        let mut ternary_weights = vec![0i8; n * n];
        for i in 0..n {
            for j in 0..n {
                if i == j {
                    ternary_weights[i * n + j] = 1;
                } else if (i + j) % 5 == 0 {
                    ternary_weights[i * n + j] = -1;
                }
            }
        }
        Self {
            state: vec![0.0; n],
            tau,
            leak: 0.1,
            ternary_weights,
            hebb_slow: vec![0.0; n * n],
        }
    }

    pub fn step_ode(&mut self, input: &[f64], dt: f64) {
        let n = self.state.len();
        let mut next = vec![0.0; n];
        for i in 0..n {
            let mut syn = 0.0;
            for j in 0..n {
                syn += (self.ternary_weights[i * n + j] as f64) * self.state[j];
            }
            let inp = input.get(i).copied().unwrap_or(0.0);
            let f_gate = 1.0 / (1.0 + (-(syn + inp)).exp());
            let dx = -((1.0 / self.tau + f_gate) * self.state[i]) + f_gate * 0.8;
            next[i] = (self.state[i] + dt * dx).clamp(-1.0, 1.0);
        }
        self.hebbian_consolidate(&next, 0.02);
        self.state = next;
    }

    pub fn hebbian_consolidate(&mut self, y: &[f64], eta: f64) {
        let n = self.state.len();
        for i in 0..n {
            for j in 0..n {
                let dw = eta * y[i] * self.state[j];
                self.hebb_slow[i * n + j] = 0.99 * self.hebb_slow[i * n + j] + dw;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ltc_remains_bounded_under_drive() {
        let mut net = LtcNetwork::new(8, 1.5);
        let inp = vec![1.0; 8];
        for _ in 0..200 {
            net.step_ode(&inp, 0.02);
        }
        assert!(net.state.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    }
}
