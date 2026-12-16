//! `ht ai` end to end: the real binary against a stand-in server on 127.0.0.1.
//!
//! The live test at the bottom talks to a real llama-server and is ignored by default:
//!   HT_AI_LIVE_HOST=127.0.0.1:18080 cargo test --test ai -- --ignored

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// What the stand-in server saw: method, path and body of each request.
type Seen = mpsc::Receiver<(String, String, String)>;

/// Serves `respond(method, path) -> raw HTTP reply` until the test ends.
fn server(respond: fn(&str, &str) -> Option<Vec<u8>>) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            thread::spawn(move || handle(stream, respond, tx));
        }
    });
    (addr, rx)
}

fn handle(mut s: TcpStream, respond: fn(&str, &str) -> Option<Vec<u8>>, tx: mpsc::Sender<(String, String, String)>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = s.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let length = head
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .map_or(0, |v| v.trim().parse::<usize>().unwrap());
    while buf.len() < head_end + 4 + length {
        let n = s.read(&mut chunk).unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, path) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
    let body = String::from_utf8_lossy(&buf[head_end + 4..]).into_owned();
    let _ = tx.send((method.clone(), path.clone(), body));
    match respond(&method, &path) {
        Some(reply) => {
            let _ = s.write_all(&reply);
        }
        // Say nothing and hold the connection, like a hung server.
        None => thread::sleep(Duration::from_secs(30)),
    }
}

fn ok_json(body: &str) -> Option<Vec<u8>> {
    Some(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes())
}

fn ht_ai(args: &[&str], stdin: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ht"));
    cmd.arg("ai").args(args);
    for k in ["HT_AI_HOST", "HT_AI_BACKEND", "HT_AI_MODEL"] {
        cmd.env_remove(k);
    }
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    if let Some(text) = stdin {
        let mut pipe = child.stdin.take().unwrap();
        if let Err(err) = pipe.write_all(text.as_bytes()) {
            assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe, "unexpected stdin write error: {err}");
        }
    }
    child.wait_with_output().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

const LLAMA_REPLY: &str = r#"{"model":"Qwen3-8B","choices":[{"index":0,"message":{"role":"assistant","content":"<think>\n\n</think>\n\nThree lines."},"finish_reason":"stop"}],"usage":{"prompt_tokens":21,"completion_tokens":3},"timings":{"prompt_per_second":250.0,"predicted_per_second":12.5}}"#;

#[test]
fn ask_pipes_stdin_pins_sampling_and_prints_json() {
    let (addr, seen) = server(|m, p| (m == "POST" && p == "/v1/chat/completions").then(|| ok_json(LLAMA_REPLY)).flatten());
    let out = ht_ai(&["--host", &addr, "--json", "--seed", "7", "summarize"], Some("line one\n\"quoted\" line two\n"));
    assert!(out.status.success(), "{}", text(&out.stderr));
    let (method, path, body) = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!((method.as_str(), path.as_str()), ("POST", "/v1/chat/completions"));
    assert!(body.contains(r#""temperature":0,"seed":7,"max_tokens":1024,"stream":false"#), "{body}");
    assert!(body.contains(r#""content":"summarize\n\nline one\n\"quoted\" line two\n""#), "{body}");
    let stdout = text(&out.stdout);
    assert_eq!(stdout.lines().count(), 1, "one line of JSON: {stdout}");
    for part in [r#""ok":true"#, r#""backend":"llamacpp""#, r#""content":"Three lines.""#, r#""seed":7"#,
        r#""prompt_tokens":21"#, r#""gen_tok_per_sec":12.5"#, r#""finish_reason":"stop""#] {
        assert!(stdout.contains(part), "{part} missing from {stdout}");
    }
}

#[test]
fn plain_output_is_just_the_answer() {
    let (addr, _seen) = server(|_, _| ok_json(LLAMA_REPLY));
    let out = ht_ai(&["--host", &addr, "say", "it"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "Three lines.\n");
}

#[test]
fn ollama_gets_its_own_api_and_chunked_replies_work() {
    let (addr, seen) = server(|_, p| {
        (p == "/api/chat").then(|| {
            let body = r#"{"model":"qwen3:8b","message":{"role":"assistant","content":"pong"},"done":true,"done_reason":"stop","prompt_eval_count":8,"prompt_eval_duration":400000000,"eval_count":2,"eval_duration":1000000000}"#;
            let (a, b) = body.split_at(40);
            format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n", a.len(), b.len()).into_bytes()
        })
    });
    let out = ht_ai(&["--backend", "ollama", "--host", &addr, "-m", "qwen3:8b", "--json", "ping"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let (_, path, body) = seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(path, "/api/chat");
    assert!(body.contains(r#""model":"qwen3:8b""#) && body.contains(r#""options":{"temperature":0,"seed":42"#), "{body}");
    let stdout = text(&out.stdout);
    assert!(stdout.contains(r#""content":"pong""#) && stdout.contains(r#""gen_tok_per_sec":2"#), "{stdout}");
}

#[test]
fn server_errors_exit_1_with_the_reason() {
    let (addr, _seen) = server(|_, _| {
        let body = r#"{"error":{"code":500,"message":"model crashed","type":"server_error"}}"#;
        Some(format!("HTTP/1.1 500 Internal Server Error\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes())
    });
    let out = ht_ai(&["--host", &addr, "x"], None);
    assert_eq!(out.status.code(), Some(1));
    let err = text(&out.stderr);
    assert!(err.starts_with("ht: ai: ") && err.contains("HTTP 500") && err.contains("model crashed"), "{err}");
}

#[test]
fn a_hung_server_hits_the_timeout() {
    let (addr, _seen) = server(|_, _| None);
    let start = Instant::now();
    let out = ht_ai(&["--host", &addr, "--timeout", "1", "--json", "x"], None);
    assert_eq!(out.status.code(), Some(1));
    assert!(start.elapsed() < Duration::from_secs(5), "took {:?}", start.elapsed());
    assert!(text(&out.stderr).contains("timed out after 1s"), "{}", text(&out.stderr));
    assert!(text(&out.stdout).starts_with(r#"{"ok":false,"error":"#));
}

#[test]
fn nothing_is_sent_to_a_non_loopback_host() {
    for host in ["192.168.1.1:8081", "localhost:18080", "0.0.0.0:18080"] {
        let out = ht_ai(&["--host", host, "secret"], Some("private data"));
        assert_eq!(out.status.code(), Some(2), "{host}");
        assert!(text(&out.stderr).starts_with("ht: ai: "), "{host}");
    }
    let out = ht_ai(&["--json"], None);
    assert_eq!(out.status.code(), Some(2), "no prompt is a usage error");
}

#[test]
fn doctor_knows_llama_cpp_from_an_impostor() {
    let (addr, _seen) = server(|_, p| match p {
        "/health" => ok_json(r#"{"status":"ok"}"#),
        "/props" => ok_json(r#"{"default_generation_settings":{"n_ctx":8192},"model_path":"/opt/models/Qwen3-8B-Q4_K_M.gguf"}"#),
        _ => None,
    });
    let out = ht_ai(&["doctor", "--host", &addr, "--json"], None);
    assert!(out.status.success(), "{} {}", text(&out.stdout), text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.contains(r#""ok":true"#) && stdout.contains(r#""model":"Qwen3-8B-Q4_K_M.gguf""#), "{stdout}");
    // The stand-in is this test process, which holds no GPU memory.
    assert!(stdout.contains(r#""gpu":"none""#), "{stdout}");

    let (addr, _seen) = server(|_, _| {
        let body = "<html><h1>Error code: 404</h1></html>";
        Some(format!("HTTP/1.0 404 Not Found\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes())
    });
    let out = ht_ai(&["doctor", "--host", &addr], None);
    assert_eq!(out.status.code(), Some(1));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("another program owns this port") && stdout.contains("UNHEALTHY"), "{stdout}");

    let (addr, _seen) = server(|_, p| match p {
        "/health" => Some(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 47\r\n\r\n{\"error\":{\"code\":503,\"message\":\"Loading model\"}}".to_vec()),
        "/props" => ok_json(r#"{"default_generation_settings":{},"model_path":""}"#),
        _ => None,
    });
    let out = ht_ai(&["doctor", "--host", &addr], None);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("still loading"), "{}", text(&out.stdout));
}

#[test]
fn doctor_reads_ollama_offload() {
    let (addr, _seen) = server(|_, p| match p {
        "/api/version" => ok_json(r#"{"version":"0.13.0"}"#),
        "/api/ps" => ok_json(r#"{"models":[{"name":"qwen3:8b","size":6000000000,"size_vram":3000000000}]}"#),
        _ => None,
    });
    let out = ht_ai(&["doctor", "--backend", "ollama", "--host", &addr, "-m", "qwen3:8b"], None);
    assert!(out.status.success(), "{}", text(&out.stdout));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("ollama 0.13.0") && stdout.contains("partial") && stdout.contains("(50%)"), "{stdout}");

    let out = ht_ai(&["doctor", "--backend", "ollama", "--host", &addr, "-m", "llama3"], None);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("llama3 is not loaded"));
}

#[test]
fn doctor_with_nothing_listening_is_unhealthy_not_a_crash() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let out = ht_ai(&["doctor", "--host", &format!("127.0.0.1:{port}")], None);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("cannot reach"), "{}", text(&out.stdout));
}

/// Against a real server: `ht ai serve` in one terminal, then run with --ignored.
#[test]
#[ignore]
fn live_llama_server_answers_deterministically() {
    let host = std::env::var("HT_AI_LIVE_HOST").unwrap_or_else(|_| "127.0.0.1:18080".into());
    let doctor = ht_ai(&["doctor", "--host", &host], None);
    assert!(doctor.status.success(), "{}", text(&doctor.stdout));
    let ask = |seed: &str| {
        let out = ht_ai(&["--host", &host, "--seed", seed, "--max-tokens", "24", "Reply with exactly: READY"], None);
        assert!(out.status.success(), "{}", text(&out.stderr));
        text(&out.stdout)
    };
    let first = ask("42");
    assert!(first.contains("READY"), "{first}");
    assert_eq!(first, ask("42"), "same seed and temperature 0 gave different answers");
    let piped = ht_ai(&["--host", &host, "--max-tokens", "16", "--json", "What number is this? Answer with the digits only."], Some("1234"));
    assert!(piped.status.success());
    assert!(text(&piped.stdout).contains("1234"), "{}", text(&piped.stdout));
}
