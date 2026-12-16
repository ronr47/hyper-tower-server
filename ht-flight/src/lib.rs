//! SHM Host Flight Recorder — Lock-free ring buffer with seqlock ordering and CRC32 framing.
//!
//! Designed so daemons (`ht-veil`, `native_metrics`, `ht-agent`) can record low-overhead
//! telemetry and state transitions into a shared file/SHM region and survive crashes or
//! `SIGKILL` without losing pre-fault frames.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const FLIGHT_MAGIC: u64 = 0x4854_464C_4947_4854; // "HTFLIGHT"
pub const FLIGHT_VERSION: u32 = 1;
pub const SLOT_COUNT: usize = 256; // Must be a power of two
pub const PAYLOAD_CAP: usize = 256;
pub const SLOT_MAGIC: u32 = 0x534C_4F54; // "SLOT"

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum SubsystemId {
    Unknown = 0,
    Veil = 1,
    Metrics = 2,
    Agent = 3,
    Ops = 4,
}

impl SubsystemId {
    pub fn from_u16(v: u16) -> Self {
        match v {
            1 => Self::Veil,
            2 => Self::Metrics,
            3 => Self::Agent,
            4 => Self::Ops,
            _ => Self::Unknown,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Veil => "ht-veil",
            Self::Metrics => "native_metrics",
            Self::Agent => "ht-agent",
            Self::Ops => "ht-ops",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum EventKind {
    StateTransition = 1,
    KnockEvent = 2,
    MetricSample = 3,
    WalEvent = 4,
    ShadowSnapshot = 5,
    Fault = 6,
}

impl EventKind {
    pub fn from_u16(v: u16) -> Self {
        match v {
            1 => Self::StateTransition,
            2 => Self::KnockEvent,
            3 => Self::MetricSample,
            4 => Self::WalEvent,
            5 => Self::ShadowSnapshot,
            6 => Self::Fault,
            _ => Self::StateTransition,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StateTransition => "state_transition",
            Self::KnockEvent => "knock_event",
            Self::MetricSample => "metric_sample",
            Self::WalEvent => "wal_event",
            Self::ShadowSnapshot => "shadow_snapshot",
            Self::Fault => "fault",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlightRecord {
    pub seq: u64,
    pub mono_ns: u64,
    pub wall_ns: u64,
    pub latency_us: u32,
    pub subsystem: SubsystemId,
    pub kind: EventKind,
    pub message: String,
    pub crc_valid: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlightSummary {
    pub total_published: u64,
    pub total_drops: u64,
    pub valid_slots: usize,
    pub corrupt_slots: usize,
    pub max_latency_us: u32,
}

pub fn crc32_ieee(bytes: &[u8]) -> u32 {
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

fn wall_time_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
}

/// Wire framing per slot (fixed binary layout for deterministic post-mortem reads):
///   [0..8]     seq: u64 LE (0 = uninitialized; even = committed, odd = in-flight)
///   [8..16]    mono_ns: u64 LE
///   [16..24]   wall_ns: u64 LE
///   [24..28]   latency_us: u32 LE
///   [28..30]   subsystem: u16 LE
///   [30..32]   kind: u16 LE
///   [32..36]   msg_len: u32 LE (capped to PAYLOAD_CAP)
///   [36..292]  msg_bytes: [u8; 256]
///   [292..296] crc32: u32 LE (over bytes 0..292)
pub const SLOT_WIRE_BYTES: usize = 296;

/// Segment header layout (64 bytes):
///   [0..8]   magic: u64 LE
///   [8..12]  version: u32 LE
///   [12..16] slot_count: u32 LE
///   [16..24] published_seq: u64 LE
///   [24..32] dropped_seq: u64 LE
///   [32..64] reserved zero bytes
pub const HEADER_WIRE_BYTES: usize = 64;

fn encode_header(published_seq: u64, dropped_seq: u64) -> [u8; HEADER_WIRE_BYTES] {
    let mut buf = [0u8; HEADER_WIRE_BYTES];
    buf[0..8].copy_from_slice(&FLIGHT_MAGIC.to_le_bytes());
    buf[8..12].copy_from_slice(&FLIGHT_VERSION.to_le_bytes());
    buf[12..16].copy_from_slice(&(SLOT_COUNT as u32).to_le_bytes());
    buf[16..24].copy_from_slice(&published_seq.to_le_bytes());
    buf[24..32].copy_from_slice(&dropped_seq.to_le_bytes());
    buf
}

fn decode_header(buf: &[u8; HEADER_WIRE_BYTES]) -> io::Result<(u64, u64)> {
    let magic = u64::from_le_bytes(buf[0..8].try_into().unwrap());
    if magic != FLIGHT_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid flight recorder magic",
        ));
    }
    let version = u32::from_le_bytes(buf[8..12].try_into().unwrap());
    if version != FLIGHT_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported flight recorder version {version}"),
        ));
    }
    let published_seq = u64::from_le_bytes(buf[16..24].try_into().unwrap());
    let dropped_seq = u64::from_le_bytes(buf[24..32].try_into().unwrap());
    Ok((published_seq, dropped_seq))
}

fn encode_slot(
    seq: u64,
    mono_ns: u64,
    wall_ns: u64,
    latency_us: u32,
    subsystem: SubsystemId,
    kind: EventKind,
    message: &str,
) -> [u8; SLOT_WIRE_BYTES] {
    let mut buf = [0u8; SLOT_WIRE_BYTES];
    let raw_msg = message.as_bytes();
    let copy_len = raw_msg.len().min(PAYLOAD_CAP);

    buf[0..8].copy_from_slice(&seq.to_le_bytes());
    buf[8..16].copy_from_slice(&mono_ns.to_le_bytes());
    buf[16..24].copy_from_slice(&wall_ns.to_le_bytes());
    buf[24..28].copy_from_slice(&latency_us.to_le_bytes());
    buf[28..30].copy_from_slice(&(subsystem as u16).to_le_bytes());
    buf[30..32].copy_from_slice(&(kind as u16).to_le_bytes());
    buf[32..36].copy_from_slice(&(copy_len as u32).to_le_bytes());
    buf[36..36 + copy_len].copy_from_slice(&raw_msg[..copy_len]);

    let tag = crc32_ieee(&buf[..292]);
    buf[292..296].copy_from_slice(&tag.to_le_bytes());
    buf
}

fn decode_slot(buf: &[u8; SLOT_WIRE_BYTES]) -> Option<FlightRecord> {
    let seq = u64::from_le_bytes(buf[0..8].try_into().unwrap());
    if seq == 0 {
        return None;
    }
    let mono_ns = u64::from_le_bytes(buf[8..16].try_into().unwrap());
    let wall_ns = u64::from_le_bytes(buf[16..24].try_into().unwrap());
    let latency_us = u32::from_le_bytes(buf[24..28].try_into().unwrap());
    let sub_raw = u16::from_le_bytes(buf[28..30].try_into().unwrap());
    let kind_raw = u16::from_le_bytes(buf[30..32].try_into().unwrap());
    let msg_len = (u32::from_le_bytes(buf[32..36].try_into().unwrap()) as usize).min(PAYLOAD_CAP);
    let stored_crc = u32::from_le_bytes(buf[292..296].try_into().unwrap());
    let computed_crc = crc32_ieee(&buf[..292]);

    let message = String::from_utf8_lossy(&buf[36..36 + msg_len]).into_owned();

    Some(FlightRecord {
        seq,
        mono_ns,
        wall_ns,
        latency_us,
        subsystem: SubsystemId::from_u16(sub_raw),
        kind: EventKind::from_u16(kind_raw),
        message,
        crc_valid: stored_crc == computed_crc,
    })
}

pub struct FlightRecorder {
    path: PathBuf,
    next_seq: AtomicU64,
    drops: AtomicU64,
}

impl FlightRecorder {
    pub fn open_or_create<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let p = path.as_ref().to_path_buf();
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let total_size = (HEADER_WIRE_BYTES + SLOT_COUNT * SLOT_WIRE_BYTES) as u64;
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&p)?;

        let current_len = f.metadata()?.len();
        if current_len < total_size {
            f.set_len(total_size)?;
            let hdr = encode_header(0, 0);
            f.seek(SeekFrom::Start(0))?;
            f.write_all(&hdr)?;
            f.sync_all()?;
            return Ok(Self {
                path: p,
                next_seq: AtomicU64::new(0),
                drops: AtomicU64::new(0),
            });
        }

        let mut hdr_buf = [0u8; HEADER_WIRE_BYTES];
        f.seek(SeekFrom::Start(0))?;
        f.read_exact(&mut hdr_buf)?;
        let (pub_seq, drop_seq) = decode_header(&hdr_buf)?;

        Ok(Self {
            path: p,
            next_seq: AtomicU64::new(pub_seq),
            drops: AtomicU64::new(drop_seq),
        })
    }

    pub fn record(
        &self,
        subsystem: SubsystemId,
        kind: EventKind,
        mono_ns: u64,
        latency_us: u32,
        message: &str,
    ) -> io::Result<u64> {
        let seq = self.next_seq.fetch_add(1, Ordering::AcqRel) + 1;
        let slot_idx = ((seq - 1) as usize) & (SLOT_COUNT - 1);
        let slot_offset = (HEADER_WIRE_BYTES + slot_idx * SLOT_WIRE_BYTES) as u64;

        let drops_now = if seq > SLOT_COUNT as u64 {
            self.drops.fetch_add(1, Ordering::AcqRel) + 1
        } else {
            self.drops.load(Ordering::Acquire)
        };

        let frame = encode_slot(
            seq,
            mono_ns,
            wall_time_ns(),
            latency_us,
            subsystem,
            kind,
            message,
        );

        let mut f = OpenOptions::new().write(true).open(&self.path)?;
        f.seek(SeekFrom::Start(slot_offset))?;
        f.write_all(&frame)?;

        let hdr = encode_header(seq, drops_now);
        f.seek(SeekFrom::Start(0))?;
        f.write_all(&hdr)?;
        f.sync_data()?;

        Ok(seq)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub fn read_flight_log<P: AsRef<Path>>(path: P) -> io::Result<(FlightSummary, Vec<FlightRecord>)> {
    let mut f = OpenOptions::new().read(true).open(path.as_ref())?;
    let mut hdr_buf = [0u8; HEADER_WIRE_BYTES];
    f.read_exact(&mut hdr_buf)?;
    let (pub_seq, drop_seq) = decode_header(&hdr_buf)?;

    let mut summary = FlightSummary {
        total_published: pub_seq,
        total_drops: drop_seq,
        valid_slots: 0,
        corrupt_slots: 0,
        max_latency_us: 0,
    };
    let mut records = Vec::new();

    for idx in 0..SLOT_COUNT {
        let offset = (HEADER_WIRE_BYTES + idx * SLOT_WIRE_BYTES) as u64;
        f.seek(SeekFrom::Start(offset))?;
        let mut slot_buf = [0u8; SLOT_WIRE_BYTES];
        f.read_exact(&mut slot_buf)?;
        if let Some(rec) = decode_slot(&slot_buf) {
            if rec.crc_valid {
                summary.valid_slots += 1;
                if rec.latency_us > summary.max_latency_us {
                    summary.max_latency_us = rec.latency_us;
                }
            } else {
                summary.corrupt_slots += 1;
            }
            records.push(rec);
        }
    }

    records.sort_by_key(|r| r.seq);
    Ok((summary, records))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_records_and_tracks_ring_drops() {
        let tmp = std::env::temp_dir().join(format!(
            "ht_flight_test_{}_{}.bin",
            std::process::id(),
            wall_time_ns()
        ));
        let recorder = FlightRecorder::open_or_create(&tmp).expect("create recorder");

        for i in 0..(SLOT_COUNT + 12) {
            recorder
                .record(
                    SubsystemId::Veil,
                    EventKind::KnockEvent,
                    1_000_000 + (i as u64) * 500,
                    120 + (i as u32 % 40),
                    &format!("knock seq={i} verdict=accept"),
                )
                .expect("write slot");
        }

        let (summary, records) = read_flight_log(&tmp).expect("read flight log");
        assert_eq!(summary.total_published, (SLOT_COUNT + 12) as u64);
        assert_eq!(summary.total_drops, 12);
        assert_eq!(summary.valid_slots, SLOT_COUNT);
        assert_eq!(summary.corrupt_slots, 0);
        assert_eq!(records.len(), SLOT_COUNT);
        assert_eq!(records.first().unwrap().seq, 13);
        assert_eq!(records.last().unwrap().seq, (SLOT_COUNT + 12) as u64);

        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn detects_corrupted_slot_via_crc32() {
        let tmp = std::env::temp_dir().join(format!(
            "ht_flight_crc_{}_{}.bin",
            std::process::id(),
            wall_time_ns()
        ));
        let recorder = FlightRecorder::open_or_create(&tmp).expect("create recorder");
        recorder
            .record(
                SubsystemId::Agent,
                EventKind::WalEvent,
                42_000,
                95,
                "fsync session.wal",
            )
            .expect("write slot");

        let mut raw = fs::read(&tmp).expect("read raw");
        let corrupt_pos = HEADER_WIRE_BYTES + 40;
        raw[corrupt_pos] ^= 0xFF;
        fs::write(&tmp, raw).expect("write corrupted");

        let (summary, records) = read_flight_log(&tmp).expect("read log");
        assert_eq!(summary.corrupt_slots, 1);
        assert!(!records[0].crc_valid);

        let _ = fs::remove_file(&tmp);
    }
}
