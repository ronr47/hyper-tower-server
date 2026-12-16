//! ht-agent — Resilient, WAL-journaled terminal coding agent for Hyper-Tower-Server.
//!
//! Invariants:
//!   1. Zero external crate dependencies (pure `std` + system `curl` for TLS/HTTP2).
//!   2. Every prompt, model reply, and tool result is fsynced to `.ht-agent/session.wal`
//!      before advancing, surviving API 429/529 outages and socket resets.
//!   3. Before any file mutation (`write_file` / `patch_file`), a `git stash create`
//!      shadow snapshot hash is recorded for instant single-command rollback.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ============================================================================
// 1. TYPES & INVARIANTS
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackendKind {
    Anthropic,
    OpenAiCompat,
}

#[derive(Clone, Debug)]
struct AgentConfig {
    backend: BackendKind,
    endpoint: String,
    api_key: String,
    model: String,
    max_retries: u32,
    wal_path: PathBuf,
    auto_approve: bool,
}

#[derive(Clone, Debug)]
struct WalEntry {
    #[allow(dead_code)]
    ts: u64,
    role: String,
    content: String,
}

#[derive(Default, Clone, Debug)]
struct Telemetry {
    turns: u32,
    api_retries: u32,
    tool_calls: u32,
    last_latency_ms: u64,
    last_shadow_ref: String,
    status: &'static str,
}

// ============================================================================
// 2. WAL JOURNAL & GIT SHADOW SNAPSHOTS
// ============================================================================

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn escape_wal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn unescape_wal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn append_wal(path: &Path, role: &str, content: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(f, "{}\t{}\t{}", now_secs(), role, escape_wal(content))?;
    f.sync_all()
}

fn load_wal(path: &Path) -> io::Result<Vec<WalEntry>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut entries = Vec::new();
    for line in reader.lines() {
        let line = line?;
        let mut parts = line.splitn(3, '\t');
        if let (Some(ts_s), Some(role), Some(body)) = (parts.next(), parts.next(), parts.next()) {
            let ts = ts_s.parse::<u64>().unwrap_or(0);
            entries.push(WalEntry {
                ts,
                role: role.to_string(),
                content: unescape_wal(body),
            });
        }
    }
    Ok(entries)
}

fn create_git_shadow_snapshot() -> String {
    match Command::new("git").args(["stash", "create"]).output() {
        Ok(out) if out.status.success() => {
            let hash = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if hash.is_empty() {
                "clean-tree".to_string()
            } else {
                hash.chars().take(12).collect()
            }
        }
        _ => "no-git".to_string(),
    }
}

// ============================================================================
// 3. MINIMAL JSON ESCAPE / EXTRACT & RESILIENT CURL TRANSPORT
// ============================================================================

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Extracts the first JSON string value associated with `"key": "..."` in a response payload.
fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{}\"", key);
    let idx = json.find(&needle)?;
    let rest = &json[idx + needle.len()..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    if !after_colon.starts_with('"') {
        return None;
    }
    let mut chars = after_colon[1..].chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let mut hex = String::with_capacity(4);
                    for _ in 0..4 {
                        hex.push(chars.next()?);
                    }
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

fn build_request_body(cfg: &AgentConfig, history: &[WalEntry]) -> String {
    let sys_prompt = "You are ht-agent, a terse systems engineer on Hyper-Tower-Server. \
Respond either with a final concise answer OR a single tool block on its own lines:\n\
TOOL: read_file <path>\n\
TOOL: run_cmd <shell_command>\n\
TOOL: write_file <path>\n<<<CONTENT\n<file body>\nCONTENT>>>";

    match cfg.backend {
        BackendKind::Anthropic => {
            let mut msgs = String::new();
            for (i, entry) in history.iter().enumerate() {
                if i > 0 {
                    msgs.push(',');
                }
                let role = if entry.role == "assistant" {
                    "assistant"
                } else {
                    "user"
                };
                msgs.push_str(&format!(
                    "{{\"role\":\"{}\",\"content\":{}}}",
                    role,
                    json_escape(&entry.content)
                ));
            }
            format!(
                "{{\"model\":{},\"max_tokens\":4096,\"system\":{},\"messages\":[{}]}}",
                json_escape(&cfg.model),
                json_escape(sys_prompt),
                msgs
            )
        }
        BackendKind::OpenAiCompat => {
            let mut msgs = format!(
                "{{\"role\":\"system\",\"content\":{}}}",
                json_escape(sys_prompt)
            );
            for entry in history {
                let role = if entry.role == "assistant" {
                    "assistant"
                } else {
                    "user"
                };
                msgs.push_str(&format!(
                    ",{{\"role\":\"{}\",\"content\":{}}}",
                    role,
                    json_escape(&entry.content)
                ));
            }
            format!(
                "{{\"model\":{},\"messages\":[{}]}}",
                json_escape(&cfg.model),
                msgs
            )
        }
    }
}

fn call_model_with_retry(
    cfg: &AgentConfig,
    history: &[WalEntry],
    telem: &mut Telemetry,
) -> Result<String, String> {
    let payload = build_request_body(cfg, history);
    let mut backoff_ms = 750u64;

    for attempt in 0..=cfg.max_retries {
        let t0 = Instant::now();
        let mut cmd = Command::new("curl");
        cmd.args([
            "-sS",
            "--connect-timeout",
            "10",
            "--max-time",
            "90",
            "-H",
            "content-type: application/json",
            "-w",
            "\n__HTTP_STATUS__:%{http_code}",
            "-X",
            "POST",
            &cfg.endpoint,
            "--data-binary",
            "@-",
        ]);
        match cfg.backend {
            BackendKind::Anthropic => {
                cmd.args([
                    "-H",
                    &format!("x-api-key: {}", cfg.api_key),
                    "-H",
                    "anthropic-version: 2023-06-01",
                ]);
            }
            BackendKind::OpenAiCompat => {
                if !cfg.api_key.is_empty() {
                    cmd.args(["-H", &format!("authorization: Bearer {}", cfg.api_key)]);
                }
            }
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn curl: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(payload.as_bytes())
                .map_err(|e| format!("failed writing payload to curl: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("curl wait failed: {e}"))?;
        telem.last_latency_ms = t0.elapsed().as_millis() as u64;

        let raw_stdout = String::from_utf8_lossy(&out.stdout);
        let (body, status_str) = raw_stdout
            .rsplit_once("\n__HTTP_STATUS__:")
            .unwrap_or((&raw_stdout, "000"));
        let status: u16 = status_str.trim().parse().unwrap_or(0);

        if out.status.success() && (200..300).contains(&status) {
            let text_key = match cfg.backend {
                BackendKind::Anthropic => "text",
                BackendKind::OpenAiCompat => "content",
            };
            if let Some(reply) = extract_json_string_field(body, text_key) {
                telem.status = "ONLINE";
                return Ok(reply);
            }
            return Err(format!("unparseable model response: {body}"));
        }

        let retryable = !out.status.success() || status == 429 || (500..=599).contains(&status);
        if retryable && attempt < cfg.max_retries {
            telem.api_retries += 1;
            telem.status = "RETRYING";
            render_hud(cfg, telem);
            thread::sleep(Duration::from_millis(backoff_ms));
            backoff_ms = (backoff_ms * 2).min(12_000);
            continue;
        }

        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "API failed after {} attempt(s) [HTTP {}]: {} {}",
            attempt + 1,
            status,
            stderr.trim(),
            body.trim()
        ));
    }
    Err("exhausted retries".to_string())
}

// ============================================================================
// 4. DETERMINISTIC TOOL EXECUTION & ARTISAN HUD
// ============================================================================

enum ParsedTool {
    ReadFile(String),
    RunCmd(String),
    WriteFile { path: String, content: String },
}

fn parse_tool_directive(reply: &str) -> Option<ParsedTool> {
    let trimmed = reply.trim();
    if let Some(rest) = trimmed.strip_prefix("TOOL: read_file ") {
        let path = rest.lines().next()?.trim().to_string();
        return Some(ParsedTool::ReadFile(path));
    }
    if let Some(rest) = trimmed.strip_prefix("TOOL: run_cmd ") {
        let cmd = rest.lines().next()?.trim().to_string();
        return Some(ParsedTool::RunCmd(cmd));
    }
    if let Some(rest) = trimmed.strip_prefix("TOOL: write_file ") {
        let mut lines = rest.lines();
        let path = lines.next()?.trim().to_string();
        let marker = lines.next()?.trim();
        if marker != "<<<CONTENT" {
            return None;
        }
        let body_start = rest.find("<<<CONTENT\n")? + "<<<CONTENT\n".len();
        let body_end = rest.rfind("\nCONTENT>>>")?;
        if body_end < body_start {
            return None;
        }
        return Some(ParsedTool::WriteFile {
            path,
            content: rest[body_start..body_end].to_string(),
        });
    }
    None
}

fn confirm_action(cfg: &AgentConfig, desc: &str) -> bool {
    if cfg.auto_approve {
        return true;
    }
    eprint!("\x1b[1;33m[CONFIRM]\x1b[0m {desc} [y/N]: ");
    let _ = io::stderr().flush();
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_ok() {
        matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    } else {
        false
    }
}

fn execute_tool(cfg: &AgentConfig, tool: ParsedTool, telem: &mut Telemetry) -> String {
    telem.tool_calls += 1;
    match tool {
        ParsedTool::ReadFile(path) => match fs::read_to_string(&path) {
            Ok(data) => {
                let capped: String = data.chars().take(16_384).collect();
                format!("TOOL_RESULT read_file ({path}):\n{capped}")
            }
            Err(e) => format!("TOOL_ERROR read_file ({path}): {e}"),
        },
        ParsedTool::RunCmd(cmd) => {
            if !confirm_action(cfg, &format!("run_cmd {cmd}")) {
                return "TOOL_DENIED: user declined command execution".to_string();
            }
            match Command::new("bash").args(["-lc", &cmd]).output() {
                Ok(out) => {
                    let code = out.status.code().unwrap_or(-1);
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let combined: String =
                        format!("exit={code}\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}")
                            .chars()
                            .take(16_384)
                            .collect();
                    format!("TOOL_RESULT run_cmd:\n{combined}")
                }
                Err(e) => format!("TOOL_ERROR run_cmd: {e}"),
            }
        }
        ParsedTool::WriteFile { path, content } => {
            if !confirm_action(cfg, &format!("write_file {path} ({} bytes)", content.len())) {
                return "TOOL_DENIED: user declined file write".to_string();
            }
            telem.last_shadow_ref = create_git_shadow_snapshot();
            if let Some(parent) = Path::new(&path).parent() {
                let _ = fs::create_dir_all(parent);
            }
            match fs::write(&path, &content) {
                Ok(()) => format!(
                    "TOOL_RESULT write_file ({path}): wrote {} bytes (git shadow={})",
                    content.len(),
                    telem.last_shadow_ref
                ),
                Err(e) => format!("TOOL_ERROR write_file ({path}): {e}"),
            }
        }
    }
}

fn render_hud(cfg: &AgentConfig, telem: &Telemetry) {
    if !io::stderr().is_terminal() {
        return;
    }
    eprintln!(
        "\x1b[1mHT-AGENT // {}\x1b[0m  STATE={:<8}  TURNS={}  TOOLS={}  RETRIES={}  LAT={}ms  SHADOW={}",
        cfg.model,
        telem.status,
        telem.turns,
        telem.tool_calls,
        telem.api_retries,
        telem.last_latency_ms,
        if telem.last_shadow_ref.is_empty() {
            "none"
        } else {
            &telem.last_shadow_ref
        }
    );
}

fn load_config() -> Result<AgentConfig, String> {
    let args: Vec<String> = env::args().collect();
    let auto_approve = args.iter().any(|a| a == "--yes" || a == "-y");
    let backend_env = env::var("HT_AGENT_BACKEND").unwrap_or_else(|_| "anthropic".to_string());
    let (backend, default_endpoint, default_model, key_var) = match backend_env.as_str() {
        "openai" | "local" | "ollama" => (
            BackendKind::OpenAiCompat,
            "http://127.0.0.1:11434/v1/chat/completions",
            "qwen2.5-coder:32b",
            "OPENAI_API_KEY",
        ),
        _ => (
            BackendKind::Anthropic,
            "https://api.anthropic.com/v1/messages",
            "claude-sonnet-4-20250514",
            "ANTHROPIC_API_KEY",
        ),
    };

    let endpoint = env::var("HT_AGENT_ENDPOINT").unwrap_or_else(|_| default_endpoint.to_string());
    let model = env::var("HT_AGENT_MODEL").unwrap_or_else(|_| default_model.to_string());
    let api_key = env::var(key_var).unwrap_or_default();
    if backend == BackendKind::Anthropic && api_key.is_empty() {
        return Err(
            "ANTHROPIC_API_KEY is unset (or set HT_AGENT_BACKEND=local + HT_AGENT_ENDPOINT=http://127.0.0.1:11434/v1/chat/completions)"
                .to_string(),
        );
    }
    Ok(AgentConfig {
        backend,
        endpoint,
        api_key,
        model,
        max_retries: 5,
        wal_path: PathBuf::from(".ht-agent/session.wal"),
        auto_approve,
    })
}

fn main() {
    let cfg = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ht-agent config error: {e}");
            std::process::exit(1);
        }
    };
    let mut history = load_wal(&cfg.wal_path).unwrap_or_default();
    let mut telem = Telemetry {
        turns: history.len() as u32,
        last_shadow_ref: create_git_shadow_snapshot(),
        status: "READY",
        ..Default::default()
    };
    let prompt_arg: Option<String> = env::args()
        .skip(1)
        .filter(|a| a != "--yes" && a != "-y")
        .reduce(|a, b| format!("{a} {b}"));

    if let Some(prompt) = prompt_arg {
        let _ = append_wal(&cfg.wal_path, "user", &prompt);
        history.push(WalEntry {
            ts: now_secs(),
            role: "user".to_string(),
            content: prompt,
        });
        loop {
            telem.turns += 1;
            render_hud(&cfg, &telem);
            match call_model_with_retry(&cfg, &history, &mut telem) {
                Ok(reply) => {
                    let _ = append_wal(&cfg.wal_path, "assistant", &reply);
                    history.push(WalEntry {
                        ts: now_secs(),
                        role: "assistant".to_string(),
                        content: reply.clone(),
                    });
                    if let Some(tool) = parse_tool_directive(&reply) {
                        let tool_out = execute_tool(&cfg, tool, &mut telem);
                        let _ = append_wal(&cfg.wal_path, "user", &tool_out);
                        history.push(WalEntry {
                            ts: now_secs(),
                            role: "user".to_string(),
                            content: tool_out,
                        });
                        continue;
                    }
                    render_hud(&cfg, &telem);
                    println!("{reply}");
                    break;
                }
                Err(err) => {
                    telem.status = "FAULT";
                    render_hud(&cfg, &telem);
                    eprintln!("ht-agent halted (WAL preserved at .ht-agent/session.wal): {err}");
                    std::process::exit(2);
                }
            }
        }
    } else {
        render_hud(&cfg, &telem);
        println!(
            "WAL entries loaded: {}. Pass a prompt as CLI args (e.g. ht-agent \"audit ht-veil\").",
            history.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wal_roundtrip_preserves_newlines_and_tabs() {
        let sample = "line1\n\tindented\\slash";
        assert_eq!(unescape_wal(&escape_wal(sample)), sample);
    }

    #[test]
    fn json_extractor_handles_escaped_quotes() {
        let raw = r#"{"id":"1","content":[{"type":"text","text":"hello \"world\"\nline2"}]}"#;
        assert_eq!(
            extract_json_string_field(raw, "text").as_deref(),
            Some("hello \"world\"\nline2")
        );
    }

    #[test]
    fn parses_write_file_directive() {
        let msg = "TOOL: write_file foo/bar.rs\n<<<CONTENT\nfn main() {}\nCONTENT>>>";
        match parse_tool_directive(msg) {
            Some(ParsedTool::WriteFile { path, content }) => {
                assert_eq!(path, "foo/bar.rs");
                assert_eq!(content, "fn main() {}");
            }
            _ => panic!("failed to parse write_file directive"),
        }
    }
}
