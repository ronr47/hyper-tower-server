//! Copies the latest state of the run into shared memory for other programs, such as
//! `telemetry_server`. Like the dashboards it only looks at the stage, so it cannot affect the run.

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::run::{Stage, View};
use crate::snapshot::{self, Block, RunState, Snapshot};

const INTERVAL: Duration = Duration::from_millis(20);

pub struct Publisher {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// The mapped block. The object is never unlinked, so readers can keep it across restarts.
struct Region {
    block: *mut Block,
    /// Holds the lock that keeps a second emitter out.
    _file: File,
}

// SAFETY: the pointer is valid until drop, and the block consists of atomics.
unsafe impl Send for Region {}

impl Region {
    fn open(name: &str) -> io::Result<Self> {
        let name = CString::new(name)?;
        // SAFETY: plain system calls on a valid name and an owned descriptor. The object is at
        // least BYTES long before it is mapped, and pages are aligned for AtomicU64.
        unsafe {
            let fd = libc::shm_open(name.as_ptr(), libc::O_CREAT | libc::O_RDWR | libc::O_CLOEXEC, 0o600);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let file = File::from_raw_fd(fd);
            if libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) != 0 {
                let e = io::Error::last_os_error();
                return Err(match e.kind() {
                    io::ErrorKind::WouldBlock => io::Error::other("another run is already publishing"),
                    _ => e,
                });
            }
            file.set_len(snapshot::BYTES as u64)?;
            let access = libc::PROT_READ | libc::PROT_WRITE;
            let block = libc::mmap(std::ptr::null_mut(), snapshot::BYTES, access, libc::MAP_SHARED, fd, 0);
            if block == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            let region = Self { block: block.cast(), _file: file };
            snapshot::initialise(region.block());
            Ok(region)
        }
    }

    fn block(&self) -> &Block {
        // SAFETY: mapped until drop.
        unsafe { &*self.block }
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: mapped by `open` and not used afterwards.
        unsafe { libc::munmap(self.block.cast(), snapshot::BYTES) };
    }
}

/// Milliseconds on the clock that all processes share and nobody can set.
fn monotonic_ms() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: writes one timespec. CLOCK_MONOTONIC always exists on Linux.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

fn describe(view: &View, run_id: u64, leaving: bool) -> Snapshot {
    let run = &view.run;
    Snapshot {
        run_id,
        generation: run.generation,
        score: run.score,
        ceiling: run.ceiling,
        graph_hash: run.hash,
        seed: run.params.seed,
        nodes: run.params.nodes as u64,
        edges: run.genome.edges.len() as u64,
        max_edges: run.edge_limit() as u64,
        candidates: run.params.candidates as u64,
        rules: run.params.rules.number().into(),
        state: match view.phase() {
            "finished" => RunState::Completed,
            _ if leaving => RunState::Stopped,
            "paused" => RunState::Paused,
            _ => RunState::Running,
        },
    }
}

impl Publisher {
    pub fn start(stage: &Arc<Stage>, name: &str) -> io::Result<Self> {
        let region = Region::open(name)?;
        let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
        let run_id = started ^ (u64::from(std::process::id()) << 48);
        let stop = Arc::new(AtomicBool::new(false));
        let (stage, stopped) = (Arc::clone(stage), Arc::clone(&stop));
        let thread = thread::Builder::new().name("publish".into()).spawn(move || {
            let mut last = None;
            loop {
                let leaving = stopped.load(Ordering::Acquire);
                let next = describe(&stage.view(), run_id, leaving);
                // A new sequence number always means that something changed.
                if last != Some(next) {
                    snapshot::write(region.block(), &next, monotonic_ms());
                    last = Some(next);
                } else {
                    snapshot::beat(region.block(), monotonic_ms());
                }
                if leaving {
                    return;
                }
                thread::sleep(INTERVAL);
            }
        })?;
        Ok(Self { stop, thread })
    }

    /// Publishes the final state. Call it once the engine has stopped.
    pub fn finish(self) -> Result<(), &'static str> {
        self.stop.store(true, Ordering::Release);
        self.thread.join().map_err(|_| "the publishing thread panicked")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{tests::PARAMS, Run};

    #[test]
    fn publishing_mirrors_the_run_without_changing_it() {
        let name = format!("/dte_test_{}", std::process::id());
        let run = Run::new(PARAMS).unwrap();
        let stage = Arc::new(Stage::new(&run, 1000));
        let publisher = Publisher::start(&stage, &name).unwrap();
        assert!(Region::open(&name).err().unwrap().to_string().contains("already publishing"));
        thread::scope(|s| {
            let engine = s.spawn(|| stage.drive(run));
            while stage.view().run.generation < 300 {
                thread::sleep(Duration::from_millis(5));
            }
            stage.quit();
            engine.join().unwrap().unwrap();
        });
        publisher.finish().unwrap();

        let region = Region::open(&name).unwrap();
        let (seq, s) = snapshot::read(region.block()).unwrap();
        let live = stage.view().run;
        assert!(seq > 2);
        assert_eq!((s.generation, s.graph_hash, s.score), (live.generation, live.hash, live.score));
        assert_eq!((s.edges, s.max_edges, s.state), (live.genome.edges.len() as u64, 132, RunState::Stopped));
        assert_eq!(Run::replay(PARAMS, s.generation).unwrap().hash, s.graph_hash);
        // SAFETY: a valid name.
        unsafe { libc::shm_unlink(CString::new(name).unwrap().as_ptr()) };
    }
}
