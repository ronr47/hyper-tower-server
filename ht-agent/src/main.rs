use std::env;
use std::fmt::Write as FmtWrite;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackendKind {
    Anthropic,
    OpenAiCompat,
}

#[derive(Clone, Debug)]
struct ProviderTarget {
    name: String,
    backend: BackendKind,
    endpoint: String,
    api_key: String,
    model: String,
}

#[derive(Clone, Debug)]
struct AgentConfig {
    top_level: String,
    strict_local: bool,
    providers: Vec<ProviderTarget>,
    active_provider_idx: usize,
    local_target: Option<ProviderTarget>,
    max_retries: u32,
    wal_path: PathBuf,
    auto_approve: bool,
}

impl AgentConfig {
    fn active(&self) -> &ProviderTarget {
        &self.providers[self.active_provider_idx]
    }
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
    failovers: u32,
    tool_calls: u32,
    local_delegations: u32,
    last_latency_ms: u64,
    last_shadow_ref: String,
    prev_shadow_ref: String,
}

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

fn is_full_hex_ref(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn create_git_shadow_snapshot() -> String {
    match Command::new("git").args(["stash", "create"]).output() {
        Ok(out) if out.status.success() => {
            let hash = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if hash.is_empty() {
                "clean".to_string()
            } else {
                hash.chars().take(8).collect()
            }
        }
        _ => "no-git".to_string(),
    }
}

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
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn parse_strict_json_string(after_quote: &str) -> Option<String> {
    let mut chars = after_quote.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000C}'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let mut hex = String::with_capacity(4);
                    for _ in 0..4 {
                        let h = chars.next()?;
                        if !h.is_ascii_hexdigit() {
                            return None;
                        }
                        hex.push(h);
                    }
                    let code = u32::from_str_radix(&hex, 16).ok()?;
                    let ch = char::from_u32(code)?;
                    out.push(ch);
                }
                _ => return None,
            },
            c if (c as u32) < 0x20 => return None,
            c => out.push(c),
        }
    }
    None
}

#[allow(dead_code)]
fn parse_strict_finite_f64(raw: &str) -> Option<f64> {
    let tok = raw.trim();
    if tok.is_empty()
        || tok.eq_ignore_ascii_case("inf")
        || tok.eq_ignore_ascii_case("+inf")
        || tok.eq_ignore_ascii_case("-inf")
        || tok.eq_ignore_ascii_case("infinity")
        || tok.eq_ignore_ascii_case("nan")
    {
        return None;
    }
    let val = tok.parse::<f64>().ok()?;
    if val.is_finite() {
        Some(val)
    } else {
        None
    }
}

fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{}\"", key);
    let mut search_from = 0;
    while let Some(rel) = json[search_from..].find(&needle) {
        let idx = search_from + rel;
        let rest = &json[idx + needle.len()..];
        let after_ws = rest.trim_start();
        if let Some(after_colon) = after_ws.strip_prefix(':') {
            let val_part = after_colon.trim_start();
            if let Some(after_quote) = val_part.strip_prefix('"') {
                return parse_strict_json_string(after_quote);
            }
        }
        search_from = idx + needle.len();
    }
    None
}

fn build_request_body(provider: &ProviderTarget, history: &[WalEntry], top_level: &str) -> String {
    let sys_prompt = if top_level.eq_ignore_ascii_case("claude") {
        "You are ht-agent operating with Claude at the top level. \
Be concise and direct. Emit at most one tool directive when needed:\n\
TOOL: read_file <path>\n\
TOOL: run_cmd <shell_command>\n\
TOOL: delegate_local <prompt>\n\
TOOL: write_file <path>\n<<<CONTENT\n<file body>\nCONTENT>>>\n\
TOOL: patch_file <path>\n<<<DIFF\n--- a/<path>\n+++ b/<path>\n@@ -start,len +start,len @@\n context/ /-/+\nDIFF>>>"
    } else {
        "You are ht-agent, a concise coding assistant. \
Emit at most one tool directive when needed:\n\
TOOL: read_file <path>\n\
TOOL: run_cmd <shell_command>\n\
TOOL: delegate_local <prompt>\n\
TOOL: write_file <path>\n<<<CONTENT\n<file body>\nCONTENT>>>\n\
TOOL: patch_file <path>\n<<<DIFF\n--- a/<path>\n+++ b/<path>\n@@ -start,len +start,len @@\n context/ /-/+\nDIFF>>>"
    };

    match provider.backend {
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
                json_escape(&provider.model),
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
                json_escape(&provider.model),
                msgs
            )
        }
    }
}

fn call_single_provider(
    provider: &ProviderTarget,
    payload: &str,
    max_retries: u32,
    telem: &mut Telemetry,
) -> Result<String, String> {
    let mut backoff_ms = 750u64;

    for attempt in 0..=max_retries {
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
            &provider.endpoint,
            "--data-binary",
            "@-",
        ]);

        match provider.backend {
            BackendKind::Anthropic => {
                cmd.args([
                    "-H",
                    &format!("x-api-key: {}", provider.api_key),
                    "-H",
                    "anthropic-version: 2023-06-01",
                ]);
            }
            BackendKind::OpenAiCompat => {
                if !provider.api_key.is_empty() {
                    cmd.args(["-H", &format!("authorization: Bearer {}", provider.api_key)]);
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
            let text_key = match provider.backend {
                BackendKind::Anthropic => "text",
                BackendKind::OpenAiCompat => "content",
            };
            if let Some(reply) = extract_json_string_field(body, text_key) {
                return Ok(reply);
            }
            return Err(format!("unparseable model response: {body}"));
        }

        let retryable = !out.status.success() || status == 429 || (500..=599).contains(&status);
        if retryable && attempt < max_retries {
            telem.api_retries += 1;
            if io::stderr().is_terminal() {
                eprintln!(
                    "  └ retrying {} ({}/{})...",
                    provider.name,
                    attempt + 1,
                    max_retries
                );
            }
            thread::sleep(Duration::from_millis(backoff_ms));
            backoff_ms = (backoff_ms * 2).min(12_000);
            continue;
        }

        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "[{}] failed after {} attempt(s) [HTTP {}]: {} {}",
            provider.name,
            attempt + 1,
            status,
            stderr.trim(),
            body.trim()
        ));
    }

    Err(format!("[{}] exhausted retries", provider.name))
}

fn call_model_with_failover(
    cfg: &mut AgentConfig,
    history: &[WalEntry],
    telem: &mut Telemetry,
) -> Result<String, String> {
    if cfg.strict_local {
        cfg.active_provider_idx = 0;
        let provider = cfg.active().clone();
        let payload = build_request_body(&provider, history, "local");
        return call_single_provider(&provider, &payload, cfg.max_retries, telem);
    }

    let total = cfg.providers.len();
    let mut errors = Vec::with_capacity(total);

    for offset in 0..total {
        let idx = (cfg.active_provider_idx + offset) % total;
        if offset > 0 {
            telem.failovers += 1;
            let next_name = cfg.providers[idx].name.clone();
            let next_model = cfg.providers[idx].model.clone();
            if io::stderr().is_terminal() {
                eprintln!("  └ failover -> {} ({})", next_name, next_model);
            }
        }
        cfg.active_provider_idx = idx;
        let provider = cfg.active().clone();
        let payload = build_request_body(&provider, history, &cfg.top_level);

        match call_single_provider(&provider, &payload, cfg.max_retries, telem) {
            Ok(reply) => return Ok(reply),
            Err(err) => errors.push(err),
        }
    }

    Err(format!("all {} provider(s) failed: {}", total, errors.join(" | ")))
}

#[derive(Debug, PartialEq, Eq)]
struct DiffHunk {
    old_start: usize,
    lines: Vec<DiffLine>,
}

#[derive(Debug, PartialEq, Eq)]
enum DiffLine {
    Context(String),
    Remove(String),
    Add(String),
}

fn parse_hunk_header(line: &str) -> Result<usize, String> {
    let rest = line
        .strip_prefix("@@ -")
        .ok_or_else(|| format!("invalid hunk header: {line}"))?;
    let old_part = rest
        .split_whitespace()
        .next()
        .ok_or_else(|| format!("missing old range in hunk header: {line}"))?;
    let start_str = old_part.split(',').next().unwrap_or(old_part);
    start_str
        .parse::<usize>()
        .map_err(|_| format!("invalid hunk start line '{start_str}' in: {line}"))
}

fn parse_unified_diff(diff_text: &str) -> Result<Vec<DiffHunk>, String> {
    let mut hunks: Vec<DiffHunk> = Vec::new();
    let mut current: Option<DiffHunk> = None;

    for raw_line in diff_text.lines() {
        if raw_line.starts_with("--- ")
            || raw_line.starts_with("+++ ")
            || raw_line.starts_with("diff ")
            || raw_line.starts_with("index ")
        {
            continue;
        }
        if raw_line.starts_with("@@ ") {
            if let Some(h) = current.take() {
                hunks.push(h);
            }
            let old_start = parse_hunk_header(raw_line)?;
            current = Some(DiffHunk {
                old_start,
                lines: Vec::new(),
            });
            continue;
        }
        if raw_line.starts_with("\\ No newline at end of file") {
            continue;
        }
        if let Some(ref mut hunk) = current {
            if let Some(ctx) = raw_line.strip_prefix(' ') {
                hunk.lines.push(DiffLine::Context(ctx.to_string()));
            } else if let Some(rem) = raw_line.strip_prefix('-') {
                hunk.lines.push(DiffLine::Remove(rem.to_string()));
            } else if let Some(add) = raw_line.strip_prefix('+') {
                hunk.lines.push(DiffLine::Add(add.to_string()));
            } else {
                return Err(format!("unexpected diff line: {raw_line}"));
            }
        }
    }

    if let Some(h) = current {
        hunks.push(h);
    }

    if hunks.is_empty() {
        return Err("unified diff contains no @@ hunks".to_string());
    }

    Ok(hunks)
}

fn apply_unified_diff(original: &str, diff_text: &str) -> Result<String, String> {
    let hunks = parse_unified_diff(diff_text)?;
    let orig_lines: Vec<&str> = if original.is_empty() {
        Vec::new()
    } else {
        original.lines().collect()
    };

    let mut out_lines: Vec<String> = Vec::new();
    let mut src_idx: usize = 0;

    for hunk in &hunks {
        let target_idx = if hunk.old_start == 0 {
            0
        } else {
            hunk.old_start.saturating_sub(1)
        };

        if target_idx < src_idx || target_idx > orig_lines.len() {
            return Err(format!(
                "hunk start {} out of bounds (src_idx={}, total_lines={})",
                hunk.old_start,
                src_idx,
                orig_lines.len()
            ));
        }

        while src_idx < target_idx {
            out_lines.push(orig_lines[src_idx].to_string());
            src_idx += 1;
        }

        for dline in &hunk.lines {
            match dline {
                DiffLine::Context(expected) => {
                    let actual = orig_lines
                        .get(src_idx)
                        .ok_or_else(|| format!("context line missing at source line {}", src_idx + 1))?;
                    if *actual != expected {
                        return Err(format!(
                            "context mismatch at line {}: expected '{}', found '{}'",
                            src_idx + 1,
                            expected,
                            actual
                        ));
                    }
                    out_lines.push((*actual).to_string());
                    src_idx += 1;
                }
                DiffLine::Remove(expected) => {
                    let actual = orig_lines
                        .get(src_idx)
                        .ok_or_else(|| format!("removal line missing at source line {}", src_idx + 1))?;
                    if *actual != expected {
                        return Err(format!(
                            "removal mismatch at line {}: expected '{}', found '{}'",
                            src_idx + 1,
                            expected,
                            actual
                        ));
                    }
                    src_idx += 1;
                }
                DiffLine::Add(added) => {
                    out_lines.push(added.clone());
                }
            }
        }
    }

    while src_idx < orig_lines.len() {
        out_lines.push(orig_lines[src_idx].to_string());
        src_idx += 1;
    }

    let mut result = out_lines.join("\n");
    if original.ends_with('\n') || !result.is_empty() {
        result.push('\n');
    }
    Ok(result)
}

enum ParsedTool {
    ReadFile(String),
    RunCmd(String),
    DelegateLocal(String),
    WriteFile { path: String, content: String },
    PatchFile { path: String, diff: String },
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
    if let Some(rest) = trimmed.strip_prefix("TOOL: delegate_local ") {
        let sub_prompt = rest.trim().to_string();
        if sub_prompt.is_empty() {
            return None;
        }
        return Some(ParsedTool::DelegateLocal(sub_prompt));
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
    if let Some(rest) = trimmed.strip_prefix("TOOL: patch_file ") {
        let mut lines = rest.lines();
        let path = lines.next()?.trim().to_string();
        let marker = lines.next()?.trim();
        if marker != "<<<DIFF" {
            return None;
        }
        let body_start = rest.find("<<<DIFF\n")? + "<<<DIFF\n".len();
        let body_end = rest.rfind("\nDIFF>>>")?;
        if body_end < body_start {
            return None;
        }
        return Some(ParsedTool::PatchFile {
            path,
            diff: rest[body_start..body_end].to_string(),
        });
    }
    None
}

fn confirm_action(cfg: &AgentConfig, desc: &str) -> bool {
    if cfg.auto_approve {
        return true;
    }
    eprint!("  approve `{desc}`? [y/N]: ");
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
        ParsedTool::ReadFile(path) => {
            if io::stderr().is_terminal() {
                eprintln!("• Read({path})");
            }
            match fs::read_to_string(&path) {
                Ok(data) => {
                    let capped: String = data.chars().take(16_384).collect();
                    if io::stderr().is_terminal() {
                        eprintln!("  └ {} bytes", data.len());
                    }
                    format!("TOOL_RESULT read_file ({path}):\n{capped}")
                }
                Err(e) => {
                    if io::stderr().is_terminal() {
                        eprintln!("  └ error: {e}");
                    }
                    format!("TOOL_ERROR read_file ({path}): {e}")
                }
            }
        }
        ParsedTool::RunCmd(cmd) => {
            if io::stderr().is_terminal() {
                eprintln!("• Bash({cmd})");
            }
            if !confirm_action(cfg, &format!("run `{cmd}`")) {
                return "TOOL_DENIED: user declined command execution".to_string();
            }
            match Command::new("bash").args(["-lc", &cmd]).output() {
                Ok(out) => {
                    let code = out.status.code().unwrap_or(-1);
                    if io::stderr().is_terminal() {
                        eprintln!("  └ exit {code}");
                    }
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
        ParsedTool::DelegateLocal(sub_prompt) => {
            telem.local_delegations += 1;
            let Some(local) = cfg.local_target.as_ref() else {
                return "TOOL_ERROR delegate_local: no local target configured".to_string();
            };
            if io::stderr().is_terminal() {
                eprintln!("• Local({})", local.model);
            }
            let mini_history = vec![WalEntry {
                ts: now_secs(),
                role: "user".to_string(),
                content: sub_prompt,
            }];
            let payload = build_request_body(local, &mini_history, "local");
            match call_single_provider(local, &payload, 1, telem) {
                Ok(resp) => {
                    if io::stderr().is_terminal() {
                        eprintln!("  └ {} chars", resp.len());
                    }
                    format!("TOOL_RESULT delegate_local ({}):\n{resp}", local.model)
                }
                Err(e) => {
                    if io::stderr().is_terminal() {
                        eprintln!("  └ error: {e}");
                    }
                    format!("TOOL_ERROR delegate_local ({}): {e}", local.model)
                }
            }
        }
        ParsedTool::WriteFile { path, content } => {
            if io::stderr().is_terminal() {
                eprintln!("• Write({path}, {}B)", content.len());
            }
            if !confirm_action(cfg, &format!("write {path}")) {
                return "TOOL_DENIED: user declined file write".to_string();
            }
            let snap = create_git_shadow_snapshot();
            if let Some(parent) = Path::new(&path).parent() {
                let _ = fs::create_dir_all(parent);
            }
            match fs::write(&path, &content) {
                Ok(()) => {
                    if is_full_hex_ref(&snap) {
                        telem.prev_shadow_ref = telem.last_shadow_ref.clone();
                        telem.last_shadow_ref = snap.clone();
                    }
                    if io::stderr().is_terminal() {
                        eprintln!("  └ wrote {}B (snap {})", content.len(), snap);
                    }
                    format!(
                        "TOOL_RESULT write_file ({path}): wrote {} bytes (git shadow={snap})",
                        content.len()
                    )
                }
                Err(e) => format!("TOOL_ERROR write_file ({path}): {e}"),
            }
        }
        ParsedTool::PatchFile { path, diff } => {
            if io::stderr().is_terminal() {
                eprintln!("• Patch({path})");
            }
            if !confirm_action(cfg, &format!("patch {path}")) {
                return "TOOL_DENIED: user declined file patch".to_string();
            }
            let original = match fs::read_to_string(&path) {
                Ok(s) => s,
                Err(e) => return format!("TOOL_ERROR patch_file ({path}) read failed: {e}"),
            };
            let patched = match apply_unified_diff(&original, &diff) {
                Ok(p) => p,
                Err(e) => return format!("TOOL_ERROR patch_file ({path}) diff failed: {e}"),
            };
            telem.last_shadow_ref = create_git_shadow_snapshot();
            match fs::write(&path, &patched) {
                Ok(()) => {
                    if io::stderr().is_terminal() {
                        eprintln!("  └ patched {}B (snap {})", patched.len(), telem.last_shadow_ref);
                    }
                    format!(
                        "TOOL_RESULT patch_file ({path}): applied diff, {} bytes (git shadow={})",
                        patched.len(),
                        telem.last_shadow_ref
                    )
                }
                Err(e) => format!("TOOL_ERROR patch_file ({path}) write failed: {e}"),
            }
        }
    }
}

fn print_banner(cfg: &AgentConfig, wal_entries: usize) {
    if !io::stderr().is_terminal() {
        return;
    }
    let active = cfg.active();
    eprintln!(
        "ht-agent · {} [{}] · top:{} · wal:{}",
        active.model, active.name, cfg.top_level, wal_entries
    );
}

fn build_provider_target(kind_str: &str, require_key: bool) -> Option<ProviderTarget> {
    match kind_str.trim().to_ascii_lowercase().as_str() {
        "anthropic" | "claude" => {
            let key = env::var("ANTHROPIC_API_KEY").unwrap_or_default();
            if require_key && key.is_empty() {
                return None;
            }
            Some(ProviderTarget {
                name: "anthropic".to_string(),
                backend: BackendKind::Anthropic,
                endpoint: env::var("HT_AGENT_ANTHROPIC_ENDPOINT")
                    .or_else(|_| {
                        if env::var("HT_AGENT_BACKEND").as_deref() == Ok("anthropic") {
                            env::var("HT_AGENT_ENDPOINT")
                        } else {
                            Err(env::VarError::NotPresent)
                        }
                    })
                    .unwrap_or_else(|_| "https://api.anthropic.com/v1/messages".to_string()),
                api_key: key,
                model: env::var("HT_AGENT_ANTHROPIC_MODEL")
                    .or_else(|_| {
                        if env::var("HT_AGENT_BACKEND").as_deref() == Ok("anthropic") {
                            env::var("HT_AGENT_MODEL")
                        } else {
                            Err(env::VarError::NotPresent)
                        }
                    })
                    .unwrap_or_else(|_| "claude-sonnet-4-20250514".to_string()),
            })
        }
        "openai" => {
            let key = env::var("OPENAI_API_KEY").unwrap_or_default();
            if require_key && key.is_empty() {
                return None;
            }
            Some(ProviderTarget {
                name: "openai".to_string(),
                backend: BackendKind::OpenAiCompat,
                endpoint: env::var("HT_AGENT_OPENAI_ENDPOINT")
                    .or_else(|_| {
                        if env::var("HT_AGENT_BACKEND").as_deref() == Ok("openai") {
                            env::var("HT_AGENT_ENDPOINT")
                        } else {
                            Err(env::VarError::NotPresent)
                        }
                    })
                    .unwrap_or_else(|_| "https://api.openai.com/v1/chat/completions".to_string()),
                api_key: key,
                model: env::var("HT_AGENT_OPENAI_MODEL")
                    .or_else(|_| {
                        if env::var("HT_AGENT_BACKEND").as_deref() == Ok("openai") {
                            env::var("HT_AGENT_MODEL")
                        } else {
                            Err(env::VarError::NotPresent)
                        }
                    })
                    .unwrap_or_else(|_| "gpt-4.1".to_string()),
            })
        }
        "local" | "ollama" | "llama" => {
            let endpoint = env::var("HT_AGENT_LOCAL_ENDPOINT")
                .or_else(|_| {
                    if matches!(
                        env::var("HT_AGENT_BACKEND").as_deref(),
                        Ok("local") | Ok("ollama")
                    ) {
                        env::var("HT_AGENT_ENDPOINT")
                    } else {
                        Err(env::VarError::NotPresent)
                    }
                })
                .unwrap_or_else(|_| "http://127.0.0.1:8082/v1/chat/completions".to_string());
            let model = env::var("HT_AGENT_LOCAL_MODEL")
                .or_else(|_| {
                    if matches!(
                        env::var("HT_AGENT_BACKEND").as_deref(),
                        Ok("local") | Ok("ollama")
                    ) {
                        env::var("HT_AGENT_MODEL")
                    } else {
                        Err(env::VarError::NotPresent)
                    }
                })
                .unwrap_or_else(|_| "local-model.gguf".to_string());
            Some(ProviderTarget {
                name: "local".to_string(),
                backend: BackendKind::OpenAiCompat,
                endpoint,
                api_key: env::var("OPENAI_API_KEY").unwrap_or_default(),
                model,
            })
        }
        _ => None,
    }
}

fn load_config() -> Result<AgentConfig, String> {
    let args: Vec<String> = env::args().collect();
    let auto_approve = args.iter().any(|a| a == "--yes" || a == "-y");

    let top_level = env::var("HT_AGENT_TOP_LEVEL").unwrap_or_else(|_| "claude".to_string());
    let failover_raw = env::var("HT_AGENT_FAILOVER").unwrap_or_default();
    let strict_local = failover_raw.trim().eq_ignore_ascii_case("local");

    let local_target = build_provider_target("local", false);
    if strict_local {
        let loc = local_target
            .clone()
            .ok_or_else(|| "strict local mode requested but local target missing".to_string())?;
        return Ok(AgentConfig {
            top_level: "local".to_string(),
            strict_local: true,
            providers: vec![loc],
            active_provider_idx: 0,
            local_target,
            max_retries: 5,
            wal_path: PathBuf::from(".ht-agent/session.wal"),
            auto_approve,
        });
    }

    let default_chain = if top_level.eq_ignore_ascii_case("claude") {
        "anthropic,local,openai".to_string()
    } else {
        match env::var("HT_AGENT_BACKEND").as_deref() {
            Ok("openai") => "openai,anthropic,local".to_string(),
            Ok("local") | Ok("ollama") => "local,anthropic,openai".to_string(),
            _ => "anthropic,openai,local".to_string(),
        }
    };

    let chain_spec = if failover_raw.trim().is_empty() {
        default_chain
    } else {
        failover_raw
    };

    let mut providers: Vec<ProviderTarget> = Vec::new();
    for item in chain_spec.split(',') {
        if let Some(target) = build_provider_target(item, true) {
            if !providers.iter().any(|p| p.name == target.name) {
                providers.push(target);
            }
        }
    }

    if providers.is_empty() {
        return Err(
            "no provider configured: set ANTHROPIC_API_KEY, OPENAI_API_KEY, or HT_AGENT_FAILOVER=local"
                .to_string(),
        );
    }

    Ok(AgentConfig {
        top_level,
        strict_local: false,
        providers,
        active_provider_idx: 0,
        local_target,
        max_retries: 5,
        wal_path: PathBuf::from(".ht-agent/session.wal"),
        auto_approve,
    })
}

fn run_agent_turn(
    cfg: &mut AgentConfig,
    history: &mut Vec<WalEntry>,
    telem: &mut Telemetry,
    prompt: String,
) -> Result<String, String> {
    let _ = append_wal(&cfg.wal_path, "user", &prompt);
    history.push(WalEntry {
        ts: now_secs(),
        role: "user".to_string(),
        content: prompt,
    });

    loop {
        telem.turns += 1;
        let reply = call_model_with_failover(cfg, history, telem)?;
        let _ = append_wal(&cfg.wal_path, "assistant", &reply);
        history.push(WalEntry {
            ts: now_secs(),
            role: "assistant".to_string(),
            content: reply.clone(),
        });

        if let Some(tool) = parse_tool_directive(&reply) {
            let tool_out = execute_tool(cfg, tool, telem);
            let _ = append_wal(&cfg.wal_path, "user", &tool_out);
            history.push(WalEntry {
                ts: now_secs(),
                role: "user".to_string(),
                content: tool_out,
            });
            continue;
        }

        return Ok(reply);
    }
}

fn archive_wal(wal_path: &Path) -> Result<PathBuf, String> {
    if !wal_path.exists() {
        return Err("no session.wal to archive".to_string());
    }
    let parent = wal_path
        .parent()
        .unwrap_or_else(|| Path::new(".ht-agent"));
    let ts = now_secs();
    let mut candidate = parent.join(format!("session-{ts}.wal.bak"));
    let mut suffix: u32 = 1;
    while candidate.exists() {
        candidate = parent.join(format!("session-{ts}.wal.bak.{suffix}"));
        suffix = suffix.saturating_add(1);
    }
    fs::rename(wal_path, &candidate).map_err(|e| format!("wal archive failed: {e}"))?;
    Ok(candidate)
}

fn run_repl(cfg: &mut AgentConfig, history: &mut Vec<WalEntry>, telem: &mut Telemetry) {
    print_banner(cfg, history.len());

    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();

    loop {
        eprint!("> ");
        let _ = io::stderr().flush();

        let Some(next_line) = lines.next() else {
            break;
        };
        let Ok(line) = next_line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        match trimmed {
            "/exit" | "/quit" => break,
            "/help" => {
                eprintln!("  /top     show top-level orchestrator and local delegation target");
                eprintln!("  /status  provider, model, and session counts");
                eprintln!("  /reset   clear .ht-agent/session.wal and history");
                eprintln!("  /exit    quit");
            }
            "/top" => {
                let local_desc = cfg
                    .local_target
                    .as_ref()
                    .map(|l| format!("{} ({})", l.model, l.endpoint))
                    .unwrap_or_else(|| "none".to_string());
                eprintln!(
                    "  top={} · active={} [{}] · strict_local={} · local={}",
                    cfg.top_level,
                    cfg.active().model,
                    cfg.active().name,
                    cfg.strict_local,
                    local_desc
                );
            }
            "/status" => {
                eprintln!(
                    "  {} [{}] · turns={} tools={} local={} retries={} failovers={} lat={}ms",
                    cfg.active().model,
                    cfg.active().name,
                    telem.turns,
                    telem.tool_calls,
                    telem.local_delegations,
                    telem.api_retries,
                    telem.failovers,
                    telem.last_latency_ms
                );
            }
            "/reset" => {
                if cfg.wal_path.exists() {
                    match archive_wal(&cfg.wal_path) {
                Ok(p) => eprintln!("  archived WAL -> {}", p.display()),
                Err(e) => eprintln!("  wal archive skipped: {e}"),
            }
                }
                history.clear();
                telem.turns = 0;
                telem.api_retries = 0;
                telem.failovers = 0;
                telem.tool_calls = 0;
                telem.local_delegations = 0;
                eprintln!("  session reset");
            }
            _ => match run_agent_turn(cfg, history, telem, trimmed.to_string()) {
                Ok(reply) => println!("\n{reply}\n"),
                Err(err) => eprintln!("error: {err}"),
            },
        }
    }
}

fn main() {
    let mut cfg = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            std::process::exit(1);
        }
    };

    let mut history = load_wal(&cfg.wal_path).unwrap_or_default();
    let mut telem = Telemetry {
        turns: history.len() as u32,
        last_shadow_ref: create_git_shadow_snapshot(),
        ..Default::default()
    };

    let prompt_arg: Option<String> = env::args()
        .skip(1)
        .filter(|a| a != "--yes" && a != "-y")
        .reduce(|a, b| format!("{a} {b}"));

    if let Some(prompt) = prompt_arg {
        print_banner(&cfg, history.len());
        match run_agent_turn(&mut cfg, &mut history, &mut telem, prompt) {
            Ok(reply) => println!("{reply}"),
            Err(err) => {
                eprintln!("error: {err}");
                std::process::exit(2);
            }
        }
    } else if io::stdin().is_terminal() && io::stderr().is_terminal() {
        run_repl(&mut cfg, &mut history, &mut telem);
    } else {
        print_banner(&cfg, history.len());
        println!("wal entries: {}", history.len());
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
    fn json_extractor_rejects_bad_unicode_and_nonfinite_floats() {
        assert!(parse_strict_json_string(r#"\u+041""#).is_none());
        assert!(parse_strict_finite_f64("1e400").is_none());
        assert!((parse_strict_finite_f64("1e2").unwrap() - 100.0).abs() < f64::EPSILON);
    }

    #[test]
    fn parses_write_patch_and_delegate_directives() {
        let write_msg = "TOOL: write_file foo/bar.rs\n<<<CONTENT\nfn main() {}\nCONTENT>>>";
        match parse_tool_directive(write_msg) {
            Some(ParsedTool::WriteFile { path, content }) => {
                assert_eq!(path, "foo/bar.rs");
                assert_eq!(content, "fn main() {}");
            }
            _ => panic!("failed to parse write_file directive"),
        }

        let patch_msg = "TOOL: patch_file foo/bar.rs\n<<<DIFF\n--- a/foo/bar.rs\n+++ b/foo/bar.rs\n@@ -1,2 +1,2 @@\n fn main() {\n-    println!(\"old\");\n+    println!(\"new\");\n }\nDIFF>>>";
        match parse_tool_directive(patch_msg) {
            Some(ParsedTool::PatchFile { path, diff }) => {
                assert_eq!(path, "foo/bar.rs");
                assert!(diff.contains("@@ -1,2 +1,2 @@"));
            }
            _ => panic!("failed to parse patch_file directive"),
        }

        let del_msg = "TOOL: delegate_local summarize ht-flight/Cargo.toml";
        match parse_tool_directive(del_msg) {
            Some(ParsedTool::DelegateLocal(p)) => {
                assert_eq!(p, "summarize ht-flight/Cargo.toml");
            }
            _ => panic!("failed to parse delegate_local directive"),
        }
    }

    #[test]
    fn applies_unified_diff_hunk() {
        let before = "alpha\nbeta\ngamma\n";
        let diff = "--- a/file.txt\n+++ b/file.txt\n@@ -1,3 +1,3 @@\n alpha\n-beta\n+BETA\n gamma\n";
        let after = apply_unified_diff(before, diff).expect("patch should apply");
        assert_eq!(after, "alpha\nBETA\ngamma\n");
    }

    #[test]
    fn rejects_mismatched_diff_context() {
        let before = "alpha\nbeta\n";
        let diff = "@@ -1,2 +1,2 @@\n alpha\n-wrong_line\n+BETA\n";
        assert!(apply_unified_diff(before, diff).is_err());
    }
}
