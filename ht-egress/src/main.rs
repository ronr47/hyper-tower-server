use ht_egress::{EgressError, EgressLease, SIGNED_LEASE_LEN};
use std::env;
use std::fs;
use std::net::IpAddr;
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};

fn print_usage() {
    eprintln!("Usage (requires HT_EGRESS_KEY env var or --key <secret>):");
    eprintln!("  ht-egress mint --subject <id> --dst-ip <ip> --dst-port <port> [--ttl <secs>] [--subnet] [--now <epoch_sec>] [--out <file>] [--key <secret>]");
    eprintln!("  ht-egress verify --subject <id> --dst-ip <ip> --dst-port <port> (--hex <hex_str> | --file <path>) [--now <epoch_sec>] [--key <secret>]");
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn get_opt(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|idx| args.get(idx + 1))
        .cloned()
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn resolve_key(args: &[String]) -> Result<Vec<u8>, String> {
    if let Some(k) = get_opt(args, "--key") {
        if k.is_empty() {
            return Err("--key must not be empty".to_string());
        }
        return Ok(k.into_bytes());
    }
    if let Ok(k) = env::var("HT_EGRESS_KEY") {
        if !k.is_empty() {
            return Ok(k.into_bytes());
        }
    }
    Err("missing signing key: set HT_EGRESS_KEY or pass --key <secret>".to_string())
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn from_hex(hex_str: &str) -> Result<Vec<u8>, String> {
    let trimmed = hex_str.trim();
    if !trimmed.len().is_multiple_of(2) {
        return Err("hex lease must have an even number of characters".to_string());
    }
    let bytes = trimmed.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i < bytes.len() {
        let hi = hex_nibble(bytes[i]).ok_or_else(|| format!("invalid hex digit '{}'", bytes[i] as char))?;
        let lo = hex_nibble(bytes[i + 1]).ok_or_else(|| format!("invalid hex digit '{}'", bytes[i + 1] as char))?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn deterministic_nonce(subject: &str, dst_ip: IpAddr, dst_port: u16, now_sec: u64, key: &[u8]) -> [u8; 16] {
    let material = format!("{subject}|{dst_ip}|{dst_port}|{now_sec}");
    let digest = ht_egress::hmac_sha256(key, material.as_bytes());
    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(&digest[..16]);
    nonce
}

fn cmd_mint(args: &[String]) -> Result<(), String> {
    let key = resolve_key(args)?;
    let subject = get_opt(args, "--subject").ok_or("--subject is required")?;
    let dst_ip_str = get_opt(args, "--dst-ip").ok_or("--dst-ip is required")?;
    let dst_ip: IpAddr = dst_ip_str
        .parse()
        .map_err(|_| format!("invalid --dst-ip '{dst_ip_str}'"))?;
    let dst_port_str = get_opt(args, "--dst-port").ok_or("--dst-port is required")?;
    let dst_port: u16 = dst_port_str
        .parse()
        .map_err(|_| format!("invalid --dst-port '{dst_port_str}'"))?;
    let ttl_secs: u64 = match get_opt(args, "--ttl") {
        Some(v) => v.parse().map_err(|_| format!("invalid --ttl '{v}'"))?,
        None => 300,
    };
    let now_sec: u64 = match get_opt(args, "--now") {
        Some(v) => v.parse().map_err(|_| format!("invalid --now '{v}'"))?,
        None => now_secs(),
    };
    let strict_ip = !has_flag(args, "--subnet");
    let nonce = deterministic_nonce(&subject, dst_ip, dst_port, now_sec, &key);

    let lease = EgressLease::mint(
        &subject,
        dst_ip,
        strict_ip,
        dst_port,
        now_sec,
        ttl_secs,
        nonce,
        &key,
    )
    .map_err(|e: EgressError| format!("failed minting lease: {e:?}"))?;

    let wire = lease.to_bytes();
    if let Some(out_file) = get_opt(args, "--out") {
        fs::write(&out_file, wire).map_err(|e| format!("failed writing '{out_file}': {e}"))?;
        eprintln!("WROTE_LEASE // path={out_file} bytes={SIGNED_LEASE_LEN} exp={}", lease.expires_at_sec);
    }
    println!("{}", to_hex(&wire));
    Ok(())
}

fn cmd_verify(args: &[String]) -> Result<(), String> {
    let key = resolve_key(args)?;
    let subject = get_opt(args, "--subject").ok_or("--subject is required")?;
    let dst_ip_str = get_opt(args, "--dst-ip").ok_or("--dst-ip is required")?;
    let dst_ip: IpAddr = dst_ip_str
        .parse()
        .map_err(|_| format!("invalid --dst-ip '{dst_ip_str}'"))?;
    let dst_port_str = get_opt(args, "--dst-port").ok_or("--dst-port is required")?;
    let dst_port: u16 = dst_port_str
        .parse()
        .map_err(|_| format!("invalid --dst-port '{dst_port_str}'"))?;
    let now_sec: u64 = match get_opt(args, "--now") {
        Some(v) => v.parse().map_err(|_| format!("invalid --now '{v}'"))?,
        None => now_secs(),
    };

    let raw_bytes = if let Some(hex_val) = get_opt(args, "--hex") {
        from_hex(&hex_val)?
    } else if let Some(file_path) = get_opt(args, "--file") {
        fs::read(&file_path).map_err(|e| format!("failed reading '{file_path}': {e}"))?
    } else {
        return Err("either --hex <str> or --file <path> is required".to_string());
    };

    let lease = EgressLease::from_bytes(&raw_bytes)
        .map_err(|e: EgressError| format!("malformed lease bytes: {e:?}"))?;

    lease
        .authorize(&subject, dst_ip, dst_port, now_sec, &key)
        .map_err(|e: EgressError| format!("lease rejected: {e:?}"))?;

    println!(
        "ALLOWED // subject={subject} dst={dst_ip}:{dst_port} exp={}",
        lease.expires_at_sec
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        process::exit(1);
    }

    let res = match args[0].as_str() {
        "mint" => cmd_mint(&args[1..]),
        "verify" => cmd_verify(&args[1..]),
        _ => {
            print_usage();
            process::exit(1);
        }
    };

    if let Err(err) = res {
        eprintln!("ht-egress error: {err}");
        process::exit(2);
    }
}
