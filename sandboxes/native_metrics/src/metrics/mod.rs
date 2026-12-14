// MODE: Deterministic Memory Safety.
#![allow(dead_code)]

mod shm;

use shm::{SlotRead, VortexShmReader};
use std::ptr::{self, read_volatile, write_volatile};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub const VORTEX_SHM_NAME: &str = "/sovereign_vortex_ring_v1";
/// "VRT2": slots carry a sequence stamp.
pub const VORTEX_MAGIC: u32 = 0x5652_5432;
pub const VORTEX_HEADER_BYTES: usize = 16;
pub const METRICS_RING_SIZE: u64 = 64 * 1024;
pub const METRICS_STRIDE: u64 = 32;
pub const MAX_METRICS_SLOTS: u32 = (METRICS_RING_SIZE / METRICS_STRIDE) as u32;

/// How many polls to wait for a claimed slot before assuming its writer died.
const MAX_PENDING_POLLS: u32 = 4;

#[derive(Copy, Clone, Debug, Default)]
#[repr(C, align(8))]
pub struct NetworkMetricFrame {
    pub total_packets: u64,
    pub dropped_packets: u64,
    pub total_bytes: u64,
    pub state_flags: u64,
}

pub struct AsyncMetricsDaemon {
    pub ring_base: u64,
    pub ring_cursor: u32,
    pub packet_counter: Arc<AtomicU64>,
    pub shm_mode: bool,
}

impl AsyncMetricsDaemon {
    pub fn new(packet_counter: Arc<AtomicU64>) -> Self {
        Self::with_shm_mode(packet_counter, false)
    }

    pub fn with_shm_mode(packet_counter: Arc<AtomicU64>, shm_mode: bool) -> Self {
        let ring_base = if shm_mode {
            0
        } else {
            let mapped = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    METRICS_RING_SIZE as usize,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            assert!(mapped != libc::MAP_FAILED, "FAIL: Unable to mmap metrics ring buffer");
            mapped as u64
        };

        Self {
            ring_base,
            ring_cursor: 0,
            packet_counter,
            shm_mode,
        }
    }

    /// Opens the ring and returns it with the oldest sequence it still holds.
    fn attach_shm(name: &str) -> Result<(VortexShmReader, u64), &'static str> {
        let reader = VortexShmReader::open(name, METRICS_STRIDE as usize)
            .map_err(|_| "FAIL: Unable to open the SHM ring")?;
        if reader.slot_count() == 0 {
            return Err("FAIL: the SHM ring has zero slots");
        }
        let head = reader.head();
        let seq = head.saturating_sub(reader.slot_count() as u64);
        println!(
            "[+] Attached read-only SHM reader to {} ({} bytes, {} slots, head={}, seq={})",
            name,
            reader.len,
            reader.slot_count(),
            head,
            seq
        );
        Ok((reader, seq))
    }

    async fn run_shm_watcher_loop(&mut self, name: &str) -> Result<(), &'static str> {
        let (mut reader, mut last_seq) = Self::attach_shm(name)?;
        let mut pending_polls = 0;
        let mut attach_failed = false;

        loop {
            // Checked before draining, so entries pushed before the swap are still read.
            let replaced = reader.is_replaced(name);
            let slots = reader.slot_count() as u64;
            let current_head = reader.head();

            if current_head < last_seq {
                eprintln!("[WARN] SHM ring was reset (head={}, seq={})", current_head, last_seq);
                last_seq = current_head.saturating_sub(slots);
                pending_polls = 0;
            }

            while last_seq < current_head {
                match reader.read_seq(last_seq) {
                    SlotRead::Ready(frame) => {
                        println!(
                            "[SHM Watcher seq={} slot={}] pkts={} drops={} bytes={} flags={}",
                            last_seq,
                            last_seq % slots,
                            frame.total_packets,
                            frame.dropped_packets,
                            frame.total_bytes,
                            frame.state_flags
                        );
                        self.packet_counter.store(frame.total_packets, Ordering::Relaxed);
                        last_seq += 1;
                    }
                    SlotRead::Lapped => {
                        // At least one further on, because this entry has been overwritten.
                        let oldest = reader.head().saturating_sub(slots).max(last_seq + 1);
                        eprintln!(
                            "[WARN] SHM ring overrun: skipped {} overwritten entries (seq={})",
                            oldest - last_seq,
                            last_seq
                        );
                        last_seq = oldest;
                    }
                    SlotRead::Pending if pending_polls < MAX_PENDING_POLLS => {
                        pending_polls += 1;
                        break;
                    }
                    SlotRead::Pending => {
                        eprintln!("[WARN] SHM seq={} was claimed but never written, skipping it", last_seq);
                        last_seq += 1;
                    }
                }
                pending_polls = 0;
            }

            if replaced {
                match Self::attach_shm(name) {
                    Ok((new_reader, seq)) => {
                        (reader, last_seq) = (new_reader, seq);
                        pending_polls = 0;
                        attach_failed = false;
                        continue;
                    }
                    // The new ring may still be under construction, so try again next time.
                    Err(e) if !attach_failed => {
                        eprintln!("[WARN] SHM ring was recreated but is not usable yet: {}", e);
                        attach_failed = true;
                    }
                    Err(_) => {}
                }
            }

            tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;
        }
    }

    pub async fn run_metrics_watcher_loop(&mut self) -> Result<(), &'static str> {
        if self.shm_mode {
            return self.run_shm_watcher_loop(VORTEX_SHM_NAME).await;
        }

        let ring_end = self
            .ring_base
            .checked_add(METRICS_RING_SIZE)
            .ok_or("FAIL: Ring end address overflowed")?;

        loop {
            let current_slot = self.ring_cursor as u64;
            if current_slot >= MAX_METRICS_SLOTS as u64 {
                return Err("FAIL: Metrics daemon tracking pointer out of bounds maps");
            }

            let byte_offset = current_slot
                .checked_mul(METRICS_STRIDE)
                .ok_or("FAIL: Metrics stride offset calculation overflowed")?;
            let target_addr = self
                .ring_base
                .checked_add(byte_offset)
                .ok_or("FAIL: Target metrics address mapping overflowed")?;

            assert!(target_addr >= self.ring_base, "FAIL: Target metrics address points under base limits");
            assert!(target_addr + METRICS_STRIDE <= ring_end, "FAIL: Target pointer overruns metrics partition layout");
            assert!(
                target_addr % std::mem::align_of::<NetworkMetricFrame>() as u64 == 0,
                "FAIL: Target metrics pointer is misaligned"
            );

            {
                let metrics_ptr = target_addr as *mut NetworkMetricFrame;
                let mut hardware_metrics: NetworkMetricFrame = unsafe { read_volatile(metrics_ptr) };

                if hardware_metrics.state_flags == 1 {
                    println!(
                        "[Metrics Watcher] Packets Processed: {}, Bytes Streamed: {}",
                        hardware_metrics.total_packets, hardware_metrics.total_bytes
                    );
                    self.packet_counter.store(hardware_metrics.total_packets, Ordering::Relaxed);
                    hardware_metrics.state_flags = 0;
                    unsafe {
                        write_volatile(metrics_ptr, hardware_metrics);
                    }
                }
            }

            self.ring_cursor = (self.ring_cursor + 1) % MAX_METRICS_SLOTS;
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
        }
    }
}

impl Drop for AsyncMetricsDaemon {
    fn drop(&mut self) {
        if self.ring_base != 0 {
            unsafe {
                libc::munmap(self.ring_base as *mut libc::c_void, METRICS_RING_SIZE as usize);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::shm::testing::Ring;
    use super::*;
    use std::time::Duration;

    fn daemon() -> (AsyncMetricsDaemon, Arc<AtomicU64>) {
        let counter = Arc::new(AtomicU64::new(0));
        (AsyncMetricsDaemon::new(counter.clone()), counter)
    }

    fn slot(d: &AsyncMetricsDaemon, i: u32) -> *mut NetworkMetricFrame {
        assert!(i < MAX_METRICS_SLOTS);
        (d.ring_base + i as u64 * METRICS_STRIDE) as *mut NetworkMetricFrame
    }

    fn frame(packets: u64, flags: u64) -> NetworkMetricFrame {
        NetworkMetricFrame { total_packets: packets, dropped_packets: 1, total_bytes: 2, state_flags: flags }
    }

    /// The loops never return on success, so run them for a while and stop them.
    async fn run_for(ms: u64, f: impl std::future::Future<Output = Result<(), &'static str>>) {
        if let Ok(r) = tokio::time::timeout(Duration::from_millis(ms), f).await {
            panic!("the watcher stopped: {r:?}");
        }
    }

    async fn wait_for(counter: &AtomicU64, want: u64) -> bool {
        for _ in 0..300 {
            if counter.load(Ordering::Relaxed) == want {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    // ---- private ring ----------------------------------------------------

    #[test]
    fn two_daemons_do_not_share_a_ring() {
        let ((a, _), (b, _)) = (daemon(), daemon());
        assert_ne!(a.ring_base, b.ring_base);
        unsafe {
            write_volatile(slot(&a, 0), frame(9, 1));
            assert_eq!(read_volatile(slot(&b, 0)).total_packets, 0);
        }
    }

    #[tokio::test]
    async fn ready_frame_is_counted_once_and_marked_read() {
        let (mut d, counter) = daemon();
        unsafe { write_volatile(slot(&d, 0), frame(u64::MAX, 1)) };
        run_for(100, d.run_metrics_watcher_loop()).await;
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
        let f = unsafe { read_volatile(slot(&d, 0)) };
        assert_eq!((f.total_packets, f.dropped_packets, f.total_bytes, f.state_flags), (u64::MAX, 1, 2, 0));
        assert_eq!(d.ring_cursor, 1);
    }

    #[tokio::test]
    async fn frames_not_marked_ready_are_left_alone() {
        for flags in [0, 2, u64::MAX] {
            let (mut d, counter) = daemon();
            unsafe { write_volatile(slot(&d, 0), frame(5, flags)) };
            run_for(100, d.run_metrics_watcher_loop()).await;
            assert_eq!(counter.load(Ordering::Relaxed), 0, "flags {flags}");
            assert_eq!(unsafe { read_volatile(slot(&d, 0)) }.state_flags, flags);
        }
    }

    #[tokio::test]
    async fn cursor_wraps_from_the_last_slot_to_the_first() {
        let (mut d, counter) = daemon();
        d.ring_cursor = MAX_METRICS_SLOTS - 1;
        unsafe {
            write_volatile(slot(&d, MAX_METRICS_SLOTS - 1), frame(1, 1));
            write_volatile(slot(&d, 0), frame(2, 1));
        }
        run_for(750, d.run_metrics_watcher_loop()).await;
        assert_eq!(counter.load(Ordering::Relaxed), 2);
        assert_eq!(d.ring_cursor, 1);
    }

    #[tokio::test]
    async fn cursor_outside_the_ring_is_an_error() {
        for cursor in [MAX_METRICS_SLOTS, u32::MAX] {
            let (mut d, _) = daemon();
            d.ring_cursor = cursor;
            assert!(d.run_metrics_watcher_loop().await.is_err());
        }
    }

    // ---- shared ring -----------------------------------------------------

    #[tokio::test]
    async fn shm_watcher_needs_a_usable_ring() {
        let mut d = AsyncMetricsDaemon::with_shm_mode(Arc::default(), true);
        assert_eq!(d.ring_base, 0);
        assert!(d.run_shm_watcher_loop("/nm_test_missing").await.is_err());
        let empty = Ring::new(0, 4);
        assert!(d.run_shm_watcher_loop(&empty.name).await.is_err());
    }

    #[tokio::test]
    async fn shm_watcher_reads_history_then_follows() {
        let ring = Ring::new(8, 8);
        (0..3).for_each(|_| ring.publish());
        let counter = Arc::new(AtomicU64::new(0));
        let mut d = AsyncMetricsDaemon::with_shm_mode(counter.clone(), true);
        let name = ring.name.clone();
        let task = tokio::spawn(async move { d.run_shm_watcher_loop(&name).await });
        assert!(wait_for(&counter, 3 * 64).await);
        (0..2).for_each(|_| ring.publish());
        assert!(wait_for(&counter, 5 * 64).await);
        // Far more than one lap between two polls: it must skip ahead, not read out of range.
        (0..1000).for_each(|_| ring.publish());
        assert!(wait_for(&counter, 1005 * 64).await);
        assert!(!task.is_finished());
        task.abort();
    }

    #[tokio::test]
    async fn shm_watcher_follows_a_recreated_ring() {
        let old = Ring::new(8, 8);
        (0..3).for_each(|_| old.publish());
        let counter = Arc::new(AtomicU64::new(0));
        let mut d = AsyncMetricsDaemon::with_shm_mode(counter.clone(), true);
        let name = old.name.clone();
        let task = tokio::spawn(async move { d.run_shm_watcher_loop(&name).await });
        assert!(wait_for(&counter, 3 * 64).await);
        // What `shm_arena_bridge unlink` followed by `push` does.
        let new = old.recreate();
        new.publish();
        assert!(wait_for(&counter, 64).await);
        new.publish();
        assert!(wait_for(&counter, 2 * 64).await);
        task.abort();
    }

    #[tokio::test]
    async fn shm_watcher_waits_for_a_slow_writer_but_not_forever() {
        let ring = Ring::new(8, 8);
        let counter = Arc::new(AtomicU64::new(0));
        let mut d = AsyncMetricsDaemon::with_shm_mode(counter.clone(), true);
        let name = ring.name.clone();
        let task = tokio::spawn(async move { d.run_shm_watcher_loop(&name).await });
        let slow = ring.claim();
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(counter.load(Ordering::Relaxed), 0);
        ring.fill(slow);
        assert!(wait_for(&counter, 64).await);
        // This writer never finishes; the entry after it must still arrive.
        ring.claim();
        ring.publish();
        assert!(wait_for(&counter, 3 * 64).await);
        task.abort();
    }
}
