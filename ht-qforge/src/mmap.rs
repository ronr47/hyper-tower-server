use std::fs::File;
use std::ops::Deref;
use std::os::unix::io::AsRawFd;
use std::path::Path;

/// Zero-copy read-only memory-mapped file backed by Linux `mmap` with RAII `munmap`.
pub struct MmapFile {
    ptr: *mut u8,
    len: usize,
}

impl MmapFile {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("open {}: {}", path.display(), e))?;
        let meta = file
            .metadata()
            .map_err(|e| format!("stat {}: {}", path.display(), e))?;
        if !meta.is_file() {
            return Err(format!("{} is not a regular file", path.display()));
        }
        let len = meta.len() as usize;
        if len == 0 {
            return Err("file is empty (0 bytes)".into());
        }

        #[cfg(target_os = "linux")]
        unsafe {
            const PROT_READ: i32 = 0x1;
            const MAP_PRIVATE: i32 = 0x02;
            let addr = libc_mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ,
                MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            );
            if addr == usize::MAX as *mut std::ffi::c_void {
                return Err(format!(
                    "map {}: {}",
                    path.display(),
                    std::io::Error::last_os_error()
                ));
            }
            Ok(Self {
                ptr: addr as *mut u8,
                len,
            })
        }

        #[cfg(not(target_os = "linux"))]
        {
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            let mut boxed = bytes.into_boxed_slice();
            let ptr = boxed.as_mut_ptr();
            std::mem::forget(boxed);
            Ok(Self { ptr, len })
        }
    }
}

impl Deref for MmapFile {
    type Target = [u8];

    #[inline(always)]
    fn deref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for MmapFile {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        unsafe {
            let _ = libc_munmap(self.ptr as *mut std::ffi::c_void, self.len);
        }
        #[cfg(not(target_os = "linux"))]
        unsafe {
            let _ = Box::from_raw(std::slice::from_raw_parts_mut(self.ptr, self.len));
        }
    }
}

#[cfg(target_os = "linux")]
extern "C" {
    #[link_name = "mmap"]
    fn libc_mmap(
        addr: *mut std::ffi::c_void,
        len: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: isize,
    ) -> *mut std::ffi::c_void;

    #[link_name = "munmap"]
    fn libc_munmap(addr: *mut std::ffi::c_void, len: usize) -> i32;
}
