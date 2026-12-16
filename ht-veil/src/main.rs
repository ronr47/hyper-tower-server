mod crypto;
mod firewall;
mod sha256;
mod wire_v2;

use crypto::{compute_mac, ct_eq_16, random_nonce, SecretKey};
use firewall::FwBackend;
use sha256::hmac_sha256;
use std::collections::HashMap;
use std::env;
use std::io::{self, IsTerminal, Write};
use std::net::{IpAddr, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wire_v2::KnockPacketV2;

const DEFAULT_UDP_PORT: u16 = 51899;
const DEFAULT_TARGET_PORT: u16 = 22;
const PINHOLE_TTL_SECS: u64 = 20;
/// How far the two clocks may be apart, and so how long a knock could be used.
const CLOCK_WINDOW_SECS: u64 = 30;

/// The v1 knock, which the guard takes only with --allow-v1-compat. v2 is in wire_v2.rs.
///
/// Wire Packet Layout (48 bytes):
/// [0..8]   : u64 little-endian UNIX timestamp (seconds)
/// [8..24]  : 128-bit random nonce
/// [24..40] : 128-bit MAC over (timestamp || nonce || target_port)
/// [40..42] : target port
/// [42..48] : reserved / padding
const SPA_PACKET_LEN: usize = 48;

static STOP: AtomicBool = AtomicBool::new(false);

/// Ends the guard's loop on Ctrl+C, `kill` or a closed terminal, so that it can clean up.
fn stop_on_signals() {
    extern "C" fn stop(_: i32) {
        STOP.store(true, Ordering::Relaxed);
    }
    extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }
    let handler = stop as extern "C" fn(i32) as usize;
    for signum in [1, 2, 15] {
        // SAFETY: the handler only stores an atomic.
        unsafe { signal(signum, handler) };
    }
}

/// Opens the port again when the guard ends, because nobody could knock after that.
struct Cloak(FwBackend);

impl Drop for Cloak {
    fn drop(&mut self) {
        match self.0.uncloak() {
            Ok(()) => eprintln!("ht-veil: the guard has ended and its firewall rules are removed"),
            Err(e) => eprintln!("ht-veil: COULD NOT REMOVE THE FIREWALL RULES: {}", e),
        }
    }
}

/// The key of the user who called `sudo`, and not of root.
fn default_key_path() -> PathBuf {
    let home = env::var("SUDO_USER")
        .ok()
        .and_then(|user| {
            let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
            let mut lines = passwd.lines().map(|l| l.split(':').collect::<Vec<_>>());
            lines.find(|f| f[0] == user)?.get(5).map(|h| h.to_string())
        })
        .or_else(|| env::var("HOME").ok())
        .unwrap_or_else(|| ".".into());
    Path::new(&home).join(".config/ht-veil/veil.key")
}

/// The words after the subcommand: options, and the rest in order.
#[derive(Default)]
struct Opts {
    rest: Vec<String>,
    allow_v1_compat: bool,
    from: Option<IpAddr>,
    subnet: bool,
}

/// Reads the options in `known`, and refuses any other word that starts with `--`.
fn parse_opts(words: &[String], known: &[&str]) -> Result<Opts, String> {
    let mut opts = Opts::default();
    let mut words = words.iter();
    while let Some(word) = words.next() {
        if !word.starts_with("--") {
            opts.rest.push(word.clone());
            continue;
        }
        if !known.contains(&word.as_str()) {
            return Err(format!("unknown option {word}"));
        }
        match word.as_str() {
            "--allow-v1-compat" => opts.allow_v1_compat = true,
            "--subnet" => opts.subnet = true,
            "--from" => {
                let value = words.next().ok_or("--from needs an IP address")?;
                let ip = value
                    .parse()
                    .map_err(|_| format!("--from: {value} is not an IP address"))?;
                opts.from = Some(ip);
            }
            _ => unreachable!("every known option is handled above"),
        }
    }
    Ok(opts)
}

fn udp_port_arg(arg: Option<&String>) -> Result<u16, ExitCode> {
    match arg.map(|s| s.parse()) {
        None => Ok(DEFAULT_UDP_PORT),
        Some(Ok(port)) if port > 0 => Ok(port),
        _ => {
            eprintln!("ht-veil: the UDP port must be a number from 1 to 65535");
            Err(ExitCode::FAILURE)
        }
    }
}

pub fn build_spa_packet(
    key: &SecretKey,
    now_secs: u64,
    nonce: [u8; 16],
    target_port: u16,
) -> [u8; SPA_PACKET_LEN] {
    let mut pkt = [0u8; SPA_PACKET_LEN];
    pkt[0..8].copy_from_slice(&now_secs.to_le_bytes());
    pkt[8..24].copy_from_slice(&nonce);
    pkt[40..42].copy_from_slice(&target_port.to_le_bytes());

    let mut signed_buf = [0u8; 26];
    signed_buf[0..8].copy_from_slice(&now_secs.to_le_bytes());
    signed_buf[8..24].copy_from_slice(&nonce);
    signed_buf[24..26].copy_from_slice(&target_port.to_le_bytes());

    let mac = compute_mac(key, &signed_buf);
    pkt[24..40].copy_from_slice(&mac);
    pkt
}

pub fn verify_spa_packet(
    key: &SecretKey,
    pkt: &[u8],
    now_secs: u64,
    expected_port: u16,
    not_before: u64,
    seen_nonces: &mut HashMap<u128, u64>,
) -> Option<u128> {
    if pkt.len() != SPA_PACKET_LEN {
        return None;
    }
    let ts = u64::from_le_bytes(pkt[0..8].try_into().ok()?);
    // An older guard may have seen knocks from before this one started, and we cannot know which.
    if now_secs.abs_diff(ts) > CLOCK_WINDOW_SECS || ts < not_before {
        return None;
    }
    let port = u16::from_le_bytes(pkt[40..42].try_into().ok()?);
    if port != expected_port {
        return None;
    }
    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(&pkt[8..24]);
    let nonce_u128 = u128::from_le_bytes(nonce);
    if seen_nonces.contains_key(&nonce_u128) {
        return None;
    }
    let mut signed_buf = [0u8; 26];
    signed_buf[0..8].copy_from_slice(&pkt[0..8]);
    signed_buf[8..24].copy_from_slice(&nonce);
    signed_buf[24..26].copy_from_slice(&pkt[40..42]);

    let expected_mac = compute_mac(key, &signed_buf);
    let mut provided_mac = [0u8; 16];
    provided_mac.copy_from_slice(&pkt[24..40]);
    if !ct_eq_16(&expected_mac, &provided_mac) {
        return None;
    }
    // Only forget a knock once its time has passed and it would be refused anyway.
    seen_nonces.retain(|_, sent| now_secs.saturating_sub(*sent) <= CLOCK_WINDOW_SECS);
    seen_nonces.insert(nonce_u128, ts);
    Some(nonce_u128)
}

/// Checks a v2 knock (wire_v2.rs) and records its nonce, as verify_spa_packet does for v1.
/// `peer` is the address the packet came from: the knock is only valid from the address it names.
pub fn verify_v2_packet(
    key: &SecretKey,
    pkt: &[u8],
    peer: IpAddr,
    now_secs: u64,
    expected_port: u16,
    not_before: u64,
    seen_nonces: &mut HashMap<u128, u64>,
) -> Option<u128> {
    let knock =
        KnockPacketV2::decode_and_verify(pkt, peer, now_secs, |m| hmac_sha256(&key.0, m)).ok()?;
    if knock.target_port != expected_port || knock.timestamp_sec < not_before {
        return None;
    }
    let nonce = u128::from_be_bytes(knock.nonce);
    if seen_nonces.contains_key(&nonce) {
        return None;
    }
    // The v2 window (wire_v2::MAX_CLOCK_SKEW_SECS) is shorter, so this keeps every nonce long enough.
    seen_nonces.retain(|_, sent| now_secs.saturating_sub(*sent) <= CLOCK_WINDOW_SECS);
    seen_nonces.insert(nonce, knock.timestamp_sec);
    Some(nonce)
}

/// Any knock the guard takes: v2 always, v1 only when `allow_v1` is set.
#[allow(clippy::too_many_arguments)]
pub fn verify_knock(
    key: &SecretKey,
    pkt: &[u8],
    peer: IpAddr,
    now_secs: u64,
    expected_port: u16,
    not_before: u64,
    seen_nonces: &mut HashMap<u128, u64>,
    allow_v1: bool,
) -> Option<u128> {
    match pkt.len() {
        wire_v2::PACKET_LEN => verify_v2_packet(
            key,
            pkt,
            peer,
            now_secs,
            expected_port,
            not_before,
            seen_nonces,
        ),
        SPA_PACKET_LEN if allow_v1 => {
            verify_spa_packet(key, pkt, now_secs, expected_port, not_before, seen_nonces)
        }
        _ => None,
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[allow(clippy::too_many_arguments)]
fn render_guard(
    is_tty: bool,
    drawn: &mut usize,
    fw: FwBackend,
    udp_port: u16,
    target_port: u16,
    allow_v1: bool,
    probes_ignored: u64,
    pinholes: &HashMap<IpAddr, (Instant, u128)>,
) {
    let mut out = String::new();
    if is_tty && *drawn > 0 {
        out.push_str(&format!("\x1b[{}F\x1b[J", *drawn));
    }
    out.push_str(&format!(
        "HT-VEIL :: mode=DARK-CLOAK :: fw={} :: udp={} -> tcp={} :: wire={} :: probes_ignored={}\n",
        fw.name(),
        udp_port,
        target_port,
        if allow_v1 { "v2+v1" } else { "v2" },
        probes_ignored
    ));
    out.push_str(
        "--------------------------------------------------------------------------------\n",
    );
    out.push_str("VERIFIED SOURCE IP     TTL      NONCE      STATUS\n");
    if pinholes.is_empty() {
        out.push_str("(no open pinholes: new connections to this port are dropped)\n");
    } else {
        let now = Instant::now();
        for (ip, (exp, nonce)) in pinholes {
            let rem = exp.saturating_duration_since(now).as_secs();
            out.push_str(&format!(
                "{:<22} {:>2}s      {:08x}   [◎] AIRLOCK OPEN (conntrack active)\n",
                ip,
                rem,
                (*nonce >> 96) as u32
            ));
        }
    }
    out.push_str(
        "--------------------------------------------------------------------------------\n",
    );
    out.push_str(
        "POSTURE : this TCP port only | new=DROP | established=ALLOW | udp_replies=ZERO\n",
    );
    if is_tty {
        *drawn = out.matches('\n').count();
        print!("{}", out);
        let _ = io::stdout().flush();
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let sub = args.get(1).map(String::as_str).unwrap_or("help");
    let key_path = default_key_path();

    match sub {
        "keygen" => {
            let key = match SecretKey::generate() {
                Ok(k) => k,
                Err(e) => {
                    eprintln!("ht-veil: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            if let Err(e) = key.save(&key_path) {
                eprintln!("ht-veil: {}", e);
                return ExitCode::FAILURE;
            }
            println!(
                "HT-VEIL KEYGEN :: saved 256-bit key -> {} (mode 0600)",
                key_path.display()
            );
            println!("Copy this key to your remote client's ~/.config/ht-veil/veil.key to unlock.");
            ExitCode::SUCCESS
        }
        "knock" => {
            let opts = match parse_opts(&args[2..], &["--from", "--subnet"]) {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("ht-veil: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            let Some(host) = opts.rest.first() else {
                eprintln!("usage: ht-veil knock <host> [udp-port] [--from <ip>] [--subnet]");
                return ExitCode::FAILURE;
            };
            let udp_port = match udp_port_arg(opts.rest.get(1)) {
                Ok(p) => p,
                Err(code) => return code,
            };
            let key = match SecretKey::load(&key_path) {
                Ok(k) => k,
                Err(e) => {
                    eprintln!("ht-veil: {} (run ht-veil keygen first)", e);
                    return ExitCode::FAILURE;
                }
            };
            let nonce = match random_nonce() {
                Ok(n) => n,
                Err(e) => {
                    eprintln!("ht-veil: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            let sock = match UdpSocket::bind("0.0.0.0:0") {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("ht-veil: bind failed: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            // The guard listens on IPv4.
            let found = (host.as_str(), udp_port).to_socket_addrs();
            let Some(dest) = found.ok().and_then(|mut all| all.find(|a| a.is_ipv4())) else {
                eprintln!("ht-veil: no IPv4 address found for {}", host);
                return ExitCode::FAILURE;
            };
            if let Err(e) = sock.connect(dest) {
                eprintln!("ht-veil: cannot reach {}: {}", dest, e);
                return ExitCode::FAILURE;
            }
            // The guard checks that the knock comes from the address inside it. Without --from that
            // is this end's own address, which is wrong behind NAT: the guard sees the public one.
            let from = match opts.from {
                Some(ip) => ip,
                None => match sock.local_addr() {
                    Ok(a) => a.ip(),
                    Err(e) => {
                        eprintln!("ht-veil: {}", e);
                        return ExitCode::FAILURE;
                    }
                },
            };
            let pkt =
                KnockPacketV2::new(from, !opts.subnet, DEFAULT_TARGET_PORT, unix_now(), nonce)
                    .encode_signed(|m| hmac_sha256(&key.0, m));
            if let Err(e) = sock.send(&pkt) {
                eprintln!("ht-veil: send failed: {}", e);
                return ExitCode::FAILURE;
            }
            println!(
                "HT-VEIL KNOCK :: sent {}B v2 knock -> {} from {}{} (no reply is expected; a valid one opens the airlock for {}s)",
                wire_v2::PACKET_LEN,
                dest,
                from,
                if opts.subnet { " and its subnet" } else { "" },
                PINHOLE_TTL_SECS
            );
            if opts.from.is_none() {
                println!("If this end is behind NAT, knock again with --from <public-ip>.");
            }
            ExitCode::SUCCESS
        }
        "guard" => {
            let opts = match parse_opts(&args[2..], &["--allow-v1-compat"]) {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("ht-veil: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            let allow_v1 = opts.allow_v1_compat;
            let udp_port = match udp_port_arg(opts.rest.first()) {
                Ok(p) => p,
                Err(code) => return code,
            };
            let key = match SecretKey::load(&key_path) {
                Ok(k) => k,
                Err(e) => {
                    eprintln!("ht-veil: {} (run ht-veil keygen first)", e);
                    return ExitCode::FAILURE;
                }
            };
            let fw = FwBackend::detect();
            if fw == FwBackend::DryRun {
                eprintln!(
                    "ht-veil: neither nft nor iptables is installed, so nothing can be closed"
                );
                return ExitCode::FAILURE;
            }
            // Before the firewall: without it nobody could knock, and the port would stay closed.
            let sock = match UdpSocket::bind(("0.0.0.0", udp_port)) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("ht-veil: cannot bind UDP {}: {}", udp_port, e);
                    return ExitCode::FAILURE;
                }
            };
            if let Err(e) = sock.set_read_timeout(Some(Duration::from_millis(500))) {
                eprintln!("ht-veil: {}", e);
                return ExitCode::FAILURE;
            }
            stop_on_signals();
            if let Err(e) = fw.init_cloak(DEFAULT_TARGET_PORT, udp_port) {
                eprintln!("ht-veil: firewall init error (it needs root): {}", e);
                // Part of the rules may be in place. This fails as well without root.
                let _ = fw.uncloak();
                return ExitCode::FAILURE;
            }
            let _cloak = Cloak(fw);
            let is_tty = io::stdout().is_terminal();
            let mut drawn = 0;
            let mut last_drawn: Option<Instant> = None;
            let started = unix_now();
            let mut probes_ignored = 0u64;
            let mut seen_nonces = HashMap::new();
            let mut pinholes: HashMap<IpAddr, (Instant, u128)> = HashMap::new();
            let mut buf = [0u8; 256];

            while !STOP.load(Ordering::Relaxed) {
                if last_drawn.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) {
                    last_drawn = Some(Instant::now());
                    render_guard(
                        is_tty,
                        &mut drawn,
                        fw,
                        udp_port,
                        DEFAULT_TARGET_PORT,
                        allow_v1,
                        probes_ignored,
                        &pinholes,
                    );
                }
                if let Ok((n, src)) = sock.recv_from(&mut buf) {
                    if let Some(nonce_id) = verify_knock(
                        &key,
                        &buf[..n],
                        src.ip(),
                        unix_now(),
                        DEFAULT_TARGET_PORT,
                        started,
                        &mut seen_nonces,
                        allow_v1,
                    ) {
                        let ip = src.ip();
                        let is_new = !pinholes.contains_key(&ip);
                        pinholes.insert(
                            ip,
                            (
                                Instant::now() + Duration::from_secs(PINHOLE_TTL_SECS),
                                nonce_id,
                            ),
                        );
                        if is_new {
                            if let Err(e) = fw.open_pinhole(ip, DEFAULT_TARGET_PORT) {
                                eprintln!("ht-veil: could not open the port for {}: {}", ip, e);
                                pinholes.remove(&ip);
                            }
                        }
                    } else {
                        probes_ignored += 1;
                    }
                }
                let now = Instant::now();
                let before = pinholes.len();
                pinholes.retain(|ip, (exp, _)| {
                    if *exp <= now {
                        if let Err(e) = fw.close_pinhole(*ip, DEFAULT_TARGET_PORT) {
                            eprintln!("ht-veil: could not close the port for {}: {}", ip, e);
                            return true;
                        }
                        false
                    } else {
                        true
                    }
                });
                if pinholes.len() != before {
                    let active: Vec<IpAddr> = pinholes.keys().copied().collect();
                    if let Err(e) = fw.sync_active_pinholes(&active, DEFAULT_TARGET_PORT, udp_port)
                    {
                        // Ending removes the rules; carrying on would leave the port open unseen.
                        eprintln!("ht-veil: could not close the port: {}", e);
                        return ExitCode::FAILURE;
                    }
                }
            }
            ExitCode::SUCCESS
        }
        "uncloak" => match FwBackend::detect().uncloak() {
            Ok(()) => {
                println!("HT-VEIL UNCLOAK :: all ht-veil firewall rules are removed");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("ht-veil: {} (it needs root)", e);
                ExitCode::FAILURE
            }
        },
        _ => {
            println!("HT-VEIL :: Zero-Surface Single-Packet Authorization Cloaking");
            println!("  ht-veil keygen                  Generate 256-bit secret key (~/.config/ht-veil/veil.key)");
            let me = env::current_exe().map_or("ht-veil".into(), |p| p.display().to_string());
            println!("  ht-veil guard [udp-port] [--allow-v1-compat]");
            println!("                                  Cloak TCP/22 behind silent UDP SPA airlock, until it ends;");
            println!("                                  v2 knocks only, unless --allow-v1-compat also takes 48B v1 ones");
            println!("  ht-veil uncloak                 Remove the firewall rules, if a guard was killed");
            println!("  ht-veil knock <host> [udp-port] [--from <ip>] [--subnet]");
            println!("                                  Send one 76B v2 knock to open a 20s airlock, valid from");
            println!("                                  this address (--from: the public one behind NAT), or");
            println!(
                "                                  with --subnet from its /24 (IPv4) or /64 (IPv6)"
            );
            println!("guard and uncloak need root: sudo {me} guard");
            ExitCode::SUCCESS
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_spa_packet_verifies_and_rejects_replay() {
        let key = SecretKey([0x42; 32]);
        let nonce = [0x11; 16];
        let pkt = build_spa_packet(&key, 1_700_000_000, nonce, 22);
        let mut seen = HashMap::new();
        assert!(verify_spa_packet(&key, &pkt, 1_700_000_005, 22, 0, &mut seen).is_some());
        assert!(verify_spa_packet(&key, &pkt, 1_700_000_006, 22, 0, &mut seen).is_none());
    }

    #[test]
    fn many_knocks_do_not_make_a_replay_possible() {
        let key = SecretKey([0x42; 32]);
        let mut seen = HashMap::new();
        let first = build_spa_packet(&key, 1_700_000_030, [0; 16], 22);
        assert!(verify_spa_packet(&key, &first, 1_700_000_000, 22, 0, &mut seen).is_some());
        for i in 1..=10_000u128 {
            let pkt = build_spa_packet(&key, 1_700_000_000, i.to_le_bytes(), 22);
            assert!(verify_spa_packet(&key, &pkt, 1_700_000_000, 22, 0, &mut seen).is_some());
        }
        assert!(verify_spa_packet(&key, &first, 1_700_000_060, 22, 0, &mut seen).is_none());
        // Once no knock from back then is valid any more, they are forgotten.
        let later = build_spa_packet(&key, 1_700_000_100, [1; 16], 22);
        assert!(verify_spa_packet(&key, &later, 1_700_000_100, 22, 0, &mut seen).is_some());
        assert_eq!(seen.len(), 1);
    }

    #[test]
    fn a_restarted_guard_refuses_old_knocks() {
        let key = SecretKey([0x42; 32]);
        let pkt = build_spa_packet(&key, 1_700_000_000, [1; 16], 22);
        let check = |started| {
            verify_spa_packet(&key, &pkt, 1_700_000_005, 22, started, &mut HashMap::new())
        };
        assert!(check(1_700_000_000).is_some());
        assert!(check(1_700_000_001).is_none());
    }

    #[test]
    fn every_byte_that_matters_is_signed() {
        let key = SecretKey([0x42; 32]);
        let good = build_spa_packet(&key, 1_700_000_000, [7; 16], 22);
        for bit in 0..42 * 8 {
            let mut pkt = good;
            pkt[bit / 8] ^= 1 << (bit % 8);
            assert!(
                verify_spa_packet(&key, &pkt, 1_700_000_000, 22, 0, &mut HashMap::new()).is_none()
            );
        }
        for len in 0..SPA_PACKET_LEN {
            assert!(verify_spa_packet(
                &key,
                &good[..len],
                1_700_000_000,
                22,
                0,
                &mut HashMap::new()
            )
            .is_none());
        }
        let other = SecretKey([0x43; 32]);
        assert!(
            verify_spa_packet(&other, &good, 1_700_000_000, 22, 0, &mut HashMap::new()).is_none()
        );
        assert!(SecretKey::from_hex(&"é".repeat(32)).is_err());
    }

    const OWNER: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 42));

    fn v2(key: &SecretKey, ts: u64, nonce: [u8; 16], port: u16) -> [u8; wire_v2::PACKET_LEN] {
        KnockPacketV2::new(OWNER, true, port, ts, nonce).encode_signed(|m| hmac_sha256(&key.0, m))
    }

    #[test]
    fn v2_knock_verifies_with_the_real_hmac_and_rejects_replay() {
        let key = SecretKey([0x42; 32]);
        let pkt = v2(&key, 1_700_000_000, [5; 16], 22);
        let mut seen = HashMap::new();
        let check =
            |seen: &mut _| verify_knock(&key, &pkt, OWNER, 1_700_000_002, 22, 0, seen, false);
        assert_eq!(check(&mut seen), Some(u128::from_be_bytes([5; 16])));
        assert_eq!(check(&mut seen), None);
    }

    #[test]
    fn v2_knock_is_refused_for_another_key_port_sender_or_older_guard() {
        let key = SecretKey([0x42; 32]);
        let pkt = v2(&key, 1_700_000_000, [6; 16], 22);
        let thief = IpAddr::V4(std::net::Ipv4Addr::new(198, 51, 100, 9));
        let check = |key: &SecretKey, peer, port, started| {
            verify_knock(
                key,
                &pkt,
                peer,
                1_700_000_000,
                port,
                started,
                &mut HashMap::new(),
                false,
            )
        };
        assert!(check(&key, OWNER, 22, 0).is_some());
        assert!(check(&SecretKey([0x43; 32]), OWNER, 22, 0).is_none());
        assert!(check(&key, OWNER, 2222, 0).is_none());
        assert!(check(&key, thief, 22, 0).is_none());
        assert!(check(&key, OWNER, 22, 1_700_000_001).is_none());
        let mut tampered = pkt;
        tampered[44] ^= 1;
        assert!(verify_knock(
            &key,
            &tampered,
            OWNER,
            1_700_000_000,
            22,
            0,
            &mut HashMap::new(),
            false
        )
        .is_none());
    }

    #[test]
    fn v1_knocks_need_allow_v1_compat() {
        let key = SecretKey([0x42; 32]);
        let pkt = build_spa_packet(&key, 1_700_000_000, [8; 16], 22);
        let check = |allow| {
            verify_knock(
                &key,
                &pkt,
                OWNER,
                1_700_000_000,
                22,
                0,
                &mut HashMap::new(),
                allow,
            )
        };
        assert!(check(false).is_none());
        assert!(check(true).is_some());
    }

    #[test]
    fn a_nonce_used_by_one_version_cannot_be_used_by_the_other() {
        let key = SecretKey([0x42; 32]);
        let nonce = 77u128;
        let mut seen = HashMap::new();
        let first = v2(&key, 1_700_000_000, nonce.to_be_bytes(), 22);
        assert!(verify_knock(&key, &first, OWNER, 1_700_000_000, 22, 0, &mut seen, true).is_some());
        let second = build_spa_packet(&key, 1_700_000_000, nonce.to_le_bytes(), 22);
        assert!(
            verify_knock(&key, &second, OWNER, 1_700_000_000, 22, 0, &mut seen, true).is_none()
        );
    }

    #[test]
    fn options_are_read_and_unknown_ones_refused() {
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let o = parse_opts(
            &words(&["host", "--from", "192.0.2.7", "--subnet", "9"]),
            &["--from", "--subnet"],
        )
        .unwrap();
        assert_eq!(o.rest, ["host", "9"]);
        assert_eq!(o.from, Some("192.0.2.7".parse().unwrap()));
        assert!(o.subnet && !o.allow_v1_compat);
        assert!(
            parse_opts(&words(&["--allow-v1-compat"]), &["--allow-v1-compat"])
                .unwrap()
                .allow_v1_compat
        );
        assert!(parse_opts(&words(&["--allow-v1-compat"]), &["--from"]).is_err());
        assert!(parse_opts(&words(&["--from"]), &["--from"]).is_err());
        assert!(parse_opts(&words(&["--from", "nope"]), &["--from"]).is_err());
    }

    #[test]
    fn rejects_tampered_mac_and_expired_timestamp() {
        let key = SecretKey([0x99; 32]);
        let nonce = [0x22; 16];
        let mut pkt = build_spa_packet(&key, 1_700_000_000, nonce, 22);
        let mut seen = HashMap::new();
        assert!(verify_spa_packet(&key, &pkt, 1_700_000_045, 22, 0, &mut seen).is_none());
        pkt[30] ^= 0x01;
        assert!(verify_spa_packet(&key, &pkt, 1_700_000_005, 22, 0, &mut seen).is_none());
    }
}
