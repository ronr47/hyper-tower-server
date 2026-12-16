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
        "{:<16} {:<8} {:>9}   {:>9}   {}",
        "SUBSYSTEM", "STATE", "LATENCY", "QUEUE", "INVARIANT"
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
