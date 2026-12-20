mod free_energy; mod ltc_ode; mod hdc_memory;
use free_energy::FreeEnergyState; use ltc_ode::{LtcCell, TernaryWeight}; use hdc_memory::TritVec;
fn main() {
    let mut fe = FreeEnergyState { mu: 0.0, precision: 1.6, tau: 1.25 };
    let mut ltc = LtcCell { x: 0.0, tau: 1.2, leak_reversal: 0.5 };
    let a = TritVec::seeded(1); let b = TritVec::seeded(2); let bound = a.bind(&b);
    let (eps, fval) = fe.step(0.75, 0.05);
    ltc.integrate(eps, TernaryWeight::Pos, 0.05);
    println!("mu={:.4} eps={:.4} F={:.4} ltc_x={:.4} sim={:.4}", fe.mu, eps, fval, ltc.x, bound.cosine_sim(&a));
}
