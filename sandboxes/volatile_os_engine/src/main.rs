use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

struct EngineState {
    bytes_written: AtomicU64,
}

/// Bytes written by `device_name` since boot, from the text of /proc/diskstats.
fn parse_written_bytes(diskstats: &str, device_name: &str) -> u64 {
    for line in diskstats.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() > 7 && parts[2] == device_name {
            if let Ok(sectors) = parts[9].parse::<u64>() {
                return sectors * 512;
            }
        }
    }
    0
}

fn fetch_disk_sectors(device_name: &str) -> u64 {
    std::fs::read_to_string("/proc/diskstats")
        .map(|stats| parse_written_bytes(&stats, device_name))
        .unwrap_or(0)
}

fn spawn_telemetry_worker(state: Arc<EngineState>, target_device: String) {
    std::thread::spawn(move || {
        let mut last_bytes = fetch_disk_sectors(&target_device);
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let current_bytes = fetch_disk_sectors(&target_device);
            let delta = current_bytes.saturating_sub(last_bytes);
            state.bytes_written.store(delta, Ordering::Relaxed);
            last_bytes = current_bytes;
        }
    });
}

async fn handle_client(mut stream: TcpStream, state: Arc<EngineState>, start_time: Instant) {
    let actual_written = state.bytes_written.load(Ordering::Relaxed);
    let duration = start_time.elapsed();

    let response_body = format!(
        "{{\n  \"engine_status\": \"HYPERTOWER_ACTIVE\",\n  \"telemetry\": {{\n    \"bytes_written_delta_100ms\": {},\n    \"latency_us\": {}\n  }}\n}}",
        actual_written,
        duration.as_micros()
    );

    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        response_body.len(),
        response_body
    );

    let _ = stream.write_all(response.as_bytes()).await;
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

    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let state_ref = Arc::clone(&state);
                tokio::spawn(async move {
                    let start_time = Instant::now();
                    handle_client(stream, state_ref, start_time).await;
                });
            }
            Err(e) => eprintln!("⚠️ Connection accept error: {}", e),
        }
    }
}
