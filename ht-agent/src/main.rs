use std::env;
use std::fmt::Write as FmtWrite;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod bp_osd_timing;

/// Tool results are cut to this many characters before the model sees them.
const TOOL_OUTPUT_CAP: usize = 16_384;
/// Model calls one prompt may make by asking for tools. With --yes nothing else stops a loop,
/// and each call may be paid for.
const MAX_TOOL_STEPS: u32 = 24;
/// Names HT_AGENT_FAILOVER may list.
const PROVIDER_NAMES: [&str; 4] = ["anthropic", "openai", "local", "ollama"];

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
    providers: Vec<ProviderTarget>,
    active_provider_idx: usize,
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
    last_latency_ms: u64,
    last_shadow_ref: String,
    status: &'static str,
    last_wal_ts: u64,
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

/// Records one entry in the WAL and in the history. A failed write is reported, not hidden:
/// the session goes on, but it would not be there after a restart.
fn journal(cfg: &AgentConfig, history: &mut Vec<WalEntry>, role: &str, content: String) {
    if let Err(e) = append_wal(&cfg.wal_path, role, &content) {
        eprintln!("warning: could not write {}: {e}", cfg.wal_path.display());
    }
    history.push(WalEntry {
        ts: now_secs(),
        role: role.to_string(),
        content,
    });
}

/// Moves the WAL to archive/ next to it, so /reset never deletes a session.
fn rotate_wal_archive(wal_path: &Path) -> Result<Option<PathBuf>, String> {
    if !wal_path.exists() {
        return Ok(None);
    }
    let parent = wal_path.parent().unwrap_or_else(|| Path::new(".ht-agent"));
    let archive_dir = parent.join("archive");
    fs::create_dir_all(&archive_dir)
        .map_err(|e| format!("failed creating WAL archive dir: {e}"))?;
    let mut archived = archive_dir.join(format!("session-{}.wal", now_secs()));
    if archived.exists() {
        archived = archive_dir.join(format!("session-{}-{}.wal", now_secs(), std::process::id()));
    }
    fs::rename(wal_path, &archived)
        .map_err(|e| format!("failed rotating WAL to {}: {e}", archived.display()))?;
    Ok(Some(archived))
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

fn git_stdout(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A commit holding the tracked files as they are now, for /undo. `git stash create` makes it
/// without touching the stash list or the files; on a clean tree it makes nothing, and then HEAD
/// is that state. The full hash, so it can never be ambiguous. Untracked files are not in it.
fn create_git_shadow_snapshot() -> String {
    match git_stdout(&["stash", "create"]) {
        Some(hash) if !hash.is_empty() => hash,
        Some(_) => git_stdout(&["rev-parse", "HEAD"]).unwrap_or_else(|| "no-git".to_string()),
        None => "no-git".to_string(),
    }
}

fn is_restorable_shadow_ref(shadow_ref: &str) -> bool {
    shadow_ref.len() >= 7 && shadow_ref.chars().all(|c| c.is_ascii_hexdigit())
}

/// Puts every tracked file back as it was in `shadow_ref`, from the top of the repository.
/// Returns a snapshot of the state just before, so an /undo can itself be undone.
fn restore_git_shadow_snapshot(shadow_ref: &str) -> Result<String, String> {
    if !is_restorable_shadow_ref(shadow_ref) {
        return Err(format!(
            "no restorable git shadow snapshot ('{shadow_ref}')"
        ));
    }
    git_stdout(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("{shadow_ref}^{{commit}}"),
    ])
    .ok_or_else(|| format!("shadow commit '{shadow_ref}' not found"))?;
    let pre_undo = create_git_shadow_snapshot();
    let out = Command::new("git")
        .args(["checkout", shadow_ref, "--", ":/"])
        .output()
        .map_err(|e| format!("failed to run git checkout: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git checkout failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(pre_undo)
}

/// At most 12 characters of a snapshot id, for display.
fn short_ref(shadow_ref: &str) -> &str {
    shadow_ref.get(..12).unwrap_or(shadow_ref)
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
                    let mut code = read_hex4(&mut chars)?;
                    // Characters outside the BMP (emoji) come as a \uD8xx\uDCxx pair.
                    if (0xD800..0xDC00).contains(&code) {
                        let mut ahead = chars.clone();
                        if ahead.next() == Some('\\') && ahead.next() == Some('u') {
                            let low = read_hex4(&mut ahead)?;
                            if (0xDC00..0xE000).contains(&low) {
                                code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                chars = ahead;
                            }
                        }
                    }
                    out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

fn read_hex4(chars: &mut std::str::Chars) -> Option<u32> {
    let hex: String = (0..4).map(|_| chars.next()).collect::<Option<_>>()?;
    u32::from_str_radix(&hex, 16).ok()
}

fn build_request_body(provider: &ProviderTarget, history: &[WalEntry]) -> String {
    let sys_prompt = "You are ht-agent, a terse systems engineer on Hyper-Tower-Server. \
Respond either with a final concise answer OR a single tool block on its own lines:\n\
TOOL: read_file <path>\n\
TOOL: run_cmd <shell_command>\n\
TOOL: write_file <path>\n<<<CONTENT\n<file body>\nCONTENT>>>\n\
TOOL: patch_file <path>\n<<<DIFF\n--- a/<path>\n+++ b/<path>\n@@ -start,len +start,len @@\n context/ /-/+\nDIFF>>>";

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
    cfg_for_hud: &AgentConfig,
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
                telem.status = "ONLINE";
                return Ok(reply);
            }
            return Err(format!("unparseable model response: {body}"));
        }

        let retryable = !out.status.success() || status == 429 || (500..=599).contains(&status);
        if retryable && attempt < max_retries {
            telem.api_retries += 1;
            telem.status = "RETRYING";
            render_hud(cfg_for_hud, telem);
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
    let total = cfg.providers.len();
    let mut errors = Vec::with_capacity(total);

    for offset in 0..total {
        let idx = (cfg.active_provider_idx + offset) % total;
        if offset > 0 {
            telem.failovers += 1;
            telem.status = "FAILOVER";
            let next_name = cfg.providers[idx].name.clone();
            let next_model = cfg.providers[idx].model.clone();
            eprintln!(
                "\x1b[1;33m[FAILOVER]\x1b[0m switching to provider '{}' ({})",
                next_name, next_model
            );
        }
        cfg.active_provider_idx = idx;
        let provider = cfg.active().clone();
        let payload = build_request_body(&provider, history);

        match call_single_provider(&provider, &payload, cfg.max_retries, telem, cfg) {
            Ok(reply) => return Ok(reply),
            Err(err) => errors.push(err),
        }
    }

    Err(format!(
        "all {} provider(s) failed: {}",
        total,
        errors.join(" | ")
    ))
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
                    let actual = orig_lines.get(src_idx).ok_or_else(|| {
                        format!("context line missing at source line {}", src_idx + 1)
                    })?;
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
                    let actual = orig_lines.get(src_idx).ok_or_else(|| {
                        format!("removal line missing at source line {}", src_idx + 1)
                    })?;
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
    WriteFile { path: String, content: String },
    PatchFile { path: String, diff: String },
}

fn parse_tool_directive(reply: &str) -> Option<ParsedTool> {
    let trimmed = reply.trim();
    if let Some(rest) = trimmed.strip_prefix("TOOL: read_file ") {
        return first_line(rest).map(ParsedTool::ReadFile);
    }
    if let Some(rest) = trimmed.strip_prefix("TOOL: run_cmd ") {
        return first_line(rest).map(ParsedTool::RunCmd);
    }
    if let Some(rest) = trimmed.strip_prefix("TOOL: write_file ") {
        let (path, content) = fenced_block(rest, "CONTENT")?;
        return Some(ParsedTool::WriteFile { path, content });
    }
    if let Some(rest) = trimmed.strip_prefix("TOOL: patch_file ") {
        let (path, diff) = fenced_block(rest, "DIFF")?;
        return Some(ParsedTool::PatchFile { path, diff });
    }
    None
}

/// The argument on the directive's own line; None when it is empty.
fn first_line(rest: &str) -> Option<String> {
    let arg = rest.lines().next()?.trim();
    (!arg.is_empty()).then(|| arg.to_string())
}

/// `<path>\n<<<TAG\n<body>TAG>>>`. The body keeps the newline of its last line, so a written
/// file ends in one; an empty body is allowed. Windows line ends are accepted.
fn fenced_block(rest: &str, tag: &str) -> Option<(String, String)> {
    let rest = rest.replace("\r\n", "\n");
    let (path_line, after) = rest.split_once('\n')?;
    let path = path_line.trim();
    let open = format!("<<<{tag}\n");
    let close = format!("{tag}>>>");
    let body = after.trim_start_matches([' ', '\t']).strip_prefix(&open)?;
    let end = body.rfind(&close)?;
    if path.is_empty() || (end > 0 && !body[..end].ends_with('\n')) {
        return None;
    }
    Some((path.to_string(), body[..end].to_string()))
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
                let capped: String = data.chars().take(TOOL_OUTPUT_CAP).collect();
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
                            .take(TOOL_OUTPUT_CAP)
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
        ParsedTool::PatchFile { path, diff } => {
            if !confirm_action(
                cfg,
                &format!("patch_file {path} ({} diff bytes)", diff.len()),
            ) {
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
                Ok(()) => format!(
                    "TOOL_RESULT patch_file ({path}): applied diff, {} bytes (git shadow={})",
                    patched.len(),
                    telem.last_shadow_ref
                ),
                Err(e) => format!("TOOL_ERROR patch_file ({path}) write failed: {e}"),
            }
        }
    }
}

fn render_hud(cfg: &AgentConfig, telem: &Telemetry) {
    if !io::stderr().is_terminal() {
        return;
    }
    let active = cfg.active();
    eprintln!(
        "\x1b[1mHT-AGENT // {} [{}]\x1b[0m  STATE={:<8}  TURNS={}  TOOLS={}  RETRIES={}  FAILOVERS={}  LAT={}ms  SHADOW={}  WAL_TS={}",
        active.model,
        active.name,
        telem.status,
        telem.turns,
        telem.tool_calls,
        telem.api_retries,
        telem.failovers,
        telem.last_latency_ms,
        if telem.last_shadow_ref.is_empty() {
            "none"
        } else {
            short_ref(&telem.last_shadow_ref)
        },
        telem.last_wal_ts
    );
}

fn build_provider_target(kind_str: &str) -> Option<ProviderTarget> {
    match kind_str.trim().to_ascii_lowercase().as_str() {
        "anthropic" => {
            let key = env::var("ANTHROPIC_API_KEY").unwrap_or_default();
            if key.is_empty() {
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
            if key.is_empty() {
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
        "local" | "ollama" => {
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
                .unwrap_or_else(|_| "http://127.0.0.1:11434/v1/chat/completions".to_string());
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
                .unwrap_or_else(|_| "qwen2.5-coder:32b".to_string());
            Some(ProviderTarget {
                name: "local".to_string(),
                backend: BackendKind::OpenAiCompat,
                endpoint,
                // Its own key: OPENAI_API_KEY must never go to a local or self-hosted endpoint.
                api_key: env::var("HT_AGENT_LOCAL_API_KEY").unwrap_or_default(),
                model,
            })
        }
        _ => None,
    }
}

fn load_config() -> Result<AgentConfig, String> {
    let args: Vec<String> = env::args().collect();
    let auto_approve = args.iter().any(|a| a == "--yes" || a == "-y");

    let primary_name = env::var("HT_AGENT_BACKEND").unwrap_or_else(|_| "anthropic".to_string());
    let chain_spec =
        env::var("HT_AGENT_FAILOVER").unwrap_or_else(|_| match primary_name.as_str() {
            "openai" => "openai,anthropic,local".to_string(),
            "local" | "ollama" => "local,anthropic,openai".to_string(),
            _ => "anthropic,openai,local".to_string(),
        });

    let mut providers: Vec<ProviderTarget> = Vec::new();
    for item in chain_spec
        .split(',')
        .map(str::trim)
        .filter(|i| !i.is_empty())
    {
        match build_provider_target(item) {
            Some(target) => {
                if !providers.iter().any(|p| p.name == target.name) {
                    providers.push(target);
                }
            }
            // Say so: a misspelt name would otherwise leave a provider out without a word.
            None if PROVIDER_NAMES.contains(&item.to_ascii_lowercase().as_str()) => {
                eprintln!("note: skipping '{item}' in the failover chain: its API key is not set");
            }
            None => eprintln!("warning: unknown provider '{item}' in HT_AGENT_FAILOVER"),
        }
    }

    if providers.is_empty() {
        return Err(
            "no provider configured: set ANTHROPIC_API_KEY, OPENAI_API_KEY, or HT_AGENT_FAILOVER=local"
                .to_string(),
        );
    }

    Ok(AgentConfig {
        providers,
        active_provider_idx: 0,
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
    journal(cfg, history, "user", prompt);

    for _ in 0..=MAX_TOOL_STEPS {
        telem.turns += 1;
        render_hud(cfg, telem);
        let reply = call_model_with_failover(cfg, history, telem)?;
        journal(cfg, history, "assistant", reply.clone());

        let Some(tool) = parse_tool_directive(&reply) else {
            render_hud(cfg, telem);
            return Ok(reply);
        };
        let tool_out = execute_tool(cfg, tool, telem);
        journal(cfg, history, "user", tool_out);
    }
    Err(format!(
        "stopped after {MAX_TOOL_STEPS} tool steps for one prompt; send another prompt to go on"
    ))
}

fn run_repl(cfg: &mut AgentConfig, history: &mut Vec<WalEntry>, telem: &mut Telemetry) {
    render_hud(cfg, telem);
    eprintln!(
        "ht-agent REPL ready (WAL entries: {}). Commands: /status, /undo, /reset, /help, /exit",
        history.len()
    );

    loop {
        eprint!("\x1b[1;36mht>\x1b[0m ");
        let _ = io::stderr().flush();

        // One line at a time, without holding the lock: confirm_action reads stdin as well, and
        // a lock held here made the first approval prompt hang for good.
        let mut line = String::new();
        match io::stdin().read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        match trimmed {
            "/exit" | "/quit" => break,
            "/help" => {
                eprintln!("  /status  — print active provider, failover chain, and telemetry");
                eprintln!("  /undo    — put tracked files back as before the last write or patch");
                eprintln!("  /reset   — archive .ht-agent/session.wal and start a new session");
                eprintln!("  /help    — show this command list");
                eprintln!("  /exit    — leave the REPL");
            }
            "/status" => {
                let chain: Vec<&str> = cfg.providers.iter().map(|p| p.name.as_str()).collect();
                eprintln!(
                    "  active={} ({}) chain=[{}] turns={} tools={} retries={} failovers={}",
                    cfg.active().name,
                    cfg.active().model,
                    chain.join(" -> "),
                    telem.turns,
                    telem.tool_calls,
                    telem.api_retries,
                    telem.failovers
                );
            }
            "/undo" => {
                let target = telem.last_shadow_ref.clone();
                let short = short_ref(&target).to_string();
                if !confirm_action(cfg, &format!("restore tracked files from snapshot {short}")) {
                    eprintln!("  /undo cancelled");
                    continue;
                }
                match restore_git_shadow_snapshot(&target) {
                    Ok(pre_undo) => {
                        let note = format!(
                            "[REPL /undo] tracked files restored from git shadow {target} (state before the undo: {pre_undo})"
                        );
                        journal(cfg, history, "user", note);
                        telem.last_shadow_ref = pre_undo;
                        telem.status = "RESTORED";
                        render_hud(cfg, telem);
                        eprintln!("  restored {short}; files the agent created are left in place");
                    }
                    Err(err) => eprintln!("  /undo failed: {err}"),
                }
            }
            "/reset" => {
                match rotate_wal_archive(&cfg.wal_path) {
                    Ok(Some(archived)) => eprintln!("  archived {}", archived.display()),
                    Ok(None) => {}
                    Err(err) => {
                        eprintln!("  /reset failed, session kept: {err}");
                        continue;
                    }
                }
                history.clear();
                telem.turns = 0;
                telem.api_retries = 0;
                telem.failovers = 0;
                telem.tool_calls = 0;
                telem.status = "READY";
                eprintln!("  new session started");
            }
            _ => match run_agent_turn(cfg, history, telem, trimmed.to_string()) {
                Ok(reply) => println!("{reply}"),
                Err(err) => {
                    telem.status = "FAULT";
                    render_hud(cfg, telem);
                    eprintln!("ht-agent turn error (WAL preserved): {err}");
                }
            },
        }
    }
}

fn parse_flag_val(args: &[String], flag: &str) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag {
            return iter.next().cloned();
        }
        if let Some(rest) = arg.strip_prefix(&format!("{flag}=")) {
            return Some(rest.to_string());
        }
    }
    None
}

fn run_qec_sim_cli(args: &[String]) {
    if let Some(flight_path) = parse_flag_val(args, "--qec-flight-out") {
        let p_err = parse_flag_val(args, "--p-err")
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.025)
            .clamp(0.0, 0.5);
        let w = parse_flag_val(args, "--workers")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(2)
            .max(1);
        let cap = parse_flag_val(args, "--osd-cap-us")
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(1.40)
            .max(0.01);
        let b = bp_osd_timing::QecTimingBudget {
            cycle_us: 1.0,
            bp_latency_us: 0.35,
            osd_cap_us: cap,
            confidence_threshold: 0.85,
            workers: w,
            max_queue_depth: 16,
        };
        match bp_osd_timing::emit_flight_jsonl(Path::new(&flight_path), b, 1_000, p_err, 0x42) {
            Ok(crc) => println!("QEC_FLIGHT_EMIT // path={flight_path} workers={w} p_err={p_err:.4} crc32=0x{crc:08x}"),
            Err(e) => {
                eprintln!("qec flight stream error: {e}");
                std::process::exit(2);
            }
        }
        return;
    }
    if args.iter().any(|a| a == "--qec-sweep") {
        let w = parse_flag_val(args, "--workers")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(2)
            .max(1);
        let cap = parse_flag_val(args, "--osd-cap-us")
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(1.8)
            .max(0.01);
        let b = bp_osd_timing::QecTimingBudget {
            cycle_us: 1.0,
            bp_latency_us: 0.35,
            osd_cap_us: cap,
            confidence_threshold: 0.85,
            workers: w,
            max_queue_depth: 16,
        };
        bp_osd_timing::run_sweep_table(b, 1_000, 0x42);
        return;
    }
    let physical_error_rate = parse_flag_val(args, "--p-err")
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.005)
        .clamp(0.0, 0.5);

    let workers = parse_flag_val(args, "--workers")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(2)
        .max(1);

    let osd_cap_us = parse_flag_val(args, "--osd-cap-us")
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(1.65)
        .max(0.01);

    let budget = bp_osd_timing::QecTimingBudget {
        cycle_us: 1.0,
        bp_latency_us: 0.35,
        osd_cap_us,
        confidence_threshold: 0.85,
        workers,
        max_queue_depth: 16,
    };

    let summary = bp_osd_timing::simulate_bp_osd_timing(budget, 1_000, physical_error_rate, 0x42);

    println!(
        "QEC_SIM // rounds={} workers={} osd_cap_us={:.3} p_err={:.4} arrival={:.3}MHz service={:.3}MHz util={:.3} osd_rate={:.3} mean_lat={:.3}us max_q={} misses={} unstable={}",
        summary.rounds_simulated,
        workers,
        osd_cap_us,
        physical_error_rate,
        summary.arrival_rate_mhz,
        summary.service_rate_mhz,
        summary.utilization,
        summary.osd_escalation_rate,
        summary.mean_decode_us,
        summary.max_queue_depth_observed,
        summary.deadline_misses,
        summary.backlog_unstable
    );
}

fn main() {
    let cli_args: Vec<String> = env::args().collect();
    if cli_args
        .iter()
        .any(|a| a == "--qec-sim" || a == "--qec-sweep" || a == "--qec-flight-out")
    {
        run_qec_sim_cli(&cli_args);
        return;
    }

    let mut cfg = match load_config() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ht-agent config error: {e}");
            std::process::exit(1);
        }
    };

    let mut history = load_wal(&cfg.wal_path).unwrap_or_default();
    let last_wal_ts = history.last().map(|e| e.ts).unwrap_or(0);
    let mut telem = Telemetry {
        turns: history.len() as u32,
        last_wal_ts,
        last_shadow_ref: create_git_shadow_snapshot(),
        status: "READY",
        ..Default::default()
    };

    let prompt_arg: Option<String> = env::args()
        .skip(1)
        .filter(|a| a != "--yes" && a != "-y")
        .reduce(|a, b| format!("{a} {b}"));

    if let Some(prompt) = prompt_arg {
        match run_agent_turn(&mut cfg, &mut history, &mut telem, prompt) {
            Ok(reply) => println!("{reply}"),
            Err(err) => {
                telem.status = "FAULT";
                render_hud(&cfg, &telem);
                eprintln!("ht-agent halted (WAL preserved at .ht-agent/session.wal): {err}");
                std::process::exit(2);
            }
        }
    } else if io::stdin().is_terminal() && io::stderr().is_terminal() {
        run_repl(&mut cfg, &mut history, &mut telem);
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
    fn parses_write_and_patch_directives() {
        let write_msg = "TOOL: write_file foo/bar.rs\n<<<CONTENT\nfn main() {}\nCONTENT>>>";
        match parse_tool_directive(write_msg) {
            Some(ParsedTool::WriteFile { path, content }) => {
                assert_eq!(path, "foo/bar.rs");
                assert_eq!(content, "fn main() {}\n");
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
    }

    #[test]
    fn tool_directives_without_an_argument_or_fence_are_not_tools() {
        for reply in [
            "TOOL: read_file \nfoo",
            "TOOL: run_cmd \n",
            "TOOL: write_file \n<<<CONTENT\nx\nCONTENT>>>",
            "TOOL: write_file a.txt\nno fence\nCONTENT>>>",
            "TOOL: write_file a.txt\n<<<CONTENT\nunterminated",
            "TOOL: write_file a.txt\n<<<CONTENT\nx CONTENT>>>",
            "TOOL: patch_file a.txt\n<<<CONTENT\nx\nCONTENT>>>",
        ] {
            assert!(parse_tool_directive(reply).is_none(), "{reply:?}");
        }
    }

    #[test]
    fn written_files_end_in_a_newline_and_empty_or_windows_bodies_work() {
        let body = |reply: &str| match parse_tool_directive(reply) {
            Some(ParsedTool::WriteFile { content, .. }) => content,
            _ => panic!("not a write_file: {reply:?}"),
        };
        assert_eq!(
            body("TOOL: write_file a.rs\n<<<CONTENT\nfn main() {}\nCONTENT>>>"),
            "fn main() {}\n"
        );
        assert_eq!(
            body("TOOL: write_file empty.txt\n<<<CONTENT\nCONTENT>>>"),
            ""
        );
        assert_eq!(
            body("TOOL: write_file a.txt\r\n<<<CONTENT\r\nl1\r\nl2\r\nCONTENT>>>"),
            "l1\nl2\n"
        );
    }

    #[test]
    fn json_extractor_joins_surrogate_pairs() {
        let raw = r#"{"content":"ok \ud83d\ude80 \u00e9 \ud800x"}"#;
        assert_eq!(
            extract_json_string_field(raw, "content").as_deref(),
            Some("ok \u{1F680} \u{e9} \u{FFFD}x")
        );
    }

    #[test]
    fn the_local_model_never_gets_the_openai_key() {
        // Only this test touches these variables.
        env::set_var("OPENAI_API_KEY", "sk-test-not-for-local");
        env::set_var(
            "HT_AGENT_LOCAL_ENDPOINT",
            "http://192.0.2.1:8080/v1/chat/completions",
        );
        let local = build_provider_target("local").expect("local needs no key");
        env::remove_var("OPENAI_API_KEY");
        env::remove_var("HT_AGENT_LOCAL_ENDPOINT");
        assert_eq!(
            local.api_key, "",
            "OPENAI_API_KEY would go to {}",
            local.endpoint
        );
    }

    #[test]
    fn only_full_hex_refs_are_restorable() {
        assert!(is_restorable_shadow_ref(
            "0123456789abcdef0123456789abcdef01234567"
        ));
        for bad in ["", "no-git", "clean-tree", "abc", "HEAD", "-- :/"] {
            assert!(!is_restorable_shadow_ref(bad), "{bad}");
        }
        assert_eq!(short_ref("0123456789abcdef"), "0123456789ab");
        assert_eq!(short_ref("no-git"), "no-git");
    }

    #[test]
    fn reset_archives_the_wal_instead_of_deleting_it() {
        let dir = env::temp_dir().join(format!("ht-agent-test-{}", std::process::id()));
        let wal = dir.join("session.wal");
        append_wal(&wal, "user", "keep me").unwrap();
        let archived = rotate_wal_archive(&wal).unwrap().expect("archived");
        assert!(!wal.exists());
        assert_eq!(load_wal(&archived).unwrap()[0].content, "keep me");
        assert_eq!(rotate_wal_archive(&wal).unwrap(), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn applies_unified_diff_hunk() {
        let before = "alpha\nbeta\ngamma\n";
        let diff =
            "--- a/file.txt\n+++ b/file.txt\n@@ -1,3 +1,3 @@\n alpha\n-beta\n+BETA\n gamma\n";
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
