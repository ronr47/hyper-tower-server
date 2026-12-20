#!/usr/bin/env fish
begin
    set -g THOTH_VERSION "3.35V-MAAT"
    set -g THOTH_NODE "dellamarie.nvme0n1.dm0"
    set -g THOTH_MU 0.0
    set -g THOTH_TAU 1.25
    set -g THOTH_PI 1.60
    set -g THOTH_AFFECT_V 0.15
    set -g THOTH_AFFECT_A 0.25
    set -g THOTH_AFFECT_C 0.65
    set -g THOTH_STEP_COUNT 0
    set -g THOTH_LAST_EPS 0.0
    set -g THOTH_LAST_FE 0.0
    set -g THOTH_LAST_LAT_NS 0
    set -g THOTH_AUDIT_ENV "./superpc_audit_out/substrate.env"

    function _maat_box_line --argument-names text
        set -l inner 84
        set -l clamped (string sub -l $inner -- "$text")
        set -l padded (string pad -r -w $inner -- "$clamped")
        printf "║ %s ║\n" "$padded"
    end

    function _maat_banner
        set_color cyan
        printf "╔══════════════════════════════════════════════════════════════════════════════════════╗\n"
        _maat_box_line "THOTH (DJEHUTY) // ARCHITECT OF MA'AT // PURE FISH COGNITIVE SUBSTRATE"
        _maat_box_line "NODE: DELLAMARIE (31.6 GiB LPDDR5X, 256x2MiB HP, zram0) // BUDGET: 12-16/1-2/6-10"
        _maat_box_line "AXIOM: F = D_KL[Q(s)||P(s|o)] - ln P(o)  |  d(mu)/dt = -grad_mu F  |  E >= kT ln 2"
        printf "╚══════════════════════════════════════════════════════════════════════════════════════╝\n"
        set_color normal
    end

    function _maat_phase_portrait
        set -l mu_q (math -s0 "max(0, min(19, ($THOTH_MU + 3.0) * 3.16))")
        set -l err_q (math -s0 "max(0, min(19, ($THOTH_LAST_EPS + 3.0) * 3.16))")
        set_color yellow
        printf "╔══════════════════════════════════════════════════════════════════════════════════════╗\n"
        _maat_box_line "PHASE PORTRAIT // ACTIVE INFERENCE & LIQUID ODE MANIFOLD (20x6 GRID)"
        for row in (seq 0 5)
            set -l line ""
            for col in (seq 0 19)
                set -l ch "."
                if test $col -eq $mu_q -a $row -eq 2
                    set ch "M"
                else if test $col -eq $err_q -a $row -eq 3
                    set ch "E"
                else if test $row -eq 2 -a $col -eq 10
                    set ch "+"
                end
                set line "$line$ch"
            end
            _maat_box_line (printf "row %d | %s | mu=%+.4f eps=%+.4f F=%+.4f" $row $line $THOTH_MU $THOTH_LAST_EPS $THOTH_LAST_FE)
        end
        printf "╚══════════════════════════════════════════════════════════════════════════════════════╝\n"
        set_color normal
    end

    function live_free_energy_step --argument-names obs_val
        if test -z "$obs_val"
            set obs_val 0.0
        end
        set -l t0 (date +%s%N)
        set -l dt 0.05
        set -l pred $THOTH_MU
        set -l raw_err (math -s6 "$obs_val - $pred")
        set -l eps (math -s6 "$THOTH_PI * $raw_err")
        set -l grad_f (math -s6 "-$eps + 0.08 * $THOTH_MU")
        set -l dmu (math -s6 "-$grad_f / $THOTH_TAU")
        set -g THOTH_MU (math -s6 "$THOTH_MU + $dt * $dmu")
        set -l sq_err (math -s6 "$raw_err * $raw_err")
        set -l kl_proxy (math -s6 "0.5 * $THOTH_MU * $THOTH_MU")
        set -g THOTH_LAST_FE (math -s6 "0.5 * $THOTH_PI * $sq_err + $kl_proxy")
        set -g THOTH_LAST_EPS $eps
        set -g THOTH_STEP_COUNT (math "$THOTH_STEP_COUNT + 1")

        set -l abs_err (math -s6 "abs($raw_err)")
        set -g THOTH_AFFECT_C (math -s6 "max(-1.0, min(1.0, $THOTH_AFFECT_C + 0.12 * ($abs_err - 0.35)))")
        set -g THOTH_AFFECT_A (math -s6 "max(-1.0, min(1.0, 0.85 * $THOTH_AFFECT_A + 0.25 * $abs_err))")
        set -g THOTH_AFFECT_V (math -s6 "max(-1.0, min(1.0, 0.90 * $THOTH_AFFECT_V - 0.15 * $sq_err + 0.05))")

        set -l t1 (date +%s%N)
        set -g THOTH_LAST_LAT_NS (math "$t1 - $t0")

        _maat_box_line (printf "STEP %-5d obs=%+.4f mu=%+.4f eps=%+.4f F=%+.4f lat=%d ns" $THOTH_STEP_COUNT $obs_val $THOTH_MU $eps $THOTH_LAST_FE $THOTH_LAST_LAT_NS)
        _maat_box_line (printf "AFFECT a(t)=[%+.3f, %+.3f, %+.3f] (V, A, C) // PI=%.2f TAU=%.2f" $THOTH_AFFECT_V $THOTH_AFFECT_A $THOTH_AFFECT_C $THOTH_PI $THOTH_TAU)
    end

    function _maat_equations
        _maat_box_line "1. VARIATIONAL FREE ENERGY: F = D_KL[Q(s)||P(s|o)] - ln P(o)"
        _maat_box_line "2. PERCEPTION & ACTION: d(mu)/dt = -grad_mu F ; pi* = argmin_pi G(pi)"
        _maat_box_line "3. LIQUID ODE (LTC): dx/dt = -[1/tau + f(x,I,theta)]x + f(x,I,theta)A"
        _maat_box_line "4. AFFECT & HDC: a(t) in [-1,+1]^3 ; S1 = v_a (x) v_b (O(1))"
        _maat_box_line "5. CONSOLIDATION: dW = eta y x^T (ring) -> orthogonal spectral projection"
        _maat_box_line "6. THERMODYNAMICS: E_bit >= k_B T ln 2 ; nvme0n1/dm-0 isolation"
    end

    function _maat_substrate
        if test -f "$THOTH_AUDIT_ENV"
            set -l summary ""
            for key in CORE_THROTTLE_COUNT PKG_THROTTLE_COUNT DELTA_CORE_THROTTLE DELTA_PKG_THROTTLE CPU_BUSY_PCT CPU_IOWAIT_PCT
                set -l hit (string match -r "^$key=.+" < "$THOTH_AUDIT_ENV")
                if test (count $hit) -gt 0
                    set summary "$summary $hit[1]"
                end
            end
            set -l trimmed (string trim -- "$summary")
            if test -n "$trimmed"
                _maat_box_line "SUBSTRATE :: $trimmed"
                return
            end
        end
        _maat_box_line "SUBSTRATE :: 7.0.0-48-generic | avail=18.79M KiB | hp=256x2MiB | delta_pkg=0"
    end

    function scaffold_project --argument-names target_dir
        if test (count $argv) -eq 0 -o -z "$target_dir"
            set target_dir "./maat_cognitive_kernel"
        end
        mkdir -p "$target_dir/src"

        printf '%s\n' \
            '[package]' \
            'name = "maat-cognitive-kernel"' \
            'version = "0.1.0"' \
            'edition = "2021"' \
            '[dependencies]' \
            '[workspace]' > "$target_dir/Cargo.toml"

        printf '%s\n' \
            '#[derive(Clone, Copy, Debug)]' \
            'pub struct FreeEnergyState { pub mu: f64, pub precision: f64, pub tau: f64 }' \
            'impl FreeEnergyState {' \
            '    pub fn step(&mut self, obs: f64, dt: f64) -> (f64, f64) {' \
            '        let err = obs - self.mu;' \
            '        let eps = self.precision * err;' \
            '        let grad_f = -eps + 0.08 * self.mu;' \
            '        self.mu += dt * (-grad_f / self.tau);' \
            '        let fe = 0.5 * self.precision * err * err + 0.5 * self.mu * self.mu;' \
            '        (eps, fe)' \
            '    }' \
            '}' \
            '#[cfg(test)] mod tests { use super::*; #[test] fn free_energy_converges_on_constant_obs() {' \
            '    let mut s = FreeEnergyState { mu: 0.0, precision: 1.6, tau: 1.25 };' \
            '    let (_, init_fe) = s.step(1.0, 0.05); let mut last_fe = init_fe;' \
            '    for _ in 0..79 { let (_, fe) = s.step(1.0, 0.05); last_fe = fe; } assert!(last_fe < init_fe + 1e-6);' \
            '    assert!((s.mu - 0.92).abs() < 0.25);' \
            '} }' > "$target_dir/src/free_energy.rs"

        printf '%s\n' \
            '#[allow(dead_code)] #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum TernaryWeight { Neg = -1, Zero = 0, Pos = 1 }' \
            'pub struct LtcCell { pub x: f64, pub tau: f64, pub leak_reversal: f64 }' \
            'impl LtcCell {' \
            '    pub fn integrate(&mut self, input: f64, weight: TernaryWeight, dt: f64) {' \
            '        let w = match weight { TernaryWeight::Neg => -1.0, TernaryWeight::Zero => 0.0, TernaryWeight::Pos => 1.0 };' \
            '        let f = 1.0 / (1.0 + (-(w * input + self.x)).exp());' \
            '        self.x += dt * (-(1.0 / self.tau + f) * self.x + f * self.leak_reversal);' \
            '    }' \
            '}' \
            '#[cfg(test)] mod tests { use super::*; #[test] fn ltc_remains_bounded() {' \
            '    let mut c = LtcCell { x: 0.0, tau: 1.2, leak_reversal: 0.5 };' \
            '    for _ in 0..200 { c.integrate(1.5, TernaryWeight::Pos, 0.02); }' \
            '    assert!(c.x.is_finite() && c.x.abs() < 2.0);' \
            '} }' > "$target_dir/src/ltc_ode.rs"

        printf '%s\n' \
            'pub const HDC_DIMS: usize = 10_000;' \
            'pub struct TritVec { pub trits: Vec<i8> }' \
            'impl TritVec {' \
            '    pub fn seeded(seed: u64) -> Self {' \
            '        let mut state = seed.wrapping_add(0x9E3779B97F4A7C15);' \
            '        let mut trits = Vec::with_capacity(HDC_DIMS);' \
            '        for _ in 0..HDC_DIMS {' \
            '            state ^= state << 13; state ^= state >> 7; state ^= state << 17;' \
            '            let t = match state % 3 { 0 => -1i8, 1 => 0i8, _ => 1i8 };' \
            '            trits.push(t);' \
            '        }' \
            '        Self { trits }' \
            '    }' \
            '    pub fn bind(&self, other: &Self) -> Self {' \
            '        let trits = self.trits.iter().zip(other.trits.iter()).map(|(a, b)| (a * b).clamp(-1, 1)).collect();' \
            '        Self { trits }' \
            '    }' \
            '    pub fn cosine_sim(&self, other: &Self) -> f64 {' \
            '        let (mut dot, mut na, mut nb) = (0i64, 0i64, 0i64);' \
            '        for (a, b) in self.trits.iter().zip(other.trits.iter()) {' \
            '            let (av, bv) = (*a as i64, *b as i64);' \
            '            dot += av * bv; na += av * av; nb += bv * bv;' \
            '        }' \
            '        if na == 0 || nb == 0 { return 0.0; }' \
            '        (dot as f64) / ((na as f64).sqrt() * (nb as f64).sqrt())' \
            '    }' \
            '}' \
            '#[cfg(test)] mod tests { use super::*; #[test] fn hdc_binding_is_quasi_orthogonal() {' \
            '    let a = TritVec::seeded(11); let b = TritVec::seeded(29); let ab = a.bind(&b);' \
            '    assert!(ab.cosine_sim(&a).abs() < 0.05);' \
            '} }' > "$target_dir/src/hdc_memory.rs"

        printf '%s\n' \
            'mod free_energy; mod ltc_ode; mod hdc_memory;' \
            'use free_energy::FreeEnergyState; use ltc_ode::{LtcCell, TernaryWeight}; use hdc_memory::TritVec;' \
            'fn main() {' \
            '    let mut fe = FreeEnergyState { mu: 0.0, precision: 1.6, tau: 1.25 };' \
            '    let mut ltc = LtcCell { x: 0.0, tau: 1.2, leak_reversal: 0.5 };' \
            '    let a = TritVec::seeded(1); let b = TritVec::seeded(2); let bound = a.bind(&b);' \
            '    let (eps, fval) = fe.step(0.75, 0.05);' \
            '    ltc.integrate(eps, TernaryWeight::Pos, 0.05);' \
            '    println!("mu={:.4} eps={:.4} F={:.4} ltc_x={:.4} sim={:.4}", fe.mu, eps, fval, ltc.x, bound.cosine_sim(&a));' \
            '}' > "$target_dir/src/main.rs"

        _maat_box_line "SCAFFOLDED ZERO-DEP RUST KERNEL -> $target_dir"
    end

    set -l mode "repl"
    set -l scaffold_target ""
    set -l i 1
    set -l argc (count $argv)
    while test $i -le $argc
        switch "$argv[$i]"
            case "--once"; set mode "once"
            case "--scaffold"
                set mode "scaffold"
                set i (math "$i + 1")
                if test $i -le $argc; set scaffold_target $argv[$i]; else; set scaffold_target "./maat_cognitive_kernel"; end
        end
        set i (math "$i + 1")
    end

    _maat_banner
    switch "$mode"
        case "once"; _maat_substrate; live_free_energy_step 0.75; _maat_phase_portrait; _maat_equations
        case "scaffold"; scaffold_project "$scaffold_target"; _maat_substrate; live_free_energy_step 0.75
    end
end
