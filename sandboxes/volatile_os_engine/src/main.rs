use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct EngineState {
    bytes_written: AtomicU64,
    /// False while /proc/diskstats has no usable line for the disk, so 0 is not taken as idle.
    disk_found: AtomicBool,
}

/// The request head may be this long; a client that sends more is not waited for.
const MAX_REQUEST_HEAD: usize = 8 * 1024;
/// How long a client has to send its request, and how long a leftover body is read and dropped.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);
/// The most of a request body that is read and dropped before closing.
const MAX_DRAIN: usize = 1024 * 1024;

/// Bytes written by `device_name` since boot, from the text of /proc/diskstats: field 9 counts
/// 512-byte sectors on every kernel. None when no line for the device has that field as a number.
fn parse_written_bytes(diskstats: &str, device_name: &str) -> Option<u64> {
    diskstats.lines().find_map(|line| {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 10 || parts[2] != device_name {
            return None;
        }
        let sectors = parts[9].parse::<u64>().ok()?;
        Some(sectors.saturating_mul(512))
    })
}

fn fetch_disk_sectors(device_name: &str) -> Option<u64> {
    let stats = std::fs::read_to_string("/proc/diskstats").ok()?;
    parse_written_bytes(&stats, device_name)
}

/// `s` as a JSON string, quotes included. TARGET_DISK comes from outside.
fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn spawn_telemetry_worker(state: Arc<EngineState>, target_device: String) {
    std::thread::spawn(move || {
        let mut last_bytes = fetch_disk_sectors(&target_device);
        if last_bytes.is_none() {
            eprintln!(
                "warning: no disk '{target_device}' in /proc/diskstats; set TARGET_DISK (lsblk -d lists them)"
            );
        }
        state
            .disk_found
            .store(last_bytes.is_some(), Ordering::Relaxed);
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let current_bytes = fetch_disk_sectors(&target_device);
            let delta = match (last_bytes, current_bytes) {
                (Some(last), Some(now)) => now.saturating_sub(last),
                _ => 0,
            };
            state.bytes_written.store(delta, Ordering::Relaxed);
            state
                .disk_found
                .store(current_bytes.is_some(), Ordering::Relaxed);
            last_bytes = current_bytes;
        }
    });
}

/// Reads until the end of the request head, EOF, MAX_REQUEST_HEAD or CLIENT_TIMEOUT. The reply does
/// not depend on the request; reading it is what lets the close below be a clean one.
async fn read_request_head(stream: &mut TcpStream) {
    let mut head = Vec::with_capacity(1024);
    let mut buf = [0u8; 1024];
    let read = async {
        while head.len() < MAX_REQUEST_HEAD && !head.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => head.extend_from_slice(&buf[..n]),
            }
        }
    };
    let _ = tokio::time::timeout(CLIENT_TIMEOUT, read).await;
}

/// Ends the reply, then reads and drops what the client still sends (a request body), up to
/// MAX_DRAIN or CLIENT_TIMEOUT. Closing with unread data makes the kernel send a reset instead,
/// and the client then loses the reply before it has read it.
async fn close_cleanly(mut stream: TcpStream) {
    if stream.shutdown().await.is_err() {
        return;
    }
    let mut buf = [0u8; 8192];
    let mut drained = 0;
    let drain = async {
        while drained < MAX_DRAIN {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => drained += n,
            }
        }
    };
    let _ = tokio::time::timeout(CLIENT_TIMEOUT, drain).await;
}

async fn handle_client(
    mut stream: TcpStream,
    state: Arc<EngineState>,
    target_device: Arc<str>,
    start_time: Instant,
) {
    read_request_head(&mut stream).await;
    let actual_written = state.bytes_written.load(Ordering::Relaxed);
    let disk_found = state.disk_found.load(Ordering::Relaxed);
    let duration = start_time.elapsed();

    let response_body = format!(
        "{{\n  \"engine_status\": \"HYPERTOWER_ACTIVE\",\n  \"telemetry\": {{\n    \"target_disk\": {},\n    \"disk_found\": {},\n    \"bytes_written_delta_100ms\": {},\n    \"latency_us\": {}\n  }}\n}}",
        json_string(&target_device),
        disk_found,
        actual_written,
        duration.as_micros()
    );

    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        response_body.len(),
        response_body
    );

    if stream.write_all(response.as_bytes()).await.is_ok() {
        close_cleanly(stream).await;
    }
}

/// Where the server listened before this was configurable: every interface, port 8080.
const DEFAULT_LISTEN: &str = "0.0.0.0:8080";

/// The address to listen on: `--listen <addr>`, else VOLATILE_LISTEN, else DEFAULT_LISTEN.
/// An empty value counts as not given; an invalid one is an error, not a silent default.
fn resolve_listen_addr(
    explicit: Option<&str>,
    env: Option<&str>,
    default: &str,
) -> Result<SocketAddr, String> {
    let raw = given(explicit).or(given(env)).unwrap_or(default);
    raw.parse()
        .map_err(|e| format!("invalid listen address '{raw}': {e}"))
}

fn given(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// The value after `--listen`, if any. `Err` when `--listen` is the last word.
fn listen_arg(args: &[String]) -> Result<Option<&str>, String> {
    match args.iter().position(|a| a == "--listen") {
        None => Ok(None),
        Some(i) => args
            .get(i + 1)
            .map(|v| Some(v.as_str()))
            .ok_or_else(|| "--listen needs an address, such as 127.0.0.1:8080".to_string()),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    println!("==========================================================");
    println!("🏰 HYPER-TOWER ONLINE: DEPLOYING ASYNC NETWORK PIPELINE");
    println!("==========================================================");

    let target_device = std::env::var("TARGET_DISK").unwrap_or_else(|_| "sda".to_string());
    let state = Arc::new(EngineState {
        bytes_written: AtomicU64::new(0),
        disk_found: AtomicBool::new(false),
    });

    spawn_telemetry_worker(Arc::clone(&state), target_device.clone());

    let args: Vec<String> = std::env::args().collect();
    let env_listen = std::env::var("VOLATILE_LISTEN").ok();
    let addr = listen_arg(&args)
        .and_then(|explicit| resolve_listen_addr(explicit, env_listen.as_deref(), DEFAULT_LISTEN))
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let listener = TcpListener::bind(addr).await?;
    // The address really bound, so that port 0 shows which port was given.
    println!(
        "Hash-Signal Pipeline exposed for disk [{}] on {}...",
        target_device,
        listener.local_addr()?
    );

    let device_name: Arc<str> = Arc::from(target_device.as_str());
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let state_ref = Arc::clone(&state);
                let device_ref = Arc::clone(&device_name);
                tokio::spawn(async move {
                    let start_time = Instant::now();
                    handle_client(stream, state_ref, device_ref, start_time).await;
                });
            }
            Err(e) => eprintln!("⚠️ Connection accept error: {}", e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A whole disk and its partition from a 6.x kernel (20 fields); sectors written is field 9.
    const STATS: &str = "\
   8       0 sda 120 4 4096 50 80 2 2048 30 0 65 80 0 0 0 0 0 0 0
   8       1 sda1 60 1 1024 10 20 0 512 5 0 12 15 0 0 0 0 0 0 0
 259       0 nvme0n1 300 0 16384 120 150 0 8192 40 0 110 160 0 0 0 0 0 0 0
";

    #[test]
    fn written_bytes_come_from_field_9_of_the_named_device_only() {
        assert_eq!(parse_written_bytes(STATS, "sda"), Some(2048 * 512));
        assert_eq!(parse_written_bytes(STATS, "sda1"), Some(512 * 512));
        assert_eq!(parse_written_bytes(STATS, "nvme0n1"), Some(8192 * 512));
        assert_eq!(parse_written_bytes(STATS, "sdb"), None);
    }

    #[test]
    fn older_kernels_with_14_fields_are_read_too() {
        let old = "   8       0 sda 1 2 3 4 5 6 777 8 9 10 11\n";
        assert_eq!(parse_written_bytes(old, "sda"), Some(777 * 512));
    }

    #[test]
    fn short_lines_for_the_device_do_not_panic() {
        for line in ["8 0 sda 1 2 3 4 5", "8 0 sda 1 2 3 4 5 6", "8 0 sda", ""] {
            assert_eq!(parse_written_bytes(line, "sda"), None, "{line:?}");
        }
    }

    #[test]
    fn garbage_and_huge_counters_do_not_panic() {
        assert_eq!(
            parse_written_bytes("8 0 sda 1 2 3 4 5 6 x 8 9 10 11", "sda"),
            None
        );
        let huge = format!("8 0 sda 1 2 3 4 5 6 {} 8 9 10 11", u64::MAX);
        assert_eq!(parse_written_bytes(&huge, "sda"), Some(u64::MAX));
        // A bad line does not hide a good one further down.
        let both = "8 0 sda 1 2\n8 0 sda 1 2 3 4 5 6 9 8 9 10 11\n";
        assert_eq!(parse_written_bytes(both, "sda"), Some(9 * 512));
    }

    #[test]
    fn disk_names_are_escaped_in_the_json() {
        assert_eq!(json_string("sda"), "\"sda\"");
        assert_eq!(json_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\u000a\"");
    }

    #[test]
    fn listen_address_comes_from_the_argument_then_the_environment_then_the_default() {
        let r = |e, v| resolve_listen_addr(e, v, DEFAULT_LISTEN).map(|a| a.to_string());
        assert_eq!(
            r(Some("127.0.0.1:1"), Some("127.0.0.1:2")).unwrap(),
            "127.0.0.1:1"
        );
        assert_eq!(r(None, Some("127.0.0.1:2")).unwrap(), "127.0.0.1:2");
        assert_eq!(r(Some("  "), Some("")).unwrap(), "0.0.0.0:8080");
        assert_eq!(r(None, None).unwrap(), "0.0.0.0:8080");
        assert_eq!(r(Some("[::1]:9"), None).unwrap(), "[::1]:9");
        assert!(r(Some("nope"), Some("127.0.0.1:2")).is_err());
        assert!(r(None, Some("127.0.0.1")).is_err());
    }

    #[test]
    fn listen_flag_needs_a_value() {
        let a = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(listen_arg(&a(&["bin"])).unwrap(), None);
        assert_eq!(
            listen_arg(&a(&["bin", "--listen", "x"])).unwrap(),
            Some("x")
        );
        assert!(listen_arg(&a(&["bin", "--listen"])).is_err());
    }
}
