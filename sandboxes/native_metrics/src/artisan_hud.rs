//! Artisan HUD — High-Data-Ink Telemetry Renderer for Hyper-Tower-Server.

use std::fmt::Write as FmtWrite;
use std::io::{self, IsTerminal, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubsystemState {
    Online,
    Armed,
    Degraded,
    Fault,
}

impl SubsystemState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Online => "ONLINE  ",
            Self::Armed => "ARMED   ",
            Self::Degraded => "DEGRADED",
            Self::Fault => "FAULT   ",
        }
    }

    pub const fn ansi_prefix(self) -> &'static str {
        match self {
            Self::Online | Self::Armed => "\x1b[1;32m",
            Self::Degraded => "\x1b[1;33m",
            Self::Fault => "\x1b[1;31m",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SubsystemRow {
    pub name: &'static str,
    pub state: SubsystemState,
    pub latency_us: u32,
    pub queue_depth: u16,
    pub queue_cap: u16,
    pub invariant_note: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct SystemSnapshot {
    pub host: &'static str,
    pub arch: &'static str,
    pub uptime_secs: u64,
    pub rows: [SubsystemRow; 4],
    pub ring_seq: u64,
    pub ring_drops: u64,
    pub rss_kib: u64,
    pub tick_ms: u64,
}

pub struct RenderSurface {
    is_tty: bool,
    frame_buf: String,
    initialized: bool,
}

impl Default for RenderSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderSurface {
    pub fn new() -> Self {
        Self {
            is_tty: io::stdout().is_terminal(),
            frame_buf: String::with_capacity(4096),
            initialized: false,
        }
    }

    pub fn render(&mut self, snap: &SystemSnapshot) -> io::Result<()> {
        self.frame_buf.clear();

        if self.is_tty {
            if !self.initialized {
                self.frame_buf.push_str("\x1b[?25l\x1b[2J");
                self.initialized = true;
            }
            self.frame_buf.push_str("\x1b[H");
            format_tty_grid(&mut self.frame_buf, snap);
        } else {
            format_plain_log(&mut self.frame_buf, snap);
        }

        let mut out = io::stdout().lock();
        out.write_all(self.frame_buf.as_bytes())?;
        out.flush()
    }
}

impl Drop for RenderSurface {
    fn drop(&mut self) {
        if self.is_tty && self.initialized {
            let _ = io::stdout().write_all(b"\x1b[?25h\n");
            let _ = io::stdout().flush();
        }
    }
}

fn format_tty_grid(buf: &mut String, s: &SystemSnapshot) {
    let days = s.uptime_secs / 86_400;
    let hours = (s.uptime_secs % 86_400) / 3_600;
    let mins = (s.uptime_secs % 3_600) / 60;

    let _ = writeln!(
        buf,
        "\x1b[1m{:<36}\x1b[0m {:>18}  UP {:02}d {:02}h {:02}m  [TTY]",
        format!("HYPER-TOWER-SERVER // {}", s.host),
        s.arch,
        days,
        hours,
        mins,
    );
    let _ = writeln!(buf, "{}", "─".repeat(80));
    let _ = writeln!(
        buf,
        "{:<16} {:<8} {:>9}   {:>9}   INVARIANT",
        "SUBSYSTEM", "STATE", "LATENCY", "QUEUE"
    );
    for row in &s.rows {
        let lat_ms = f64::from(row.latency_us) / 1000.0;
        let _ = writeln!(
            buf,
            "{:<16} {}{}\x1b[0m {:>6.2} ms   {:>3} / {:<3}   {}",
            row.name,
            row.state.ansi_prefix(),
            row.state.label(),
            lat_ms,
            row.queue_depth,
            row.queue_cap,
            row.invariant_note,
        );
    }
    let rss_mib = s.rss_kib as f64 / 1024.0;
    let _ = writeln!(buf, "{}", "─".repeat(80));
    let _ = writeln!(
        buf,
        "RING SEQ {:08}   DROP {}   RSS {:.1} MiB   TICK {} ms   [CTRL-C] exit",
        s.ring_seq, s.ring_drops, rss_mib, s.tick_ms
    );
}

fn format_plain_log(buf: &mut String, s: &SystemSnapshot) {
    let _ = writeln!(
        buf,
        "host={} arch={} uptime_s={} ring_seq={} ring_drops={} rss_kib={}",
        s.host, s.arch, s.uptime_secs, s.ring_seq, s.ring_drops, s.rss_kib
    );
    for row in &s.rows {
        let _ = writeln!(
            buf,
            "  subsys={} state={} latency_us={} queue={}/{} invariant=\"{}\"",
            row.name,
            row.state.label().trim(),
            row.latency_us,
            row.queue_depth,
            row.queue_cap,
            row.invariant_note
        );
    }
}

/// Builds a `SystemSnapshot` from a pre-loaded `FlightSummary` and slice of `FlightRecord`s.
/// Keep `records` ordered by `seq` ascending so the newest event per subsystem wins.
#[allow(clippy::too_many_arguments)]
pub fn snapshot_from_flight_records(
    host: &'static str,
    arch: &'static str,
    uptime_secs: u64,
    rss_kib: u64,
    tick_ms: u64,
    summary_published: u64,
    summary_drops: u64,
    events: &[(u8, u32, bool, &'static str)], // (subsys_code, latency_us, ok, note)
) -> SystemSnapshot {
    let mut rows = [
        SubsystemRow {
            name: "ht-veil",
            state: SubsystemState::Online,
            latency_us: 0,
            queue_depth: 0,
            queue_cap: 128,
            invariant_note: "v2 ip-bound knocks",
        },
        SubsystemRow {
            name: "native_metrics",
            state: SubsystemState::Online,
            latency_us: 0,
            queue_depth: 0,
            queue_cap: 128,
            invariant_note: "bounded accept loop",
        },
        SubsystemRow {
            name: "ht-agent",
            state: SubsystemState::Online,
            latency_us: 0,
            queue_depth: 0,
            queue_cap: 64,
            invariant_note: "wal + shadow snap",
        },
        SubsystemRow {
            name: "ht-ops",
            state: SubsystemState::Online,
            latency_us: 0,
            queue_depth: 0,
            queue_cap: 64,
            invariant_note: "execstoppost uncloak",
        },
    ];

    for &(code, latency_us, ok, note) in events {
        let idx = match code {
            1 => 0, // SubsystemId::Veil
            2 => 1, // SubsystemId::Metrics
            3 => 2, // SubsystemId::Agent
            4 => 3, // SubsystemId::Ops
            _ => continue,
        };
        rows[idx].latency_us = latency_us;
        rows[idx].state = if ok {
            SubsystemState::Online
        } else {
            SubsystemState::Fault
        };
        rows[idx].invariant_note = note;
    }

    SystemSnapshot {
        host,
        arch,
        uptime_secs,
        rows,
        ring_seq: summary_published,
        ring_drops: summary_drops,
        rss_kib,
        tick_ms,
    }
}

#[allow(unexpected_cfgs)]
#[cfg(feature = "ht-flight")]
pub fn load_hud_snapshot_from_flight<P: AsRef<std::path::Path>>(
    path: P,
    host: &'static str,
    arch: &'static str,
    uptime_secs: u64,
    rss_kib: u64,
    tick_ms: u64,
) -> std::io::Result<SystemSnapshot> {
    let (summary, records): (ht_flight::FlightSummary, Vec<ht_flight::FlightRecord>) =
        ht_flight::read_flight_log(path)?;
    let mapped: Vec<(u8, u32, bool, &'static str)> = records
        .iter()
        .map(|r| {
            let ok = r.crc_valid && r.kind != ht_flight::EventKind::Fault;
            let note = match r.kind {
                ht_flight::EventKind::KnockEvent => "v2 knock event",
                ht_flight::EventKind::MetricSample => "metric sample",
                ht_flight::EventKind::WalEvent => "wal fsync event",
                ht_flight::EventKind::ShadowSnapshot => "git shadow snap",
                ht_flight::EventKind::Fault => "fault event",
                ht_flight::EventKind::StateTransition => "state transition",
            };
            (r.subsystem as u8, r.latency_us, ok, note)
        })
        .collect();

    Ok(snapshot_from_flight_records(
        host,
        arch,
        uptime_secs,
        rss_kib,
        tick_ms,
        summary.total_published,
        summary.total_drops,
        &mapped,
    ))
}

#[cfg(test)]
mod flight_hud_tests {
    use super::*;

    #[test]
    fn maps_recent_events_and_ring_counters_into_snapshot() {
        let events = [
            (1u8, 140u32, true, "knock ok"),
            (3u8, 420u32, false, "wal retry"),
        ];
        let snap = snapshot_from_flight_records(
            "tower-01",
            "x86_64-linux",
            3600,
            65536,
            250,
            1024,
            7,
            &events,
        );
        assert_eq!(snap.ring_seq, 1024);
        assert_eq!(snap.ring_drops, 7);
        assert_eq!(snap.rows[0].latency_us, 140);
        assert_eq!(snap.rows[0].state, SubsystemState::Online);
        assert_eq!(snap.rows[2].latency_us, 420);
        assert_eq!(snap.rows[2].state, SubsystemState::Fault);
    }
}
