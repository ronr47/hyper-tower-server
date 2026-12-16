#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QecTimingBudget {
    /// Syndrome cycle duration in microseconds.
    pub cycle_us: f64,
    /// Mean belief-propagation (BP) decode latency in microseconds.
    pub bp_latency_us: f64,
    /// Hard latency cap for bounded OSD post-processing in microseconds.
    pub osd_cap_us: f64,
    /// Minimum confidence required to accept BP without OSD escalation (0.0..=1.0).
    pub confidence_threshold: f64,
    /// Number of parallel decoder workers.
    pub workers: usize,
    /// Maximum tolerated syndrome queue depth (in rounds) before a deadline miss is counted.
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

/// Deterministic LCG (0..1) so simulations are reproducible with zero external dependencies.
fn lcg_next_unit(state: &mut u64) -> f64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let top_bits = (*state >> 11) as f64;
    top_bits / ((1_u64 << 53) as f64)
}

/// Simulates syndrome extraction rounds with confidence-gated BP-OSD routing and hard OSD caps.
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

    // Total decode capacity across all workers per syndrome cycle (in us of work).
    let worker_capacity_per_cycle_us = (workers as f64) * cycle_us;

    for _ in 0..rounds {
        // Synthetic confidence proxy: higher physical error rate lowers expected BP confidence.
        let noise_draw = lcg_next_unit(&mut rng_state);
        let confidence = (1.0 - (p_err * 6.0 * (0.5 + noise_draw))).clamp(0.0, 1.0);

        let decode_us = if confidence < conf_thresh {
            osd_escalations += 1;
            // OSD work scales with noise draw but is strictly capped at `osd_cap_us`.
            let raw_osd = budget.bp_latency_us + (budget.osd_cap_us - budget.bp_latency_us) * (0.4 + 0.6 * noise_draw);
            raw_osd.min(budget.osd_cap_us).max(budget.bp_latency_us)
        } else {
            budget.bp_latency_us
        };

        total_decode_us += decode_us;

        // 1 new syndrome arrives this cycle; compute additional backlog if decode work exceeds per-cycle capacity.
        let extra_rounds_added = if decode_us > worker_capacity_per_cycle_us {
            ((decode_us - worker_capacity_per_cycle_us) / cycle_us).ceil() as usize
        } else {
            0
        };

        queue = queue.saturating_add(1 + extra_rounds_added);

        // Drain 1 completed syndrome round per cycle when decode fits inside per-cycle capacity.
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
}
