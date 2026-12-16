//! The real binary, on a port of its own, over real sockets.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

struct Server {
    child: Child,
    addr: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(disk: &str) -> Server {
    let mut child = Command::new(env!("CARGO_BIN_EXE_volatile_os_engine"))
        .args(["--listen", "127.0.0.1:0"])
        .env("TARGET_DISK", disk)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the server");
    let stdout = child.stdout.take().unwrap();
    let mut lines = BufReader::new(stdout).lines();
    let addr = loop {
        let line = lines
            .next()
            .expect("server ended before listening")
            .unwrap();
        if let Some((_, rest)) = line.split_once("] on ") {
            break rest.trim_end_matches('.').to_string();
        }
    };
    Server { child, addr }
}

/// Sends `request`, reads until the server closes, and returns what came back.
fn exchange(addr: &str, request: &[u8]) -> std::io::Result<String> {
    let mut s = TcpStream::connect(addr)?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    // The server may close before the body is all sent; what counts is the reply.
    let _ = s.write_all(request);
    let mut reply = Vec::new();
    s.read_to_end(&mut reply)?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

fn body_of(reply: &str) -> &str {
    let (head, body) = reply.split_once("\r\n\r\n").expect("no end of headers");
    let len: usize = head
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .expect("no Content-Length")
        .parse()
        .unwrap();
    assert_eq!(body.len(), len, "body shorter than Content-Length");
    body
}

#[test]
fn a_plain_get_is_answered_with_json() {
    let server = start("sda");
    let reply = exchange(&server.addr, b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    assert!(reply.starts_with("HTTP/1.1 200 OK\r\n"), "{reply}");
    assert!(body_of(&reply).contains("\"engine_status\": \"HYPERTOWER_ACTIVE\""));
}

#[test]
fn every_client_gets_the_whole_reply_even_with_a_request_body() {
    let server = start("sda");
    let body = vec![b'x'; 64 * 1024];
    let mut request = format!(
        "POST / HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    request.extend_from_slice(&body);
    let mut failures = Vec::new();
    for i in 0..200 {
        match exchange(&server.addr, &request) {
            Ok(r) if r.starts_with("HTTP/1.1 200 OK\r\n") => {}
            Ok(r) => failures.push(format!("#{i}: {} bytes, {:?}", r.len(), r.get(..40))),
            Err(e) => failures.push(format!("#{i}: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of 200 lost the reply: {:?}",
        failures.len(),
        &failures[..failures.len().min(5)]
    );
}

#[test]
fn a_disk_that_does_not_exist_is_reported_not_shown_as_zero() {
    let server = start("ht_no_such_disk");
    let reply = exchange(&server.addr, b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let body = body_of(&reply);
    assert!(body.contains("\"disk_found\": false"), "{body}");
    assert!(
        body.contains("\"target_disk\": \"ht_no_such_disk\""),
        "{body}"
    );
}
