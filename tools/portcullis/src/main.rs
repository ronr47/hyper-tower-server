mod gate;
mod policy;
mod proxy;
mod secrets;
mod store;
mod util;

use policy::{Action, Policy};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use store::{event, Store};
use util::*;

const USAGE: &str = "\
portcullis - firewall and flight recorder for AI agent tool calls (MCP over stdio)

  portcullis init [FILE]                    write a starter policy (default portcullis.toml)
  portcullis check --policy FILE            validate a policy and point out weak spots
  portcullis run --policy FILE --name NAME [--session ID] -- COMMAND [ARGS...]
                                            run an MCP server behind the firewall
  portcullis tools                          list trusted and quarantined tool definitions
  portcullis trust SERVER TOOL [--sha SHA]  review, then trust, a quarantined definition
  portcullis pending                        list calls waiting for approval
  portcullis approve ID                     approve one exact call, once
  portcullis verify [--head MAC]            check the audit log; --head also detects truncation
  portcullis report [--json]                summarise the audit log

State lives in $PORTCULLIS_STATE, else $XDG_STATE_HOME/portcullis, else ~/.local/state/portcullis.
";

struct Args {
    pos: Vec<String>,
    opts: BTreeMap<String, String>,
    command: Vec<String>,
}

fn parse(raw: Vec<String>, valued: &[&str], flags: &[&str]) -> Res<Args> {
    let mut a = Args { pos: vec![], opts: BTreeMap::new(), command: vec![] };
    let mut it = raw.into_iter();
    while let Some(x) = it.next() {
        if x == "--" {
            a.command = it.collect();
            break;
        }
        match x.strip_prefix("--") {
            Some(f) if flags.contains(&f) => {
                a.opts.insert(f.into(), String::new());
            }
            Some(o) if valued.contains(&o) => {
                let v = it.next().ok_or(format!("--{o} needs a value"))?;
                a.opts.insert(o.into(), v);
            }
            Some(_) => return Err(format!("unknown option {x}\n\n{USAGE}")),
            None => a.pos.push(x),
        }
    }
    Ok(a)
}

fn state_dir() -> Res<PathBuf> {
    let env = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(p) = env("PORTCULLIS_STATE") {
        return Ok(p);
    }
    if let Some(p) = env("XDG_STATE_HOME") {
        return Ok(p.join("portcullis"));
    }
    env("HOME").map(|h| h.join(".local/state/portcullis")).ok_or("set PORTCULLIS_STATE or HOME".into())
}

/// Servers started by the same agent process share a session, so data-flow tracking spans them.
fn default_session() -> String {
    let ppid = std::os::unix::process::parent_id();
    let start = std::fs::read_to_string(format!("/proc/{ppid}/stat"))
        .ok()
        // The command name may contain spaces; fields are counted after its closing ')'.
        .and_then(|s| s.rsplit_once(')')?.1.split_whitespace().nth(19).map(String::from));
    match start {
        Some(s) => format!("p{ppid}-{s}"),
        None => {
            eprintln!("portcullis: cannot identify the agent process; data-flow tracking covers this server only (use --session)");
            format!("s{}-{}", std::process::id(), now_ms())
        }
    }
}

fn load_policy(a: &Args) -> Res<(Policy, PathBuf)> {
    let path = a.opts.get("policy").ok_or("--policy FILE is required")?;
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let real = Path::new(path).canonicalize().map_err(|e| format!("{path}: {e}"))?;
    Ok((Policy::parse(&text)?, real))
}

/// Require a person at a terminal. Stdin is not enough: an agent can pipe into it.
fn confirm(question: &str) -> Res<()> {
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|_| "approval needs an interactive terminal")?;
    write!(&tty, "{question} Type yes: ").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&tty).read_line(&mut line).map_err(|e| e.to_string())?;
    if line.trim() == "yes" { Ok(()) } else { Err("not approved".into()) }
}

fn pretty(v: &Value) -> String {
    let s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.lines().map(printable).collect::<Vec<_>>().join("\n")
}

fn main() {
    let code = match cli() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("portcullis: {e}");
            1
        }
    };
    std::process::exit(code);
}

fn cli() -> Res<i32> {
    let mut raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.is_empty() || ["help", "--help", "-h"].contains(&raw[0].as_str()) {
        print!("{USAGE}");
        return Ok(0);
    }
    let cmd = raw.remove(0);
    let a = parse(raw, &["policy", "name", "session", "sha", "head"], &["json"])?;
    let store = || Store::open(&state_dir()?);
    match (cmd.as_str(), a.pos.as_slice()) {
        ("--version", []) => println!("portcullis {}", env!("CARGO_PKG_VERSION")),
        ("init", pos) if pos.len() < 2 => {
            let file = pos.first().map(String::as_str).unwrap_or("portcullis.toml");
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(file)
                .and_then(|mut f| f.write_all(include_bytes!("../starter_policy.toml")))
                .map_err(|e| format!("{file}: {e}"))?;
            println!("Wrote {file}. Edit the rules, then run: portcullis check --policy {file}");
        }
        ("check", []) => {
            let (p, _) = load_policy(&a)?;
            secrets::Scanner::new(&p.secrets.extra_patterns)?;
            println!("Policy is valid: {} rule(s).", p.rules.len());
            for r in p.rules.iter().filter(|r| r.action != Action::Deny) {
                if !(r.reads_untrusted || r.reads_private || r.sends_out) {
                    println!("warning: {:?} has no data-flow flags, so it is treated as harmless", r.tool);
                }
                if r.checks.is_empty() && r.action == Action::Allow {
                    println!("warning: {:?} is allowed with any arguments", r.tool);
                }
            }
        }
        ("run", []) => {
            let (mut p, path) = load_policy(&a)?;
            let name = a.opts.get("name").ok_or("--name is required")?.clone();
            let session = a.opts.get("session").cloned().unwrap_or_else(default_session);
            if !store::valid_name(&name) || !store::valid_name(&session) {
                return Err("names may use only letters, digits, '.', '_' and '-'".into());
            }
            if a.command.is_empty() {
                return Err("give the server command after --".into());
            }
            let s = store()?;
            p.protected = vec![path, s.dir.clone()];
            return proxy::run(gate::Gate::new(p, s, name, session)?, &a.command);
        }
        ("tools", []) => {
            let s = store()?;
            for server in s.servers()? {
                let pins = s.pins(&server)?;
                for (t, p) in &pins.trusted {
                    println!("trusted      {server} {t}  {}", &p.sha[..12]);
                }
                for (t, p) in &pins.pending {
                    println!("QUARANTINED  {server} {t}  {}  ({})", &p.sha[..12], p.reason);
                }
            }
        }
        ("trust", [server, tool]) => {
            if !store::valid_name(server) {
                return Err("invalid server name".into());
            }
            let s = store()?;
            let pins = s.pins(server)?;
            let new = pins.pending.get(tool).ok_or("no quarantined definition for that tool")?;
            if let Some(old) = pins.trusted.get(tool) {
                println!("--- currently trusted\n{}\n", pretty(&old.definition));
            }
            println!("+++ quarantined ({})\n{}\n", new.reason, pretty(&new.definition));
            let sha = match a.opts.get("sha") {
                Some(sha) => sha.clone(),
                None => new.sha.clone(),
            };
            confirm(&format!("Trust this definition of {tool} ({})?", &new.sha[..12]))?;
            s.trust(server, tool, &sha)?;
            s.audit(event("tool_trusted", server, "", json!({"tool": tool, "sha": new.sha})))?;
            println!("Trusted. Restart the agent's connection to {server} to use it.");
        }
        ("pending", []) => {
            for (id, v) in store()?.pending_approvals()? {
                println!("{id}\n{}\n", pretty(&v));
            }
        }
        ("approve", [id]) => {
            let s = store()?;
            let (_, v) =
                s.pending_approvals()?.into_iter().find(|(i, _)| i == id).ok_or("no pending approval with that id")?;
            println!("{}", pretty(&v));
            confirm("Allow this exact call, once?")?;
            let ttl = v["ttl"].as_u64().ok_or("approval request is corrupt")?;
            // Record first: a grant must never exist without evidence of who made it possible.
            let server = v["server"].as_str().unwrap_or("");
            s.audit(event("approval_granted", server, "", json!({"id": id, "tool": v["tool"]})))?;
            s.grant(id, ttl)?;
            println!("Approved for {ttl} seconds. Ask the agent to retry.");
        }
        ("verify", []) => {
            let (records, head) = store()?.verify()?;
            if let Some(h) = a.opts.get("head") {
                let found = h == store::GENESIS
                    || records.iter().any(|r| r["prev"] == json!(h))
                    || *h == head;
                if !found {
                    return Err("that head is not in the log: records have been removed".into());
                }
            }
            println!("OK: {} records, chain intact.\nhead {head}", records.len());
            println!("Store the head somewhere else; pass it to --head later to detect truncation.");
        }
        ("report", []) => {
            let (records, head) = store()?.verify()?;
            let mut tools: BTreeMap<String, [u64; 2]> = BTreeMap::new();
            let mut reasons: BTreeMap<String, u64> = BTreeMap::new();
            let (mut redactions, mut hints) = (0, 0);
            for r in &records {
                match r["event"].as_str().unwrap_or("") {
                    "call" => {
                        let ok = r["decision"] == "allow";
                        let name = format!("{}/{}", r["server"].as_str().unwrap_or(""), r["tool"].as_str().unwrap_or(""));
                        tools.entry(name).or_default()[usize::from(!ok)] += 1;
                        if !ok {
                            *reasons.entry(r["reason"].as_str().unwrap_or("").into()).or_default() += 1;
                        }
                    }
                    "result" => {
                        redactions += r["redactions"].as_u64().unwrap_or(0);
                        hints += u64::from(!r["injection_hint"].is_null());
                    }
                    _ => {}
                }
            }
            let allowed: u64 = tools.values().map(|c| c[0]).sum();
            let denied: u64 = tools.values().map(|c| c[1]).sum();
            if a.opts.contains_key("json") {
                println!(
                    "{}",
                    json!({"records": records.len(), "allowed": allowed, "blocked": denied, "reasons": reasons,
                        "secrets_redacted": redactions, "injection_hints": hints, "head": head,
                        "tools": tools.iter().map(|(t, c)| json!({"tool": t, "allowed": c[0], "blocked": c[1]})).collect::<Vec<_>>()})
                );
            } else {
                println!("Audit log verified: {} records", records.len());
                println!("Calls allowed {allowed}, blocked {denied}");
                println!("Secrets redacted {redactions}, injection hints {hints}\n\nBlocked by reason");
                reasons.iter().for_each(|(r, n)| println!("  {n:>5}  {r}"));
                println!("\nAllowed / blocked by tool");
                tools.iter().for_each(|(t, c)| println!("  {:>5} / {:<5} {t}", c[0], c[1]));
            }
        }
        _ => return Err(format!("unknown command or wrong arguments\n\n{USAGE}")),
    }
    Ok(0)
}
