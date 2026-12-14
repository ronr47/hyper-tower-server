use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, CStr};
use std::fs;

pub struct SiliconTopo {
    pub hostname: String,
    pub logical_cpus: usize,
    pub physical_cores: usize,
    pub core_siblings: BTreeMap<usize, Vec<usize>>,
    pub ram_total_gb: usize,
    pub ram_avail_gb: usize,
    pub shm_avail_mb: usize,
}

impl SiliconTopo {
    pub fn probe() -> Self {
        let hostname = fs::read_to_string("/etc/hostname")
            .unwrap_or_else(|_| "hyper-tower".into())
            .trim()
            .to_string();

        // Every CPU of the machine, even if this process may only use some of them.
        let mut cpus = fs::read_to_string("/sys/devices/system/cpu/online")
            .map(|s| parse_cpu_list(&s))
            .unwrap_or_default();
        if cpus.is_empty() {
            cpus = (0..std::thread::available_parallelism().map_or(1, |n| n.get())).collect();
        }
        let logical_cpus = cpus.len();

        // A core is known by its first thread. Core ids repeat on each socket.
        let mut core_siblings: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for cpu in cpus {
            let path = format!(
                "/sys/devices/system/cpu/cpu{}/topology/thread_siblings_list",
                cpu
            );
            let first = fs::read_to_string(path)
                .ok()
                .and_then(|s| parse_cpu_list(&s).first().copied())
                .unwrap_or(cpu);
            core_siblings.entry(first).or_default().push(cpu);
        }
        let physical_cores = core_siblings.len();

        let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let ram_total_kb = parse_meminfo_kb(&meminfo, "MemTotal:");
        let ram_avail_kb = parse_meminfo_kb(&meminfo, "MemAvailable:");

        let ram_total_gb = ram_total_kb / (1024 * 1024);
        let ram_avail_gb = ram_avail_kb / (1024 * 1024);
        let shm_avail_mb = free_bytes(c"/dev/shm").unwrap_or(0) / (1024 * 1024);

        Self {
            hostname,
            logical_cpus,
            physical_cores,
            core_siblings,
            ram_total_gb,
            ram_avail_gb,
            shm_avail_mb,
        }
    }
}

/// Reads a kernel CPU list such as `0-3,8`.
fn parse_cpu_list(list: &str) -> Vec<usize> {
    let range = |part: &str| {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        Some(first.parse::<usize>().ok()?..=last.parse().ok()?)
    };
    list.trim().split(',').filter_map(range).flatten().collect()
}

/// The room left for this user in the file system at `path`.
fn free_bytes(path: &CStr) -> Option<usize> {
    extern "C" {
        fn statvfs(path: *const c_char, out: *mut [u64; 32]) -> c_int;
    }
    // On 64-bit Linux the struct starts with eight-byte fields: block size, fragment size,
    // blocks, free blocks, and free blocks for this user. It is 112 bytes, so it fits.
    let mut out = [0u64; 32];
    // SAFETY: both pointers are valid for the call, and `out` is larger than the struct.
    let ok = cfg!(all(target_os = "linux", target_pointer_width = "64"))
        && unsafe { statvfs(path.as_ptr(), &mut out) } == 0;
    ok.then(|| (out[1] * out[4]) as usize)
}

fn parse_meminfo_kb(meminfo: &str, key: &str) -> usize {
    meminfo
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cpu_lists() {
        assert_eq!(parse_cpu_list("0-3,8\n"), [0, 1, 2, 3, 8]);
        assert_eq!(parse_cpu_list("5\n"), [5]);
        assert!(parse_cpu_list("\n").is_empty());
    }
}
