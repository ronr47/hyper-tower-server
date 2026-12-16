#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecoderPath {
    FastPrimary,
    BpOsdFallback,
    GraphMatchingFallback,
}

#[derive(Clone, Copy, Debug)]
pub struct RoutingPolicy {
    pub cycle_budget_ns: u64,
    pub min_confidence: f64,
    pub max_escalation_rate: f64,
    pub max_bp_iters: u32,
    pub osd_order: u8,
}

#[derive(Default, Clone, Debug)]
pub struct RoutingStats {
    pub total_rounds: u64,
    pub escalations: u64,
    pub backlog_breaches: u64,
    pub latencies_ns: Vec<u64>,
}

impl RoutingPolicy {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.cycle_budget_ns == 0 {
            return Err("cycle_budget_ns must be > 0");
        }
        if !self.min_confidence.is_finite() || !(0.0..=1.0).contains(&self.min_confidence) {
            return Err("min_confidence must be finite in [0.0, 1.0]");
        }
        if !self.max_escalation_rate.is_finite()
            || !(0.0..=1.0).contains(&self.max_escalation_rate)
        {
            return Err("max_escalation_rate must be finite in [0.0, 1.0]");
        }
        if self.max_bp_iters == 0 {
            return Err("max_bp_iters must be > 0");
        }
        Ok(())
    }
}

pub fn decide_decoder_path(
    policy: &RoutingPolicy,
    stats: &RoutingStats,
    confidence: f64,
    syndrome_weight: usize,
    use_bp_osd: bool,
) -> Result<DecoderPath, &'static str> {
    policy.validate()?;
    if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
        return Err("confidence must be finite in [0.0, 1.0]");
    }

    let current_esc_rate = if stats.total_rounds == 0 {
        0.0
    } else {
        stats.escalations as f64 / stats.total_rounds as f64
    };

    let low_confidence = confidence < policy.min_confidence;
    let high_syndrome = syndrome_weight > 0 && !confidence.is_finite();
    let budget_allows_escalation = current_esc_rate < policy.max_escalation_rate;

    if (low_confidence || high_syndrome) && budget_allows_escalation {
        if use_bp_osd {
            Ok(DecoderPath::BpOsdFallback)
        } else {
            Ok(DecoderPath::GraphMatchingFallback)
        }
    } else {
        Ok(DecoderPath::FastPrimary)
    }
}

pub fn record_round(
    stats: &mut RoutingStats,
    policy: &RoutingPolicy,
    path: DecoderPath,
    latency_ns: u64,
) {
    stats.total_rounds += 1;
    if path != DecoderPath::FastPrimary {
        stats.escalations += 1;
    }
    if latency_ns > policy.cycle_budget_ns {
        stats.backlog_breaches += 1;
    }
    stats.latencies_ns.push(latency_ns);
}

pub fn percentile_ns(latencies_ns: &[u64], pct: f64) -> Option<u64> {
    if latencies_ns.is_empty() || !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
        return None;
    }
    let mut sorted = latencies_ns.to_vec();
    sorted.sort_unstable();
    let idx = (((pct / 100.0) * (sorted.len() as f64 - 1.0)).round() as usize)
        .min(sorted.len() - 1);
    Some(sorted[idx])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_policy_bounds_and_escalation_cap() {
        let policy = RoutingPolicy {
            cycle_budget_ns: 1_000,
            min_confidence: 0.85,
            max_escalation_rate: 0.20,
            max_bp_iters: 20,
            osd_order: 2,
        };
        assert!(policy.validate().is_ok());

        let mut stats = RoutingStats::default();
        let path = decide_decoder_path(&policy, &stats, 0.50, 4, true).unwrap();
        assert_eq!(path, DecoderPath::BpOsdFallback);
        record_round(&mut stats, &policy, path, 1_500);
        assert_eq!(stats.backlog_breaches, 1);

        for _ in 0..4 {
            let p = decide_decoder_path(&policy, &stats, 0.95, 0, true).unwrap();
            record_round(&mut stats, &policy, p, 400);
        }
        let capped = decide_decoder_path(&policy, &stats, 0.10, 8, true).unwrap();
        assert_eq!(capped, DecoderPath::FastPrimary);
        assert_eq!(percentile_ns(&stats.latencies_ns, 50.0), Some(400));
    }
}
