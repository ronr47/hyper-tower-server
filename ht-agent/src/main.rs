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

fn is_restorable_shadow_ref(shadow_ref: &str) -> bool {
    let trimmed = shadow_ref.trim();
    !trimmed.is_empty()
        && trimmed != "none"
        && trimmed != "clean-tree"
        && trimmed != "no-git"
        && trimmed.chars().all(|c| c.is_ascii_hexdigit())
}

fn restore_git_shadow_snapshot(shadow_ref: &str) -> Result<String, String> {
    if !is_restorable_shadow_ref(shadow_ref) {
        return Err(format!("no restorable git shadow snapshot ('{shadow_ref}')"));
    }

    let verify = Command::new("git")
        .args(["rev-parse", "--verify", &format!("{shadow_ref}^{{commit}}")])
        .output()
        .map_err(|e| format!("failed to verify shadow ref: {e}"))?;
    if !verify.status.success() {
        return Err(format!("shadow commit '{shadow_ref}' not found in git object store"));
    }

    let pre_undo = create_git_shadow_snapshot();

    let checkout = Command::new("git")
        .args(["checkout", shadow_ref, "--", "."])
        .output()
        .map_err(|e| format!("failed to run git checkout: {e}"))?;
    if !checkout.status.success() {
        let stderr = String::from_utf8_lossy(&checkout.stderr);
        return Err(format!("git checkout failed: {}", stderr.trim()));
    }

    Ok(pre_undo)
}

fn rotate_wal_archive(wal_path: &Path) -> Result<Option<PathBuf>, String> {
    if !wal_path.exists() {
        return Ok(None);
    }

    let parent = wal_path.parent().unwrap_or_else(|| Path::new(".ht-agent"));
    let archive_dir = parent.join("archive");
    fs::create_dir_all(&archive_dir)
        .map_err(|e| format!("failed creating WAL archive dir: {e}"))?;

    let archived_name = format!("session-{}.wal", now_secs());
    let mut archived_path = archive_dir.join(&archived_name);
    if archived_path.exists() {
        archived_path = archive_dir.join(format!("session-{}-{}.wal", now_secs(), std::process::id()));
    }

    fs::rename(wal_path, &archived_path)
        .map_err(|e| format!("failed rotating WAL to {}: {}", archived_path.display(), e))?;

    Ok(Some(archived_path))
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
            Err(err) => {
                errors.push(err);
            }
        }
    }

    Err(format!("all {} provider(s) failed: {}", total, errors.join(" | ")))
}

// ============================================================================
// UNIFIED DIFF PATCHER
// ============================================================================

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
    // Expected format: @@ -old_start[,old_count] +new_start[,new_count] @@...
    let rest = line
        .strip_prefix("@@ -")
        .ok_or_else(|| format!("invalid hunk header: {line}"))?;
    let old_part = rest
        .split_whitespace()
        .next()
        .ok_or_else(|| format!("missing old range in hunk header: {line}"))?;
    let start_str = old_part.split(',').next().unwrap_or(old_part);
    let old_start = start_str
        .parse::<usize>()
        .map_err(|_| format!("invalid hunk start line '{start_str}' in: {line}"))?;
    Ok(old_start)
}

fn parse_unified_diff(diff_text: &str) -> Result<Vec<DiffHunk>, String> {
    let mut hunks: Vec<DiffHunk> = Vec::new();
    let mut current: Option<DiffHunk> = None;

    for raw_line in diff_text.lines() {
        if raw_line.starts_with("--- ") || raw_line.starts_with("+++ ") || raw_line.starts_with("diff ") || raw_line.starts_with("index ") {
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

// ============================================================================
// TOOL EXECUTION, REPL & ARTISAN HUD
// ============================================================================

enum ParsedTool {
    ReadFile(String),
    RunCmd(String),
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
        ParsedTool::PatchFile { path, diff } => {
            if !confirm_action(cfg, &format!("patch_file {path} ({} diff bytes)", diff.len())) {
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
        "\x1b[1mHT-AGENT // {} [{}]\x1b[0m  STATE={:<8}  TURNS={}  TOOLS={}  RETRIES={}  FAILOVERS={}  LAT={}ms  SHADOW={}",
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
            &telem.last_shadow_ref
        }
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

    let primary_name = env::var("HT_AGENT_BACKEND").unwrap_or_else(|_| "anthropic".to_string());
    let chain_spec = env::var("HT_AGENT_FAILOVER").unwrap_or_else(|_| match primary_name.as_str() {
        "openai" => "openai,anthropic,local".to_string(),
        "local" | "ollama" => "local,anthropic,openai".to_string(),
        _ => "anthropic,openai,local".to_string(),
    });

    let mut providers: Vec<ProviderTarget> = Vec::new();
    for item in chain_spec.split(',') {
        if let Some(target) = build_provider_target(item) {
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
    let _ = append_wal(&cfg.wal_path, "user", &prompt);
    history.push(WalEntry {
        ts: now_secs(),
        role: "user".to_string(),
        content: prompt,
    });

    loop {
        telem.turns += 1;
        render_hud(cfg, telem);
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

        render_hud(cfg, telem);
        return Ok(reply);
    }
}

fn run_repl(cfg: &mut AgentConfig, history: &mut Vec<WalEntry>, telem: &mut Telemetry) {
    render_hud(cfg, telem);
    eprintln!(
        "ht-agent REPL ready (WAL entries: {}). Commands: /status, /reset, /help, /exit",
        history.len()
    );

    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();

    loop {
        eprint!("\x1b[1;36mht>\x1b[0m ");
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
                eprintln!("  /status  — print active provider, failover chain, and telemetry");
                eprintln!("  /undo    — restore working tree from telem.last_shadow_ref");
                eprintln!("  /reset   — archive and rotate .ht-agent/session.wal and clear history");
                eprintln!("  /help    — show this command list");
                eprintln!("  /exit    — leave the REPL");
            }
            "/status" => {
                let chain: Vec<&str> = cfg.providers.iter().map(|p| p.name.as_str()).collect();
                eprintln!(
                    "  active={} ({}) chain=[{}] turns={} tools={} retries={} failovers={} shadow={}",
                    cfg.active().name,
                    cfg.active().model,
                    chain.join(" -> "),
                    telem.turns,
                    telem.tool_calls,
                    telem.api_retries,
                    telem.failovers,
                    if telem.last_shadow_ref.is_empty() {
                        "none"
                    } else {
                        &telem.last_shadow_ref
                    }
                );
            }
            "/undo" => {
                let target_shadow = telem.last_shadow_ref.clone();
                if !confirm_action(cfg, &format!("undo using shadow snapshot '{target_shadow}'")) {
                    eprintln!("  /undo cancelled.");
                    continue;
                }
                match restore_git_shadow_snapshot(&target_shadow) {
                    Ok(pre_undo_ref) => {
                        let note = format!(
                            "[REPL /undo] restored from shadow {target_shadow} (pre-undo snapshot={pre_undo_ref})"
                        );
                        let _ = append_wal(&cfg.wal_path, "user", &note);
                        history.push(WalEntry {
                            ts: now_secs(),
                            role: "user".to_string(),
                            content: note,
                        });
                        telem.last_shadow_ref = pre_undo_ref;
                        telem.status = "RESTORED";
                        render_hud(cfg, telem);
                        eprintln!("  restored snapshot {target_shadow}");
                    }
                    Err(err) => {
                        eprintln!("  /undo failed: {err}");
                    }
                }
            }
            "/reset" => {
                match rotate_wal_archive(&cfg.wal_path) {
                    Ok(Some(archived)) => {
                        eprintln!("  WAL archived to {}", archived.display());
                    }
                    Ok(None) => {
                        eprintln!("  no active WAL file to archive.");
                    }
                    Err(err) => {
                        eprintln!("  /reset failed: {err}");
                        continue;
                    }
                }
                history.clear();
                telem.turns = 0;
                telem.api_retries = 0;
                telem.failovers = 0;
                telem.tool_calls = 0;
                telem.status = "READY";
                render_hud(cfg, telem);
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

fn main() {
    let mut cfg = match load_config() {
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
    #[test]
    fn validates_shadow_ref_and_rotates_wal() {
        assert!(!is_restorable_shadow_ref(""));
        assert!(!is_restorable_shadow_ref("clean-tree"));
        assert!(!is_restorable_shadow_ref("no-git"));
        assert!(!is_restorable_shadow_ref("not_hex_1234"));
        assert!(is_restorable_shadow_ref("a59cb7c4d231"));

        let tmp_dir = std::env::temp_dir().join(format!(
            "ht_agent_wal_rot_{}_{}",
            std::process::id(),
            now_secs()
        ));
        let wal_file = tmp_dir.join("session.wal");
        append_wal(&wal_file, "user", "hello").expect("append wal");
        assert!(wal_file.exists());

        let rotated = rotate_wal_archive(&wal_file)
            .expect("rotate wal")
            .expect("archived path");
        assert!(!wal_file.exists());
        assert!(rotated.exists());

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
