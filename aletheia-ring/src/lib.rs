use core::sync::atomic::{AtomicU64, Ordering};

pub const RING_CAPACITY: usize = 1024;
pub const RING_MASK: usize = RING_CAPACITY - 1;
pub const HEADER_SIZE: usize = 128;
pub const SLOT_SIZE: usize = 64;

#[repr(u32)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BackendId {
    VulkanQwen3_8B = 1,
    OpenVinoQwen25_1_5B = 2,
}

#[repr(C, align(64))]
pub struct RingHeader {
    pub head: AtomicU64,
    pub _pad_head: [u8; 56],
    pub tail: AtomicU64,
    pub _pad_tail: [u8; 56],
}

#[repr(C, align(64))]
#[derive(Copy, Clone, Debug)]
pub struct SlotFrame {
    pub seq: u64,
    pub timestamp_ns: u64,
    pub latency_us: u32,
    pub backend_id: u32,
    pub status_code: u32,
    pub _reserved: [u8; 36],
}

impl Default for SlotFrame {
    fn default() -> Self {
        Self {
            seq: 0,
            timestamp_ns: 0,
            latency_us: 0,
            backend_id: 0,
            status_code: 0,
            _reserved: [0u8; 36],
        }
    }
}

const _: () = assert!(core::mem::size_of::<RingHeader>() == HEADER_SIZE);
const _: () = assert!(core::mem::size_of::<SlotFrame>() == SLOT_SIZE);
const _: () = assert!(core::mem::align_of::<SlotFrame>() == 64);

pub struct RingWriter<'a> {
    head: &'a AtomicU64,
    tail: &'a AtomicU64,
    slots: &'a mut [SlotFrame; RING_CAPACITY],
    next_seq: u64,
    pub dropped_frames: u64,
}

impl<'a> RingWriter<'a> {
    #[inline]
    pub fn new(
        head: &'a AtomicU64,
        tail: &'a AtomicU64,
        slots: &'a mut [SlotFrame; RING_CAPACITY],
        start_seq: u64,
    ) -> Self {
        Self {
            head,
            tail,
            slots,
            next_seq: start_seq,
            dropped_frames: 0,
        }
    }

    #[inline]
    pub fn try_publish(
        &mut self,
        timestamp_ns: u64,
        latency_us: u32,
        backend: BackendId,
        status_code: u32,
    ) -> bool {
        let h = self.head.load(Ordering::Relaxed);
        let t = self.tail.load(Ordering::Acquire);

        if h.wrapping_sub(t) >= RING_CAPACITY as u64 {
            self.dropped_frames = self.dropped_frames.wrapping_add(1);
            return false;
        }

        let idx = (h as usize) & RING_MASK;
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);

        let slot = &mut self.slots[idx];
        slot.seq = seq;
        slot.timestamp_ns = timestamp_ns;
        slot.latency_us = latency_us;
        slot.backend_id = backend as u32;
        slot.status_code = status_code;

        self.head.store(h.wrapping_add(1), Ordering::Release);
        true
    }
}

/// Minimal C ABI entry point for zero-allocation shared-memory frame writes.
/// # Safety
/// `shm_base` must point to a valid mapped region of at least `128 + 1024 * 64` bytes
/// aligned to 64 bytes and remain valid for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn aletheia_ring_write(
    shm_base: *mut u8,
    seq: u64,
    timestamp_ns: u64,
    latency_us: u32,
    backend_id: u32,
    status_code: u32,
) -> i32 {
    if shm_base.is_null() {
        return -1;
    }

    let header_ptr = shm_base as *mut RingHeader;
    let head = &(*header_ptr).head;
    let tail = &(*header_ptr).tail;
    let slots_ptr = shm_base.add(HEADER_SIZE) as *mut SlotFrame;

    let h = head.load(Ordering::Relaxed);
    let t = tail.load(Ordering::Acquire);
    if h.wrapping_sub(t) >= RING_CAPACITY as u64 {
        return 1; // Ring full / contention
    }

    let idx = (h as usize) & RING_MASK;
    let slot = &mut *slots_ptr.add(idx);
    slot.seq = seq;
    slot.timestamp_ns = timestamp_ns;
    slot.latency_us = latency_us;
    slot.backend_id = backend_id;
    slot.status_code = status_code;

    head.store(h.wrapping_add(1), Ordering::Release);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_layout_and_write() {
        assert_eq!(core::mem::size_of::<SlotFrame>(), 64);
        assert_eq!(core::mem::align_of::<SlotFrame>(), 64);
        assert_eq!(core::mem::size_of::<RingHeader>(), 128);

        let head = AtomicU64::new(0);
        let tail = AtomicU64::new(0);
        let mut slots = [SlotFrame::default(); RING_CAPACITY];

        let mut writer = RingWriter::new(&head, &tail, &mut slots, 1);
        assert!(writer.try_publish(1_700_000_000_000, 420, BackendId::VulkanQwen3_8B, 0));
        assert_eq!(head.load(Ordering::Acquire), 1);
        assert_eq!(slots[0].seq, 1);
        assert_eq!(slots[0].latency_us, 420);
        assert_eq!(slots[0].backend_id, 1);
    }
}
pub mod bandit;
