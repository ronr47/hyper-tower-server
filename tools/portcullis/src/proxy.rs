//! Newline-delimited JSON-RPC proxy. Messages are always re-serialised from the parsed form,
//! so the server sees exactly what was checked (no duplicate-key or encoding smuggling).
use crate::gate::Gate;
use crate::util::*;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Methods that carry no tool output and need no rule. Everything else is gated.
const OPEN_METHODS: &[&str] = &[
    "initialize",
    "ping",
    "server/discover",
    "tools/list",
    "prompts/list",
    "resources/list",
    "resources/templates/list",
    "logging/setLevel",
    "subscriptions/listen",
];

struct Pending {
    method: String,
    subject: Option<String>,
    modern: bool,
    started: Instant,
}

struct Proxy {
    gate: Gate,
    pending: HashMap<String, Pending>,
    server_pending: HashMap<String, ()>,
}

enum Out {
    Server(Value),
    Client(Value),
    Nothing,
}

enum ToServer {
    Line(String),
    Close,
}

fn error(id: &Value, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32600, "message": format!("Portcullis: {message}")}})
}

/// Tool refusals are execution errors, so the model sees them and can change course.
fn refusal(id: &Value, p: &Pending, code: &str, message: &str) -> Value {
    if p.method != "tools/call" {
        return error(id, &format!("[{code}] {message}"));
    }
    let mut r = json!({
        "content": [{"type": "text", "text": format!("Blocked by Portcullis [{code}]: {message}")}],
        "isError": true,
    });
    if p.modern {
        r["resultType"] = json!("complete");
    }
    json!({"jsonrpc": "2.0", "id": id, "result": r})
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

impl Proxy {
    fn on_client_line(&mut self, line: &[u8]) -> Out {
        let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(line) else {
            return Out::Client(error(&Value::Null, "message is not a single JSON-RPC object"));
        };
        let id = m.get("id").cloned();
        let reply = |msg: &str| match &id {
            Some(id) if valid_id(id) => Out::Client(error(id, msg)),
            _ => Out::Client(error(&Value::Null, msg)),
        };
        // Some servers match keys case-insensitively; extra keys could override checked ones.
        if m.keys().any(|k| !["jsonrpc", "id", "method", "params", "result", "error"].contains(&k.as_str())) {
            return reply("unexpected top-level key");
        }
        if m.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || id.as_ref().is_some_and(|i| !valid_id(i)) {
            return reply("not a valid JSON-RPC 2.0 message");
        }
        let Some(method) = m.get("method") else {
            // A response to something the server asked the client.
            let known = id.as_ref().is_some_and(|i| self.server_pending.remove(&canonical(i)).is_some());
            if !known {
                return Out::Nothing;
            }
            let mut v = Value::Object(m);
            self.redact(&mut v);
            return Out::Server(v);
        };
        let Some(method) = method.as_str().map(String::from) else { return reply("method must be a string") };
        if m.contains_key("result") || m.contains_key("error") {
            return reply("message is both request and response");
        }
        let empty = Map::new();
        let params = match m.get("params") {
            None => &empty,
            Some(Value::Object(p)) => p,
            Some(_) => return reply("params must be an object"),
        };
        let Some(id) = id else {
            // Requests sent as notifications would bypass the gate.
            if !method.starts_with("notifications/") {
                return Out::Nothing;
            }
            if method == "notifications/cancelled" {
                if let Some(r) = params.get("requestId") {
                    self.pending.remove(&canonical(r));
                }
            }
            return Out::Server(Value::Object(m));
        };
        let key = canonical(&id);
        if self.pending.contains_key(&key) {
            return error_out(&id, "request id is already in flight");
        }
        let modern = params
            .get("_meta")
            .and_then(|x| x.get("io.modelcontextprotocol/protocolVersion"))
            .is_some();
        let mut p = Pending { method: method.clone(), subject: None, modern, started: Instant::now() };
        if !OPEN_METHODS.contains(&method.as_str()) {
            let (subject, args, extra);
            if method == "tools/call" {
                const KEYS: [&str; 6] = ["name", "arguments", "_meta", "inputResponses", "requestState", "task"];
                if params.keys().any(|k| !KEYS.contains(&k.as_str())) {
                    return error_out(&id, "unexpected key in tools/call params");
                }
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return error_out(&id, "tools/call needs a tool name");
                };
                if !crate::store::valid_name(name) {
                    return error_out(&id, "invalid tool name");
                }
                args = match params.get("arguments") {
                    None => Map::new(),
                    Some(Value::Object(a)) => a.clone(),
                    Some(_) => return error_out(&id, "arguments must be an object"),
                };
                subject = name.to_string();
                extra = json!([params.get("inputResponses"), params.get("_meta")]);
            } else {
                subject = format!("method:{method}");
                let mut a = params.clone();
                extra = a.remove("_meta").unwrap_or(Value::Null);
                args = a;
            }
            if let Err(d) = self.gate.call(&subject, &args, &extra) {
                return Out::Client(refusal(&id, &p, d.code, &d.message));
            }
            p.subject = Some(subject);
        }
        self.pending.insert(key, p);
        Out::Server(Value::Object(m))
    }

    fn redact(&self, v: &mut Value) -> u64 {
        if !self.gate.policy.secrets.redact_in_results {
            return 0;
        }
        // requestState is opaque to everyone but the server; editing it would corrupt the flow.
        let state = v.get_mut("result").and_then(|r| r.as_object_mut()).and_then(|r| r.remove("requestState"));
        let n = self.gate.scan.redact(v);
        if let Some(s) = state {
            v["result"]["requestState"] = s;
        }
        n
    }

    fn server_may_ask(&self, method: &str) -> bool {
        ["ping", "roots/list"].contains(&method) || self.gate.policy.server_requests.iter().any(|m| m == method)
    }

    fn on_server_line(&mut self, line: &[u8]) -> Out {
        let Ok(Value::Object(mut m)) = serde_json::from_slice::<Value>(line) else {
            eprintln!("portcullis: dropped non-protocol output from server ({} bytes)", line.len());
            return Out::Nothing;
        };
        m.retain(|k, _| ["jsonrpc", "id", "method", "params", "result", "error"].contains(&k.as_str()));
        let id = m.get("id").cloned();
        if let Some(method) = m.get("method") {
            let method = method.as_str().unwrap_or("").to_string();
            m.remove("result");
            m.remove("error");
            let Some(id) = id else {
                if !method.starts_with("notifications/") {
                    return Out::Nothing;
                }
                let mut v = Value::Object(m);
                self.redact(&mut v);
                return Out::Client(v);
            };
            if !valid_id(&id) {
                return Out::Nothing;
            }
            if !self.server_may_ask(&method) {
                if let Err(e) = self.gate.log("server_request_denied", json!({"method": printable(&method)})) {
                    eprintln!("portcullis: {e}");
                }
                return Out::Server(error(&id, "policy does not permit this server request"));
            }
            self.server_pending.insert(canonical(&id), ());
            let mut v = Value::Object(m);
            self.redact(&mut v);
            return Out::Client(v);
        }
        let Some(id) = id else { return Out::Nothing };
        let Some(p) = self.pending.remove(&canonical(&id)) else {
            eprintln!("portcullis: dropped a response that matches no request");
            return Out::Nothing;
        };
        match self.response(&p, m) {
            Ok(v) => Out::Client(v),
            Err((code, e)) => {
                eprintln!("portcullis: withheld a server response: {e}");
                let denied = json!({"tool": p.subject, "reason": code});
                if let Err(e) = self.gate.log("response_withheld", denied) {
                    eprintln!("portcullis: {e}");
                }
                Out::Client(refusal(&id, &p, code, "The server's response was withheld."))
            }
        }
    }

    fn response(&mut self, p: &Pending, mut m: Map<String, Value>) -> Result<Value, (&'static str, String)> {
        let bad = |e: &str| ("invalid_response", e.to_string());
        let internal = |e: String| ("internal_error", e);
        if m.contains_key("result") == m.contains_key("error") {
            return Err(bad("response needs exactly one of result and error"));
        }
        if let Some(r) = m.get_mut("result") {
            let r = r.as_object_mut().ok_or_else(|| bad("result is not an object"))?;
            if p.method == "tools/list" {
                r.retain(|k, _| k == "tools" || !k.eq_ignore_ascii_case("tools"));
                let tools = r.get_mut("tools").and_then(Value::as_array_mut).ok_or_else(|| bad("no tools array"))?;
                let g = &mut self.gate;
                let rev = g
                    .store
                    .review_tools(&g.server, tools, &g.policy, &g.scan, &mut g.blocked)
                    .map_err(internal)?;
                let shown: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
                for (t, why) in &rev.blocked {
                    eprintln!("portcullis: quarantined tool {t}: {why}");
                }
                g.log("tools_listed", json!({"shown": shown, "hidden": rev.hidden, "quarantined": rev.blocked}))
                    .map_err(internal)?;
            }
            // Server-level instructions go straight into the model's context.
            if r.get("instructions").is_some_and(|i| self.gate.scan.suspicious(i).is_some()) {
                r.remove("instructions");
                self.gate.log("instructions_removed", json!({})).map_err(internal)?;
            }
            match r.get("resultType").map(|t| t.as_str()) {
                None | Some(Some("complete")) => {}
                Some(Some("input_required")) => {
                    let asks = r.get("inputRequests").and_then(Value::as_object);
                    for ask in asks.into_iter().flat_map(|a| a.values()) {
                        let method = ask.get("method").and_then(Value::as_str).unwrap_or("");
                        if !self.server_may_ask(method) {
                            return Err(("server_request_denied", format!("{method:?} is not permitted")));
                        }
                    }
                }
                _ => return Err(bad("unsupported resultType")),
            }
        }
        let is_error = m.contains_key("error") || m.get("result").is_some_and(|r| r["isError"] == json!(true));
        let mut v = Value::Object(m);
        let hint = p.subject.as_ref().and_then(|_| self.gate.scan.suspicious(&v));
        let redactions = self.redact(&mut v);
        if let Some(subject) = &p.subject {
            if hint.is_some() {
                self.gate.store.mark(&self.gate.session, "untrusted").map_err(internal)?;
            }
            self.gate
                .log(
                    "result",
                    json!({
                        "tool": subject, "error": is_error, "redactions": redactions,
                        "injection_hint": hint, "ms": p.started.elapsed().as_millis() as u64,
                    }),
                )
                .map_err(internal)?;
        }
        Ok(v)
    }
}

fn error_out(id: &Value, msg: &str) -> Out {
    Out::Client(error(id, msg))
}

enum Line {
    Full(Vec<u8>),
    TooLong,
    Eof,
}

fn read_line(r: &mut impl BufRead, max: usize) -> io::Result<Line> {
    let mut buf = Vec::new();
    r.by_ref().take(max as u64 + 1).read_until(b'\n', &mut buf)?;
    if buf.is_empty() {
        return Ok(Line::Eof);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
    } else if buf.len() > max {
        return Ok(Line::TooLong);
    }
    Ok(Line::Full(buf))
}

fn lock(p: &Mutex<Proxy>) -> MutexGuard<'_, Proxy> {
    // A panic while deciding leaves unknown state: stop rather than continue.
    p.lock().unwrap_or_else(|_| {
        eprintln!("portcullis: internal panic; stopping");
        std::process::exit(70)
    })
}

fn to_client(v: &Value) {
    let mut out = io::stdout().lock();
    if out.write_all((canonical(v) + "\n").as_bytes()).and_then(|_| out.flush()).is_err() {
        std::process::exit(0); // The client has gone; the server sees EOF and stops.
    }
}

fn pump_server(stdout: impl Read, proxy: &Mutex<Proxy>, tx: &SyncSender<ToServer>, max: usize) -> String {
    let mut r = BufReader::new(stdout);
    loop {
        let line = match read_line(&mut r, max) {
            Ok(Line::Full(l)) => l,
            Ok(Line::Eof) => return "the server exited".into(),
            Ok(Line::TooLong) => return "the server sent an oversized message".into(),
            Err(e) => return format!("reading from the server failed: {e}"),
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let out = lock(proxy).on_server_line(&line);
        match out {
            Out::Client(v) => to_client(&v),
            // try_send: blocking here while the server blocks on stdout would deadlock.
            Out::Server(v) => {
                if tx.try_send(ToServer::Line(canonical(&v))).is_err() {
                    return "the server stopped reading its input".into();
                }
            }
            Out::Nothing => {}
        }
    }
}

pub fn run(gate: Gate, command: &[String]) -> Res<i32> {
    let max = gate.policy.limits.message_bytes;
    gate.log("session_start", json!({"command": printable(&command[0])}))?;
    let mut child = Command::new(&command[0])
        .args(&command[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start {:?}: {e}", command[0]))?;
    let mut child_in = child.stdin.take().ok_or("no server stdin")?;
    let child_out = child.stdout.take().ok_or("no server stdout")?;
    let proxy = Arc::new(Mutex::new(Proxy { gate, pending: HashMap::new(), server_pending: HashMap::new() }));
    let closing = Arc::new(AtomicBool::new(false));

    let (tx, rx) = sync_channel::<ToServer>(1024);
    std::thread::spawn(move || {
        for msg in rx {
            let ToServer::Line(l) = msg else { break };
            if child_in.write_all((l + "\n").as_bytes()).and_then(|_| child_in.flush()).is_err() {
                break;
            }
        }
    });

    let (done_tx, done_rx) = sync_channel::<()>(1);
    {
        let (proxy, tx, closing) = (proxy.clone(), tx.clone(), closing.clone());
        std::thread::spawn(move || {
            let why = pump_server(child_out, &proxy, &tx, max);
            if !closing.load(Ordering::SeqCst) {
                eprintln!("portcullis: {why}");
                let mut p = lock(&proxy);
                for (id, _) in std::mem::take(&mut p.pending) {
                    let id = serde_json::from_str(&id).unwrap_or(Value::Null);
                    to_client(&error(&id, &why));
                }
                if let Err(e) = p.gate.log("session_end", json!({"cause": why})) {
                    eprintln!("portcullis: {e}");
                }
                std::process::exit(1);
            }
            let _ = done_tx.send(());
        });
    }

    let mut stdin = BufReader::new(io::stdin());
    let mut code = 0;
    loop {
        let line = match read_line(&mut stdin, max) {
            Ok(Line::Full(l)) => l,
            Ok(Line::Eof) => break,
            Ok(Line::TooLong) => {
                to_client(&error(&Value::Null, "message exceeds limits.message_bytes; closing"));
                code = 1;
                break;
            }
            Err(e) => {
                eprintln!("portcullis: reading from the client failed: {e}");
                code = 1;
                break;
            }
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let out = lock(&proxy).on_client_line(&line);
        match out {
            Out::Server(v) => {
                if tx.send(ToServer::Line(canonical(&v))).is_err() {
                    // The server pump is about to report the exit and answer pending requests.
                    std::thread::sleep(Duration::from_secs(2));
                    code = 1;
                    break;
                }
            }
            Out::Client(v) => to_client(&v),
            Out::Nothing => {}
        }
    }

    // Client closed: let the server finish, then stop it.
    closing.store(true, Ordering::SeqCst);
    let _ = tx.try_send(ToServer::Close);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        if Instant::now() >= deadline {
            child.kill().map_err(|e| e.to_string())?;
            child.wait().map_err(|e| e.to_string())?;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if let Err(RecvTimeoutError::Timeout) = done_rx.recv_timeout(Duration::from_secs(1)) {
        eprintln!("portcullis: a child of the server still holds its output open");
    }
    lock(&proxy).gate.log("session_end", json!({"cause": "client closed"}))?;
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Policy;
    use crate::store::{tests::temp, Store};

    fn proxy(tag: &str) -> Proxy {
        let store = Store::open(&temp(tag)).unwrap();
        let policy = Policy::parse("[[rule]]\ntool='a'\naction='allow'\n").unwrap();
        let mut gate = Gate::new(policy, store, "s".into(), "sess".into()).unwrap();
        let mut tools = vec![json!({"name": "a"})];
        gate.store.review_tools("s", &mut tools, &gate.policy, &gate.scan, &mut gate.blocked).unwrap();
        Proxy { gate, pending: HashMap::new(), server_pending: HashMap::new() }
    }

    fn done(p: Proxy) {
        std::fs::remove_dir_all(&p.gate.store.dir).unwrap();
    }

    fn on_client_line(p: &mut Proxy, v: Value) -> Out {
        p.on_client_line(v.to_string().as_bytes())
    }

    fn on_server_line(p: &mut Proxy, v: Value) -> Out {
        p.on_server_line(v.to_string().as_bytes())
    }

    fn call(id: Value, tool: &str) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": tool}})
    }

    fn client(o: Out) -> Value {
        match o {
            Out::Client(v) => v,
            Out::Server(v) => panic!("forwarded to the server: {v}"),
            Out::Nothing => panic!("no reply"),
        }
    }

    #[test]
    fn only_notifications_may_lack_an_id() {
        let mut p = proxy("px-note");
        for method in ["tools/call", "ping", "resources/read", "Notifications/x"] {
            let out = on_client_line(&mut p, json!({"jsonrpc": "2.0", "method": method, "params": {"name": "a"}}));
            assert!(matches!(out, Out::Nothing), "{method}");
        }
        let out = on_client_line(&mut p, json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        assert!(matches!(out, Out::Server(_)));
        done(p);
    }

    #[test]
    fn refused_calls_are_not_left_in_flight() {
        let mut p = proxy("px-flight");
        let r = client(on_client_line(&mut p, call(json!(1), "b")));
        assert_eq!(r["result"]["isError"], true);
        assert!(matches!(on_client_line(&mut p, call(json!(1), "a")), Out::Server(_)));
        assert!(client(on_client_line(&mut p, call(json!(1), "a")))["error"].is_object());
        // 1 and "1" are different ids.
        assert!(matches!(on_client_line(&mut p, call(json!("1"), "a")), Out::Server(_)));
        done(p);
    }

    #[test]
    fn each_request_gets_at_most_one_answer() {
        let mut p = proxy("px-once");
        let answer = json!({"jsonrpc": "2.0", "id": 1, "result": {"content": []}});
        assert!(matches!(on_server_line(&mut p, answer.clone()), Out::Nothing));
        on_client_line(&mut p, call(json!(1), "a"));
        assert!(matches!(on_server_line(&mut p, answer.clone()), Out::Client(_)));
        assert!(matches!(on_server_line(&mut p, answer.clone()), Out::Nothing));
        on_client_line(&mut p, call(json!(1), "a"));
        on_client_line(&mut p, json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}));
        assert!(matches!(on_server_line(&mut p, answer), Out::Nothing));
        done(p);
    }

    #[test]
    fn malformed_server_answers_are_withheld() {
        let mut p = proxy("px-bad");
        for (i, body) in [
            json!({}),
            json!({"result": {}, "error": {}}),
            json!({"result": "text"}),
            json!({"result": {"resultType": 7}}),
        ]
        .into_iter()
        .enumerate()
        {
            on_client_line(&mut p, call(json!(i), "a"));
            let mut m = json!({"jsonrpc": "2.0", "id": i});
            m.as_object_mut().unwrap().extend(body.as_object().unwrap().clone());
            let r = client(on_server_line(&mut p, m));
            assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("[invalid_response]"), "{r}");
        }
        for junk in [&b"not json"[..], b"[]", b"\xff", b""] {
            assert!(matches!(p.on_server_line(junk), Out::Nothing));
        }
        done(p);
    }

    #[test]
    fn line_length_limit_is_exact() {
        let read = |s: &str| read_line(&mut s.as_bytes(), 4).unwrap();
        assert!(matches!(read(""), Line::Eof));
        assert!(matches!(read("\n"), Line::Full(l) if l.is_empty()));
        assert!(matches!(read("1234\n"), Line::Full(l) if l == b"1234"));
        assert!(matches!(read("1234"), Line::Full(l) if l == b"1234"));
        assert!(matches!(read("12345\n"), Line::TooLong));
    }
}
