// MODE: Deterministic Memory Safety.
#![allow(dead_code)]

use std::io;
use std::mem;
use std::ptr::{self, read_unaligned};
use std::sync::atomic::{fence, AtomicU64, Ordering};

use super::{NetworkMetricFrame, VORTEX_HEADER_BYTES, VORTEX_MAGIC};

pub struct VortexShmReader {
    ptr: *const u8,
    pub len: usize,
    data_offset: usize,
    stride: usize,
    capacity: usize,
}

fn copy_shm_name_stack(name: &str) -> io::Result<[u8; 128]> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() >= 128 || bytes.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid SHM name"));
    }
    let mut buf = [0u8; 128];
    buf[..bytes.len()].copy_from_slice(bytes);
    Ok(buf)
}

impl VortexShmReader {
    pub fn open(name: &str, stride: usize) -> io::Result<Self> {
        if stride < mem::size_of::<NetworkMetricFrame>() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "stride smaller than NetworkMetricFrame",
            ));
        }

        let cname = copy_shm_name_stack(name)?;
        let fd = unsafe { libc::shm_open(cname.as_ptr() as *const libc::c_char, libc::O_RDONLY, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }

        let mut st: libc::stat = unsafe { mem::zeroed() };
        let rc = unsafe { libc::fstat(fd, &mut st) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(err);
        }

        if st.st_size < VORTEX_HEADER_BYTES as i64 {
            unsafe { libc::close(fd) };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "SHM object smaller than ring header",
            ));
        }

        let len = usize::try_from(st.st_size)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "SHM size overflows usize"))?;

        let mapped = unsafe {
            libc::mmap(ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd, 0)
        };
        unsafe { libc::close(fd) };

        if mapped == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }

        let base = mapped as *const u8;
        let magic = unsafe { ptr::read_unaligned(base as *const u32) };
        let cap_u32 = unsafe { ptr::read_unaligned(base.add(4) as *const u32) };
        fence(Ordering::Acquire);

        if magic != VORTEX_MAGIC {
            unsafe { libc::munmap(mapped, len) };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected SHM ring magic",
            ));
        }

        let available_slots = (len - VORTEX_HEADER_BYTES) / stride;
        let capacity = if cap_u32 > 0 {
            (cap_u32 as usize).min(available_slots)
        } else {
            available_slots
        };

        Ok(Self {
            ptr: base,
            len,
            data_offset: VORTEX_HEADER_BYTES,
            stride,
            capacity,
        })
    }

    pub fn head(&self) -> u64 {
        if self.len < 16 {
            return 0;
        }
        let atomic_head = unsafe { &*(self.ptr.add(8) as *const AtomicU64) };
        atomic_head.load(Ordering::Acquire)
    }

    pub fn slot_count(&self) -> usize {
        self.capacity
    }

    pub fn read_slot(&self, slot_index: usize) -> io::Result<NetworkMetricFrame> {
        let rel_offset = slot_index
            .checked_mul(self.stride)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "slot offset overflow"))?;
        let offset = self
            .data_offset
            .checked_add(rel_offset)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "header + slot overflow"))?;
        let end = offset
            .checked_add(mem::size_of::<NetworkMetricFrame>())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "slot end overflow"))?;

        if end > self.len {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "slot read exceeds mapped SHM length",
            ));
        }

        fence(Ordering::Acquire);
        let src_ptr = unsafe { self.ptr.add(offset) as *const NetworkMetricFrame };
        let frame = unsafe { read_unaligned(src_ptr) };
        fence(Ordering::Acquire);
        Ok(frame)
    }
}

impl Drop for VortexShmReader {
    fn drop(&mut self) {
        if !self.ptr.is_null() && self.len > 0 {
            unsafe {
                libc::munmap(self.ptr as *mut libc::c_void, self.len);
            }
            self.ptr = ptr::null();
            self.len = 0;
        }
    }
}

unsafe impl Send for VortexShmReader {}
unsafe impl Sync for VortexShmReader {}

/// Writer side of the ring, for tests. Layout: magic u32, capacity u32, head u64, slots.
#[cfg(test)]
pub mod testing {
    use super::*;
    use std::ffi::CString;
    use std::ptr::write_volatile;
    use std::sync::atomic::AtomicU32;

    pub const STRIDE: usize = mem::size_of::<NetworkMetricFrame>();

    pub struct Ring {
        pub name: String,
        pub base: *mut u8,
        pub len: usize,
        capacity: u64,
    }

    unsafe impl Send for Ring {}
    unsafe impl Sync for Ring {}

    impl Ring {
        /// `slots` sizes the object; `capacity` is what the header claims.
        pub fn new(slots: usize, capacity: u32) -> Ring {
            static N: AtomicU32 = AtomicU32::new(0);
            let name = format!("/nm_test_{}_{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
            Ring::create(name, VORTEX_HEADER_BYTES + slots * STRIDE, VORTEX_MAGIC, capacity)
        }

        pub fn create(name: String, len: usize, magic: u32, capacity: u32) -> Ring {
            let c = CString::new(name.as_str()).unwrap();
            unsafe {
                let fd = libc::shm_open(c.as_ptr(), libc::O_CREAT | libc::O_EXCL | libc::O_RDWR, 0o600);
                assert!(fd >= 0, "{}", io::Error::last_os_error());
                assert_eq!(libc::ftruncate(fd, len as i64), 0);
                // At least one page, so a tiny object can still be given a header.
                let prot = libc::PROT_READ | libc::PROT_WRITE;
                let base = libc::mmap(ptr::null_mut(), len.max(4096), prot, libc::MAP_SHARED, fd, 0);
                libc::close(fd);
                assert_ne!(base, libc::MAP_FAILED);
                let base = base as *mut u8;
                if len > 0 {
                    (base as *mut u32).write(magic);
                    (base.add(4) as *mut u32).write(capacity);
                }
                Ring { name, base, len, capacity: capacity as u64 }
            }
        }

        pub fn recreate(&self) -> Ring {
            let c = CString::new(self.name.as_str()).unwrap();
            assert_eq!(unsafe { libc::shm_unlink(c.as_ptr()) }, 0);
            Ring::create(self.name.clone(), self.len, VORTEX_MAGIC, self.capacity as u32)
        }

        pub fn head(&self) -> &AtomicU64 {
            unsafe { &*(self.base.add(8) as *const AtomicU64) }
        }

        /// Same values as shm_arena_bridge.c, so a frame can be checked against its sequence.
        pub fn frame(seq: u64) -> NetworkMetricFrame {
            let total_packets = (seq + 1) * 64;
            NetworkMetricFrame { total_packets, dropped_packets: 0, total_bytes: total_packets * 1500, state_flags: 1 }
        }

        pub fn fill(&self, seq: u64) {
            let i = (seq % self.capacity) as usize;
            assert!(VORTEX_HEADER_BYTES + (i + 1) * STRIDE <= self.len);
            let f = Self::frame(seq);
            unsafe {
                let p = self.base.add(VORTEX_HEADER_BYTES + i * STRIDE) as *mut u64;
                for (k, v) in [f.total_packets, f.dropped_packets, f.total_bytes, f.state_flags].into_iter().enumerate() {
                    write_volatile(p.add(k), v);
                }
            }
        }

        /// Correct order for a single writer: fill the slot, then publish it.
        pub fn publish(&self) {
            let seq = self.head().load(Ordering::Relaxed);
            self.fill(seq);
            self.head().store(seq + 1, Ordering::Release);
        }

        /// The first half of a push in shm_arena_bridge.c: the head moves before the data is there.
        pub fn claim_like_bridge(&self) -> u64 {
            self.head().fetch_add(1, Ordering::AcqRel)
        }
    }

    impl Drop for Ring {
        fn drop(&mut self) {
            let c = CString::new(self.name.as_str()).unwrap();
            unsafe {
                libc::munmap(self.base as *mut libc::c_void, self.len.max(4096));
                libc::shm_unlink(c.as_ptr());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{Ring, STRIDE};
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn same(a: &NetworkMetricFrame, b: &NetworkMetricFrame) -> bool {
        (a.total_packets, a.dropped_packets, a.total_bytes, a.state_flags)
            == (b.total_packets, b.dropped_packets, b.total_bytes, b.state_flags)
    }

    fn kind(r: io::Result<VortexShmReader>) -> io::ErrorKind {
        match r {
            Ok(_) => panic!("opened"),
            Err(e) => e.kind(),
        }
    }

    /// A reader on the writer's own mapping. Thread sanitizers track virtual addresses, so they
    /// cannot see a race between two mappings of the same memory.
    fn reader_on_same_mapping(ring: &Ring, capacity: usize) -> mem::ManuallyDrop<VortexShmReader> {
        mem::ManuallyDrop::new(VortexShmReader {
            ptr: ring.base,
            len: ring.len,
            data_offset: VORTEX_HEADER_BYTES,
            stride: STRIDE,
            capacity,
        })
    }

    #[test]
    fn bad_names_and_strides_are_refused() {
        for name in ["", "/a\0b", &format!("/{}", "x".repeat(127))] {
            assert_eq!(kind(VortexShmReader::open(name, STRIDE)), io::ErrorKind::InvalidInput);
        }
        let ring = Ring::new(1, 1);
        assert_eq!(kind(VortexShmReader::open(&ring.name, STRIDE - 1)), io::ErrorKind::InvalidInput);
        assert_eq!(kind(VortexShmReader::open("/nm_test_missing", STRIDE)), io::ErrorKind::NotFound);
    }

    #[test]
    fn objects_that_are_not_rings_are_refused() {
        for (i, (len, magic)) in [(0, 0), (15, VORTEX_MAGIC), (16, 0), (48, VORTEX_MAGIC.swap_bytes())].into_iter().enumerate() {
            let ring = Ring::create(format!("/nm_test_bad_{}_{i}", std::process::id()), len, magic, 1);
            assert_eq!(kind(VortexShmReader::open(&ring.name, STRIDE)), io::ErrorKind::InvalidData, "{len}");
        }
    }

    #[test]
    fn capacity_never_exceeds_the_mapped_memory() {
        for (slots, claimed, want) in [(0, 8, 0), (4, 4, 4), (4, 2, 2), (4, 0, 4), (4, u32::MAX, 4)] {
            let ring = Ring::new(slots, claimed);
            let r = VortexShmReader::open(&ring.name, STRIDE).unwrap();
            assert_eq!(r.slot_count(), want, "{slots} slots, header says {claimed}");
        }
        let name = format!("/nm_test_part_{}", std::process::id());
        let ring = Ring::create(name, VORTEX_HEADER_BYTES + 3 * STRIDE - 1, VORTEX_MAGIC, 8);
        assert_eq!(VortexShmReader::open(&ring.name, STRIDE).unwrap().slot_count(), 2);
    }

    #[test]
    fn slots_read_back_exactly_and_stop_at_the_end() {
        let ring = Ring::new(4, 4);
        let r = VortexShmReader::open(&ring.name, STRIDE).unwrap();
        assert_eq!(r.head(), 0);
        (0..4).for_each(|_| ring.publish());
        assert_eq!(r.head(), 4);
        for i in 0..4 {
            assert!(same(&r.read_slot(i).unwrap(), &Ring::frame(i as u64)));
        }
        for i in [4, usize::MAX / STRIDE, usize::MAX] {
            assert!(r.read_slot(i).is_err(), "{i}");
        }
        ring.publish();
        assert!(same(&r.read_slot(0).unwrap(), &Ring::frame(4)), "a lap replaces the oldest slot");
    }

    /// Sound as long as the writer fills before it publishes and never laps a reader.
    fn stream(readers: usize, open: impl Fn(&Ring) -> mem::ManuallyDrop<VortexShmReader> + Sync) {
        const CAP: u64 = 8;
        const COUNT: u64 = 20_000;
        let ring = Ring::new(CAP as usize, CAP as u32);
        let done: Vec<AtomicU64> = (0..readers).map(|_| AtomicU64::new(0)).collect();
        std::thread::scope(|s| {
            for d in &done {
                let (ring, open) = (&ring, &open);
                s.spawn(move || {
                    let r = open(ring);
                    for seq in 0..COUNT {
                        while r.head() <= seq {
                            std::thread::yield_now();
                        }
                        let f = r.read_slot((seq % CAP) as usize).unwrap();
                        // Let the writer finish even if this assertion is about to fail.
                        d.store(if same(&f, &Ring::frame(seq)) { seq + 1 } else { COUNT }, Ordering::Release);
                        assert!(same(&f, &Ring::frame(seq)), "seq {seq}: {f:?}");
                    }
                });
            }
            for seq in 0..COUNT {
                while done.iter().any(|d| d.load(Ordering::Acquire) + CAP <= seq) {
                    std::thread::yield_now();
                }
                ring.publish();
            }
        });
    }

    #[test]
    fn concurrent_readers_see_every_frame_intact() {
        stream(3, |ring| mem::ManuallyDrop::new(VortexShmReader::open(&ring.name, STRIDE).unwrap()));
    }

    #[test]
    fn concurrent_readers_on_one_mapping() {
        stream(3, |ring| reader_on_same_mapping(ring, 8));
    }

    // ---- known races, kept as reproducers: cargo test -- --ignored known_bug ----

    #[test]
    #[ignore = "known bug: shm_arena_bridge.c advances the head before it writes the slot"]
    fn known_bug_head_exposes_a_slot_that_is_not_written_yet() {
        let ring = Ring::new(4, 4);
        let r = VortexShmReader::open(&ring.name, STRIDE).unwrap();
        let seq = ring.claim_like_bridge();
        // The writer is preempted here. The watcher reads every slot below the head, once.
        assert!(r.head() > seq);
        let f = r.read_slot(seq as usize).unwrap();
        ring.fill(seq);
        assert!(same(&f, &Ring::frame(seq)), "accepted an unwritten frame: {f:?}");
    }

    #[test]
    #[ignore = "known bug: read_slot cannot tell that the slot was overwritten while it was read"]
    fn known_bug_lapped_reader_accepts_the_wrong_frame() {
        const CAP: u64 = 4;
        let ring = Ring::new(CAP as usize, CAP as u32);
        let stop = AtomicBool::new(false);
        let (mut wrong, mut torn, mut read) = (0u64, 0u64, 0u64);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let seq = ring.claim_like_bridge();
                    ring.fill(seq);
                }
            });
            let r = VortexShmReader::open(&ring.name, STRIDE).unwrap();
            let start = std::time::Instant::now();
            while start.elapsed().as_millis() < 500 {
                let head = r.head();
                // The same window the watcher reads after it skips ahead.
                for seq in head.saturating_sub(CAP)..head {
                    let f = r.read_slot((seq % CAP) as usize).unwrap();
                    read += 1;
                    wrong += u64::from(!same(&f, &Ring::frame(seq)));
                    torn += u64::from(f.total_bytes != f.total_packets * 1500);
                }
            }
            stop.store(true, Ordering::Relaxed);
        });
        assert_eq!((wrong, torn), (0, 0), "of {read} reads: {wrong} wrong frame, {torn} torn");
    }
}
