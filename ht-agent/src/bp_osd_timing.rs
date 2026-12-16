#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QecTimingBudget {
    pub cycle_us: f64,
    pub bp_latency_us: f64,
    pub osd_cap_us: f64,
    pub confidence_threshold: f64,
    pub workers: usize,
    pub max_queue_depth: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacklogSummary {
    pub rounds_simulated: usize,
    pub osd_escalations: usize,
    pub osd_escalation_rate: f64,
    pub mean_decode_us: f64,
    pub arrival_rate_mhz: f64,
    pub service_rate_mhz: f64,
    pub utilization: f64,
    pub max_queue_depth_observed: usize,
    pub deadline_misses: usize,
    pub backlog_unstable: bool,
}

fn lcg_next_unit(state: &mut u64) -> f64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let top_bits = (*state >> 11) as f64;
    top_bits / ((1_u64 << 53) as f64)
}

/// Simulates syndrome rounds with confidence-gated OSD escalation and per-cycle worker capacity.
pub fn simulate_bp_osd_timing(
    budget: QecTimingBudget,
    rounds: usize,
    physical_error_rate: f64,
    seed: u64,
) -> BacklogSummary {
    let cycle_us = budget.cycle_us.max(1e-6);
    let workers = budget.workers.max(1);
    let p_err = physical_error_rate.clamp(0.0, 0.5);
    let conf_thresh = budget.confidence_threshold.clamp(0.0, 1.0);

    let mut rng_state = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut queue: usize = 0;
    let mut max_queue_depth_observed: usize = 0;
    let mut deadline_misses: usize = 0;
    let mut osd_escalations: usize = 0;
    let mut total_decode_us: f64 = 0.0;

    let worker_capacity_per_cycle_us = (workers as f64) * cycle_us;

    for _ in 0..rounds {
        let noise_draw = lcg_next_unit(&mut rng_state);
        let confidence = (1.0 - (p_err * 6.0 * (0.5 + noise_draw))).clamp(0.0, 1.0);

        let decode_us = if confidence < conf_thresh {
            osd_escalations += 1;
            let raw_osd = budget.bp_latency_us
                + (budget.osd_cap_us - budget.bp_latency_us) * (0.4 + 0.6 * noise_draw);
            raw_osd.min(budget.osd_cap_us).max(budget.bp_latency_us)
        } else {
            budget.bp_latency_us
        };

        total_decode_us += decode_us;

        let extra_rounds_added = if decode_us > worker_capacity_per_cycle_us {
            ((decode_us - worker_capacity_per_cycle_us) / cycle_us).ceil() as usize
        } else {
            0
        };

        queue = queue.saturating_add(1 + extra_rounds_added);

        if decode_us <= worker_capacity_per_cycle_us && queue > 0 {
            queue -= 1;
        }

        if queue > max_queue_depth_observed {
            max_queue_depth_observed = queue;
        }
        if queue > budget.max_queue_depth {
            deadline_misses += 1;
        }
    }

    let simulated = rounds.max(1);
    let mean_decode_us = total_decode_us / (simulated as f64);
    let arrival_rate_mhz = 1.0 / cycle_us;
    let service_rate_mhz = (workers as f64) / mean_decode_us.max(1e-6);
    let utilization = arrival_rate_mhz / service_rate_mhz.max(1e-9);
    let osd_escalation_rate = (osd_escalations as f64) / (simulated as f64);

    BacklogSummary {
        rounds_simulated: rounds,
        osd_escalations,
        osd_escalation_rate,
        mean_decode_us,
        arrival_rate_mhz,
        service_rate_mhz,
        utilization,
        max_queue_depth_observed,
        deadline_misses,
        backlog_unstable: utilization >= 1.0 || deadline_misses > 0,
    }
}

/// Runs a deterministic sweep over physical error rates and prints a scannable telemetry table.
pub fn run_sweep_table(base_budget: QecTimingBudget, rounds: usize, seed: u64) {
    let error_rates = [0.002_f64, 0.005, 0.012, 0.025, 0.040];
    println!(
        "{:<8} {:<8} {:<8} {:<8} {:<8} {:<8} {:<8}",
        "P_ERR", "UTIL", "OSD_RATE", "MEAN_US", "MAX_Q", "MISSES", "STATE"
    );
    for (idx, &p_err) in error_rates.iter().enumerate() {
        let s = simulate_bp_osd_timing(base_budget, rounds, p_err, seed ^ (idx as u64));
        let state = if s.backlog_unstable { "UNSTABLE" } else { "STABLE" };
        println!(
            "{:<8.4} {:<8.3} {:<8.3} {:<8.3} {:<8} {:<8} {:<8}",
            p_err,
            s.utilization,
            s.osd_escalation_rate,
            s.mean_decode_us,
            s.max_queue_depth_observed,
            s.deadline_misses,
            state
        );
    }
}



fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Appends a deterministic, CRC32-tagged QEC backlog record to `out_path`.
pub fn emit_flight_jsonl(
    out_path: &std::path::Path,
    budget: QecTimingBudget,
    rounds: usize,
    physical_error_rate: f64,
    seed: u64,
) -> std::io::Result<u32> {
    use std::fs::OpenOptions;
    use std::io::Write;

    let s = simulate_bp_osd_timing(budget, rounds, physical_error_rate, seed);
    let body = format!(
        "{{\"subsystem\":\"ht-agent\",\"kind\":\"qec_backlog\",\"rounds\":{},\"workers\":{},\"p_err\":{:.4},\"arrival_mhz\":{:.3},\"service_mhz\":{:.3},\"util\":{:.3},\"osd_rate\":{:.3},\"max_q\":{},\"misses\":{},\"unstable\":{}}}",
        s.rounds_simulated,
        budget.workers,
        physical_error_rate,
        s.arrival_rate_mhz,
        s.service_rate_mhz,
        s.utilization,
        s.osd_escalation_rate,
        s.max_queue_depth_observed,
        s.deadline_misses,
        s.backlog_unstable
    );
    let crc = crc32_ieee(body.as_bytes());
    let line = format!("{{\"crc32\":\"0x{crc:08x}\",\"payload\":{body}}}\n");

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut f = OpenOptions::new().create(true).append(true).open(out_path)?;
    f.write_all(line.as_bytes())?;
    f.sync_all()?;
    Ok(crc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_error_rate_stays_within_budget() {
        let budget = QecTimingBudget {
            cycle_us: 1.0,
            bp_latency_us: 0.35,
            osd_cap_us: 1.35,
            confidence_threshold: 0.85,
            workers: 2,
            max_queue_depth: 16,
        };
        let out = simulate_bp_osd_timing(budget, 1_000, 0.002, 0x42);
        assert!(out.utilization < 1.0);
        assert_eq!(out.deadline_misses, 0);
        assert!(!out.backlog_unstable);
    }

    #[test]
    fn single_slow_worker_triggers_backlog_instability() {
        let budget = QecTimingBudget {
            cycle_us: 1.0,
            bp_latency_us: 0.8,
            osd_cap_us: 2.5,
            confidence_threshold: 0.90,
            workers: 1,
            max_queue_depth: 8,
        };
        let out = simulate_bp_osd_timing(budget, 500, 0.04, 0x42);
        assert!(out.utilization > 1.0);
        assert!(out.backlog_unstable);
    }

    #[test]
    fn worker_scaling_resolves_high_error_backlog() {
        let base = QecTimingBudget {
            cycle_us: 1.0,
            bp_latency_us: 0.35,
            osd_cap_us: 1.40,
            confidence_threshold: 0.85,
            workers: 1,
            max_queue_depth: 16,
        };
        let w1 = simulate_bp_osd_timing(base, 1_000, 0.040, 0x42);
        let mut two_workers = base;
        two_workers.workers = 2;
        let w2 = simulate_bp_osd_timing(two_workers, 1_000, 0.040, 0x42);

        assert!(w1.backlog_unstable);
        assert!(w1.deadline_misses > 0);
        assert!(!w2.backlog_unstable);
        assert_eq!(w2.deadline_misses, 0);
        assert_eq!(w2.max_queue_depth_observed, 0);
        assert!(w2.utilization < w1.utilization);
    }

    #[test]
    fn sweep_table_runs_without_panic() {
        let budget = QecTimingBudget {
            cycle_us: 1.0,
            bp_latency_us: 0.35,
            osd_cap_us: 1.40,
            confidence_threshold: 0.85,
            workers: 2,
            max_queue_depth: 16,
        };
        run_sweep_table(budget, 200, 0x42);
    }
}
