//! Follows the snapshot that `det-topo-evo --publish` keeps in shared memory.
//!
//! The memory is mapped read-only, so nothing here can influence a run. The newest snapshot is
//! handed on through a `watch` channel, which never makes the watcher wait for a reader.

use std::ffi::CString;
use std::fmt::{self, Write};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::MetadataExt;
use std::time::Duration;

use tokio::sync::watch;

use crate::snapshot::{self, Block, Snapshot};

const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// How long the emitter may be silent before its snapshot counts as stale.
const STALE_AFTER_MS: u64 = 2500;

/// The newest snapshot, kept even after its emitter is gone.
#[derive(Clone, Copy, Debug, Default)]
pub struct TopologyView {
    /// The shared memory exists and could be opened.
    pub attached: bool,
    /// Grows with every change. 0 means that there has been no snapshot.
    pub seq: u64,
    pub heartbeat_ms: u64,
    pub snapshot: Option<Snapshot>,
}

impl TopologyView {
    /// Time since the emitter last showed signs of life, not since the last HTTP request.
    fn age_ms(&self, now_ms: u64) -> Option<u64> {
        self.snapshot.map(|_| now_ms.saturating_sub(self.heartbeat_ms))
    }

    fn freshness(&self, now_ms: u64) -> &'static str {
        match self.age_ms(now_ms) {
            None => "NO SNAPSHOT",
            Some(age) if age > STALE_AFTER_MS || !self.attached => "STALE",
            Some(_) => "LIVE",
        }
    }

    pub fn is_healthy(&self, now_ms: u64) -> bool {
        self.freshness(now_ms) == "LIVE"
    }

    /// 64-bit hashes and ids are strings, because JavaScript numbers cannot hold them.
    pub fn write_snapshot_json(&self, out: &mut impl Write, now_ms: u64) -> fmt::Result {
        let (freshness, attached, seq) = (self.freshness(now_ms), self.attached, self.seq);
        write!(out, r#"{{"freshness":"{freshness}","attached":{attached},"seq":{seq}"#)?;
        if let (Some(s), Some(age)) = (self.snapshot, self.age_ms(now_ms)) {
            write!(
                out,
                concat!(
                    r#","age_ms":{},"state":"{}","generation":{},"score":{},"max_score":{},"#,
                    r#""nodes":{},"edges":{},"max_edges":{},"graph_hash":"{:#018x}","#,
                    r#""run_id":"{:#018x}","seed":"{:#x}","candidates":{},"rules":{}"#
                ),
                age, s.state.name(), s.generation, s.score, s.ceiling,
                s.nodes, s.edges, s.max_edges, s.graph_hash,
                s.run_id, s.seed, s.candidates, s.rules
            )?;
        }
        out.write_char('}')
    }

    pub fn write_health_json(&self, out: &mut impl Write, now_ms: u64) -> fmt::Result {
        let (attached, stale) = (self.attached, !self.is_healthy(now_ms));
        write!(out, r#"{{"attached":{attached},"stale":{stale},"last_seen_age_ms":"#)?;
        match self.age_ms(now_ms) {
            Some(age) => write!(out, "{age}}}"),
            None => out.write_str("null}"),
        }
    }
}

/// Milliseconds on the clock that the emitter also uses for its heartbeat.
pub fn monotonic_ms() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: writes one timespec. CLOCK_MONOTONIC always exists on Linux.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

struct Mapping {
    block: *const Block,
    /// Device and inode, to notice when the name points at a new object.
    id: (u64, u64),
}

// SAFETY: the pointer is valid until drop, and the block consists of atomics.
unsafe impl Send for Mapping {}

impl Mapping {
    fn open_object(name: &str) -> io::Result<(File, (u64, u64), u64)> {
        let name = CString::new(name)?;
        // SAFETY: a valid name; the descriptor is owned by the File from here on.
        let file = unsafe {
            let fd = libc::shm_open(name.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC, 0);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            File::from_raw_fd(fd)
        };
        let meta = file.metadata()?;
        Ok((file, (meta.dev(), meta.ino()), meta.len()))
    }

    fn open(name: &str) -> io::Result<Self> {
        let (file, id, len) = Self::open_object(name)?;
        if len < snapshot::BYTES as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // SAFETY: the object is long enough, and pages are aligned for AtomicU64. The emitter
        // never shrinks it. Only loads are done through this read-only mapping.
        let block = unsafe {
            let fd = file.as_raw_fd();
            libc::mmap(std::ptr::null_mut(), snapshot::BYTES, libc::PROT_READ, libc::MAP_SHARED, fd, 0)
        };
        if block == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { block: block.cast(), id })
    }

    fn is_current(&self, name: &str) -> bool {
        Self::open_object(name).is_ok_and(|(_, id, _)| id == self.id)
    }

    fn block(&self) -> &Block {
        // SAFETY: mapped until drop.
        unsafe { &*self.block }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: mapped by `open` and not used afterwards.
        unsafe { libc::munmap(self.block as *mut libc::c_void, snapshot::BYTES) };
    }
}

/// Starts following `name`, which does not have to exist yet. Readers are only woken by a new
/// snapshot, or when the memory appears or disappears.
pub fn watch(name: &str) -> watch::Receiver<TopologyView> {
    let (sender, receiver) = watch::channel(TopologyView::default());
    let name = name.to_owned();
    tokio::spawn(async move {
        let mut mapping: Option<Mapping> = None;
        while !sender.is_closed() {
            if !mapping.as_ref().is_some_and(|m| m.is_current(&name)) {
                mapping = Mapping::open(&name).ok();
            }
            sender.send_if_modified(|view| refresh(view, mapping.as_ref().map(Mapping::block)));
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    });
    receiver
}

/// Returns whether readers need to know.
fn refresh(view: &mut TopologyView, block: Option<&Block>) -> bool {
    let before = (view.attached, view.seq, view.snapshot);
    view.attached = block.is_some();
    if let Some(block) = block {
        // None means that there is nothing yet, or that it is changing: the next poll gets it.
        if let Some((seq, snapshot)) = snapshot::read(block) {
            (view.seq, view.snapshot) = (seq, Some(snapshot));
            view.heartbeat_ms = snapshot::heartbeat_ms(block);
        }
    }
    (view.attached, view.seq, view.snapshot) != before
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::snapshot::RunState;
    use std::sync::atomic::AtomicU64;

    pub fn sample(generation: u64) -> Snapshot {
        Snapshot {
            run_id: 1, generation, score: 11_030, ceiling: 12_900, graph_hash: 0xf3b2, seed: 2,
            nodes: 12, edges: 126, max_edges: 132, candidates: 8, state: RunState::Running, rules: 1,
        }
    }

    pub fn view_of(snapshot: Snapshot, seq: u64) -> TopologyView {
        TopologyView { attached: true, seq, heartbeat_ms: monotonic_ms(), snapshot: Some(snapshot) }
    }

    #[test]
    fn freshness_follows_the_emitter() {
        let view = TopologyView { heartbeat_ms: 1000, ..view_of(sample(1), 1) };
        assert_eq!(view.freshness(1000 + STALE_AFTER_MS), "LIVE");
        assert_eq!(view.freshness(1001 + STALE_AFTER_MS), "STALE");
        assert_eq!(TopologyView { attached: false, ..view }.freshness(1000), "STALE");
        assert_eq!(TopologyView::default().freshness(u64::MAX), "NO SNAPSHOT");
    }

    #[test]
    fn the_largest_snapshot_fits_the_response_buffer() {
        let s = Snapshot {
            run_id: u64::MAX, generation: u64::MAX, score: i64::MIN, ceiling: i64::MIN,
            graph_hash: u64::MAX, seed: u64::MAX, nodes: u64::MAX, edges: u64::MAX,
            max_edges: u64::MAX, candidates: u64::MAX, state: RunState::Completed, rules: u64::MAX,
        };
        let view = TopologyView { attached: false, seq: u64::MAX, heartbeat_ms: 0, snapshot: Some(s) };
        let mut out = crate::http::StackBuf::<1024>::new();
        view.write_snapshot_json(&mut out, u64::MAX).unwrap();
        assert!(out.as_bytes().ends_with(b"}"));
    }

    #[test]
    fn a_heartbeat_alone_wakes_nobody() {
        let block: Block = std::array::from_fn(|_| AtomicU64::new(0));
        let mut view = TopologyView::default();
        snapshot::initialise(&block);
        assert!(refresh(&mut view, Some(&block)));
        assert!(view.attached && view.snapshot.is_none());
        snapshot::write(&block, &sample(5), 10);
        assert!(refresh(&mut view, Some(&block)));
        snapshot::beat(&block, 20);
        assert!(!refresh(&mut view, Some(&block)));
        assert_eq!((view.seq, view.heartbeat_ms, view.snapshot), (1, 20, Some(sample(5))));
        assert!(refresh(&mut view, None));
        assert_eq!((view.attached, view.snapshot), (false, Some(sample(5))));
    }

    #[tokio::test]
    async fn watcher_waits_for_the_memory_and_follows_a_replacement() {
        let name = format!("/nm_test_topology_{}", std::process::id());
        let mut receiver = watch(&name);
        let unlink = || unsafe { libc::shm_unlink(CString::new(name.as_str()).unwrap().as_ptr()) };
        assert!(!receiver.borrow().attached);
        for generation in [100, 200] {
            let path = format!("/dev/shm{name}");
            let words: Block = std::array::from_fn(|_| AtomicU64::new(0));
            snapshot::initialise(&words);
            snapshot::write(&words, &sample(generation), monotonic_ms());
            let bytes: Vec<u8> = words.iter().flat_map(|w| w.load(std::sync::atomic::Ordering::Relaxed).to_ne_bytes()).collect();
            std::fs::write(&path, bytes).unwrap();
            let arrived = receiver.wait_for(|v| v.snapshot.is_some_and(|s| s.generation == generation));
            assert!(tokio::time::timeout(Duration::from_secs(5), arrived).await.is_ok());
            unlink();
        }
        let gone = receiver.wait_for(|v| !v.attached);
        assert!(tokio::time::timeout(Duration::from_secs(5), gone).await.is_ok());
        assert_eq!(receiver.borrow().snapshot, Some(sample(200)));
    }
}
