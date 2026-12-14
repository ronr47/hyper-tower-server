use crate::util::Res;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Allow,
    Approve,
    Deny,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Pinning {
    /// Trust a clean definition the first time it is seen, then block any change.
    #[default]
    FirstUse,
    /// Every definition needs `portcullis trust` before it is usable.
    Review,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Exfil {
    #[default]
    Approve,
    Deny,
    Off,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    pub calls_per_session: u64,
    pub calls_per_minute: u64,
    /// Identical consecutive calls permitted before the agent is considered stuck.
    pub identical_calls: u64,
    /// Budget in whatever unit the rules' `cost` uses. 0 disables it.
    pub cost_per_session: u64,
    pub message_bytes: usize,
    pub approval_ttl_seconds: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            calls_per_session: 1000,
            calls_per_minute: 120,
            identical_calls: 5,
            cost_per_session: 0,
            message_bytes: 16 << 20,
            approval_ttl_seconds: 600,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Secrets {
    pub block_in_arguments: bool,
    pub redact_in_results: bool,
    pub extra_patterns: Vec<String>,
}

impl Default for Secrets {
    fn default() -> Self {
        Secrets { block_in_arguments: true, redact_in_results: true, extra_patterns: vec![] }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub arg: String,
    #[serde(default)]
    pub optional: bool,
    pub within: Option<Vec<PathBuf>>,
    pub hosts: Option<Vec<String>>,
    pub matches: Option<String>,
    pub forbids: Option<String>,
    #[serde(skip)]
    matches_re: Option<Regex>,
    #[serde(skip)]
    forbids_re: Option<Regex>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Tool name; `*` is a wildcard. `method:NAME` gates a non-tool MCP method.
    pub tool: String,
    pub action: Action,
    #[serde(default)]
    pub reads_untrusted: bool,
    #[serde(default)]
    pub reads_private: bool,
    #[serde(default)]
    pub sends_out: bool,
    #[serde(default)]
    pub repeatable: bool,
    #[serde(default)]
    pub cost: u64,
    /// If set, any argument not named here is refused.
    pub only_args: Option<Vec<String>>,
    #[serde(default, rename = "check")]
    pub checks: Vec<Check>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Policy {
    pub pinning: Pinning,
    pub exfiltration: Exfil,
    pub log_arguments: bool,
    /// Requests a server may make of the client, beyond `ping` and `roots/list`.
    pub server_requests: Vec<String>,
    pub limits: Limits,
    pub secrets: Secrets,
    #[serde(rename = "rule")]
    pub rules: Vec<Rule>,
    /// Never reachable through a `within` check (policy file, state directory).
    #[serde(skip)]
    pub protected: Vec<PathBuf>,
}

fn full(re: &str) -> Res<Regex> {
    Regex::new(&format!("^(?:{re})$")).map_err(|e| format!("bad regex {re:?}: {e}"))
}

impl Policy {
    pub fn parse(text: &str) -> Res<Policy> {
        let mut p: Policy = toml::from_str(text).map_err(|e| format!("policy: {e}"))?;
        let l = &p.limits;
        if l.calls_per_session == 0 || l.calls_per_minute == 0 || l.identical_calls == 0 {
            return Err("policy: call limits must be at least 1".into());
        }
        if l.message_bytes < 1024 {
            return Err("policy: limits.message_bytes must be at least 1024".into());
        }
        for r in &mut p.rules {
            for c in &mut r.checks {
                if c.within.is_none() && c.hosts.is_none() && c.matches.is_none() && c.forbids.is_none() {
                    return Err(format!("rule {:?}: check on {:?} tests nothing", r.tool, c.arg));
                }
                if let Some(roots) = &mut c.within {
                    for root in roots.iter_mut() {
                        if !root.is_absolute() {
                            return Err(format!("rule {:?}: root {root:?} must be absolute", r.tool));
                        }
                        *root = root
                            .canonicalize()
                            .map_err(|e| format!("rule {:?}: root {root:?}: {e}", r.tool))?;
                    }
                }
                c.matches_re = c.matches.as_deref().map(full).transpose()?;
                c.forbids_re = c
                    .forbids
                    .as_deref()
                    .map(|f| Regex::new(f).map_err(|e| format!("bad regex {f:?}: {e}")))
                    .transpose()?;
            }
        }
        Ok(p)
    }

    /// First matching rule wins. No match means no access.
    pub fn rule(&self, tool: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| glob(&r.tool, tool))
    }
}

pub fn glob(pat: &str, s: &str) -> bool {
    // `*` must never silently grant non-tool methods.
    if s.starts_with("method:") && !pat.starts_with("method:") {
        return false;
    }
    let parts: Vec<&str> = pat.split('*').collect();
    if parts.len() == 1 {
        return pat == s;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if s.len() < first.len() + last.len() || !s.starts_with(first) || !s.ends_with(last) {
        return false;
    }
    let mut rest = &s[first.len()..s.len() - last.len()];
    for p in &parts[1..parts.len() - 1] {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    true
}

impl Rule {
    pub fn check_args(&self, args: &Map<String, Value>, protected: &[PathBuf]) -> Res<()> {
        if let Some(only) = &self.only_args {
            if let Some(k) = args.keys().find(|k| !only.contains(k)) {
                return Err(format!("argument {k:?} is not permitted for this tool"));
            }
        }
        for c in &self.checks {
            // Some servers match keys case-insensitively, so "Path" could shadow "path".
            if let Some(k) = args.keys().find(|k| **k != c.arg && k.eq_ignore_ascii_case(&c.arg)) {
                return Err(format!("argument {k:?} is ambiguous with {:?}", c.arg));
            }
            let Some(v) = args.get(&c.arg) else {
                if c.optional {
                    continue;
                }
                return Err(format!("argument {:?} is required by policy", c.arg));
            };
            let values: Vec<String> = match v {
                Value::Array(a) => a.iter().map(scalar).collect::<Res<_>>()?,
                other => vec![scalar(other)?],
            };
            for s in &values {
                c.test(s, protected).map_err(|e| format!("argument {:?} {e}", c.arg))?;
            }
        }
        Ok(())
    }
}

fn scalar(v: &Value) -> Res<String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err("a checked argument must be a scalar or a list of scalars".into()),
    }
}

impl Check {
    fn test(&self, s: &str, protected: &[PathBuf]) -> Res<()> {
        if let Some(roots) = &self.within {
            let real = resolve(s)?;
            if protected.iter().any(|p| real.starts_with(p)) {
                return Err("points at Portcullis's own policy or state".into());
            }
            if !roots.iter().any(|r| real.starts_with(r)) {
                return Err("is outside the permitted directories".into());
            }
        }
        if let Some(hosts) = &self.hosts {
            let host = url_host(s)?;
            let ok = hosts.iter().any(|h| match h.strip_prefix("*.") {
                Some(base) => host.strip_suffix(base).is_some_and(|x| x.ends_with('.')),
                None => host == *h,
            });
            if !ok {
                return Err(format!("targets host {host:?}, which is not permitted"));
            }
        }
        if self.matches_re.as_ref().is_some_and(|re| !re.is_match(s)) {
            return Err("does not match the permitted pattern".into());
        }
        if self.forbids_re.as_ref().is_some_and(|re| re.is_match(s)) {
            return Err("contains a forbidden pattern".into());
        }
        Ok(())
    }
}

/// Resolve symlinks in the part of the path that exists; refuse anything ambiguous.
fn resolve(s: &str) -> Res<PathBuf> {
    let p = Path::new(s);
    if !p.is_absolute() || s.contains('\0') {
        return Err("must be an absolute path".into());
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("must not contain '..'".into());
    }
    let mut tail = Vec::new();
    let mut cur = p;
    loop {
        match cur.symlink_metadata() {
            Ok(_) => {
                // A dangling symlink exists but cannot be resolved: refuse it.
                let mut real = cur.canonicalize().map_err(|_| "cannot be resolved".to_string())?;
                real.extend(tail.iter().rev());
                return Ok(real);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let (Some(parent), Some(name)) = (cur.parent(), cur.file_name()) else {
                    return Err("cannot be resolved".into());
                };
                tail.push(name.to_owned());
                cur = parent;
            }
            Err(_) => return Err("cannot be resolved".into()),
        }
    }
}

/// Deliberately strict: anything URL parsers are known to disagree about is refused.
fn url_host(s: &str) -> Res<String> {
    let bad = || "is not a plain http(s) URL".to_string();
    if !s.bytes().all(|b| b.is_ascii_graphic()) || s.contains('\\') {
        return Err(bad());
    }
    let lower = s.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or_else(bad)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = match authority.split_once(':') {
        Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
        Some(_) => return Err(bad()),
        None => authority,
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return Err(bad());
    }
    Ok(host.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn globs() {
        assert!(glob("read_*", "read_file"));
        assert!(glob("*", "x"));
        assert!(glob("a*b*c", "a1b2c"));
        assert!(!glob("a*b*c", "a1c"));
        assert!(!glob("ab*ba", "aba"));
        assert!(!glob("*", "method:resources/read"));
        assert!(glob("method:*", "method:resources/read"));
    }

    #[test]
    fn url_tricks_are_refused() {
        assert_eq!(url_host("https://API.example.com:443/x").unwrap(), "api.example.com");
        for u in [
            "https://good.com@evil.com/",
            "https://good.com\\@evil.com",
            "file:///etc/passwd",
            "https://[::1]/",
            "//good.com",
            "https://g\u{043e}od.com/",
            "https://good.com:/",
            " https://good.com",
            "https://%67ood.com/",
        ] {
            assert!(url_host(u).is_err(), "{u}");
        }
    }

    fn policy(dir: &Path) -> Policy {
        Policy::parse(&format!(
            "[[rule]]\ntool='r'\naction='allow'\n[[rule.check]]\narg='path'\nwithin=[{dir:?}]\n\
             [[rule]]\ntool='f'\naction='allow'\n[[rule.check]]\narg='url'\nhosts=['ok.com','*.sub.com']"
        ))
        .unwrap()
    }

    fn run(p: &Policy, tool: &str, args: Value) -> Res<()> {
        p.rule(tool).unwrap().check_args(args.as_object().unwrap(), &p.protected)
    }

    #[test]
    fn path_escapes_are_refused() {
        let base = std::env::temp_dir().join(format!("pc-path-{}", std::process::id()));
        let root = base.join("root");
        std::fs::create_dir_all(root.join("state")).unwrap();
        for (target, name) in [("/etc", "link"), ("/nonexistent-xyz", "dangling")] {
            let l = root.join(name);
            let _ = std::fs::remove_file(&l);
            std::os::unix::fs::symlink(target, l).unwrap();
        }
        let mut p = policy(&root);
        p.protected = vec![root.canonicalize().unwrap().join("state")];
        let at = |s: &str| json!({"path": format!("{}/{s}", root.display())});
        assert!(run(&p, "r", at("new/file.txt")).is_ok());
        assert!(run(&p, "r", at("../x")).is_err());
        assert!(run(&p, "r", at("link/passwd")).is_err());
        assert!(run(&p, "r", at("dangling")).is_err());
        assert!(run(&p, "r", at("state/key")).is_err());
        assert!(run(&p, "r", json!({"path": format!("{}-sibling/x", root.display())})).is_err());
        assert!(run(&p, "r", json!({"path": "relative"})).is_err());
        assert!(run(&p, "r", json!({})).is_err());
        assert!(run(&p, "r", json!({"path": [at("a")["path"], "/etc/passwd"]})).is_err());
        let mut shadow = at("a");
        shadow["Path"] = json!("/etc/passwd");
        assert!(run(&p, "r", shadow).is_err());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn hosts() {
        let p = policy(&std::env::temp_dir());
        assert!(run(&p, "f", json!({"url": "https://ok.com/a"})).is_ok());
        assert!(run(&p, "f", json!({"url": "https://a.sub.com/a"})).is_ok());
        assert!(run(&p, "f", json!({"url": "https://evilsub.com/a"})).is_err());
        assert!(run(&p, "f", json!({"url": "https://ok.com.evil.com/a"})).is_err());
    }

    #[test]
    fn typos_and_empty_checks_are_errors() {
        assert!(Policy::parse("pining='review'").is_err());
        assert!(Policy::parse("[[rule]]\ntool='x'\naction='allow'\n[[rule.check]]\narg='a'").is_err());
        assert!(Policy::parse("").unwrap().rule("anything").is_none());
    }
}
