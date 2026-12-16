//! `ht ai`: ask a language model that runs on this machine, and nowhere else.
//!
//! Contract:
//! - Only literal loopback addresses (127.0.0.0/8, ::1) are accepted, and the connected peer is
//!   checked again, so a prompt or piped file can never leave the host. Hostnames such as
//!   `localhost` are refused: they go through /etc/hosts and the resolver.
//! - Sampling defaults are deterministic (temperature 0, fixed seed). The same model, build and
//!   device give the same answer; a different GPU kernel or batch size may not.
//! - There is no silent fallback between backends: the answer always comes from the one named.
//! - Exit codes: 0 success, 1 the backend failed or is unhealthy, 2 usage or configuration error.

use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use crate::json::{self, Value};

pub const DEFAULT_LLAMACPP_ADDR: &str = "127.0.0.1:18080";
pub const DEFAULT_OLLAMA_ADDR: &str = "127.0.0.1:11434";
/// Chosen by `ht-nexus/bench/llm_bench.sh` on this workstation; see the README for the numbers.
pub const RECOMMENDED_MODEL: &str = "/opt/models/Qwen3-8B-Q4_K_M.gguf";
const LLAMA_SERVER_VULKAN: &str = "src/ai/llama.cpp/build-vulkan/bin/llama-server";
const MAX_STDIN_BYTES: usize = 8 * 1024 * 1024;
const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

// ---- errors ------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub enum AiError {
    /// Bad flags or values: exit 2.
    Usage(String),
    /// A setting that must not be used, such as a non-loopback host: exit 2.
    Config(String),
    /// The backend could not be reached, failed or answered nonsense: exit 1.
    Backend(String),
}

impl AiError {
    pub fn exit_code(&self) -> ExitCode {
        match self {
            AiError::Usage(_) | AiError::Config(_) => ExitCode::from(2),
            AiError::Backend(_) => ExitCode::from(1),
        }
    }
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AiError::Usage(m) | AiError::Config(m) | AiError::Backend(m) => f.write_str(m),
        }
    }
}

fn usage(m: impl Into<String>) -> AiError {
    AiError::Usage(m.into())
}

fn backend(m: impl Into<String>) -> AiError {
    AiError::Backend(m.into())
}

// ---- configuration -----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    LlamaCpp,
    Ollama,
}

impl BackendKind {
    pub fn parse(s: &str) -> Result<Self, AiError> {
        match s {
            "llamacpp" | "llama.cpp" | "llama-server" => Ok(BackendKind::LlamaCpp),
            "ollama" => Ok(BackendKind::Ollama),
            other => Err(usage(format!("unknown backend '{other}' (llamacpp | ollama)"))),
        }
    }

    pub fn default_addr(self) -> &'static str {
        match self {
            BackendKind::LlamaCpp => DEFAULT_LLAMACPP_ADDR,
            BackendKind::Ollama => DEFAULT_OLLAMA_ADDR,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            BackendKind::LlamaCpp => "llamacpp",
            BackendKind::Ollama => "ollama",
        }
    }
}

/// `ip:port` with a literal loopback IP; anything else is refused before a socket is opened.
pub fn parse_loopback(host_port: &str) -> Result<SocketAddr, AiError> {
    let trimmed = host_port.strip_prefix("http://").unwrap_or(host_port).trim_end_matches('/');
    let addr: SocketAddr = trimmed.parse().map_err(|_| {
        AiError::Config(format!(
            "host '{host_port}' must be a literal loopback ip:port such as {DEFAULT_LLAMACPP_ADDR} or [::1]:18080 (names are not resolved)"
        ))
    })?;
    if !addr.ip().is_loopback() {
        return Err(AiError::Config(format!(
            "refusing non-loopback host {addr}: ht ai only talks to this machine"
        )));
    }
    if addr.port() == 0 {
        return Err(AiError::Config("port 0 is not a server port".into()));
    }
    Ok(addr)
}

#[derive(Debug, Clone, PartialEq)]
pub struct AiConfig {
    pub backend: BackendKind,
    /// None until resolved: the backend's default, unless `--host` or HT_AI_HOST says otherwise.
    pub host_port: Option<String>,
    pub model: String,
    pub system: Option<String>,
    pub temperature: f64,
    pub seed: u64,
    pub max_tokens: u32,
    pub timeout: Duration,
    pub json_output: bool,
    pub read_stdin: bool,
    pub think: bool,
    pub ctx: u32,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            backend: BackendKind::LlamaCpp,
            host_port: None,
            model: String::new(),
            system: None,
            temperature: 0.0,
            seed: 42,
            max_tokens: 1024,
            timeout: Duration::from_secs(300),
            json_output: false,
            read_stdin: true,
            think: false,
            ctx: 8192,
        }
    }
}

impl AiConfig {
    pub fn addr(&self) -> Result<SocketAddr, AiError> {
        parse_loopback(self.host_port.as_deref().unwrap_or(self.backend.default_addr()))
    }
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Help,
    Ask(Vec<String>),
    Doctor,
    Bench,
    Serve,
}

/// Flags win over HT_AI_* environment variables, which win over defaults.
pub fn parse_args(args: &[String], envs: &dyn Fn(&str) -> Option<String>) -> Result<(Action, AiConfig), AiError> {
    let mut cfg = AiConfig::default();
    if let Some(b) = envs("HT_AI_BACKEND") {
        cfg.backend = BackendKind::parse(&b)?;
    }
    cfg.host_port = envs("HT_AI_HOST");
    if let Some(m) = envs("HT_AI_MODEL") {
        cfg.model = m;
    }

    let mut sub: Option<Action> = None;
    let mut words: Vec<String> = Vec::new();
    let mut it = args.iter();
    let mut only_words = false;

    while let Some(arg) = it.next() {
        let a = arg.as_str();
        if only_words {
            words.push(arg.clone());
            continue;
        }
        let mut value = |flag: &str| it.next().cloned().ok_or_else(|| usage(format!("{flag} needs a value")));
        match a {
            "--" => only_words = true,
            "-h" | "--help" => return Ok((Action::Help, cfg)),
            "help" | "doctor" | "bench" | "serve" if sub.is_none() && words.is_empty() => {
                sub = Some(match a {
                    "help" => return Ok((Action::Help, cfg)),
                    "doctor" => Action::Doctor,
                    "bench" => Action::Bench,
                    _ => Action::Serve,
                });
            }
            "--json" => cfg.json_output = true,
            "--no-stdin" => cfg.read_stdin = false,
            "--think" => cfg.think = true,
            "--backend" => cfg.backend = BackendKind::parse(&value(a)?)?,
            "--host" => cfg.host_port = Some(value(a)?),
            "--model" | "-m" => cfg.model = value(a)?,
            "--system" => cfg.system = Some(value(a)?),
            "--temp" => {
                let v = value(a)?;
                cfg.temperature = v
                    .parse::<f64>()
                    .ok()
                    .filter(|t| t.is_finite() && (0.0..=2.0).contains(t))
                    .ok_or_else(|| usage(format!("--temp must be a number from 0 to 2, not '{v}'")))?;
            }
            "--seed" => {
                let v = value(a)?;
                cfg.seed = v.parse().map_err(|_| usage(format!("--seed must be a whole number, not '{v}'")))?;
            }
            "--max-tokens" => cfg.max_tokens = positive(a, &value(a)?)?,
            "--ctx" => cfg.ctx = positive(a, &value(a)?)?,
            "--timeout" => cfg.timeout = Duration::from_secs(positive(a, &value(a)?)? as u64),
            flag if flag.starts_with('-') && flag.len() > 1 => {
                return Err(usage(format!("unknown option '{flag}' (put '--' before a prompt that starts with '-')")));
            }
            _ => words.push(arg.clone()),
        }
    }

    let action = match sub {
        Some(Action::Doctor | Action::Bench | Action::Serve) if !words.is_empty() => {
            return Err(usage(format!("unexpected argument '{}'", words[0])));
        }
        Some(action) => action,
        None => Action::Ask(words),
    };
    if cfg.backend == BackendKind::Ollama && cfg.model.is_empty() && matches!(action, Action::Ask(_)) {
        return Err(AiError::Config("ollama needs --model NAME (or HT_AI_MODEL)".into()));
    }
    // Check the host now, so a bad one is refused before anything else happens.
    cfg.addr()?;
    Ok((action, cfg))
}

fn positive(flag: &str, v: &str) -> Result<u32, AiError> {
    v.parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| usage(format!("{flag} must be a whole number above 0, not '{v}'")))
}

// ---- loopback HTTP/1.1 client ------------------------------------------------------------

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: String,
}

fn remaining(deadline: Instant, timeout: Duration) -> Result<Duration, AiError> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| backend(format!("timed out after {}s", timeout.as_secs())))
}

/// One request on a fresh connection. `deadline` covers connecting, sending and the whole reply.
pub fn http(addr: SocketAddr, method: &str, path: &str, body: Option<&str>, timeout: Duration) -> Result<Reply, AiError> {
    let deadline = Instant::now() + timeout;
    let mut s = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT.min(timeout)).map_err(|e| {
        backend(format!("cannot reach {addr}: {e}"))
    })?;
    // Belt and braces: whatever was connected to must itself be on this machine.
    match s.peer_addr() {
        Ok(peer) if peer.ip().is_loopback() => {}
        Ok(peer) => return Err(AiError::Config(format!("connected peer {peer} is not loopback; aborting"))),
        Err(e) => return Err(backend(format!("cannot check peer address: {e}"))),
    }

    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nUser-Agent: ht-ai\r\nAccept: application/json\r\nConnection: close\r\n"
    );
    if let Some(b) = body {
        req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    if let Some(b) = body {
        req.push_str(b);
    }
    let io_err = |e: io::Error| {
        if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) {
            backend(format!("timed out after {}s waiting for {addr}", timeout.as_secs()))
        } else {
            backend(format!("connection to {addr} failed: {e}"))
        }
    };
    s.set_write_timeout(Some(remaining(deadline, timeout)?)).map_err(io_err)?;
    s.write_all(req.as_bytes()).map_err(io_err)?;

    let mut raw = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        s.set_read_timeout(Some(remaining(deadline, timeout)?)).map_err(io_err)?;
        let n = s.read(&mut chunk).map_err(io_err)?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&chunk[..n]);
        if raw.len() > MAX_REPLY_BYTES {
            return Err(backend(format!("reply from {addr} is larger than {MAX_REPLY_BYTES} bytes")));
        }
    }
    parse_reply(&raw)
}

/// Splits a complete HTTP/1.1 response read until close, decoding chunked bodies.
pub fn parse_reply(raw: &[u8]) -> Result<Reply, AiError> {
    let bad = |m: &str| backend(format!("malformed HTTP reply: {m}"));
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| bad("no end of headers"))?;
    let head = std::str::from_utf8(&raw[..split]).map_err(|_| bad("headers are not text"))?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .strip_prefix("HTTP/1.")
        .and_then(|r| r.get(2..5))
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or_else(|| bad("bad status line"))?;
    let (mut length, mut chunked) = (None, false);
    for line in lines {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            length = Some(v.parse::<usize>().map_err(|_| bad("bad Content-Length"))?);
        } else if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") {
            chunked = true;
        }
    }
    let rest = &raw[split + 4..];
    let body = if chunked {
        dechunk(rest).ok_or_else(|| bad("broken chunked body"))?
    } else if let Some(n) = length {
        rest.get(..n).ok_or_else(|| bad("body shorter than Content-Length"))?.to_vec()
    } else {
        rest.to_vec()
    };
    let body = String::from_utf8(body).map_err(|_| bad("body is not UTF-8"))?;
    Ok(Reply { status, body })
}

fn dechunk(mut rest: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = rest.windows(2).position(|w| w == b"\r\n")?;
        let size_text = std::str::from_utf8(&rest[..eol]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        rest = &rest[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(rest.get(..size)?);
        rest = rest.get(size..)?.strip_prefix(b"\r\n")?;
    }
}

fn json_reply(addr: SocketAddr, method: &str, path: &str, body: Option<&str>, timeout: Duration) -> Result<Value, AiError> {
    let r = http(addr, method, path, body, timeout)?;
    let parsed = json::parse(&r.body);
    if !(200..300).contains(&r.status) {
        // llama.cpp: {"error":{"message":..}}; ollama: {"error":".."}.
        let detail = parsed
            .ok()
            .and_then(|v| {
                let e = v.get("error")?;
                e.as_str().or_else(|| e.get("message")?.as_str()).map(String::from)
            })
            .unwrap_or_else(|| r.body.chars().take(200).collect());
        return Err(backend(format!("{method} {path} returned HTTP {}: {}", r.status, detail.trim())));
    }
    parsed.map_err(|e| backend(format!("{path} did not return JSON: {e}")))
}

// ---- inference ---------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq)]
pub struct Answer {
    pub content: String,
    pub reasoning: Option<String>,
    pub model: String,
    pub finish_reason: String,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub prompt_tps: Option<f64>,
    pub gen_tps: Option<f64>,
    pub elapsed_ms: u64,
}

fn messages(cfg: &AiConfig, prompt: &str) -> String {
    let mut m = String::from("[");
    if let Some(sys) = &cfg.system {
        m.push_str(&format!(r#"{{"role":"system","content":{}}},"#, json::quoted(sys)));
    }
    m.push_str(&format!(r#"{{"role":"user","content":{}}}]"#, json::quoted(prompt)));
    m
}

pub fn request_body(cfg: &AiConfig, prompt: &str) -> String {
    let (temp, msgs) = (json::number(cfg.temperature), messages(cfg, prompt));
    match cfg.backend {
        BackendKind::LlamaCpp => {
            let model = if cfg.model.is_empty() { String::new() } else { format!(r#""model":{},"#, json::quoted(&cfg.model)) };
            format!(
                r#"{{{model}"messages":{msgs},"temperature":{temp},"seed":{},"max_tokens":{},"stream":false,"chat_template_kwargs":{{"enable_thinking":{}}}}}"#,
                cfg.seed, cfg.max_tokens, cfg.think
            )
        }
        BackendKind::Ollama => format!(
            r#"{{"model":{},"messages":{msgs},"stream":false,"options":{{"temperature":{temp},"seed":{},"num_predict":{},"num_ctx":{}}}}}"#,
            json::quoted(&cfg.model), cfg.seed, cfg.max_tokens, cfg.ctx
        ),
    }
}

/// Moves a leading `<think>…</think>` block out of the answer (Qwen3 emits one even when empty).
fn split_think(text: &str) -> (String, Option<String>) {
    let t = text.trim_start();
    if let Some(after) = t.strip_prefix("<think>") {
        if let Some(end) = after.find("</think>") {
            let thought = after[..end].trim();
            let rest = after[end + "</think>".len()..].trim_start().to_string();
            return (rest, (!thought.is_empty()).then(|| thought.to_string()));
        }
    }
    (text.to_string(), None)
}

pub fn parse_answer(kind: BackendKind, v: &Value) -> Result<Answer, AiError> {
    let missing = |what: &str| backend(format!("reply has no {what}"));
    let mut a = Answer::default();
    match kind {
        BackendKind::LlamaCpp => {
            let choice = v.get("choices").and_then(|c| c.index(0)).ok_or_else(|| missing("choices[0]"))?;
            let raw = choice.at(&["message", "content"]).and_then(Value::as_str).ok_or_else(|| missing("message.content"))?;
            (a.content, a.reasoning) = split_think(raw);
            if let Some(r) = choice.at(&["message", "reasoning_content"]).and_then(Value::as_str) {
                a.reasoning = Some(r.trim().to_string()).filter(|s| !s.is_empty());
            }
            a.finish_reason = choice.get("finish_reason").and_then(Value::as_str).unwrap_or("").into();
            a.model = v.get("model").and_then(Value::as_str).unwrap_or("").into();
            a.prompt_tokens = v.at(&["usage", "prompt_tokens"]).and_then(Value::as_u64);
            a.completion_tokens = v.at(&["usage", "completion_tokens"]).and_then(Value::as_u64);
            a.prompt_tps = v.at(&["timings", "prompt_per_second"]).and_then(Value::as_f64);
            a.gen_tps = v.at(&["timings", "predicted_per_second"]).and_then(Value::as_f64);
        }
        BackendKind::Ollama => {
            let raw = v.at(&["message", "content"]).and_then(Value::as_str).ok_or_else(|| missing("message.content"))?;
            (a.content, a.reasoning) = split_think(raw);
            if let Some(r) = v.at(&["message", "thinking"]).and_then(Value::as_str) {
                a.reasoning = Some(r.trim().to_string()).filter(|s| !s.is_empty());
            }
            a.finish_reason = v.get("done_reason").and_then(Value::as_str).unwrap_or("").into();
            a.model = v.get("model").and_then(Value::as_str).unwrap_or("").into();
            a.prompt_tokens = v.get("prompt_eval_count").and_then(Value::as_u64);
            a.completion_tokens = v.get("eval_count").and_then(Value::as_u64);
            let rate = |n: Option<u64>, ns: Option<u64>| match (n, ns) {
                (Some(n), Some(ns)) if ns > 0 => Some(n as f64 * 1e9 / ns as f64),
                _ => None,
            };
            a.prompt_tps = rate(a.prompt_tokens, v.get("prompt_eval_duration").and_then(Value::as_u64));
            a.gen_tps = rate(a.completion_tokens, v.get("eval_duration").and_then(Value::as_u64));
        }
    }
    Ok(a)
}

pub fn run_inference(cfg: &AiConfig, prompt: &str) -> Result<Answer, AiError> {
    let addr = cfg.addr()?;
    let path = match cfg.backend {
        BackendKind::LlamaCpp => "/v1/chat/completions",
        BackendKind::Ollama => "/api/chat",
    };
    let start = Instant::now();
    let v = json_reply(addr, "POST", path, Some(&request_body(cfg, prompt)), cfg.timeout).map_err(|e| match e {
        AiError::Backend(m) if m.starts_with("cannot reach") => backend(format!(
            "{m}\n  start it with `ht ai serve`, or choose another with --backend / --host (no automatic fallback)"
        )),
        other => other,
    })?;
    let mut a = parse_answer(cfg.backend, &v)?;
    a.elapsed_ms = start.elapsed().as_millis() as u64;
    Ok(a)
}

fn opt_u64(n: Option<u64>) -> String {
    n.map_or("null".into(), |n| n.to_string())
}

fn opt_f64(n: Option<f64>) -> String {
    n.map_or("null".into(), |n| json::number((n * 100.0).round() / 100.0))
}

pub fn answer_json(cfg: &AiConfig, a: &Answer) -> String {
    let addr = cfg.addr().map(|a| a.to_string()).unwrap_or_default();
    let model = if a.model.is_empty() { &cfg.model } else { &a.model };
    format!(
        r#"{{"ok":true,"backend":"{}","host":{},"model":{},"temperature":{},"seed":{},"max_tokens":{},"finish_reason":{},"prompt_tokens":{},"completion_tokens":{},"prompt_tok_per_sec":{},"gen_tok_per_sec":{},"elapsed_ms":{},"content":{},"reasoning":{}}}"#,
        cfg.backend.name(),
        json::quoted(&addr),
        json::quoted(model),
        json::number(cfg.temperature),
        cfg.seed,
        cfg.max_tokens,
        json::quoted(&a.finish_reason),
        opt_u64(a.prompt_tokens),
        opt_u64(a.completion_tokens),
        opt_f64(a.prompt_tps),
        opt_f64(a.gen_tps),
        a.elapsed_ms,
        json::quoted(&a.content),
        a.reasoning.as_deref().map_or("null".into(), json::quoted),
    )
}

/// Builds the prompt from the words and, when stdin is a pipe or file, what it holds.
pub fn compose_prompt(words: &[String], piped: Option<String>) -> Result<String, AiError> {
    let cli = words.join(" ");
    match (piped.filter(|p| !p.trim().is_empty()), cli.trim().is_empty()) {
        (Some(p), false) => Ok(format!("{cli}\n\n{p}")),
        (Some(p), true) => Ok(p),
        (None, false) => Ok(cli),
        (None, true) => Err(usage("no prompt: give one as words, or pipe text in")),
    }
}

fn read_stdin_if_piped() -> Result<Option<String>, AiError> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Ok(None);
    }
    let mut buf = Vec::new();
    stdin
        .lock()
        .take(MAX_STDIN_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| usage(format!("cannot read stdin: {e}")))?;
    if buf.len() > MAX_STDIN_BYTES {
        return Err(usage(format!("stdin is larger than {} MiB", MAX_STDIN_BYTES >> 20)));
    }
    String::from_utf8(buf).map(Some).map_err(|_| usage("stdin is not UTF-8 text"))
}

// ---- doctor ------------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq)]
pub struct Health {
    pub reachable: bool,
    pub server: String,
    pub model: Option<String>,
    /// "full", "partial", "none" or "unknown".
    pub gpu: String,
    pub gpu_detail: String,
    pub problems: Vec<String>,
}

impl Health {
    pub fn healthy(&self) -> bool {
        self.reachable && self.model.is_some() && self.problems.is_empty()
    }
}

/// True for the reply llama-server gives on every path until its model is ready
/// (tools/server/server-http.cpp, middleware_server_state):
/// `503 {"error":{"message":"Loading model","type":"unavailable_error","code":503}}`.
/// `/props` gets the same reply then, so it cannot tell a loading server from another program.
/// Older builds leave out `type`; when it is there, it has to be `unavailable_error`.
fn is_llama_loading(status: u16, body: &str) -> bool {
    if status != 503 {
        return false;
    }
    let Ok(v) = json::parse(body) else { return false };
    let Some(e) = v.get("error") else { return false };
    let type_fits = e.get("type").is_none_or(|t| t.as_str() == Some("unavailable_error"));
    type_fits && e.get("message").and_then(Value::as_str) == Some("Loading model")
}

pub fn check_health(cfg: &AiConfig) -> Result<Health, AiError> {
    let addr = cfg.addr()?;
    let t = cfg.timeout.min(Duration::from_secs(10));
    let mut h = Health { gpu: "unknown".into(), ..Default::default() };
    match cfg.backend {
        BackendKind::LlamaCpp => {
            let health = match http(addr, "GET", "/health", None, t) {
                Ok(r) => r,
                Err(e) => {
                    h.problems.push(e.to_string());
                    return Ok(h);
                }
            };
            h.reachable = true;
            if is_llama_loading(health.status, &health.body) {
                // Model and GPU are only known once loading is done.
                h.server = "llama.cpp".into();
                h.problems.push("llama-server is still loading the model".into());
                return Ok(h);
            }
            let props = json_reply(addr, "GET", "/props", None, t).ok();
            let is_llama = props.as_ref().is_some_and(|p| p.get("default_generation_settings").is_some() || p.get("model_path").is_some());
            if !is_llama {
                h.server = "unknown".into();
                h.problems.push(format!("{addr} answers, but not like llama-server (/props missing); another program owns this port"));
                return Ok(h);
            }
            h.server = "llama.cpp".into();
            match (health.status, json::parse(&health.body).ok().and_then(|v| v.get("status")?.as_str().map(String::from))) {
                (200, Some(s)) if s == "ok" => {}
                // Builds whose /props answers while /health still says 503.
                (503, _) => h.problems.push("llama-server is still loading the model".into()),
                (code, s) => h.problems.push(format!("/health returned HTTP {code} ({})", s.unwrap_or_default())),
            }
            h.model = props
                .as_ref()
                .and_then(|p| p.get("model_path")?.as_str())
                .filter(|s| !s.is_empty())
                .map(|p| Path::new(p).file_name().map_or(p.into(), |n| n.to_string_lossy().into_owned()));
            if h.model.is_none() {
                h.problems.push("no model is loaded".into());
            }
            (h.gpu, h.gpu_detail) = llama_gpu_status(addr.port());
        }
        BackendKind::Ollama => {
            let version = match json_reply(addr, "GET", "/api/version", None, t) {
                Ok(v) => v,
                Err(e) => {
                    h.problems.push(e.to_string());
                    return Ok(h);
                }
            };
            h.reachable = true;
            let Some(ver) = version.get("version").and_then(Value::as_str) else {
                h.server = "unknown".into();
                h.problems.push(format!("{addr} answers, but not like ollama (/api/version)"));
                return Ok(h);
            };
            h.server = format!("ollama {ver}");
            let ps = json_reply(addr, "GET", "/api/ps", None, t)?;
            let loaded: Vec<&Value> = match ps.get("models") {
                Some(Value::Array(m)) => m.iter().collect(),
                _ => Vec::new(),
            };
            let wanted = loaded
                .iter()
                .find(|m| cfg.model.is_empty() || m.get("name").and_then(Value::as_str) == Some(cfg.model.as_str()));
            match wanted {
                Some(m) => {
                    h.model = m.get("name").and_then(Value::as_str).map(String::from);
                    let (size, vram) = (m.get("size").and_then(Value::as_u64), m.get("size_vram").and_then(Value::as_u64));
                    (h.gpu, h.gpu_detail) = match (size, vram) {
                        (Some(s), Some(v)) if s > 0 => {
                            let pct = v * 100 / s;
                            let kind = if v >= s { "full" } else if v == 0 { "none" } else { "partial" };
                            (kind.into(), format!("{} of {} MiB on the GPU ({pct}%)", v >> 20, s >> 20))
                        }
                        _ => ("unknown".into(), "ollama did not report size_vram".into()),
                    };
                }
                None => {
                    let want = if cfg.model.is_empty() { "any model".to_string() } else { cfg.model.clone() };
                    h.problems.push(format!("{want} is not loaded (ollama loads on first use; `ollama run` it once)"));
                }
            }
        }
    }
    Ok(h)
}

/// The listening process's `-ngl` and the GPU memory it holds, read from /proc.
fn llama_gpu_status(port: u16) -> (String, String) {
    let Some(pid) = listener_pid(port) else {
        return ("unknown".into(), "cannot see the server process (another user's, or in a container)".into());
    };
    let cmdline = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let args: Vec<String> = cmdline.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    let ngl = gpu_layers_arg(&args);
    let mib = drm_memory_kib(pid) / 1024;
    let kind = match (ngl.as_deref(), mib) {
        (_, 0) => "none",
        (Some("0"), _) => "partial",
        (Some(n), _) if n.parse::<u32>().is_ok_and(|n| n < 99) => "partial",
        _ => "full",
    };
    let ngl_text = ngl.map_or("default".into(), |n| n);
    (kind.into(), format!("pid {pid}, -ngl {ngl_text}, {mib} MiB GPU memory"))
}

pub fn gpu_layers_arg(args: &[String]) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        for flag in ["-ngl", "--n-gpu-layers", "--gpu-layers"] {
            if a == flag {
                return it.next().cloned();
            }
            if let Some(v) = a.strip_prefix(flag).and_then(|r| r.strip_prefix('=')) {
                return Some(v.into());
            }
        }
    }
    None
}

/// Inode of a socket listening on `port`, from /proc/net/tcp-style text.
pub fn listening_inode(table: &str, port: u16) -> Option<u64> {
    table.lines().skip(1).find_map(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        let local_port = u16::from_str_radix(f.get(1)?.rsplit(':').next()?, 16).ok()?;
        (local_port == port && *f.get(3)? == "0A").then(|| f.get(9)?.parse().ok())?
    })
}

fn listener_pid(port: u16) -> Option<u32> {
    let inode = ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .find_map(|p| listening_inode(&fs::read_to_string(p).ok()?, port))?;
    let target = format!("socket:[{inode}]");
    fs::read_dir("/proc").ok()?.flatten().find_map(|e| {
        let pid: u32 = e.file_name().to_str()?.parse().ok()?;
        let fds = fs::read_dir(e.path().join("fd")).ok()?;
        fds.flatten()
            .any(|fd| fs::read_link(fd.path()).is_ok_and(|l| l.as_os_str() == target.as_str()))
            .then_some(pid)
    })
}

/// Sum of drm-total-<region> over the process's DRM descriptors, in KiB.
pub fn drm_memory_kib(pid: u32) -> u64 {
    let Ok(dir) = fs::read_dir(format!("/proc/{pid}/fdinfo")) else { return 0 };
    dir.flatten()
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .map(|text| drm_text_kib(&text))
        .sum()
}

pub fn drm_text_kib(text: &str) -> u64 {
    text.lines()
        .filter_map(|line| {
            let (key, rest) = line.split_once(':')?;
            let region = key.strip_prefix("drm-total-")?;
            if !(matches!(region, "system" | "gtt" | "stolen") || region.starts_with("vram")) {
                return None;
            }
            let mut parts = rest.split_whitespace();
            let n: u64 = parts.next()?.parse().ok()?;
            Some(match parts.next() {
                Some("KiB") => n,
                Some("MiB") => n << 10,
                Some("GiB") => n << 20,
                _ => n >> 10,
            })
        })
        .sum()
}

fn mark(ok: bool) -> &'static str {
    if ok { "✓" } else { "✗" }
}

pub fn health_report(cfg: &AiConfig, h: &Health) -> String {
    let addr = cfg.addr().map(|a| a.to_string()).unwrap_or_default();
    let mut out = format!("HT AI DOCTOR :: backend={} :: {addr}\n", cfg.backend.name());
    let server = if h.server.is_empty() { "-" } else { &h.server };
    out += &format!("  [{}] reachable    {server}\n", mark(h.reachable));
    out += &format!("  [{}] model        {}\n", mark(h.model.is_some()), h.model.as_deref().unwrap_or("-"));
    let gpu_ok = h.gpu == "full";
    out += &format!("  [{}] gpu offload  {} {}\n", if gpu_ok { "✓" } else { "·" }, h.gpu, h.gpu_detail);
    for p in &h.problems {
        out += &format!("  !  {p}\n");
    }
    out += if h.healthy() { "VERDICT    : HEALTHY" } else { "VERDICT    : UNHEALTHY" };
    out
}

pub fn health_json(cfg: &AiConfig, h: &Health) -> String {
    let addr = cfg.addr().map(|a| a.to_string()).unwrap_or_default();
    let problems: Vec<String> = h.problems.iter().map(|p| json::quoted(p)).collect();
    format!(
        r#"{{"ok":{},"backend":"{}","host":{},"reachable":{},"server":{},"model":{},"gpu":{},"gpu_detail":{},"problems":[{}]}}"#,
        h.healthy(),
        cfg.backend.name(),
        json::quoted(&addr),
        h.reachable,
        json::quoted(&h.server),
        h.model.as_deref().map_or("null".into(), json::quoted),
        json::quoted(&h.gpu),
        json::quoted(&h.gpu_detail),
        problems.join(",")
    )
}

// ---- serve and bench ---------------------------------------------------------------------

/// The model for `serve` and `bench`: --model / HT_AI_MODEL, else the first GGUF (by name) in
/// sandboxes/qwen_custom_workspace, else the benchmarked recommendation if it is present.
pub fn resolve_model_file(cfg: &AiConfig, ws: &Path) -> Result<PathBuf, AiError> {
    if !cfg.model.is_empty() {
        let p = PathBuf::from(&cfg.model);
        return if p.is_file() { Ok(p) } else { Err(AiError::Config(format!("model file not found: {}", p.display()))) };
    }
    let mut found: Vec<PathBuf> = fs::read_dir(ws.join("sandboxes/qwen_custom_workspace"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "gguf") && p.is_file())
        .collect();
    // read_dir order is not defined; sorting keeps the choice the same on every run.
    found.sort();
    if let Some(p) = found.into_iter().next() {
        return Ok(p);
    }
    let rec = PathBuf::from(RECOMMENDED_MODEL);
    if rec.is_file() {
        return Ok(rec);
    }
    Err(AiError::Config("no model: pass --model path/to/model.gguf (or set HT_AI_MODEL)".into()))
}

/// HT_LLAMA_SERVER, else the Vulkan build under ~/src/ai/llama.cpp, else `llama-server` on PATH.
fn llama_server_binary() -> PathBuf {
    if let Ok(p) = env::var("HT_LLAMA_SERVER") {
        return PathBuf::from(p);
    }
    if let Ok(home) = env::var("HOME") {
        let p = Path::new(&home).join(LLAMA_SERVER_VULKAN);
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from("llama-server")
}

pub fn serve_args(cfg: &AiConfig, model: &Path) -> Result<Vec<String>, AiError> {
    let addr = cfg.addr()?;
    let host = addr.ip().to_string();
    Ok(vec![
        "-m".into(), model.display().to_string(),
        "--host".into(), host,
        "--port".into(), addr.port().to_string(),
        "-ngl".into(), "99".into(),
        "-c".into(), cfg.ctx.to_string(),
        "--jinja".into(),
    ])
}

fn run_serve(cfg: &AiConfig, ws: &Path) -> Result<ExitCode, AiError> {
    if cfg.backend != BackendKind::LlamaCpp {
        return Err(usage("serve starts llama-server only; start ollama with `ollama serve`"));
    }
    let model = resolve_model_file(cfg, ws)?;
    let bin = llama_server_binary();
    let args = serve_args(cfg, &model)?;
    eprintln!("HT AI      : {} {}", bin.display(), args.join(" "));
    let mut command = Command::new(&bin);
    command.args(&args);
    match crate::signals::run(&mut command) {
        Ok(status) => Ok(crate::exit_code(status)),
        Err(e) => Err(backend(format!("cannot start {}: {e}", bin.display()))),
    }
}

fn run_bench(cfg: &AiConfig, ws: &Path) -> Result<ExitCode, AiError> {
    let script = ws.join("ht-nexus/bench/llm_bench.sh");
    if !script.is_file() {
        return Err(AiError::Config(format!("benchmark script not found: {}", script.display())));
    }
    let model = resolve_model_file(cfg, ws)?;
    match Command::new(&script).arg(&model).status() {
        Ok(status) => Ok(crate::exit_code(status)),
        Err(e) => Err(backend(format!("cannot run {}: {e}", script.display()))),
    }
}

// ---- dispatch ----------------------------------------------------------------------------

pub fn print_ai_help() {
    println!(
        "USAGE: ht ai [OPTIONS] <prompt...>        ask; text piped on stdin is appended
       ht ai doctor [--backend B] [--json]  check server, model and GPU offload
       ht ai serve [--model FILE.gguf]      start llama-server (Vulkan, all layers on GPU)
       ht ai bench [--model FILE.gguf]      benchmark a model on CPU and GPU

OPTIONS:
  --backend <llamacpp|ollama>  inference backend (default llamacpp; env HT_AI_BACKEND)
  --host <ip:port>             loopback only (default {DEFAULT_LLAMACPP_ADDR}, ollama {DEFAULT_OLLAMA_ADDR}; env HT_AI_HOST)
  --model, -m <name|path>      ollama model name, or GGUF file for serve/bench (env HT_AI_MODEL)
  --system <text>              system prompt
  --temp <0..2>                sampling temperature (default 0)
  --seed <u64>                 sampling seed (default 42)
  --max-tokens <n>             most tokens to generate (default 1024)
  --timeout <sec>              whole-request limit (default 300)
  --ctx <n>                    context size for serve, num_ctx for ollama (default 8192)
  --think                      let reasoning models think first (off by default)
  --no-stdin                   never read stdin
  --json                       one line of JSON on stdout, errors included
  --                           everything after is prompt text

EXIT: 0 ok, 1 backend failed or unhealthy, 2 usage or configuration error"
    );
}

pub fn dispatch(ws: &Path, args: &[String]) -> ExitCode {
    let want_json = args.iter().any(|a| a == "--json");
    let fail = |e: AiError| {
        eprintln!("ht: ai: {e}");
        if want_json {
            println!(r#"{{"ok":false,"error":{}}}"#, json::quoted(&e.to_string()));
        }
        e.exit_code()
    };
    let (action, cfg) = match parse_args(args, &|k| env::var(k).ok()) {
        Ok(parsed) => parsed,
        Err(e) => return fail(e),
    };
    match action {
        Action::Help => {
            print_ai_help();
            ExitCode::SUCCESS
        }
        Action::Doctor => match check_health(&cfg) {
            Ok(h) => {
                if cfg.json_output {
                    println!("{}", health_json(&cfg, &h));
                } else {
                    println!("{}", health_report(&cfg, &h));
                }
                if h.healthy() { ExitCode::SUCCESS } else { ExitCode::from(1) }
            }
            Err(e) => fail(e),
        },
        Action::Serve => run_serve(&cfg, ws).unwrap_or_else(fail),
        Action::Bench => run_bench(&cfg, ws).unwrap_or_else(fail),
        Action::Ask(words) => {
            let piped = if cfg.read_stdin {
                match read_stdin_if_piped() {
                    Ok(p) => p,
                    Err(e) => return fail(e),
                }
            } else {
                None
            };
            let prompt = match compose_prompt(&words, piped) {
                Ok(p) => p,
                Err(e) => return fail(e),
            };
            match run_inference(&cfg, &prompt) {
                Ok(a) => {
                    if cfg.json_output {
                        println!("{}", answer_json(&cfg, &a));
                    } else {
                        println!("{}", a.content.trim());
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<(Action, AiConfig), AiError> {
        parse_with(args, &[])
    }

    fn parse_with(args: &[&str], envs: &[(&str, &str)]) -> Result<(Action, AiConfig), AiError> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let envs: Vec<(String, String)> = envs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        parse_args(&args, &|k| envs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()))
    }

    fn code(e: &AiError) -> ExitCode {
        e.exit_code()
    }

    const LOADING: &str = r#"{"error":{"message":"Loading model","type":"unavailable_error","code":503}}"#;

    /// Answers every request with `status` and `body`, as a server on this machine would.
    fn fake_server(status: u16, body: &'static str) -> SocketAddr {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        addr
    }

    fn doctor_at(addr: SocketAddr) -> Health {
        let (_, cfg) = parse(&["--host", &addr.to_string(), "doctor"]).unwrap();
        check_health(&cfg).unwrap()
    }

    #[test]
    fn loading_reply_is_recognised_exactly() {
        assert!(is_llama_loading(503, LOADING));
        assert!(is_llama_loading(503, r#"{"error":{"code":503,"message":"Loading model"}}"#));
        assert!(!is_llama_loading(503, r#"{"error":{"message":"Loading model","type":"server_error"}}"#));
        // The same body with another status, other 503s and other unavailable_errors are not it.
        assert!(!is_llama_loading(200, LOADING));
        assert!(!is_llama_loading(503, r#"{"error":{"message":"no slot available","type":"unavailable_error","code":503}}"#));
        assert!(!is_llama_loading(503, r#"{"error":"Loading model"}"#));
        assert!(!is_llama_loading(503, "Service Unavailable"));
        assert!(!is_llama_loading(503, ""));
    }

    #[test]
    fn doctor_reports_a_loading_llama_server_as_llama_cpp() {
        let h = doctor_at(fake_server(503, LOADING));
        assert!(h.reachable);
        assert_eq!(h.server, "llama.cpp");
        assert_eq!(h.problems, ["llama-server is still loading the model"]);
        assert!(!h.healthy());
    }

    #[test]
    fn doctor_reports_another_program_that_answers_503() {
        let h = doctor_at(fake_server(503, "Service Unavailable"));
        assert!(h.reachable);
        assert_eq!(h.server, "unknown");
        assert!(h.problems.iter().any(|p| p.contains("another program owns this port")), "{:?}", h.problems);
    }

    #[test]
    fn defaults_are_deterministic_and_local() {
        let (action, cfg) = parse(&["hello", "world"]).unwrap();
        assert_eq!(action, Action::Ask(vec!["hello".into(), "world".into()]));
        assert_eq!((cfg.temperature, cfg.seed, cfg.max_tokens), (0.0, 42, 1024));
        assert_eq!(cfg.addr().unwrap().to_string(), DEFAULT_LLAMACPP_ADDR);
        let (_, cfg) = parse(&["--backend", "ollama", "-m", "qwen", "x"]).unwrap();
        assert_eq!(cfg.addr().unwrap().to_string(), DEFAULT_OLLAMA_ADDR);
    }

    #[test]
    fn only_literal_loopback_hosts_are_accepted() {
        for ok in ["127.0.0.1:1", "127.1.2.3:18080", "[::1]:18080", "http://127.0.0.1:9/"] {
            assert!(parse_loopback(ok).is_ok(), "{ok}");
        }
        for bad in ["192.168.1.1:8081", "10.0.0.1:80", "0.0.0.0:18080", "[::]:1", "localhost:18080",
            "example.com:80", "127.0.0.1", "127.0.0.1:0", "https://127.0.0.1:1", "[::ffff:8.8.8.8]:53", ""] {
            let e = parse_loopback(bad).unwrap_err();
            assert!(matches!(e, AiError::Config(_)), "{bad}: {e:?}");
        }
        // Refused at parse time, before any socket, with exit code 2.
        let e = parse(&["--host", "192.168.1.1:8081", "ping"]).unwrap_err();
        assert_eq!(code(&e), ExitCode::from(2));
        let e = parse_with(&["ping"], &[("HT_AI_HOST", "8.8.8.8:53")]).unwrap_err();
        assert!(e.to_string().contains("non-loopback"));
    }

    #[test]
    fn flags_win_over_environment() {
        let envs = [("HT_AI_HOST", "127.0.0.2:5000"), ("HT_AI_BACKEND", "ollama"), ("HT_AI_MODEL", "m")];
        let (_, cfg) = parse_with(&["x"], &envs).unwrap();
        assert_eq!((cfg.backend, cfg.model.as_str()), (BackendKind::Ollama, "m"));
        assert_eq!(cfg.addr().unwrap().to_string(), "127.0.0.2:5000");
        let (_, cfg) = parse_with(&["--host", "127.0.0.3:6000", "--backend", "llamacpp", "x"], &envs).unwrap();
        assert_eq!((cfg.backend, cfg.addr().unwrap().to_string()), (BackendKind::LlamaCpp, "127.0.0.3:6000".into()));
    }

    // The sketch pushed unknown tokens into the prompt; a typo must never change the request.
    #[test]
    fn unknown_options_are_refused_not_prompted() {
        for bad in [&["--tmep", "0", "x"][..], &["x", "-t"], &["--JSON", "x"]] {
            let e = parse(bad).unwrap_err();
            assert!(e.to_string().contains("unknown option"), "{bad:?}");
            assert_eq!(code(&e), ExitCode::from(2));
        }
        let (action, _) = parse(&["--", "--not-a-flag", "-x"]).unwrap();
        assert_eq!(action, Action::Ask(vec!["--not-a-flag".into(), "-x".into()]));
        let (action, _) = parse(&["-"]).unwrap();
        assert_eq!(action, Action::Ask(vec!["-".into()]));
    }

    #[test]
    fn bad_values_are_refused() {
        for bad in [
            &["--temp", "NaN", "x"][..], &["--temp", "inf", "x"], &["--temp", "-0.1", "x"], &["--temp", "2.5", "x"],
            &["--seed", "-1", "x"], &["--max-tokens", "0", "x"], &["--timeout", "0", "x"], &["--ctx", "abc", "x"],
            &["--backend", "openai", "x"], &["--host"], &["x", "--model"],
        ] {
            let e = parse(bad).unwrap_err();
            assert_eq!(code(&e), ExitCode::from(2), "{bad:?}");
        }
        let (_, cfg) = parse(&["--temp", "0.7", "--seed", "18446744073709551615", "--timeout", "5", "x"]).unwrap();
        assert_eq!((cfg.temperature, cfg.seed, cfg.timeout), (0.7, u64::MAX, Duration::from_secs(5)));
    }

    #[test]
    fn subcommands_only_lead() {
        assert_eq!(parse(&["doctor"]).unwrap().0, Action::Doctor);
        assert_eq!(parse(&["--json", "doctor"]).unwrap().0, Action::Doctor);
        assert_eq!(parse(&["serve", "--model", "/m.gguf"]).unwrap().0, Action::Serve);
        assert_eq!(parse(&["ask", "the", "doctor"]).unwrap().0, Action::Ask(vec!["ask".into(), "the".into(), "doctor".into()]));
        assert!(parse(&["doctor", "extra"]).is_err());
        assert_eq!(parse(&["--help"]).unwrap().0, Action::Help);
        assert!(matches!(parse(&["--backend", "ollama", "x"]).unwrap_err(), AiError::Config(_)));
        assert!(parse(&["--backend", "ollama", "doctor"]).is_ok());
    }

    #[test]
    fn prompt_joins_words_and_stdin() {
        let w = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(compose_prompt(&w(&["summarize"]), Some("text".into())).unwrap(), "summarize\n\ntext");
        assert_eq!(compose_prompt(&w(&[]), Some("only pipe".into())).unwrap(), "only pipe");
        assert_eq!(compose_prompt(&w(&["a", "b"]), None).unwrap(), "a b");
        assert_eq!(compose_prompt(&w(&["a"]), Some("  \n".into())).unwrap(), "a");
        assert!(compose_prompt(&w(&[]), None).is_err());
        assert!(compose_prompt(&w(&[]), Some("".into())).is_err());
    }

    #[test]
    fn request_bodies_are_valid_json_with_sampling_pinned() {
        let mut cfg = AiConfig { system: Some("be \"brief\"".into()), ..Default::default() };
        let v = json::parse(&request_body(&cfg, "line1\nline2 \u{1}")).unwrap();
        assert_eq!(v.get("temperature").and_then(Value::as_f64), Some(0.0));
        assert_eq!(v.get("seed").and_then(Value::as_u64), Some(42));
        assert_eq!(v.get("stream").and_then(Value::as_bool), Some(false));
        assert_eq!(v.at(&["chat_template_kwargs", "enable_thinking"]).and_then(Value::as_bool), Some(false));
        let msgs = v.get("messages").unwrap();
        assert_eq!(msgs.index(0).and_then(|m| m.get("content")?.as_str()), Some("be \"brief\""));
        assert_eq!(msgs.index(1).and_then(|m| m.get("content")?.as_str()), Some("line1\nline2 \u{1}"));
        cfg.backend = BackendKind::Ollama;
        cfg.model = "qwen3:8b".into();
        let v = json::parse(&request_body(&cfg, "p")).unwrap();
        assert_eq!(v.get("model").and_then(Value::as_str), Some("qwen3:8b"));
        assert_eq!(v.at(&["options", "seed"]).and_then(Value::as_u64), Some(42));
        assert_eq!(v.at(&["options", "num_predict"]).and_then(Value::as_u64), Some(1024));
    }

    #[test]
    fn answers_parse_and_think_blocks_move_aside() {
        let v = json::parse(r#"{"model":"q","choices":[{"message":{"content":"<think>\n\n</think>\n\nOK"},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":5,"completion_tokens":2},"timings":{"prompt_per_second":100.5,"predicted_per_second":9.25}}"#).unwrap();
        let a = parse_answer(BackendKind::LlamaCpp, &v).unwrap();
        assert_eq!((a.content.as_str(), a.reasoning.clone(), a.finish_reason.as_str()), ("OK", None, "stop"));
        assert_eq!((a.prompt_tokens, a.completion_tokens, a.gen_tps), (Some(5), Some(2), Some(9.25)));
        let v = json::parse(r#"{"choices":[{"message":{"content":"<think>hmm</think>yes"}}]}"#).unwrap();
        let a = parse_answer(BackendKind::LlamaCpp, &v).unwrap();
        assert_eq!((a.content.as_str(), a.reasoning.as_deref()), ("yes", Some("hmm")));
        let v = json::parse(r#"{"model":"m","message":{"content":"hi"},"done_reason":"stop","prompt_eval_count":10,
            "prompt_eval_duration":500000000,"eval_count":4,"eval_duration":2000000000}"#).unwrap();
        let a = parse_answer(BackendKind::Ollama, &v).unwrap();
        assert_eq!((a.prompt_tps, a.gen_tps), (Some(20.0), Some(2.0)));
        assert!(parse_answer(BackendKind::LlamaCpp, &json::parse(r#"{"choices":[]}"#).unwrap()).is_err());
        assert!(parse_answer(BackendKind::Ollama, &json::parse("{}").unwrap()).is_err());
    }

    #[test]
    fn json_output_is_parseable_and_complete() {
        let cfg = AiConfig::default();
        let a = Answer { content: "a \"q\"\n".into(), finish_reason: "stop".into(), gen_tps: Some(f64::NAN), ..Default::default() };
        let v = json::parse(&answer_json(&cfg, &a)).unwrap();
        assert_eq!(v.get("content").and_then(Value::as_str), Some("a \"q\"\n"));
        assert_eq!(v.get("gen_tok_per_sec"), Some(&Value::Null));
        assert_eq!(v.get("backend").and_then(Value::as_str), Some("llamacpp"));
        for key in ["seed", "temperature", "max_tokens", "host", "model", "elapsed_ms", "reasoning"] {
            assert!(v.get(key).is_some(), "{key}");
        }
        let h = Health { problems: vec!["x \"y\"".into()], gpu: "unknown".into(), ..Default::default() };
        let v = json::parse(&health_json(&cfg, &h)).unwrap();
        assert_eq!(v.get("ok").and_then(Value::as_bool), Some(false));
    }

    #[test]
    fn http_replies_parse_including_chunked() {
        let r = parse_reply(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi trailing").unwrap();
        assert_eq!((r.status, r.body.as_str()), (200, "hi"));
        let r = parse_reply(b"HTTP/1.1 503 Busy\r\nTransfer-Encoding: chunked\r\n\r\n4;x=y\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n").unwrap();
        assert_eq!((r.status, r.body.as_str()), (503, "Wikipedia"));
        let r = parse_reply(b"HTTP/1.0 404 Not Found\r\n\r\nno length").unwrap();
        assert_eq!((r.status, r.body.as_str()), (404, "no length"));
        for bad in [&b"garbage"[..], b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nZZ\r\n", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nab",
            b"HTTP/2 200\r\n\r\n", b"HTTP/1.1 200 OK\r\nContent-Length: x\r\n\r\n"] {
            assert!(parse_reply(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn proc_parsing_finds_listeners_layers_and_gpu_memory() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
           0: 0100007F:46A0 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 424242 1\n\
           1: 0100007F:46A1 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 515151 1\n";
        assert_eq!(listening_inode(tcp, 18080), Some(424242));
        assert_eq!(listening_inode(tcp, 18081), None, "an established socket is not a listener");
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(gpu_layers_arg(&a(&["llama-server", "-m", "x", "-ngl", "99"])), Some("99".into()));
        assert_eq!(gpu_layers_arg(&a(&["llama-server", "--n-gpu-layers=20"])), Some("20".into()));
        assert_eq!(gpu_layers_arg(&a(&["llama-server"])), None);
        let fdinfo = "drm-driver:\txe\ndrm-total-system:\t0\ndrm-total-gtt:\t4604428 KiB\ndrm-total-vram0:\t2 MiB\n\
            drm-total-cycles-rcs:\t25223513111\ndrm-resident-gtt:\t4604428 KiB\n";
        assert_eq!(drm_text_kib(fdinfo), 4604428 + 2048);
    }

    #[test]
    fn model_choice_is_explicit_then_sorted() {
        let ws = env::temp_dir().join(format!("ht-ai-ws-{}", std::process::id()));
        let dir = ws.join("sandboxes/qwen_custom_workspace");
        fs::create_dir_all(&dir).unwrap();
        for name in ["zeta.gguf", "alpha.gguf", "notes.txt"] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        let cfg = AiConfig::default();
        assert_eq!(resolve_model_file(&cfg, &ws).unwrap(), dir.join("alpha.gguf"));
        let explicit = AiConfig { model: dir.join("zeta.gguf").display().to_string(), ..Default::default() };
        assert_eq!(resolve_model_file(&explicit, &ws).unwrap(), dir.join("zeta.gguf"));
        let missing = AiConfig { model: "/no/such.gguf".into(), ..Default::default() };
        assert!(matches!(resolve_model_file(&missing, &ws), Err(AiError::Config(_))));
        let args = serve_args(&AiConfig { host_port: Some("[::1]:18090".into()), ..Default::default() }, &dir.join("alpha.gguf")).unwrap();
        assert_eq!(args[2..6], ["--host".to_string(), "::1".into(), "--port".into(), "18090".into()]);
        assert!(args.windows(2).any(|w| w == ["-ngl", "99"]));
        fs::remove_dir_all(&ws).unwrap();
    }
}
