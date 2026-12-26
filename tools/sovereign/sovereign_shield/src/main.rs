use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::ExitCode;

const SEAL_FILE: &str = ".bastion.seal";
const XOR_KEY: u8 = 0x5A;

const SIG_GOOGLE: &[u8] = &[b'A' ^ XOR_KEY, b'I' ^ XOR_KEY, b'z' ^ XOR_KEY, b'a' ^ XOR_KEY, b'S' ^ XOR_KEY, b'y' ^ XOR_KEY];
const SIG_AWS: &[u8] = &[b'A' ^ XOR_KEY, b'K' ^ XOR_KEY, b'I' ^ XOR_KEY, b'A' ^ XOR_KEY];
const SIG_GH: &[u8] = &[b'g' ^ XOR_KEY, b'h' ^ XOR_KEY, b'p' ^ XOR_KEY, b'_' ^ XOR_KEY];
const SIG_OAI: &[u8] = &[b's' ^ XOR_KEY, b'k' ^ XOR_KEY, b'-' ^ XOR_KEY, b'p' ^ XOR_KEY, b'r' ^ XOR_KEY, b'o' ^ XOR_KEY, b'j' ^ XOR_KEY, b'-' ^ XOR_KEY];
const SIG_PRIV: &[u8] = &[b'-' ^ XOR_KEY, b'-' ^ XOR_KEY, b'-' ^ XOR_KEY, b'-' ^ XOR_KEY, b'-' ^ XOR_KEY, b'B' ^ XOR_KEY, b'E' ^ XOR_KEY, b'G' ^ XOR_KEY, b'I' ^ XOR_KEY, b'N' ^ XOR_KEY, b' ' ^ XOR_KEY];
const SIG_WG: &[u8] = &[b'P' ^ XOR_KEY, b'r' ^ XOR_KEY, b'i' ^ XOR_KEY, b'v' ^ XOR_KEY, b'a' ^ XOR_KEY, b't' ^ XOR_KEY, b'e' ^ XOR_KEY, b'K' ^ XOR_KEY, b'e' ^ XOR_KEY, b'y' ^ XOR_KEY, b' ' ^ XOR_KEY, b'=' ^ XOR_KEY];

fn decode_sig(enc: &[u8]) -> Vec<u8> {
    enc.iter().map(|b| b ^ XOR_KEY).collect()
}

fn fnv1a(h: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(h, |h, &b| (h ^ b as u64).wrapping_mul(1099511628211))
}

const FNV_OFFSET: u64 = 14695981039346656037;

fn fnv1a_file(path: &Path) -> Option<(u64, u64, u32)> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mode = meta.permissions().mode() & 0o7777;
    let size = meta.len();
    let mut f = File::open(path).ok()?;
    let mut h = FNV_OFFSET;
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h = fnv1a(h, &buf[..n]);
    }
    Some((h, size, mode))
}

/// Hash, size and mode of what is at `path` itself. A symlink is never followed: its target
/// is what gets sealed, so a loop cannot repeat the tree and a link cannot lead out of it,
/// while pointing it somewhere else is still drift. Mode 0 marks a symlink.
fn fingerprint(path: &Path) -> Option<(u64, u64, u32)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(path).ok()?;
        let bytes = target.as_os_str().as_encoded_bytes();
        return Some((fnv1a(fnv1a(FNV_OFFSET, b"symlink:"), bytes), bytes.len() as u64, 0));
    }
    if meta.is_file() {
        fnv1a_file(path)
    } else {
        None
    }
}

/// The roots that are sealed, relative to the folder the tool runs in.
const SEAL_ROOTS: [&str; 2] = ["bin", "tools/sovereign"];

/// Every artifact under `dir` in sorted order, as seal lines. Hidden names and target/ are left out.
fn collect_seal(dir: &Path, lines: &mut Vec<String>, warnings: &mut usize) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if name.starts_with('.') || name == "target" {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if meta.is_dir() {
            collect_seal(&path, lines, warnings);
        } else if let Some((hash, size, mode)) = fingerprint(&path) {
            if (mode & 0o002) != 0 {
                eprintln!("[ALERT] World-writable artifact: {} (mode {:04o})", path.display(), mode);
                *warnings += 1;
            }
            lines.push(format!("{:016x} {} {:04o} {}", hash, size, mode, path.display()));
        }
    }
}

fn collect_all(warnings: &mut usize) -> Vec<String> {
    let mut lines = Vec::new();
    for root in SEAL_ROOTS {
        collect_seal(Path::new(root), &mut lines, warnings);
    }
    lines
}

/// Writes the whole seal, private from the start. Any write error fails the seal: a seal that
/// was cut short would vouch for less than it says.
fn write_seal(lines: &[String]) -> std::io::Result<()> {
    let mut out = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(SEAL_FILE)?;
    let mut text = lines.join("\n");
    text.push('\n');
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    // An older seal file may have been created with other permissions.
    fs::set_permissions(SEAL_FILE, fs::Permissions::from_mode(0o600))
}

fn cmd_seal() -> ExitCode {
    let mut warnings = 0usize;
    let lines = collect_all(&mut warnings);
    if let Err(e) = write_seal(&lines) {
        eprintln!("[BASTION-RS] Failed to write {}: {}", SEAL_FILE, e);
        return ExitCode::FAILURE;
    }
    println!(
        "[BASTION-RS] Sealed {} sovereign artifacts into {} (Warnings: {})",
        lines.len(),
        SEAL_FILE,
        warnings
    );
    if warnings > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// One seal line: hash, size, mode and path. None if any part is missing or not a number.
fn parse_seal_line(line: &str) -> Option<(u64, u64, u32, &str)> {
    let mut parts = line.splitn(4, ' ');
    let hash = u64::from_str_radix(parts.next()?, 16).ok()?;
    let size = parts.next()?.parse().ok()?;
    let mode = u32::from_str_radix(parts.next()?, 8).ok()?;
    let path = parts.next().filter(|p| !p.is_empty())?;
    Some((hash, size, mode, path))
}

fn cmd_verify() -> ExitCode {
    let text = match fs::read_to_string(SEAL_FILE) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("[ALERT] Cannot read {} ({e}) — run seal first.", SEAL_FILE);
            return ExitCode::FAILURE;
        }
    };
    let mut checked = 0usize;
    let mut drift = 0usize;
    let mut sealed = std::collections::HashSet::new();

    // Fails closed: an entry that cannot be read is a violation, never skipped.
    for (n, line) in text.lines().enumerate() {
        let Some((exp_hash, exp_size, exp_mode, rel)) = parse_seal_line(line) else {
            eprintln!("[BREACH] Unreadable entry on line {} of {}", n + 1, SEAL_FILE);
            drift += 1;
            continue;
        };
        checked += 1;
        sealed.insert(rel.to_string());
        let path = Path::new(rel);

        match fingerprint(path) {
            None => {
                eprintln!("[BREACH] Missing sealed artifact: {}", path.display());
                drift += 1;
            }
            Some((cur_hash, cur_size, cur_mode)) => {
                if cur_hash != exp_hash || cur_size != exp_size || cur_mode != exp_mode {
                    eprintln!(
                        "[BREACH] Drift on {} (hash {:016x}->{:016x} | mode {:04o}->{:04o})",
                        path.display(), exp_hash, cur_hash, exp_mode, cur_mode
                    );
                    drift += 1;
                }
            }
        }
    }
    if checked == 0 {
        eprintln!("[BREACH] {} vouches for nothing", SEAL_FILE);
        drift += 1;
    }
    // What is there now but was never sealed, such as a binary dropped into bin/.
    let mut ignored = 0;
    for line in collect_all(&mut ignored) {
        let rel = parse_seal_line(&line).map(|(.., p)| p.to_string()).unwrap_or(line);
        if !sealed.contains(&rel) {
            eprintln!("[BREACH] Unsealed artifact: {rel}");
            drift += 1;
        }
    }

    if drift > 0 {
        eprintln!("[BASTION-RS] COMPROMISED: {} violation(s) across {} artifacts", drift, checked);
        ExitCode::FAILURE
    } else {
        println!("[BASTION-RS] VERIFIED: {} sealed artifacts intact | Status: OPTIMAL [0x42]", checked);
        ExitCode::SUCCESS
    }
}

/// True for `<virtualenv>/lib/python3.x/site-packages`, which holds only installed packages.
/// Python marks the top folder of a virtualenv with `pyvenv.cfg`; a name alone proves nothing.
fn is_virtualenv_packages(dir: &Path) -> bool {
    dir.ends_with("site-packages")
        && dir.ancestors().nth(3).is_some_and(|top| top.join("pyvenv.cfg").is_file())
}

fn walk_scrub(dir: &Path, sigs: &[(&str, Vec<u8>)], hits: &mut usize) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if name == ".git" || name == "target" || name == "__pycache__" || name == ".bastion.seal" || name == "configuration_keys" || name == "bin" {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if is_virtualenv_packages(&path) {
                eprintln!("[SCRUBBER-RS] Skipped installed packages: {}", path.display());
                continue;
            }
            walk_scrub(&path, sigs, hits);
        } else if meta.is_file() && meta.len() > 0 && meta.len() <= 16 * 1024 * 1024 {
            if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("iso"))
            {
                continue;
            }
            if let Ok(bytes) = fs::read(&path) {
                for (label, pat) in sigs {
                    if bytes.windows(pat.len()).any(|w| w == pat.as_slice()) {
                        eprintln!("[LEAK_BLOCKED] {} signature detected in {}", label, path.display());
                        *hits += 1;
                    }
                }
            }
        }
    }
}

fn check_mode_0600(path: &Path, hits: &mut usize) {
    if let Ok(meta) = fs::metadata(path) {
        let mode = meta.permissions().mode() & 0o7777;
        if (mode & 0o077) != 0 {
            eprintln!("[PERM_ALERT] {} exposed with mode {:04o} (must be 0600/0700)", path.display(), mode);
            *hits += 1;
        }
    }
}

fn cmd_scrub() -> ExitCode {
    let sigs = [
        ("Google API Key", decode_sig(SIG_GOOGLE)),
        ("AWS Access Key", decode_sig(SIG_AWS)),
        ("GitHub Token", decode_sig(SIG_GH)),
        ("OpenAI Key", decode_sig(SIG_OAI)),
        ("Private PEM Key", decode_sig(SIG_PRIV)),
        ("WireGuard PrivateKey", decode_sig(SIG_WG)),
    ];
    let mut hits = 0usize;
    walk_scrub(Path::new("."), &sigs, &mut hits);

    check_mode_0600(Path::new("configuration_keys"), &mut hits);
    for key_name in ["privatekey", "phone_private", "server_private", "phone.conf"] {
        check_mode_0600(&Path::new("configuration_keys").join(key_name), &mut hits);
    }
    if let Ok(home) = env::var("HOME") {
        check_mode_0600(&Path::new(&home).join(".gemini.key"), &mut hits);
    }

    if hits > 0 {
        eprintln!("[SCRUBBER-RS] FAILED: {} exposure(s) detected.", hits);
        ExitCode::FAILURE
    } else {
        println!("[SCRUBBER-RS] CLEAN: Zero leaked secrets & key permissions locked | Status: OPTIMAL [0x42]");
        ExitCode::SUCCESS
    }
}

fn cmd_perimeter() -> ExitCode {
    let mut alerts = 0usize;
    if let Ok(val) = env::var("LD_PRELOAD") {
        if !val.is_empty() {
            println!("[ALERT]   LD_PRELOAD active: {}", val);
            alerts += 1;
        }
    }

    for (file, proto, is_v6) in [("/proc/net/tcp", "TCPv4", false), ("/proc/net/tcp6", "TCPv6", true)] {
        if let Ok(content) = fs::read_to_string(file) {
            for line in content.lines().skip(1) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 4 && cols[3] == "0A" {
                    if let Some((addr, port_hex)) = cols[1].split_once(':') {
                        let port = u16::from_str_radix(port_hex, 16).unwrap_or(0);
                        let wildcard = if is_v6 {
                            addr == "00000000000000000000000000000000"
                        } else {
                            addr == "00000000"
                        };
                        if wildcard {
                            println!("[EXPOSED] {} Wildcard Listener on *:{}", proto, port);
                            alerts += 1;
                        } else {
                            println!("[BOUND]   {} Scoped Listener on {}:{}", proto, addr, port);
                        }
                    }
                }
            }
        }
    }

    if let Ok(entries) = fs::read_dir("/dev/shm") {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(meta) = fs::metadata(&p) {
                let mode = meta.permissions().mode() & 0o7777;
                if (mode & 0o077) != 0 {

println!("[WARN]    Permissive /dev/shm arena: {} (mode {:04o})", p.display(), mode);
alerts += 1;
}
}
}
}
if alerts == 0 {
println!("[PERIMETER-RS] ZERO WILDCARD EXPOSURES | /dev/shm CLEAN | Status: OPTIMAL [0x42]");
ExitCode::SUCCESS
} else {
println!("[PERIMETER-RS] {} surface exposure warning(s) detected.", alerts);
ExitCode::FAILURE
}
}
fn main() -> ExitCode {
let arg = env::args().nth(1).unwrap_or_else(|| "--shield".to_string());
match arg.as_str() {
"--seal" => cmd_seal(),
"--verify" => cmd_verify(),
"--scrub" => cmd_scrub(),
"--perimeter" => cmd_perimeter(),
"--shield" => {
let s = cmd_scrub();
let _ = cmd_perimeter();
let v = cmd_verify();
if s == ExitCode::SUCCESS && v == ExitCode::SUCCESS {
ExitCode::SUCCESS
} else {
ExitCode::FAILURE
}
}
_ => {
eprintln!("Usage: sovereign_shield [--shield|--seal|--verify|--scrub|--perimeter]");
ExitCode::FAILURE
}
}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_installed_packages_of_a_real_virtualenv_are_skipped() {
        let root = env::temp_dir().join(format!("shield-venv-{}", std::process::id()));
        let packages = "lib/python3.14/site-packages";
        let leaks = [
            // In the virtualenv, but not an installed package.
            "real/.venv/pip.conf".to_string(),
            // Only called like one.
            "app/venv/settings.py".to_string(),
            "app/.venv-pqc/notes.txt".to_string(),
            format!("app/venv/{packages}/a.py"),
            // Skipped: somebody else's code.
            format!("real/.venv/{packages}/b.py"),
        ];
        for leak in &leaks {
            let path = root.join(leak);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, decode_sig(SIG_AWS)).unwrap();
        }
        fs::write(root.join("real/.venv/pyvenv.cfg"), "version = 3.14\n").unwrap();

        let mut hits = 0;
        walk_scrub(&root, &[("AWS", decode_sig(SIG_AWS))], &mut hits);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(hits, leaks.len() - 1);
    }
}
