use std::fmt::{self, Write as FmtWrite};
use std::fs::File;
use std::future::Future;
use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};
use tokio::time::{sleep, timeout};

use crate::topology::{monotonic_ms, TopologyView};

pub struct StackBuf<const N: usize> {
    pub buf: [u8; N],
    pub len: usize,
}

impl<const N: usize> StackBuf<N> {
    pub const fn new() -> Self {
        Self { buf: [0u8; N], len: 0 }
    }
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl<const N: usize> FmtWrite for StackBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let to_copy = bytes.len().min(N.saturating_sub(self.len));
        self.buf[self.len..self.len + to_copy].copy_from_slice(&bytes[..to_copy]);
        self.len += to_copy;
        if to_copy < bytes.len() { Err(fmt::Error) } else { Ok(()) }
    }
}

fn read_proc_stack<const N: usize>(path: &str, out: &mut [u8; N]) -> usize {
    let Ok(mut file) = File::open(path) else { return 0 };
    let mut total = 0;
    while total < N {
        match file.read(&mut out[total..]) {
            Ok(0) | Err(_) => break,
            Ok(n) => total += n,
        }
    }
    total
}

fn write_telemetry_json<const N: usize>(out: &mut StackBuf<N>, daemon_ticks: u64) {
    let mut raw = [0u8; 2048];

    let n = read_proc_stack("/proc/uptime", &mut raw);
    let uptime_secs = core::str::from_utf8(&raw[..n])
        .ok()
        .and_then(|s| s.split_whitespace().next())
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0);

    let n = read_proc_stack("/proc/loadavg", &mut raw);
    let (l1, l5, l15) = core::str::from_utf8(&raw[..n])
        .ok()
        .map(|s| {
            let mut p = s.split_whitespace();
            (
                p.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0),
                p.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0),
                p.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0),
            )
        })
        .unwrap_or((0.0, 0.0, 0.0));

    let (mut mem_total, mut mem_avail) = (0u64, 0u64);
    let n = read_proc_stack("/proc/meminfo", &mut raw);
    if let Ok(meminfo) = core::str::from_utf8(&raw[..n]) {
        for line in meminfo.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                mem_total = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                mem_avail = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
            }
        }
    }

    let mut host_raw = [0u8; 64];
    let hn = read_proc_stack("/etc/hostname", &mut host_raw);
    let hostname = core::str::from_utf8(&host_raw[..hn])
        .ok()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Dellamarie");

    let ts_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);

    let _ = write!(
        out,
        "{{\n  \"node\": \"{}\",\n  \"status\": \"ONLINE\",\n  \"timestamp_ms\": {},\n  \"daemon_ticks\": {},\n  \"uptime_secs\": {:.2},\n  \"load_avg\": [{:.2}, {:.2}, {:.2}],\n  \"memory_kb\": {{ \"total\": {}, \"available\": {} }}\n}}",
        hostname, ts_ms, daemon_ticks, uptime_secs, l1, l5, l15, mem_total, mem_avail
    );
}

const MAX_REQUEST_BYTES: usize = 8 * 1024;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);
/// Each open stream holds a connection, so there is a limit.
const MAX_STREAMS: usize = 32;
/// Most connections served at once, streams included. Further clients wait in the kernel's accept
/// queue and hold no descriptor here, so clients alone can never use up the process's descriptors
/// (often 1024). A client that stalls keeps its place for at most CLIENT_TIMEOUT.
const MAX_CONNECTIONS: usize = 128;
/// After a failed accept, usually for want of descriptors: wait instead of spinning or stopping.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);
/// Streams skip snapshots that arrive faster than this; the newest one is always sent.
const STREAM_INTERVAL: Duration = Duration::from_millis(100);
const STREAM_KEEPALIVE: Duration = Duration::from_secs(10);

struct Context {
    counter: Arc<AtomicU64>,
    topology: watch::Receiver<TopologyView>,
    streams: Semaphore,
}

pub async fn run_http_server(
    bind_addr: &str,
    shared_counter: Arc<AtomicU64>,
    topology: watch::Receiver<TopologyView>,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(bind_addr).await?;
    println!("[+] Telemetry HTTP/JSON endpoint listening on http://{}", bind_addr);
    serve(listener, shared_counter, topology, MAX_CONNECTIONS).await;
    Ok(())
}

/// Where connections come from: the listener, or in tests one that fails on purpose.
trait Connections {
    fn next(&self) -> impl Future<Output = io::Result<TcpStream>>;
}

impl Connections for TcpListener {
    async fn next(&self) -> io::Result<TcpStream> {
        self.accept().await.map(|(socket, _)| socket)
    }
}

/// Runs until the process ends. Nothing a client does, and no failed accept, stops it: the daemon
/// runs beside it in one `select!`, so its end would be the end of the whole process.
async fn serve(
    listener: impl Connections,
    counter: Arc<AtomicU64>,
    topology: watch::Receiver<TopologyView>,
    max_connections: usize,
) {
    let context = Arc::new(Context { counter, topology, streams: Semaphore::new(MAX_STREAMS) });
    let places = Arc::new(Semaphore::new(max_connections));
    loop {
        // A place first: while all are taken, new clients wait in the kernel's queue.
        let Ok(place) = places.clone().acquire_owned().await else { return };
        match listener.next().await {
            Ok(socket) => {
                let context = context.clone();
                // A client that stalls or hangs up only ends its own task.
                tokio::spawn(async move {
                    drop(answer(socket, &context).await);
                    drop(place);
                });
            }
            Err(e) => {
                eprintln!("[WARN] telemetry accept failed, retrying: {}", e);
                sleep(ACCEPT_RETRY).await;
            }
        }
    }
}

async fn send(socket: &mut TcpStream, bytes: &[u8]) -> std::io::Result<()> {
    timeout(CLIENT_TIMEOUT, socket.write_all(bytes)).await?
}

async fn read_request(socket: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut request = Vec::with_capacity(1024);
    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = socket.read_buf(&mut request).await?;
        if n == 0 || request.len() > MAX_REQUEST_BYTES {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
    Ok(request)
}

async fn answer(mut socket: TcpStream, context: &Context) -> std::io::Result<()> {
    let request = timeout(CLIENT_TIMEOUT, read_request(&mut socket)).await??;
    let req = core::str::from_utf8(&request).unwrap_or("");
    let mut parts = req.lines().next().unwrap_or("").split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    let path = target.split('?').next().unwrap_or("/");

    let origin = req.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.eq_ignore_ascii_case("Origin") { Some(v.trim()) } else { None }
    }).unwrap_or("https://saltobo.com");

    let allowed = match origin {
        "https://saltobo.com" | "https://www.saltobo.com" | "http://localhost:5173" => origin,
        _ => "https://saltobo.com",
    };

    let mut resp = StackBuf::<1536>::new();
    if method == "OPTIONS" {
        let _ = write!(
            resp,
            "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: {}\r\nAccess-Control-Allow-Methods: GET, HEAD, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nAccess-Control-Max-Age: 86400\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            allowed
        );
        return send(&mut socket, resp.as_bytes()).await;
    }

    let mut body = StackBuf::<1024>::new();
    let status = match (method, path) {
        ("GET" | "HEAD", "/telemetry" | "/" | "/health") => {
            write_telemetry_json(&mut body, context.counter.load(Ordering::Relaxed));
            "200 OK"
        }
        ("GET" | "HEAD", "/api/topology/snapshot" | "/topology") => {
            let view = *context.topology.borrow();
            let _ = view.write_snapshot_json(&mut body, monotonic_ms());
            "200 OK"
        }
        ("GET" | "HEAD", "/api/topology/health") => {
            let view = *context.topology.borrow();
            let _ = view.write_health_json(&mut body, monotonic_ms());
            if view.is_healthy(monotonic_ms()) { "200 OK" } else { "503 Service Unavailable" }
        }
        ("GET", "/api/topology/stream") => match context.streams.try_acquire() {
            Ok(_place) => return stream(&mut socket, context.topology.clone(), allowed).await,
            Err(_) => {
                let _ = body.write_str("{\"error\":\"too_many_streams\"}");
                "503 Service Unavailable"
            }
        },
        _ => {
            let _ = body.write_str("{\"error\":\"not_found\"}");
            "404 Not Found"
        }
    };

    let _ = write!(
        resp,
        "HTTP/1.1 {}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status, allowed, body.len
    );
    send(&mut socket, resp.as_bytes()).await?;
    if method != "HEAD" {
        send(&mut socket, body.as_bytes()).await?;
    }
    Ok(())
}

/// Server-Sent Events: a `snapshot` event whenever there is a newer one. Slow clients skip some.
async fn stream(
    socket: &mut TcpStream,
    mut topology: watch::Receiver<TopologyView>,
    allowed: &str,
) -> std::io::Result<()> {
    let mut head = StackBuf::<512>::new();
    let _ = write!(
        head,
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nAccess-Control-Allow-Origin: {}\r\nVary: Origin\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        allowed
    );
    send(socket, head.as_bytes()).await?;
    loop {
        let view = *topology.borrow_and_update();
        if view.snapshot.is_some() {
            let mut event = StackBuf::<1280>::new();
            let _ = write!(event, "event: snapshot\nid: {}\ndata: ", view.seq);
            let _ = view.write_snapshot_json(&mut event, monotonic_ms());
            let _ = event.write_str("\n\n");
            send(socket, event.as_bytes()).await?;
        }
        sleep(STREAM_INTERVAL).await;
        loop {
            match timeout(STREAM_KEEPALIVE, topology.changed()).await {
                Ok(Ok(())) => break,
                // The watcher is gone, so nothing will ever change again.
                Ok(Err(_)) => return Ok(()),
                // Also how a client that has left is noticed while nothing changes.
                Err(_) => send(socket, b": keep-alive\n\n").await?,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_buf_truncates_and_reports_overflow() {
        let mut b = StackBuf::<4>::new();
        assert!(b.write_str("ab").is_ok());
        assert!(b.write_str("cd").is_ok());
        assert!(b.write_str("").is_ok());
        assert!(b.write_str("e").is_err());
        assert_eq!(b.as_bytes(), b"abcd");
        let mut b = StackBuf::<4>::new();
        assert!(b.write_str("abcdef").is_err());
        assert_eq!(b.as_bytes(), b"abcd");
        assert!(StackBuf::<0>::new().write_str("a").is_err());
    }

    #[test]
    fn telemetry_reports_the_counter_and_fits_its_buffer() {
        for ticks in [0, u64::MAX] {
            let mut b = StackBuf::<512>::new();
            write_telemetry_json(&mut b, ticks);
            let s = core::str::from_utf8(b.as_bytes()).unwrap();
            assert!(s.contains(&format!("\"daemon_ticks\": {ticks},")), "{s}");
            assert!(s.ends_with('}'), "cut off: {s}");
        }
    }

    // ---- topology routes ---------------------------------------------------

    use crate::topology::tests::{sample, view_of};
    use std::net::SocketAddr;

    async fn start(view: TopologyView) -> (SocketAddr, watch::Sender<TopologyView>) {
        let (sender, receiver) = watch::channel(view);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, Arc::new(AtomicU64::new(7)), receiver, MAX_CONNECTIONS));
        (address, sender)
    }

    /// Fails the way a process out of descriptors does, a few times, then accepts normally.
    struct FailingFirst {
        listener: TcpListener,
        failures_left: AtomicU64,
    }

    impl Connections for FailingFirst {
        async fn next(&self) -> io::Result<TcpStream> {
            let left = self.failures_left.load(Ordering::Relaxed);
            if left > 0 {
                self.failures_left.store(left - 1, Ordering::Relaxed);
                return Err(io::Error::from_raw_os_error(libc::EMFILE));
            }
            self.listener.next().await
        }
    }

    #[tokio::test]
    async fn failed_accepts_do_not_stop_the_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let failing = FailingFirst { listener, failures_left: AtomicU64::new(3) };
        let (_sender, receiver) = watch::channel(view_of(sample(5), 1));
        let server = tokio::spawn(serve(failing, Arc::new(AtomicU64::new(0)), receiver, MAX_CONNECTIONS));
        let (head, _) = ask(address, "GET /health").await;
        assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
        assert!(!server.is_finished());
        server.abort();
    }

    #[tokio::test]
    async fn clients_beyond_the_cap_wait_for_a_free_place() {
        let (_sender, receiver) = watch::channel(view_of(sample(5), 1));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, Arc::new(AtomicU64::new(0)), receiver, 2));
        let idle = [TcpStream::connect(address).await.unwrap(), TcpStream::connect(address).await.unwrap()];
        sleep(Duration::from_millis(100)).await;

        let mut third = TcpStream::connect(address).await.unwrap();
        third.write_all(b"GET /health HTTP/1.1\r\n\r\n").await.unwrap();
        let mut byte = [0u8; 1];
        assert!(timeout(Duration::from_millis(500), third.read(&mut byte)).await.is_err(), "answered beyond the cap");

        // One idle client leaves; its place goes to the one that waited.
        let [leaving, _staying] = idle;
        drop(leaving);
        let mut reply = String::new();
        timeout(Duration::from_secs(5), third.read_to_string(&mut reply)).await.unwrap().unwrap();
        assert!(reply.starts_with("HTTP/1.1 200 OK"), "{reply}");
    }

    async fn ask(address: SocketAddr, line: &str) -> (String, String) {
        let mut s = TcpStream::connect(address).await.unwrap();
        s.write_all(format!("{line} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
        let mut reply = String::new();
        timeout(Duration::from_secs(5), s.read_to_string(&mut reply)).await.unwrap().unwrap();
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        (head.to_owned(), body.to_owned())
    }

    #[tokio::test]
    async fn snapshot_is_served_and_head_matches_get() {
        let (address, sender) = start(view_of(sample(418), 3)).await;
        for path in ["/api/topology/snapshot", "/topology", "/topology?x=1"] {
            let (head, body) = ask(address, &format!("GET {path}")).await;
            assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
            assert!(head.contains(&format!("Content-Length: {}", body.len())));
            for part in ["\"seq\":3,", "\"generation\":418,", "\"graph_hash\":\"0x", "\"freshness\":\"LIVE\""] {
                assert!(body.contains(part), "{part} is missing from {body}");
            }
        }
        for path in ["/api/topology/snapshot", "/api/topology/health", "/telemetry"] {
            let (head, body) = ask(address, &format!("HEAD {path}")).await;
            assert!(head.starts_with("HTTP/1.1 200 OK") && body.is_empty(), "{path}: {head}");
            assert!(!head.contains("Content-Length: 0"));
        }
        // Reading changed nothing.
        assert_eq!(sender.borrow().snapshot, Some(sample(418)));
        assert!(ask(address, "GET /telemetry").await.1.contains("\"daemon_ticks\": 7,"));
        assert!(ask(address, "POST /topology").await.0.starts_with("HTTP/1.1 404"));
    }

    #[tokio::test]
    async fn without_a_snapshot_no_numbers_are_invented() {
        let (address, _sender) = start(TopologyView::default()).await;
        let (head, body) = ask(address, "GET /api/topology/snapshot").await;
        assert!(head.starts_with("HTTP/1.1 200 OK"));
        assert_eq!(body, "{\"freshness\":\"NO SNAPSHOT\",\"attached\":false,\"seq\":0}");
        let (head, body) = ask(address, "GET /api/topology/health").await;
        assert!(head.starts_with("HTTP/1.1 503"));
        assert_eq!(body, "{\"attached\":false,\"stale\":true,\"last_seen_age_ms\":null}");
    }

    #[tokio::test]
    async fn stalled_and_oversized_clients_do_not_block_others() {
        let (address, _sender) = start(view_of(sample(1), 1)).await;
        let mut stalled = Vec::new();
        for _ in 0..50 {
            let mut s = TcpStream::connect(address).await.unwrap();
            s.write_all(b"GET /topo").await.unwrap();
            stalled.push(s);
        }
        let mut big = TcpStream::connect(address).await.unwrap();
        // The server may hang up before everything is written.
        let _ = big.write_all(&vec![b'a'; MAX_REQUEST_BYTES * 4]).await;
        let replies = (0..20).map(|_| tokio::spawn(ask(address, "GET /topology")));
        for reply in replies.collect::<Vec<_>>() {
            assert!(reply.await.unwrap().0.starts_with("HTTP/1.1 200 OK"));
        }
    }

    #[tokio::test]
    async fn stream_sends_one_event_per_change() {
        let (address, sender) = start(TopologyView::default()).await;
        let mut s = TcpStream::connect(address).await.unwrap();
        s.write_all(b"GET /api/topology/stream HTTP/1.1\r\n\r\n").await.unwrap();
        let mut seen = String::new();
        for seq in 1..=3u64 {
            sleep(STREAM_INTERVAL * 2).await;
            assert_eq!(seen.matches("event: snapshot").count() as u64, seq - 1);
            sender.send_replace(view_of(sample(seq * 10), seq));
            while !seen.contains(&format!("id: {seq}\n")) || !seen.ends_with("\n\n") {
                let mut chunk = [0u8; 2048];
                let n = timeout(Duration::from_secs(5), s.read(&mut chunk)).await.unwrap().unwrap();
                seen += core::str::from_utf8(&chunk[..n]).unwrap();
            }
        }
        assert!(seen.contains("text/event-stream") && seen.contains("\"generation\":30,"));
    }
}
