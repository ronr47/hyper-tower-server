//! Read-only HTTP view of a run. Nothing a client sends can change the run.
//!
//!   /                    the web dashboard
//!   /api/state           the run as it is now, as JSON
//!   /api/changes?from=N  the changes from number N on; together they rebuild any earlier moment
//!   /metrics             the headline numbers, for Prometheus

use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::run::{Run, Stage, View};

const DASHBOARD: &str = include_str!("dashboard.html");
/// Also the most connections served at once; further ones wait in the kernel's queue.
const WORKERS: usize = 4;
const MAX_REQUEST_BYTES: usize = 8 * 1024;
/// Keeps a reply below about 300 kB. Clients ask again until they have `total` changes.
const CHANGES_PER_REPLY: usize = 4096;
const CLIENT_DEADLINE: Duration = Duration::from_secs(2);

struct Response {
    status: &'static str,
    content_type: &'static str,
    body: String,
}

impl Response {
    fn ok(content_type: &'static str, body: String) -> Self {
        Self { status: "200 OK", content_type, body }
    }

    fn error(status: &'static str) -> Self {
        Self { status, content_type: "text/plain; charset=utf-8", body: format!("{status}\n") }
    }
}

/// Starts the workers and returns. They run until the process ends.
pub fn serve(listener: TcpListener, stage: &Arc<Stage>) -> io::Result<()> {
    for id in 0..WORKERS {
        let (listener, stage) = (listener.try_clone()?, Arc::clone(stage));
        thread::Builder::new().name(format!("http-{id}")).spawn(move || loop {
            match listener.accept() {
                // A client that hangs up or stalls is its own problem, not the run's.
                Ok((stream, _)) => drop(answer(stream, &stage)),
                // Usually out of file descriptors: wait instead of spinning.
                Err(_) => thread::sleep(Duration::from_millis(100)),
            }
        })?;
    }
    Ok(())
}

fn answer(mut stream: TcpStream, stage: &Stage) -> io::Result<()> {
    stream.set_write_timeout(Some(CLIENT_DEADLINE))?;
    let request = read_head(&mut stream)?;
    stage.count_http_request();

    let mut words = request.split(' ');
    let method = words.next().unwrap_or_default();
    let target = words.next().unwrap_or_default();
    let response = route(method, target, &stage.view());

    let Response { status, content_type, body } = response;
    let allow = if status.starts_with("405") { "Allow: GET, HEAD\r\n" } else { "" };
    let head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         {allow}\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; \
         script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    if method != "HEAD" {
        stream.write_all(body.as_bytes())?;
    }
    stream.flush()
}

/// Reads up to the blank line. The deadline covers the whole request, not each read, so a client
/// that sends one byte at a time cannot hold a worker.
fn read_head(stream: &mut TcpStream) -> io::Result<String> {
    let deadline = Instant::now() + CLIENT_DEADLINE;
    let mut head = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        let n = stream.read(&mut chunk)?;
        if n == 0 || head.len() + n > MAX_REQUEST_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        head.extend_from_slice(&chunk[..n]);
    }
    let first_line = head.split(|&b| b == b'\r').next().unwrap_or_default();
    Ok(String::from_utf8_lossy(first_line).into_owned())
}

fn route(method: &str, target: &str, view: &View) -> Response {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if !matches!(method, "GET" | "HEAD") {
        return Response::error("405 Method Not Allowed");
    }
    match path {
        "/" => Response::ok("text/html; charset=utf-8", DASHBOARD.to_owned()),
        "/api/state" => Response::ok("application/json", state_json(view)),
        "/api/changes" => {
            let from = query.split('&').find_map(|pair| pair.strip_prefix("from=")).unwrap_or("0");
            match from.parse() {
                Ok(from) => Response::ok("application/json", changes_json(&view.run, from)),
                Err(_) => Response::error("400 Bad Request"),
            }
        }
        "/metrics" => Response::ok("text/plain; version=0.0.4; charset=utf-8", metrics(view)),
        _ => Response::error("404 Not Found"),
    }
}

fn optional(weight: Option<i32>) -> String {
    weight.map_or("null".to_owned(), |w| w.to_string())
}

/// Each change is `[generation, from, to, before, after, score, hash]`.
fn changes_json(run: &Run, from: usize) -> String {
    let changes = run.changes.starting_at(from).take(CHANGES_PER_REPLY).map(|c| {
        format!(
            r#"[{},{},{},{},{},{},"{:#018x}"]"#,
            c.generation, c.from, c.to, optional(c.before), optional(c.after), c.score, c.hash
        )
    });
    let changes = changes.collect::<Vec<_>>().join(",");
    format!(r#"{{"from":{from},"total":{},"changes":[{changes}]}}"#, run.changes.len())
}

/// Every string in here is made of digits and fixed words, so none needs escaping.
/// The seed and hash are strings because JavaScript numbers cannot hold 64 bits.
fn state_json(view: &View) -> String {
    let run = &view.run;
    let list = |items: Vec<String>| items.join(",");

    let edges = run.genome.edges.iter();
    let edges = list(edges.map(|e| format!("[{},{},{}]", e.from, e.to, e.weight_milli)).collect());
    let points = list(run.history.points.iter().map(i64::to_string).collect());
    let changes = run.changes.newest_first().take(8).map(|c| {
        format!(
            r#"{{"generation":{},"from":{},"to":{},"before":{},"after":{}}}"#,
            c.generation, c.from, c.to, optional(c.before), optional(c.after)
        )
    });
    let changes = list(changes.collect());
    let measured = view.measured_speed.map_or("null".to_owned(), |s| format!("{s:.1}"));

    format!(
        concat!(
            r#"{{"phase":"{}","speed":{},"measured_speed":{},"#,
            r#""seed":"{:#x}","nodes":{},"candidates":{},"rules":{},"#,
            r#""generation":{},"accepted":{},"since_last_change":{},"#,
            r#""score":{},"ceiling":{},"percent":{:.1},"#,
            r#""edge_limit":{},"nodes_reached":{},"hash":"{:#018x}","replay":"{}","#,
            r#""history":{{"stride":{},"points":[{}]}},"changes":[{}],"edges":[{}]}}"#
        ),
        view.phase(), view.speed, measured,
        run.params.seed, run.params.nodes, run.params.candidates, run.params.rules.number(),
        run.generation, run.accepted, run.since_last_change(),
        run.score, run.ceiling, run.percent_of_ceiling(),
        run.edge_limit(), run.nodes_reached, run.hash, run.replay_command(),
        run.history.stride, points, changes, edges
    )
}

fn metrics(view: &View) -> String {
    let run = &view.run;
    let mut out = String::new();
    for (name, kind, help, value) in [
        ("generations_total", "counter", "Generations finished.", run.generation as i64),
        ("accepted_total", "counter", "Generations that changed the graph.", run.accepted as i64),
        ("score", "gauge", "Score of the current graph.", run.score),
        ("score_ceiling", "gauge", "Highest possible score for this many nodes.", run.ceiling),
        ("edges", "gauge", "Edges in the current graph.", run.genome.edges.len() as i64),
        ("running", "gauge", "1 while generations advance.", (view.phase() == "running") as i64),
        ("http_requests_total", "counter", "HTTP requests received.", view.http_requests as i64),
    ] {
        // Writing to a String cannot fail.
        let _ = write!(
            out,
            "# HELP det_topo_evo_{name} {help}\n# TYPE det_topo_evo_{name} {kind}\ndet_topo_evo_{name} {value}\n"
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{tests::PARAMS, Run};

    fn start() -> (std::net::SocketAddr, Arc<Stage>) {
        let stage = Arc::new(Stage::new(&Run::replay(PARAMS, 300).unwrap(), 20));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        serve(listener, &stage).unwrap();
        (address, stage)
    }

    fn send(address: std::net::SocketAddr, request: &str) -> String {
        let mut s = TcpStream::connect(address).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        s.read_to_string(&mut reply).unwrap();
        reply
    }

    #[test]
    fn routes_answer_and_the_run_is_untouched() {
        let (address, stage) = start();
        let before = stage.view().run.hash;
        for (request, status, contains) in [
            ("GET / HTTP/1.1\r\n\r\n", "200 OK", "<!DOCTYPE html>"),
            ("GET /api/state?x=1 HTTP/1.1\r\n\r\n", "200 OK", "\"generation\":300"),
            ("GET /metrics HTTP/1.1\r\n\r\n", "200 OK", "det_topo_evo_generations_total 300\n"),
            ("GET /api/changes HTTP/1.1\r\n\r\n", "200 OK", "[1,2,8,null,493,524,\"0x70e0954390d1b979\"]"),
            ("GET /api/changes?from=99999999 HTTP/1.1\r\n\r\n", "200 OK", "\"changes\":[]}"),
            ("GET /api/changes?from=-1 HTTP/1.1\r\n\r\n", "400", "400 Bad Request"),
            ("GET /nope HTTP/1.1\r\n\r\n", "404", "404 Not Found"),
            ("POST / HTTP/1.1\r\n\r\n", "405", "Allow: GET, HEAD"),
            ("\r\n\r\n", "405", ""),
        ] {
            let reply = send(address, request);
            assert!(reply.starts_with(&format!("HTTP/1.1 {status}")), "{request:?}: {reply}");
            assert!(reply.contains(contains), "{request:?}");
        }
        let view = stage.view();
        assert_eq!((view.run.hash, view.http_requests), (before, 9));
    }

    #[test]
    fn changes_arrive_in_parts_without_gaps() {
        let run = Run::replay(PARAMS, 300).unwrap();
        let total = run.changes.len();
        let count = |json: &str| json.matches(",\"0x").count();
        assert_eq!(count(&changes_json(&run, 0)), total);
        assert_eq!(count(&changes_json(&run, total - 2)), 2);
        assert!(changes_json(&run, total - 2).contains(&format!("\"total\":{total},")));
        let last = format!("{:#018x}\"]]}}", run.hash);
        assert!(changes_json(&run, total - 1).ends_with(&last));
    }

    #[test]
    fn head_sends_the_length_but_no_body() {
        let reply = send(start().0, "HEAD / HTTP/1.1\r\n\r\n");
        assert!(reply.contains(&format!("Content-Length: {}\r\n", DASHBOARD.len())));
        assert!(reply.ends_with("\r\n\r\n"));
    }

    #[test]
    fn stalled_and_oversized_clients_do_not_block_others() {
        let (address, _) = start();
        let stalled: Vec<_> = (0..WORKERS).map(|_| TcpStream::connect(address).unwrap()).collect();
        let began = Instant::now();
        assert!(send(address, "GET /metrics HTTP/1.1\r\n\r\n").contains("200 OK"));
        assert!(began.elapsed() < CLIENT_DEADLINE * 2);
        drop(stalled);
        let mut s = TcpStream::connect(address).unwrap();
        // The server may hang up before everything is written.
        let _ = s.write_all(&vec![b'a'; MAX_REQUEST_BYTES * 4]);
        assert!(send(address, "GET /metrics HTTP/1.1\r\n\r\n").contains("200 OK"));
    }
}
