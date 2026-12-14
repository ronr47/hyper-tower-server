mod entropy;
mod ising;

use entropy::{harvest_silicon_seed, WyRand};
use ising::IsingModel;
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Instant;

const SPARKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// RAII user-private scratch directory in /dev/shm (mode 0700), auto-cleaned on drop.
struct PrivateShmScratch(Option<PathBuf>);

impl PrivateShmScratch {
    fn new() -> Self {
        let shm = Path::new("/dev/shm");
        if !shm.is_dir() {
            return Self(None);
        }
        let uid = fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("Uid:"))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .map(String::from)
            })
            .unwrap_or_else(|| "user".into());

        let dir = shm.join(format!("ht-qoracle-{}-{}", uid, std::process::id()));
        // Private from the start, and never something that was already there.
        use std::os::unix::fs::DirBuilderExt;
        if fs::DirBuilder::new().mode(0o700).create(&dir).is_ok() {
            Self(Some(dir))
        } else {
            Self(None)
        }
    }
}

impl Drop for PrivateShmScratch {
    fn drop(&mut self) {
        if let Some(ref dir) = self.0 {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

pub struct AnnealOutcome {
    pub best_spins: Vec<i8>,
    pub best_energy: f64,
    pub tunnel_events: u64,
    pub coherence: f64,
}

/// An odd number of `replicas` is rounded up, because the ring alternates between even and odd.
pub fn run_pimc(
    model: &IsingModel,
    replicas: usize,
    epochs: usize,
    sweeps_per_epoch: usize,
    mut on_epoch: impl FnMut(usize, f64, f64, f64, u64, f64, &[f64], &[i8]),
) -> AnnealOutcome {
    let n = model.num_spins;
    let replicas = replicas.next_multiple_of(2);
    let mut trotter_ring: Vec<Vec<i8>> = (0..replicas)
        .map(|r| {
            let mut rng = WyRand::new(harvest_silicon_seed(r as u64 + 1));
            (0..n)
                .map(|_| if rng.next_u64() & 1 == 0 { 1 } else { -1 })
                .collect()
        })
        .collect();

    let mut best_spins = trotter_ring[0].clone();
    let mut best_energy = model.energy(&best_spins);

    let gamma_max = 2.2_f64;
    let gamma_min = 0.01_f64;
    let temp = 0.08_f64;
    let mut tunnel_events: u64 = 0;
    let mut final_coherence = 0.0;

    for epoch in 0..epochs {
        let progress = epoch as f64 / (epochs.saturating_sub(1).max(1)) as f64;
        let gamma = gamma_max * (gamma_min / gamma_max).powf(progress);
        let arg = (gamma / (replicas as f64 * temp)).tanh().max(1e-12);
        let j_perp = -0.5 * temp * arg.ln();
        // First the even replicas, then the odd ones. Each then sees neighbours that hold still;
        // updating all at once makes every other replica the same.
        let mut epoch_tunnels = 0;
        for parity in 0..2 {
            let prev_ring = trotter_ring.clone();
            epoch_tunnels += thread::scope(|s| {
                let mut handles = Vec::with_capacity(replicas);
                for (r_idx, spins) in trotter_ring.iter_mut().enumerate().skip(parity).step_by(2) {
                    let left = &prev_ring[(r_idx + replicas - 1) % replicas];
                    let right = &prev_ring[(r_idx + 1) % replicas];
                    handles.push(s.spawn(move || {
                        let mut rng =
                            WyRand::new(harvest_silicon_seed((epoch as u64) * 131 + r_idx as u64));
                        let mut local_tunnels = 0u64;
                        for _ in 0..sweeps_per_epoch {
                            for i in 0..n {
                                let de_problem = model.flip_delta(spins, i) / (replicas as f64);
                                let si = spins[i] as f64;
                                let ring_sum = (left[i] + right[i]) as f64;
                                let de_quantum = 2.0 * j_perp * si * ring_sum;
                                let de_total = de_problem + de_quantum;
                                if de_total <= 0.0 || rng.next_f64() < (-de_total / temp).exp() {
                                    if de_problem > 0.0 && de_total <= 0.0 {
                                        local_tunnels += 1;
                                    }
                                    spins[i] = -spins[i];
                                }
                            }
                        }
                        local_tunnels
                    }));
                }
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or(0))
                    .sum::<u64>()
            });
        }
        if epoch + 1 == epochs {
            trotter_ring
                .iter_mut()
                .for_each(|spins| model.settle(spins));
            model.settle(&mut best_spins);
            best_energy = model.energy(&best_spins);
        }

        tunnel_events += epoch_tunnels;

        let mut rep_energies = Vec::with_capacity(replicas);
        for spins in &trotter_ring {
            let e = model.energy(spins);
            rep_energies.push(e);
            if e < best_energy {
                best_energy = e;
                best_spins.clone_from(spins);
            }
        }

        let mut overlap_sum = 0.0;
        for i in 0..n {
            let sum_s: i32 = trotter_ring.iter().map(|r| r[i] as i32).sum();
            overlap_sum += (sum_s.abs() as f64) / (replicas as f64);
        }
        final_coherence = overlap_sum / (n as f64);

        on_epoch(
            epoch,
            gamma,
            temp,
            best_energy,
            tunnel_events,
            final_coherence,
            &rep_energies,
            &best_spins,
        );
    }

    AnnealOutcome {
        best_spins,
        best_energy,
        tunnel_events,
        coherence: final_coherence,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_hud(
    is_tty: bool,
    drawn: &mut usize,
    model: &IsingModel,
    replicas: usize,
    gamma: f64,
    gamma_max: f64,
    temp: f64,
    best_e: f64,
    tunnel_events: u64,
    coherence: f64,
    mflips_per_sec: f64,
    history: &[f64],
    rep_energies: &[f64],
    done: bool,
) {
    let mut out = String::new();
    if is_tty && *drawn > 0 {
        out.push_str(&format!("\x1b[{}F\x1b[J", *drawn));
    }

    out.push_str(&format!(
        "HT-QORACLE :: spins={} :: edges={} :: replicas={} :: {:.1} Mflips/s\n",
        model.num_spins, model.num_edges, replicas, mflips_per_sec
    ));
    out.push_str(
        "--------------------------------------------------------------------------------\n",
    );

    let ratio = (gamma / gamma_max).clamp(0.0, 1.0);
    let filled = (ratio * 20.0).round() as usize;
    let bar: String = (0..20)
        .map(|i| if i < filled { '█' } else { '░' })
        .collect();

    out.push_str(&format!(
        "TRANSVERSE Γ : [{}] {:.3}  |  TEMP T : {:.3}\n",
        bar, gamma, temp
    ));
    out.push_str(&format!(
        "LOWEST FOUND : {:>10.2}  |  TUNNELING EVENTS: {:<10}  |  COHERENCE: {:>5.1}%\n",
        best_e,
        tunnel_events,
        coherence * 100.0
    ));

    let sparkline = build_sparkline(history, 44);
    out.push_str(&format!("ENERGY CURVE : {}\n", sparkline));
    out.push_str(
        "--------------------------------------------------------------------------------\n",
    );

    out.push_str("REPLICA ENERGIES: ");
    for (idx, e) in rep_energies.iter().take(8).enumerate() {
        out.push_str(&format!("R{:02}:{:.0}  ", idx, e));
    }
    out.push('\n');

    if done {
        out.push_str("LOWEST STATE    : written -> .qoracle.ground\n");
    } else {
        out.push_str("LOWEST STATE    : collapsing transverse field...\n");
    }

    if is_tty {
        *drawn = out.matches('\n').count();
        print!("{}", out);
        let _ = io::stdout().flush();
    } else if done {
        print!("{}", out);
    }
}

fn build_sparkline(history: &[f64], width: usize) -> String {
    if history.is_empty() {
        return String::new();
    }
    let min_v = history.iter().copied().fold(f64::INFINITY, f64::min);
    let max_v = history.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = (max_v - min_v).max(1e-9);

    let step = (history.len() as f64 / width as f64).max(1.0);
    let mut s = String::new();
    let mut pos = 0.0;
    while (pos as usize) < history.len() && s.chars().count() < width {
        let v = history[pos as usize];
        let norm = 1.0 - ((v - min_v) / span).clamp(0.0, 1.0);
        let idx = (norm * 7.0).round() as usize;
        s.push(SPARKS[idx.min(7)]);
        pos += step;
    }
    s
}

fn main() -> ExitCode {
    let _scratch = PrivateShmScratch::new();
    let args: Vec<String> = env::args().collect();
    let mut problem = String::new();
    let mut random_problem = |spins: usize, seed: u64| {
        problem = format!("{spins} {seed}");
        IsingModel::frustrated_glass(spins, 6, seed)
    };
    let model = if let Some(path_arg) = args.get(1) {
        if path_arg == "--help" || path_arg == "-h" {
            println!("usage: ht-qoracle [path/to/problem.ising | spin_count [problem_seed]]");
            return ExitCode::SUCCESS;
        }
        if let Ok(n) = path_arg.parse::<usize>() {
            let seed = match args.get(2).map(|s| s.parse()) {
                None => harvest_silicon_seed(0x51A),
                Some(Ok(seed)) => seed,
                Some(Err(_)) => {
                    eprintln!("ht-qoracle: the problem seed must be a whole number");
                    return ExitCode::FAILURE;
                }
            };
            random_problem(n.max(16), seed)
        } else {
            match IsingModel::from_file(Path::new(path_arg)) {
                Ok(m) => {
                    problem = path_arg.clone();
                    m
                }
                Err(e) => {
                    eprintln!("ht-qoracle: {}", e);
                    return ExitCode::FAILURE;
                }
            }
        }
    } else {
        random_problem(1024, harvest_silicon_seed(0x51A))
    };

    let replicas = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(8)
        .max(4)
        .next_multiple_of(2);
    let epochs = 120usize;
    let sweeps_per_epoch = 64usize;
    let gamma_max = 2.2_f64;
    let is_tty = io::stdout().is_terminal();
    let mut drawn = 0;
    let t_start = Instant::now();
    let mut history = Vec::with_capacity(epochs);

    let outcome = run_pimc(
        &model,
        replicas,
        epochs,
        sweeps_per_epoch,
        |epoch, gamma, temp, best_e, tunnels, coherence, rep_energies, _| {
            history.push(best_e);
            let total_flips = ((epoch + 1) * replicas * sweeps_per_epoch * model.num_spins) as f64;
            let elapsed_s = t_start.elapsed().as_secs_f64().max(1e-6);
            let mflips = (total_flips / 1e6) / elapsed_s;
            if epoch % 3 == 0 || epoch + 1 == epochs {
                render_hud(
                    is_tty,
                    &mut drawn,
                    &model,
                    replicas,
                    gamma,
                    gamma_max,
                    temp,
                    best_e,
                    tunnels,
                    coherence,
                    mflips,
                    &history,
                    rep_energies,
                    epoch + 1 == epochs,
                );
            }
        },
    );

    let mut ground_out = format!(
        "# HT-QORACLE LOWEST STATE FOUND | problem={} | energy={:.6} | coherence={:.4}\n",
        problem, outcome.best_energy, outcome.coherence
    );
    for (i, s) in outcome.best_spins.iter().enumerate() {
        ground_out.push_str(&format!("{}\t{}\n", i, s));
    }
    if let Err(e) = fs::write(".qoracle.ground", ground_out) {
        eprintln!("ht-qoracle: failed writing .qoracle.ground: {}", e);
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_flip_delta_matches_full_hamiltonian() {
        let model = IsingModel::frustrated_glass(64, 5, 0xCAFEBABE);
        let mut spins: Vec<i8> = (0..64).map(|i| if i % 3 == 0 { 1 } else { -1 }).collect();
        for i in 0..64 {
            let e_before = model.energy(&spins);
            let delta = model.flip_delta(&spins, i);
            spins[i] = -spins[i];
            let e_after = model.energy(&spins);
            assert!(
                ((e_after - e_before) - delta).abs() < 1e-9,
                "energy mismatch at spin {}: exact={}, delta={}",
                i,
                e_after - e_before,
                delta
            );
        }
    }

    #[test]
    fn parses_ising_manifest_and_finds_exact_ferromagnetic_ground_state() {
        let spec = "
# 4-spin ferromagnetic ring (ground state: all +1 or all -1 -> E = -4.0)
e 0 1 1.0
e 1 2 1.0
e 2 3 1.0
e 3 0 1.0
";
        let model = IsingModel::parse(spec).expect("valid .ising input");
        assert_eq!(model.num_spins, 4);
        assert_eq!(model.num_edges, 4);
        let outcome = run_pimc(&model, 4, 40, 32, |_, _, _, _, _, _, _, _| {});
        assert!(
            (outcome.best_energy - (-4.0)).abs() < 1e-9,
            "expected ground energy -4.0, got {}",
            outcome.best_energy
        );
    }

    #[test]
    fn solves_antiferromagnetic_max_cut_ring() {
        let spec = "
e 0 1 -1.0
e 1 2 -1.0
e 2 3 -1.0
e 3 0 -1.0
";
        let model = IsingModel::parse(spec).expect("valid .ising input");
        let outcome = run_pimc(&model, 4, 40, 32, |_, _, _, _, _, _, _, _| {});
        assert!((outcome.best_energy - (-4.0)).abs() < 1e-9);
    }

    #[test]
    fn private_shm_scratch_cleans_up_on_drop() {
        let path_copy = {
            let scratch = PrivateShmScratch::new();
            scratch.0.clone()
        };
        if let Some(p) = path_copy {
            assert!(!p.exists(), "scratch dir {} leaked after Drop", p.display());
        }
    }
}
