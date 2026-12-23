#[derive(Clone, Debug)]
pub struct LtcNetwork {
    pub state: Vec<f64>,
    pub tau: f64,
    /// Reversal potential the gated conductance drives each unit toward.
    pub reversal: f64,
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
            reversal: 0.8,
            ternary_weights,
            hebb_slow: vec![0.0; n * n],
        }
    }

    pub fn step_ode(&mut self, input: &[f64], dt: f64) {
        let n = self.state.len();
        if n == 0 {
            return;
        }
        let next: Vec<f64> = self
            .ternary_weights
            .chunks_exact(n)
            .zip(&self.state)
            .enumerate()
            .map(|(i, (row, &x_i))| {
                let syn: f64 = row
                    .iter()
                    .zip(&self.state)
                    .map(|(&w, &x_j)| f64::from(w) * x_j)
                    .sum();
                let inp = input.get(i).copied().unwrap_or(0.0);
                let f_gate = 1.0 / (1.0 + (-(syn + inp)).exp());
                let dx = -((1.0 / self.tau + f_gate) * x_i) + f_gate * self.reversal;
                (x_i + dt * dx).clamp(-1.0, 1.0)
            })
            .collect();
        self.hebbian_consolidate(&next, 0.02);
        self.state = next;
    }

    pub fn hebbian_consolidate(&mut self, y: &[f64], eta: f64) {
        let n = self.state.len();
        if n == 0 {
            return;
        }
        for (row, &y_i) in self.hebb_slow.chunks_exact_mut(n).zip(y) {
            for (h, &x_j) in row.iter_mut().zip(&self.state) {
                *h = 0.99 * *h + eta * y_i * x_j;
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

    #[test]
    fn empty_network_step_is_a_no_op() {
        let mut net = LtcNetwork::new(0, 1.5);
        net.step_ode(&[], 0.02);
        assert!(net.state.is_empty());
    }
}
