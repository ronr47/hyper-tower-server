//! The live numbers at the top of the screen, read from the kernel once a second.

use std::collections::VecDeque;
use std::fs;
use std::time::Instant;

const HISTORY: usize = 24;

#[derive(Default)]
pub struct Meters {
    /// Share of the last second that each CPU was busy, from 0 to 1.
    pub cores: Vec<f64>,
    pub history: VecDeque<f64>,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    /// Bytes per second on the interface that leads to the internet.
    pub net: Option<(f64, f64)>,
    pub battery: Option<u8>,
    last_cpu: Vec<(u64, u64)>,
    last_net: Option<(Instant, u64, u64)>,
}

impl Meters {
    pub fn sample(&mut self) {
        let cpu = cpu_times(&fs::read_to_string("/proc/stat").unwrap_or_default());
        if cpu.len() == self.last_cpu.len() && !cpu.is_empty() {
            self.cores = cpu.iter().zip(&self.last_cpu).map(|(now, then)| busy(*now, *then)).collect();
            self.history.push_back(self.average());
            if self.history.len() > HISTORY {
                self.history.pop_front();
            }
        }
        self.last_cpu = cpu;

        let memory = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let gb = |key: &str| {
            let line = memory.lines().find(|l| l.starts_with(key));
            let kb = line.and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<f64>().ok());
            kb.unwrap_or(0.0) / (1024.0 * 1024.0)
        };
        self.ram_total_gb = gb("MemTotal:");
        self.ram_used_gb = (self.ram_total_gb - gb("MemAvailable:")).max(0.0);

        let route = fs::read_to_string("/proc/net/route").unwrap_or_default();
        let now = default_interface(&route).and_then(|name| {
            let read = |what: &str| {
                let path = format!("/sys/class/net/{name}/statistics/{what}_bytes");
                fs::read_to_string(path).ok()?.trim().parse::<u64>().ok()
            };
            Some((Instant::now(), read("rx")?, read("tx")?))
        });
        self.net = now.zip(self.last_net).map(|((t, rx, tx), (t0, rx0, tx0))| {
            let seconds = (t - t0).as_secs_f64().max(0.001);
            (rx.saturating_sub(rx0) as f64 / seconds, tx.saturating_sub(tx0) as f64 / seconds)
        });
        self.last_net = now;

        self.battery = fs::read_dir("/sys/class/power_supply").ok().and_then(|dir| {
            dir.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("BAT"))
                .find_map(|e| fs::read_to_string(e.path().join("capacity")).ok()?.trim().parse().ok())
        });
    }

    pub fn average(&self) -> f64 {
        self.cores.iter().sum::<f64>() / self.cores.len().max(1) as f64
    }
}

/// Busy and total time of each CPU, in clock ticks.
fn cpu_times(stat: &str) -> Vec<(u64, u64)> {
    stat.lines()
        .filter(|l| l.starts_with("cpu") && !l.starts_with("cpu "))
        .map(|l| {
            let t: Vec<u64> = l.split_whitespace().skip(1).take(8).filter_map(|v| v.parse().ok()).collect();
            let total: u64 = t.iter().sum();
            // Idle, and waiting for a disk.
            let idle = t.get(3).unwrap_or(&0) + t.get(4).unwrap_or(&0);
            (total - idle, total)
        })
        .collect()
}

fn busy(now: (u64, u64), then: (u64, u64)) -> f64 {
    match now.1.saturating_sub(then.1) {
        0 => 0.0,
        total => (now.0.saturating_sub(then.0) as f64 / total as f64).min(1.0),
    }
}

fn default_interface(route: &str) -> Option<&str> {
    route.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        let name = fields.next()?;
        (fields.next()? == "00000000").then_some(name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_kernel_numbers() {
        let stat = "cpu  9 9 9 9\ncpu0 10 0 10 70 10 0 0 0 5 0\ncpu1 0 0 0 0 0 0 0 0\nintr 5\n";
        assert_eq!(cpu_times(stat), [(20, 100), (0, 0)]);
        assert_eq!(busy((70, 200), (20, 100)), 0.5);
        assert_eq!(busy((20, 100), (20, 100)), 0.0);
        let route = "Iface Destination Gateway\ndocker0 000011AC 0\nwlan0 00000000 0102\n";
        assert_eq!(default_interface(route), Some("wlan0"));
    }
}
