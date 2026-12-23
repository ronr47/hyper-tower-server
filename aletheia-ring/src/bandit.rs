//! Zero-allocation 4D LinUCB bandit kernel exported via C ABI.

pub const DIM: usize = 4;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LinUcbState {
    pub a_inv: [[f64; DIM]; DIM],
    pub b: [f64; DIM],
    pub alpha_ucb: f64,
    pub pulls: u64,
}

impl LinUcbState {
    pub fn new(lam: f64, alpha_ucb: f64) -> Self {
        let d = 1.0 / lam.max(1e-6);
        let mut a_inv = [[0.0; DIM]; DIM];
        for i in 0..DIM {
            a_inv[i][i] = d;
        }
        Self { a_inv, b: [0.0; DIM], alpha_ucb, pulls: 0 }
    }

    #[inline(always)]
    pub fn score(&self, x: &[f64; DIM]) -> f64 {
        let mut theta = [0.0; DIM];
        let mut ax = [0.0; DIM];
        for r in 0..DIM {
            let mut tb = 0.0;
            let mut tx = 0.0;
            for c in 0..DIM {
                tb += self.a_inv[r][c] * self.b[c];
                tx += self.a_inv[r][c] * x[c];
            }
            theta[r] = tb;
            ax[r] = tx;
        }
        let mut mean = 0.0;
        let mut var = 0.0;
        for i in 0..DIM {
            mean += theta[i] * x[i];
            var += x[i] * ax[i];
        }
        mean + self.alpha_ucb * var.max(0.0).sqrt()
    }

    #[inline(always)]
    pub fn update(&mut self, x: &[f64; DIM], reward: f64) {
        let mut ax = [0.0; DIM];
        for r in 0..DIM {
            let mut tx = 0.0;
            for c in 0..DIM {
                tx += self.a_inv[r][c] * x[c];
            }
            ax[r] = tx;
            self.b[r] += reward * x[r];
        }
        let mut denom = 1.0;
        for i in 0..DIM {
            denom += x[i] * ax[i];
        }
        let inv_denom = 1.0 / denom;
        for r in 0..DIM {
            for c in 0..DIM {
                self.a_inv[r][c] -= (ax[r] * ax[c]) * inv_denom;
            }
        }
        self.pulls += 1;
    }
}

#[no_mangle]
pub extern "C" fn aletheia_bandit_init(state: *mut LinUcbState, lam: f64, alpha_ucb: f64) {
    if state.is_null() {
        return;
    }
    unsafe { *state = LinUcbState::new(lam, alpha_ucb); }
}

#[no_mangle]
pub extern "C" fn aletheia_bandit_score(state: *const LinUcbState, x: *const f64) -> f64 {
    if state.is_null() || x.is_null() {
        return f64::NEG_INFINITY;
    }
    unsafe {
        let feat = &*(x as *const [f64; DIM]);
        (*state).score(feat)
    }
}

#[no_mangle]
pub extern "C" fn aletheia_bandit_update(state: *mut LinUcbState, x: *const f64, reward: f64) {
    if state.is_null() || x.is_null() {
        return;
    }
    unsafe {
        let feat = &*(x as *const [f64; DIM]);
        (*state).update(feat, reward);
    }
}
