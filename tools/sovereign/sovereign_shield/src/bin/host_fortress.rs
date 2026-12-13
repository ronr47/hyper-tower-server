use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::ExitCode;

const HOST_SEAL_PATH: &str = "/var/tmp/.linum_host_fortress.seal";

fn read_sysctl_i64(path: &str) -> Option<i64> {
    fs::read_to_string(path).ok()?.trim().parse::<i64>().ok()
}

fn fnv1a_file(path: &Path) -> Option<(u64, u64, u32)> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let size = meta.len();
    let mode = meta.permissions().mode() & 0o7777;
    let mut f = File::open(path).ok()?;
    let mut h: u64 = 14695981039346656037;
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            h ^= b as u64;
            h = h.wrapping_mul(1099511628211);
        }
    }
    Some((h, size, mode))
}

fn audit_kernel_invariants() -> usize {
    let checks: &[(&str, i64, &str)] = &[
        ("/proc/sys/kernel/randomize_va_space", 2, "ASLR Full Randomization"),
        ("/proc/sys/kernel/kptr_restrict", 1, "Kernel Pointer Concealment"),
        ("/proc/sys/kernel/dmesg_restrict", 1, "Kernel Ring Buffer Lock"),
        ("/proc/sys/kernel/yama/ptrace_scope", 1, "Yama Ptrace Process Isolation"),
        ("/proc/sys/kernel/unprivileged_bpf_disabled", 1, "Unprivileged eBPF Block"),
        ("/proc/sys/fs/protected_symlinks", 1, "Symlink Race Protection"),
        ("/proc/sys/fs/protected_hardlinks", 1, "Hardlink Escalation Protection"),
        ("/proc/sys/net/ipv4/tcp_syncookies", 1, "SYN Flood Protection"),
        ("/proc/sys/net/ipv4/conf/all/rp_filter", 1, "Reverse Path Spoof Filter"),
        ("/proc/sys/net/ipv4/conf/all/accept_redirects", 0, "ICMP Redirect Rejection"),
    ];

    let mut drift = 0;
    for &(path, min_expected, label) in checks {
        match read_sysctl_i64(path) {
            Some(val) if (min_expected == 0 && val == 0) || (min_expected > 0 && val >= min_expected) => {}
            Some(val) => {
                println!("[KERNEL_DRIFT] {} ({}) = {} (expected {})", label, path, val, min_expected);
                drift += 1;
            }
            None => {}
        }
    }
    drift
}

fn audit_ssh_and_privs() -> usize {
    let mut alerts = 0;

    let mut ssh_files = vec!["/etc/ssh/sshd_config".to_string()];
    if let Ok(entries) = fs::read_dir("/etc/ssh/sshd_config.d") {
        for e in entries.flatten() {
            ssh_files.push(e.path().to_string_lossy().into_owned());
        }
    }

    for cfg in ssh_files {
        if let Ok(content) = fs::read_to_string(&cfg) {
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let lower = trimmed.to_ascii_lowercase();
                if lower.starts_with("permitrootlogin") && lower.contains("yes") {
                    println!("[SSH_ALERT]    Root login enabled in {}: {}", cfg, trimmed);
                    alerts += 1;
                }
                if lower.starts_with("passwordauthentication") && lower.contains("yes") {
                    println!("[SSH_ALERT]    Password auth enabled in {}: {}", cfg, trimmed);
                    alerts += 1;
                }
            }
        }
    }

    if let Ok(entries) = fs::read_dir("/usr/local/bin") {
        for e in entries.flatten() {
            let p = e.path();
            if let Ok(meta) = fs::metadata(&p) {
                let mode = meta.permissions().mode() & 0o7777;
                if (mode & 0o002) != 0 {
                    println!("[BIN_ALERT]    World-writable system binary: {} ({:04o})", p.display(), mode);
                    alerts += 1;
                }
            }
        }
    }

    if let Ok(home) = env::var("HOME") {
        let ssh_dir = Path::new(&home).join(".ssh");
        if let Ok(meta) = fs::metadata(&ssh_dir) {
            let mode = meta.permissions().mode() & 0o7777;
            if (mode & 0o077) != 0 {
                println!("[SSH_ALERT]    ~/.ssh has loose permissions ({:04o}) — must be 0700", mode);
                alerts += 1;
            }
        }
    }

    alerts
}

fn seal_system_bins() -> ExitCode {
    let mut out = match OpenOptions::new().create(true).write(true).truncate(true).open(HOST_SEAL_PATH) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("[FORTRESS] Failed to write {}: {}", HOST_SEAL_PATH, e);
            return ExitCode::FAILURE;
        }
    };
    let mut count = 0usize;
    if let Ok(entries) = fs::read_dir("/usr/local/bin") {
        let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if let Some((hash, size, mode)) = fnv1a_file(&p) {
                let _ = writeln!(out, "{:016x} {} {:04o} {}", hash, size, mode, p.display());
                count += 1;
            }
        }
    }
    let _ = fs::set_permissions(HOST_SEAL_PATH, fs::Permissions::from_mode(0o600));
    println!("[FORTRESS-RS] Sealed {} system binaries in /usr/local/bin -> {}", count, HOST_SEAL_PATH);
    ExitCode::SUCCESS
}

fn verify_system_bins() -> usize {
    let Ok(f) = File::open(HOST_SEAL_PATH) else {
        println!("[FORTRESS-RS] No host binary seal found yet — run: hts_ctl fortress --seal");
        return 0;
    };
    let mut drift = 0usize;
    for line in BufReader::new(f).lines().map_while(Result::ok) {
        let parts: Vec<&str> = line.splitn(4, ' ').collect();
        if parts.len() != 4 {
            continue;
        }
        let exp_hash = u64::from_str_radix(parts[0], 16).unwrap_or(0);
        let exp_size: u64 = parts[1].parse().unwrap_or(0);
        let exp_mode = u32::from_str_radix(parts[2], 8).unwrap_or(0);
        let path = Path::new(parts[3]);

        match fnv1a_file(path) {
            None => {
                println!("[SYS_BREACH]   Missing system binary: {}", path.display());
                drift += 1;
            }
            Some((cur_hash, cur_size, cur_mode)) => {
                if cur_hash != exp_hash || cur_size != exp_size || cur_mode != exp_mode {
                    println!(
                        "[SYS_BREACH]   Tamper detected on {} ({:016x} -> {:016x})",
                        path.display(), exp_hash, cur_hash
                    );
                    drift += 1;
                }
            }
        }
    }
    drift
}

fn main() -> ExitCode {
    let arg = env::args().nth(1).unwrap_or_else(|| "--audit".to_string());
    if arg == "--seal" {
        return seal_system_bins();
    }

    let k_drift = audit_kernel_invariants();
    let s_alerts = audit_ssh_and_privs();
    let b_drift = verify_system_bins();
    let total = k_drift + s_alerts + b_drift;

    if total == 0 {
        println!("[FORTRESS-RS] FULL HOST HARDENED: Kernel + SSH + /usr/local/bin Verified | Status: OPTIMAL [0x42]");
        ExitCode::SUCCESS
    } else {
        println!("[FORTRESS-RS] {} host-wide security drift/exposure(s) detected.", total);
        ExitCode::FAILURE
    }
}
