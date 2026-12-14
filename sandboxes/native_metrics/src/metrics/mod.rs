// MODE: Deterministic Memory Safety.
#![allow(dead_code)]

mod shm;

use shm::VortexShmReader;
use std::ptr::{self, read_volatile, write_volatile};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub const VORTEX_SHM_NAME: &str = "/sovereign_vortex_ring_v1";
pub const VORTEX_MAGIC: u32 = 0x5652_5431;
pub const VORTEX_HEADER_BYTES: usize = 16;
pub const METRICS_RING_SIZE: u64 = 64 * 1024;
pub const METRICS_STRIDE: u64 = 32;
pub const MAX_METRICS_SLOTS: u32 = (METRICS_RING_SIZE / METRICS_STRIDE) as u32;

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

    async fn run_shm_watcher_loop(&mut self) -> Result<(), &'static str> {
        let reader = VortexShmReader::open(VORTEX_SHM_NAME, METRICS_STRIDE as usize)
            .map_err(|_| "FAIL: Unable to open /sovereign_vortex_ring_v1 SHM ring")?;

        let slots = reader.slot_count();
        if slots == 0 {
            return Err("FAIL: /sovereign_vortex_ring_v1 has zero slots");
        }

        let initial_head = reader.head();
        let slots_u64 = slots as u64;
        let mut last_seq: u64 = initial_head.saturating_sub(initial_head.min(slots_u64));

        println!(
            "[+] Attached read-only SHM reader to {} ({} bytes, {} slots, head={}, seq={})",
            VORTEX_SHM_NAME,
            reader.len,
            slots,
            initial_head,
            last_seq
        );

        loop {
            let current_head = reader.head();
            if current_head > last_seq {
                let lag = current_head - last_seq;
                if lag > slots_u64 {
                    let skipped = lag - slots_u64;
                    eprintln!(
                        "[WARN] SHM ring overrun: skipped {} overwrote entries (head={}, seq={})",
                        skipped, current_head, last_seq
                    );
                    last_seq = current_head - slots_u64;
                }

                while last_seq < current_head {
                    let slot = (last_seq % slots_u64) as usize;
                    match reader.read_slot(slot) {
                        Ok(frame) => {
                            println!(
                                "[SHM Watcher seq={} slot={}] pkts={} drops={} bytes={} flags={}",
                                last_seq,
                                slot,
                                frame.total_packets,
                                frame.dropped_packets,
                                frame.total_bytes,
                                frame.state_flags
                            );
                            self.packet_counter.store(frame.total_packets, Ordering::Relaxed);
                        }
                        Err(e) => {
                            eprintln!("[WARN] SHM seq={} slot={} read error: {}", last_seq, slot, e);
                        }
                    }
                    last_seq += 1;
                }
            }

            tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;
        }
    }

    pub async fn run_metrics_watcher_loop(&mut self) -> Result<(), &'static str> {
        if self.shm_mode {
            return self.run_shm_watcher_loop().await;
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
