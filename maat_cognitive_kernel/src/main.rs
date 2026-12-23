mod free_energy;
mod hdc_memory;
mod ltc_ode;

use free_energy::ActiveInferenceState;
use hdc_memory::HolographicMemory;
use ltc_ode::LtcNetwork;

fn main() {
    let mut ai = ActiveInferenceState::new(0.0, 1.25);
    let mut ltc = LtcNetwork::new(16, 1.6);
    let k = HolographicMemory::pseudo_random(42);
    let v = HolographicMemory::pseudo_random(1337);
    let bound = k.bind(&v);
    for step in 0..10 {
        let obs = 0.5 * (step as f64 * 0.3).sin();
        ai.step(obs, 0.03);
        ltc.step_ode(&[obs; 16], 0.03);
    }
    println!(
        "F={:.4} MU={:.4} EFE={:.4} LTC0={:.4} HDC_SIM={:.4}",
        ai.free_energy,
        ai.mu,
        ai.expected_free_energy(0.5),
        ltc.state[0],
        bound.bind(&k).cosine_similarity(&v)
    );
}
