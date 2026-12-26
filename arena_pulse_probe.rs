use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn read_meminfo_kb(key: &str) -> Option<u64> {
    let data = fs::read_to_string("/proc/meminfo").ok()?;
    for line in data.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            let num = rest.split_whitespace().next()?.parse::<u64>().ok()?;
            return Some(num);
        }
    }
    None
}

fn http_get_local(port: u16, path: &str) -> Result<String, String> {
    let addr = format!("127.0.0.1:{port}");
    let mut stream = TcpStream::connect_timeout(&addr.parse().unwrap(), Duration::from_millis(400))
        .map_err(|e| format!("connect {addr}: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_millis(800))).ok();
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).map_err(|e| format!("write: {e}"))?;
    let mut buf = Vec::with_capacity(8192);
    stream.read_to_end(&mut buf).map_err(|e| format!("read: {e}"))?;
    let text = String::from_utf8_lossy(&buf);
    match text.split_once("\r\n\r\n") {
        Some((_, body)) => Ok(body.to_string()),
        None => Ok(text.to_string()),
    }
}

fn max_thermal_mc() -> Option<f64> {
    let entries = fs::read_dir("/sys/class/thermal").ok()?;
    let mut max_c = 0.0_f64;
    let mut found = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("thermal_zone") {
            continue;
        }
        let temp_path = entry.path().join("temp");
        if let Ok(raw) = fs::read_to_string(temp_path) {
            if let Ok(mc) = raw.trim().parse::<f64>() {
                let c = mc / 1000.0;
                if !found || c > max_c {
                    max_c = c;
                    found = true;
                }
            }
        }
    }
    found.then_some(max_c)
}

fn main() {
    let t0 = Instant::now();
    let total_kb = read_meminfo_kb("MemTotal:").unwrap_or(0);
    let avail_kb = read_meminfo_kb("MemAvailable:").unwrap_or(0);
    let swap_total_kb = read_meminfo_kb("SwapTotal:").unwrap_or(0);
    let swap_free_kb = read_meminfo_kb("SwapFree:").unwrap_or(0);
    let swap_used_gib = (swap_total_kb.saturating_sub(swap_free_kb)) as f64 / 1_048_576.0;

    let temp_c = max_thermal_mc().map(|v| format!("{v:.1}C")).unwrap_or_else(|| "N/A".into());
    let health = http_get_local(18080, "/health").unwrap_or_else(|e| format!("ERR({e})"));
    let slots = http_get_local(18080, "/slots").unwrap_or_else(|e| format!("ERR({e})"));

    let busy_slots = slots.matches("\"is_processing\":true").count();
    let elapsed_ms = t0.elapsed().as_millis();

    println!(
        "ARENA_PULSE | rtt={}ms | ram_avail={:.2}/{:.2}GiB | swap_used={:.3}GiB | max_thermal={} | slots_busy={} | health={}",
        elapsed_ms,
        avail_kb as f64 / 1_048_576.0,
        total_kb as f64 / 1_048_576.0,
        swap_used_gib,
        temp_c,
        busy_slots,
        health.trim()
    );
}
