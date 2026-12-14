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
