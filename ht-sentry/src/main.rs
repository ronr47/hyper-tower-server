mod pidmap;
mod procnet;

use pidmap::{build_inode_pid_map, ProcOwner};
use procnet::{external_connections, scan_all_sockets, NetSocket};
use std::collections::HashSet;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Allowlist key: `(program, remote_port)`, or the local port for an incoming connection. The program is the path of its file, because a
/// process can give itself any name. Where only root may see the file, it is `uid:N`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AllowRule {
    program: String,
    port: u16,
    incoming: bool,
}

impl AllowRule {
    /// The rule that allows this connection, or `None` if its program is unknown.
    fn for_row(owner: &ProcOwner, socket: &NetSocket) -> Option<Self> {
        let program = match owner.pid {
            0 => format!("uid:{}", socket.uid),
            _ => owner.exe.clone()?,
        };
        let incoming = socket.incoming;
        let end = if incoming {
            socket.local
        } else {
            socket.remote
        };
        Some(Self {
            program,
            port: end.port(),
            incoming,
        })
    }

    /// Reads a line of the allowlist. Rules by name, as in older versions, are not valid.
    fn parse(line: &str) -> Option<Self> {
        let (program, port) = line.rsplit_once('\t')?;
        let port = port.trim_end();
        let incoming = port.strip_prefix("in:");
        let valid = program.starts_with('/') || program.starts_with("uid:");
        valid.then_some(Self {
            program: program.to_string(),
            port: incoming.unwrap_or(port).parse().ok()?,
            incoming: incoming.is_some(),
        })
    }
}

fn allowlist_path() -> PathBuf {
    let home = env::var("HOME").unwrap_or_else(|_| ".".into());
    Path::new(&home).join(".config/ht-sentry/allow.list")
}

fn load_allowlist(path: &Path) -> Result<HashSet<AllowRule>, String> {
    let mut set = HashSet::new();
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("cannot read {}: {}", path.display(), e)),
    };
    let mut ignored = 0;
    for line in text.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        match AllowRule::parse(line) {
            Some(rule) => {
                set.insert(rule);
            }
            None => ignored += 1,
        }
    }
    if ignored > 0 {
        eprintln!(
            "ht-sentry: ignored {} line(s) of {} that are not a program path and a port; --learn replaces them",
            ignored,
            path.display()
        );
    }
    Ok(set)
}

fn save_allowlist(path: &Path, rules: &HashSet<AllowRule>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut sorted: Vec<&AllowRule> = rules.iter().collect();
    sorted.sort_by_key(|r| (&r.program, r.incoming, r.port));

    let mut out =
        String::from("# HT-SENTRY EGRESS ALLOWLIST (program\\tremote_port, or in:local_port)\n");
    for r in sorted {
        let direction = if r.incoming { "in:" } else { "" };
        out.push_str(&format!("{}\t{}{}\n", r.program, direction, r.port));
    }
    fs::write(path, out).map_err(|e| e.to_string())
}

struct EgressRow {
    socket: NetSocket,
    owner: ProcOwner,
    allowed: bool,
}

impl EgressRow {
    fn state(&self) -> String {
        let name = self.socket.state_name();
        if self.socket.incoming {
            format!("{} (in:{})", name, self.socket.local.port())
        } else {
            name.to_string()
        }
    }
}

fn collect_egress(rules: &HashSet<AllowRule>) -> Result<(Vec<EgressRow>, f64), String> {
    let t0 = Instant::now();
    let mut sockets = external_connections(&scan_all_sockets()?);
    let inode_map = build_inode_pid_map();
    // A connection that closed in between has no owner any more, which is nothing unusual.
    if sockets.iter().any(|s| !inode_map.contains_key(&s.inode)) {
        let still_open: HashSet<u64> = scan_all_sockets()?.iter().map(|s| s.inode).collect();
        sockets.retain(|s| inode_map.contains_key(&s.inode) || still_open.contains(&s.inode));
    }

    let mut rows = Vec::new();
    for sock in sockets {
        let owner = inode_map.get(&sock.inode).cloned().unwrap_or(ProcOwner {
            pid: 0,
            // Not one name for all: a rule for it would trust every program we cannot see.
            comm: format!("uid:{}", sock.uid),
            exe: None,
        });
        let allowed = AllowRule::for_row(&owner, &sock).is_some_and(|r| rules.contains(&r));
        rows.push(EgressRow {
            socket: sock,
            owner,
            allowed,
        });
    }

    rows.sort_by(|a, b| {
        a.allowed
            .cmp(&b.allowed)
            .then_with(|| a.owner.pid.cmp(&b.owner.pid))
            .then_with(|| {
                a.socket
                    .remote
                    .to_string()
                    .cmp(&b.socket.remote.to_string())
            })
    });

    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok((rows, ms))
}

fn render_radar(
    is_tty: bool,
    drawn: &mut usize,
    rows: &[EgressRow],
    scan_ms: f64,
    rule_count: usize,
    policy_path: &Path,
    once: bool,
) {
    let mut out = String::new();
    if is_tty && !once && *drawn > 0 {
        out.push_str(&format!("\x1b[{}F\x1b[J", *drawn));
    }

    let anomalies = rows.iter().filter(|r| !r.allowed).count();
    let status = if rule_count == 0 {
        "UNLEARNED-BASELINE"
    } else if anomalies > 0 {
        "ANOMALY-DETECTED"
    } else {
        "RADAR-ARMED"
    };

    out.push_str(&format!(
        "HT-SENTRY :: status={} :: external={} :: anomalies={} :: scan={:.1}ms\n",
        status,
        rows.len(),
        anomalies,
        scan_ms
    ));
    out.push_str(
        "--------------------------------------------------------------------------------\n",
    );
    out.push_str("STATUS     PID      PROCESS          PROTO  REMOTE DESTINATION          STATE\n");
    if rows.is_empty() {
        out.push_str("(no open connections with other machines in this sweep)\n");
    } else {
        for r in rows.iter().take(24) {
            let badge = if r.allowed {
                "[✓] ALLOW"
            } else {
                "[!] ALERT"
            };
            let comm_trim = if r.owner.comm.chars().count() > 16 {
                let mut s: String = r.owner.comm.chars().take(15).collect();
                s.push('…');
                s
            } else {
                r.owner.comm.clone()
            };
            out.push_str(&format!(
                "{:<10} {:<8} {:<16} {:<6} {:<27} {}\n",
                badge,
                r.owner.pid,
                comm_trim,
                r.socket.proto.label(),
                r.socket.remote,
                r.state()
            ));
            // The name may be a lie, so show what it really is.
            if !r.allowed && r.owner.pid != 0 {
                let exe = r.owner.exe.as_deref().unwrap_or("unknown");
                out.push_str(&format!("           program: {}\n", exe));
            }
        }
        if rows.len() > 24 {
            out.push_str(&format!("(and {} more)\n", rows.len() - 24));
        }
    }
    let unnamed = rows.iter().filter(|r| r.owner.pid == 0).count();
    if unnamed > 0 {
        out.push_str(&format!(
            "({} of other users, shown as uid:N; only root can see their programs)\n",
            unnamed
        ));
    }
    out.push_str(
        "--------------------------------------------------------------------------------\n",
    );
    out.push_str(&format!(
        "POLICY   : {} ({} rules) | --learn trusts current | --once single sweep\n",
        policy_path.display(),
        rule_count
    ));
    if is_tty && !once {
        *drawn = out.matches('\n').count();
        print!("{}", out);
        let _ = io::stdout().flush();
    } else {
        print!("{}", out);
    }
}

fn log_anomalies(
    log_path: &Path,
    rows: &[EgressRow],
    seen_alerts: &mut HashSet<String>,
    report: bool,
) -> io::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for r in rows.iter().filter(|r| !r.allowed) {
        let sig = format!(
            "{}:{}:{:?}:{}->{}",
            r.owner.pid,
            r.owner.comm,
            r.owner.exe,
            r.socket.proto.label(),
            r.socket.remote
        );
        if !seen_alerts.contains(&sig) {
            {
                let mut f = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(log_path)?;
                let line = format!(
                    "ts={} ALERT pid={} comm={} exe={} proto={} remote={} state={}",
                    now,
                    r.owner.pid,
                    r.owner.comm,
                    r.owner.exe.as_deref().unwrap_or("-"),
                    r.socket.proto.label(),
                    r.socket.remote,
                    r.state()
                );
                if report {
                    println!("{line}");
                }
                writeln!(f, "{line}")?;
            }
            seen_alerts.insert(sig);
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let policy_path = allowlist_path();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("HT-SENTRY :: Zero-Dependency Kernel Egress Anomaly Radar");
        println!("  ht-sentry             Live terminal radar monitoring /proc/net/{{tcp,udp}}");
        println!(
            "  ht-sentry --learn     Snapshot current outbound sockets into baseline allowlist"
        );
        println!("  ht-sentry --once      Single sweep (exits with 1 if anomalies exist, 2 if it could not look)");
        return ExitCode::SUCCESS;
    }

    if let Some(unknown) = args[1..].iter().find(|a| *a != "--learn" && *a != "--once") {
        eprintln!("ht-sentry: unknown option '{}' (see --help)", unknown);
        return ExitCode::from(2);
    }

    let mut rules = match load_allowlist(&policy_path) {
        Ok(rules) => rules,
        Err(e) => {
            eprintln!("ht-sentry: {}", e);
            return ExitCode::from(2);
        }
    };
    if args.iter().any(|a| a == "--learn") {
        let rows = match collect_egress(&rules) {
            Ok((rows, _)) => rows,
            Err(e) => {
                eprintln!("ht-sentry: {}", e);
                return ExitCode::from(2);
            }
        };
        let known = rules.len();
        for r in &rows {
            match AllowRule::for_row(&r.owner, &r.socket) {
                Some(rule) => {
                    rules.insert(rule);
                }
                None => eprintln!(
                    "ht-sentry: not trusted, its program is unknown: pid {}",
                    r.owner.pid
                ),
            }
        }
        if let Err(e) = save_allowlist(&policy_path, &rules) {
            eprintln!("ht-sentry: failed saving baseline: {}", e);
            return ExitCode::FAILURE;
        }
        println!(
            "HT-SENTRY LEARN :: {} new trusted rule(s), {} in all -> {}",
            rules.len() - known,
            rules.len(),
            policy_path.display()
        );
        return ExitCode::SUCCESS;
    }

    let once = args.iter().any(|a| a == "--once");
    let log_file = env::var("HOME")
        .map(|h| Path::new(&h).join(".local/share/ht-sentry.alerts.log"))
        .unwrap_or_else(|_| PathBuf::from("ht-sentry.alerts.log"));
    if let Some(Err(e)) = log_file.parent().map(fs::create_dir_all) {
        eprintln!(
            "ht-sentry: cannot create the folder for {}: {}",
            log_file.display(),
            e
        );
    }
    let mut log_failed = false;

    let is_tty = io::stdout().is_terminal();
    let mut drawn = 0;
    let mut seen_alerts = HashSet::new();

    loop {
        let (rows, scan_ms) = match collect_egress(&rules) {
            Ok(result) => result,
            Err(e) => {
                eprintln!("ht-sentry: {}", e);
                return ExitCode::from(2);
            }
        };
        if let Err(e) = log_anomalies(&log_file, &rows, &mut seen_alerts, !is_tty && !once) {
            if !log_failed {
                eprintln!(
                    "ht-sentry: cannot write alerts to {}: {}",
                    log_file.display(),
                    e
                );
            }
            log_failed = true;
        }
        // As a service there is no screen to redraw. The alerts are reported on their own.
        if is_tty || once {
            render_radar(
                is_tty,
                &mut drawn,
                &rows,
                scan_ms,
                rules.len(),
                &policy_path,
                once,
            );
        }
        if once {
            let has_anomaly = rows.iter().any(|r| !r.allowed);
            return if has_anomaly {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            };
        }
        thread::sleep(Duration::from_millis(750));
    }
}

#[cfg(test)]
mod tests {
    use super::pidmap::{printable, ProcOwner};
    use super::procnet::{external_connections, parse_proc_net_table, Proto};
    use super::AllowRule;

    #[test]
    fn parses_kernel_proc_net_tcp_and_filters_loopback() {
        let sample = "
sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
0: 0100007F:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 12345 1 0000000000000000 100 0 0 10 0
1: 0A00000A:9E22 01010101:01BB 01 00000000:00000000 00:00000000 00000000  1000        0 98765 1 0000000000000000 20 4 30 10 -1
2: 0100007F:8124 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 55555 1 0000000000000000 20 4 30 10 -1
";
        let sockets = parse_proc_net_table(sample, Proto::Tcp4);
        assert_eq!(sockets.len(), 3);
        assert!(!sockets[0].has_external_peer());
        assert!(sockets[1].has_external_peer());
        assert_eq!(sockets[1].remote.to_string(), "1.1.1.1:443");
        assert_eq!(sockets[1].inode, 98765);
        assert!(!sockets[2].has_external_peer());
    }

    #[test]
    fn leaves_out_mapped_loopback_and_marks_incoming_connections() {
        let line = |local: &str, remote: &str, state: &str, inode: u32| {
            format!("0: {local} {remote} {state} 0:0 0:0 0 1000 0 {inode} 1\n")
        };
        let any = "00000000000000000000000000000000";
        let loopback = "0000000000000000FFFF00000100007F";
        let here = "0000000000000000FFFF00000A00000A";
        let peer = "0000000000000000FFFF000001010101";
        let table = [
            "header\n".to_string(),
            line(&format!("{any}:01BB"), &format!("{any}:0000"), "0A", 1),
            line(
                &format!("{loopback}:1F91"),
                &format!("{loopback}:8CA8"),
                "01",
                2,
            ),
            line(&format!("{here}:01BB"), &format!("{peer}:C000"), "01", 3),
            line(&format!("{here}:C001"), &format!("{peer}:01BB"), "01", 4),
        ];
        let sockets = parse_proc_net_table(&table.concat(), Proto::Tcp6);
        assert_eq!(sockets.len(), 4);
        let inodes: Vec<u64> = external_connections(&sockets)
            .iter()
            .map(|s| s.inode)
            .collect();
        assert_eq!(inodes, [3, 4]);
        let incoming: Vec<bool> = external_connections(&sockets)
            .iter()
            .map(|s| s.incoming)
            .collect();
        assert_eq!(incoming, [true, false]);
        assert_eq!(sockets[0].uid, 1000);
    }

    #[test]
    fn names_cannot_add_lines_or_control_the_terminal() {
        assert_eq!(
            printable("a\x1b[2J\tb\nchrome"),
            "a\u{FFFD}[2J\u{FFFD}b\u{FFFD}chrome"
        );
    }

    #[test]
    fn rules_are_about_files_and_not_names() {
        let line = "h\n0: 0A00000A:9E22 01010101:01BB 01 0:0 0:0 0 1000 0 7 1\n";
        let socket = &parse_proc_net_table(line, Proto::Tcp4)[0];
        let rule = |pid, exe: Option<&str>| {
            let (comm, exe) = ("chrome".to_string(), exe.map(String::from));
            AllowRule::for_row(&ProcOwner { pid, comm, exe }, socket)
        };
        let chrome = AllowRule::parse("/opt/google/chrome/chrome\t443");
        assert!(chrome.is_some());
        assert_eq!(rule(5, Some("/opt/google/chrome/chrome")), chrome);
        assert_ne!(rule(5, Some("/tmp/chrome")), chrome);
        assert_eq!(rule(5, None), None);
        assert_eq!(rule(0, None), AllowRule::parse("uid:1000\t443"));
        // Trusting a program to call a port does not trust it to be called there, or the reverse.
        let called = AllowRule::parse("/a b\tin:443").unwrap();
        assert!(called.incoming && called.port == 443 && called.program == "/a b");
        assert_ne!(Some(called), AllowRule::parse("/a b\t443"));
        // Rules by name, from older versions, must not come back to life.
        assert_eq!(AllowRule::parse("chrome\t443"), None);
    }
}
