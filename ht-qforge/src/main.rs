mod elf;
mod mmap;
mod x86;

use elf::analyze_elf;
use mmap::MmapFile;
use std::env;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

/// 64-byte cache-line-aligned slot to prevent L1 false sharing during multi-core probes.
#[repr(align(64))]
struct AlignedCoreSlot {
    min_cycles: AtomicU64,
}

impl AlignedCoreSlot {
    const fn new() -> Self {
        Self {
            min_cycles: AtomicU64::new(u64::MAX),
        }
    }
}

#[inline(always)]
fn read_cycles() -> u64 {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        use std::arch::x86_64::{_mm_lfence, _rdtsc};
        // The fences stop the CPU from reading its clock before earlier work is done.
        _mm_lfence();
        let ticks = _rdtsc();
        _mm_lfence();
        ticks
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        0
    }
}

/// One bit for each CPU.
type CpuMask = [u64; 16];

extern "C" {
    fn sched_getaffinity(pid: i32, size: usize, mask: *mut CpuMask) -> i32;
    fn sched_setaffinity(pid: i32, size: usize, mask: *const CpuMask) -> i32;
}

/// The CPUs that this process may use, which `taskset` can limit.
fn allowed_cpus() -> Vec<usize> {
    let mut mask: CpuMask = [0; 16];
    // SAFETY: the mask outlives the call, and its size is the one passed.
    if unsafe { sched_getaffinity(0, std::mem::size_of::<CpuMask>(), &mut mask) } < 0 {
        return Vec::new();
    }
    let allowed = |cpu: &usize| mask[cpu / 64] >> (cpu % 64) & 1 == 1;
    (0..mask.len() * 64).filter(allowed).collect()
}

/// Keeps the calling thread on one CPU.
fn pin_to_cpu(cpu: usize) -> bool {
    let mut mask: CpuMask = [0; 16];
    mask[cpu / 64] = 1 << (cpu % 64);
    // SAFETY: as above.
    unsafe { sched_setaffinity(0, std::mem::size_of::<CpuMask>(), &mask) == 0 }
}

/// The fewest clock ticks each CPU needed for 32 multiply-adds in a row.
fn probe_cores() -> Vec<(usize, u64)> {
    let cpus = allowed_cpus();
    let slots: Vec<AlignedCoreSlot> = cpus.iter().map(|_| AlignedCoreSlot::new()).collect();
    thread::scope(|s| {
        for (&cpu, slot) in cpus.iter().zip(&slots) {
            s.spawn(move || {
                if !pin_to_cpu(cpu) {
                    return;
                }
                let mut best = u64::MAX;
                let mut acc = cpu as u64 + 1;
                for _ in 0..4096 {
                    let t0 = read_cycles();
                    for _ in 0..32 {
                        acc = acc.wrapping_mul(6364136223846793005).wrapping_add(1);
                        // SAFETY: no instructions. It hides the value from the compiler,
                        // which would otherwise fold all 32 steps into one.
                        unsafe { std::arch::asm!("/* {0} */", inout(reg) acc, options(nomem, nostack, preserves_flags)) };
                    }
                    let delta = read_cycles().saturating_sub(t0);
                    if delta > 0 && delta < best {
                        best = delta;
                    }
                }
                std::hint::black_box(acc);
                slot.min_cycles.store(best, Ordering::Relaxed);
            });
        }
    });
    let ticks = slots.iter().map(|s| s.min_cycles.load(Ordering::Relaxed));
    cpus.into_iter()
        .zip(ticks)
        .filter(|&(_, t)| t != u64::MAX)
        .collect()
}

fn shorten(name: &str, width: usize) -> String {
    if name.chars().count() <= width {
        return name.to_string();
    }
    let start: String = name.chars().take(width - 1).collect();
    start + "…"
}

fn format_bytes(b: u64) -> String {
    if b >= 1024 * 1024 {
        format!("{:.2} MB", b as f64 / (1024.0 * 1024.0))
    } else if b >= 1024 {
        format!("{:.1} KB", b as f64 / 1024.0)
    } else {
        format!("{} B", b)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let target = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "det-topo-evo/target/release/det-topo-evo".to_string());
    if target == "--help" || target == "-h" {
        println!("usage: ht-qforge <path/to/elf-binary>");
        return ExitCode::SUCCESS;
    }
    let path = Path::new(&target);
    let mapped = match MmapFile::open(path) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("ht-qforge: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let total_size = mapped.len() as u64;
    let report = match analyze_elf(&mapped) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("ht-qforge: ELF parse error: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let cores = probe_cores();
    let bin_name = path.file_name().and_then(|n| n.to_str()).unwrap_or(&target);
    println!(
        "HT-QFORGE :: bin={} :: size={} :: arch={} :: AVX={:.1}% (VEX:{} EVEX:{})",
        bin_name,
        format_bytes(total_size),
        report.machine,
        report.simd.density_pct,
        report.simd.vex,
        report.simd.evex
    );
    println!("--------------------------------------------------------------------------------");
    let text_size = report
        .sections
        .iter()
        .find(|s| s.name == ".text")
        .map(|s| s.size)
        .unwrap_or(1);
    for sec in report.sections.iter().take(5) {
        let pct = (sec.size as f64 / total_size.max(1) as f64) * 100.0;
        let filled = ((pct / 100.0) * 20.0).round() as usize;
        let bar: String = (0..20)
            .map(|i| if i < filled.min(20) { '█' } else { '░' })
            .collect();
        println!(
            "SECTION  {:<17} [{}] {:>10} ({:>5.1}%)",
            shorten(&sec.name, 17),
            bar,
            format_bytes(sec.size),
            pct
        );
    }
    println!("--------------------------------------------------------------------------------");
    if report.top_symbols.is_empty() {
        println!("SYMBOLS  (stripped release binary — run on unstripped/debug for symbol map)");
    } else {
        println!("HEAVIEST FUNCTIONS (share of .text):");
        for (i, sym) in report.top_symbols.iter().enumerate() {
            let pct = (sym.size as f64 / text_size.max(1) as f64) * 100.0;
            let disp = shorten(&sym.name, 48);
            println!(
                "  {}. {:<48} {:>9} ({:>4.1}%)",
                i + 1,
                disp,
                format_bytes(sym.size),
                pct
            );
        }
    }
    println!("--------------------------------------------------------------------------------");
    print!(
        "CORE PROBE (fewest RDTSC ticks for 32 multiply-adds, {} cores):\n ",
        cores.len()
    );
    for (cpu, ticks) in cores {
        print!(" C{:02}:{}", cpu, ticks);
    }
    println!();
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use elf::demangle_rust;

    #[test]
    fn demangles_legacy_rust_symbols() {
        let raw = "_ZN12det_topo_evo6solver11evolve_step17h9a8b7c6d5e4f3a2bE";
        assert_eq!(demangle_rust(raw), "det_topo_evo::solver::evolve_step");
    }

    #[test]
    fn self_inspects_own_test_binary_via_mmap() {
        let exe = env::current_exe().expect("current test binary path");
        let mapped = MmapFile::open(&exe).expect("mmap self");
        let report = analyze_elf(&mapped).expect("parse own ELF64");
        assert!(!report.sections.is_empty());
        assert!(report.sections.iter().any(|s| s.name == ".text"));
    }

    #[test]
    fn rejects_corrupt_or_truncated_bytes_safely() {
        assert!(analyze_elf(b"not-an-elf").is_err());
        assert!(analyze_elf(b"\x7fELF\x02truncated").is_err());
    }

    #[test]
    fn damaged_files_never_crash_it() {
        let good = std::fs::read("/proc/self/exe").unwrap();
        let field = |at: usize| u64::from_le_bytes(good[at..at + 8].try_into().unwrap()) as usize;
        let (table, count) = (field(40), good[60] as usize);
        // Every field of every section header, and of the file header, with extreme values.
        let mut bytes = good.clone();
        // An unknown machine, so that the code is not scanned each time.
        bytes[18] = 0;
        for at in (24..64)
            .step_by(4)
            .chain((table..table + count * 64).step_by(4))
        {
            for value in [0u32, 1, 0x7FFF_FFFF, u32::MAX] {
                bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
                let headers = [&bytes[..64], &bytes[table..]].concat();
                let _ = analyze_elf(&headers);
                if at < table + 2 * 64 || value == u32::MAX {
                    let _ = analyze_elf(&bytes);
                }
                bytes[at..at + 4].copy_from_slice(&good[at..at + 4]);
            }
        }
        assert!(analyze_elf(&bytes).is_ok());
    }

    #[test]
    fn names_cannot_control_the_terminal() {
        let mut bytes = std::fs::read("/proc/self/exe").unwrap();
        let at = bytes.windows(7).rposition(|w| w == b"\0.text\0").unwrap();
        bytes[at + 1..at + 6].copy_from_slice(b"\x1b[2J\x07");
        let names: Vec<String> = analyze_elf(&bytes)
            .unwrap()
            .sections
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert!(
            names.iter().any(|n| n == "\u{FFFD}[2J\u{FFFD}"),
            "{names:?}"
        );
        assert!(!names.iter().any(|n| n.contains(char::is_control)));
    }

    #[test]
    fn cache_line_slots_have_64_byte_alignment() {
        assert_eq!(std::mem::align_of::<AlignedCoreSlot>(), 64);
    }
}
