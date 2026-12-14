mod graph;
mod hash;
mod ledger;
mod silicon;

use graph::{BuildGraph, Node};
use hash::{hash_path, Digest, Hasher};
use ledger::{Ledger, LedgerEntry};
use silicon::WorkstationSpec;
use std::collections::{HashMap, VecDeque};
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const TELEMETRY_SOCK: &str = "/tmp/ht-qbuild.sock";

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuantumState {
    Dormant,
    Superposition,
    Collapsing,
    Interference,
    Collapsed,
    Decoherence,
}

impl QuantumState {
    fn glyph(self) -> &'static str {
        match self {
            Self::Dormant => "[·]",
            Self::Superposition => "[?]",
            Self::Collapsing => "[~]",
            Self::Interference => "[=]",
            Self::Collapsed => "[#]",
            Self::Decoherence => "[!]",
        }
    }
}

struct NodeTelemetry {
    state: QuantumState,
    slot: Option<usize>,
    hash: Digest,
    elapsed_ms: u128,
    note: String,
}

enum WorkerMsg {
    Started {
        id: usize,
        slot: usize,
    },
    Finished {
        id: usize,
        slot: usize,
        ok: bool,
        elapsed: Duration,
        /// What the command printed, if it failed.
        log: String,
    },
}

fn compute_causal_hash(
    node: &Node,
    dep_outputs: &HashMap<String, Digest>,
) -> Result<Digest, String> {
    let mut h = Hasher::new();
    h.update_str(&node.cmd);
    let mut sorted_deps = node.deps.clone();
    sorted_deps.sort();
    for dep in &sorted_deps {
        h.update_str(dep);
        if let Some(&d_hash) = dep_outputs.get(dep) {
            h.update(&d_hash.0.to_le_bytes());
        }
    }
    let mut sorted_inputs = node.inputs.clone();
    sorted_inputs.sort();
    for input in &sorted_inputs {
        h.update_str(input);
        let digest =
            hash_path(Path::new(input)).map_err(|e| format!("missing input '{}': {}", input, e))?;
        h.update(&digest.0.to_le_bytes());
    }
    Ok(h.finish())
}

/// Depends on the outputs alone: if they come out the same, nothing that uses them has to run.
/// A node without outputs is represented by its causes.
fn compute_output_hash(node: &Node, causal_hash: Digest) -> Result<Digest, String> {
    if node.outputs.is_empty() {
        return Ok(causal_hash);
    }
    let mut h = Hasher::new();
    let mut sorted_outs = node.outputs.clone();
    sorted_outs.sort();
    for out in &sorted_outs {
        let p = Path::new(out);
        let d = hash_path(p).map_err(|e| format!("missing declared output '{}': {}", out, e))?;
        h.update_str(out);
        h.update(&d.0.to_le_bytes());
    }
    Ok(h.finish())
}

fn broadcast_sock(sock: Option<&UnixDatagram>, payload: &str) {
    if let Some(s) = sock {
        let _ = s.send_to(payload.as_bytes(), TELEMETRY_SOCK);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_ui(
    is_tty: bool,
    drawn_lines: &mut usize,
    spec: &WorkstationSpec,
    slot_busy: &[bool],
    start: Instant,
    nodes: &[Node],
    telemetry: &[NodeTelemetry],
    root_hash: Option<Digest>,
    error_banner: Option<&str>,
    sock: Option<&UnixDatagram>,
) {
    let mut buf = String::new();
    if is_tty && *drawn_lines > 0 {
        buf.push_str(&format!("\x1b[{}F\x1b[J", *drawn_lines));
    }
    let elapsed = start.elapsed().as_millis();
    let shm_label = if spec.shm_dir.is_some() {
        format!("/dev/shm ({}GB RAM)", spec.ram_gb)
    } else {
        "disk".into()
    };
    buf.push_str(&format!(
        "HT-QBUILD :: host={} :: cores={} :: stage={} :: {}ms\n",
        spec.hostname, spec.total_cores, shm_label, elapsed
    ));
    let display_slots = slot_busy.len().min(32);
    let mut reactor = String::from("REACTOR  :: [");
    for (i, &busy) in slot_busy.iter().take(display_slots).enumerate() {
        if i > 0 {
            reactor.push(' ');
        }
        reactor.push_str(&format!("{:02}:{}", i, if busy { '#' } else { '·' }));
    }
    if slot_busy.len() > display_slots {
        reactor.push_str(&format!(" +{}", slot_busy.len() - display_slots));
    }
    reactor.push_str("] (jobs)\n");
    buf.push_str(&reactor);
    buf.push_str(
        "--------------------------------------------------------------------------------\n",
    );
    buf.push_str("NODE               SLOT   STATE   HASH       TIME     ACTION\n");
    let mut cached = 0;
    let mut built = 0;
    let mut active_total = 0;
    for (node, tel) in nodes.iter().zip(telemetry.iter()) {
        if tel.state != QuantumState::Dormant {
            active_total += 1;
        }
        match tel.state {
            QuantumState::Interference => cached += 1,
            QuantumState::Collapsed => built += 1,
            _ => {}
        }
        let slot_col = tel
            .slot
            .map(|c| format!("J{:02}", c))
            .unwrap_or_else(|| "---".into());
        let hash_col = if tel.hash == Digest::zero() {
            "--------".to_string()
        } else {
            tel.hash.short_hex()
        };
        let action_col = if tel.note.is_empty() {
            node.cmd.as_str()
        } else {
            tel.note.as_str()
        };
        buf.push_str(&format!(
            "{:<18} {:<6} {}     {} {:>6}ms    {}\n",
            truncate(&node.name, 18),
            slot_col,
            tel.state.glyph(),
            hash_col,
            tel.elapsed_ms,
            truncate(action_col, 36)
        ));
    }
    buf.push_str(
        "--------------------------------------------------------------------------------\n",
    );
    let root_str = root_hash
        .map(|d| d.short_hex())
        .unwrap_or_else(|| "pending".to_string());
    buf.push_str(&format!(
        "COLLAPSE: {}/{} cached | {}/{} built | SOCK: {} | ROOT: {}\n",
        cached, active_total, built, active_total, TELEMETRY_SOCK, root_str
    ));
    broadcast_sock(
        sock,
        &format!(
            "{{\"host\":\"{}\",\"cached\":{},\"built\":{},\"total\":{},\"ms\":{},\"root\":\"{}\"}}\n",
            spec.hostname, cached, built, active_total, elapsed, root_str
        ),
    );
    if let Some(err) = error_banner {
        buf.push_str(&format!("DECOHERENCE: {}\n", err));
    }
    if is_tty {
        *drawn_lines = buf.matches('\n').count();
        print!("{}", buf);
        let _ = io::stdout().flush();
    } else if root_hash.is_some() || error_banner.is_some() {
        print!("{}", buf);
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let target = args.get(1).map(String::as_str);
    let spec = WorkstationSpec::probe();
    let manifest_src = match fs::read_to_string("Hyperfile") {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ht-qbuild: cannot read Hyperfile: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let graph = match BuildGraph::parse(&manifest_src) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("ht-qbuild: manifest error: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let cone = match graph.causal_cone(target) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ht-qbuild: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let ledger_path = Path::new(".ht-qbuild.ledger");
    let mut ledger = Ledger::load(ledger_path);
    let n = graph.nodes.len();
    let mut indegree = vec![0usize; n];
    let mut dependents = vec![Vec::new(); n];
    for &id in &cone {
        for dep in &graph.nodes[id].deps {
            let dep_id = graph.name_to_id[dep];
            if cone.contains(&dep_id) {
                dependents[dep_id].push(id);
                indegree[id] += 1;
            }
        }
    }
    let mut telemetry: Vec<NodeTelemetry> = (0..n)
        .map(|id| NodeTelemetry {
            state: if cone.contains(&id) {
                QuantumState::Superposition
            } else {
                QuantumState::Dormant
            },
            slot: None,
            hash: Digest::zero(),
            elapsed_ms: 0,
            note: String::new(),
        })
        .collect();
    let worker_count = spec.total_cores.min(cone.len().max(1));
    let shm_target_env = spec
        .shm_dir
        .as_ref()
        .map(|d| d.join("cargo-target").to_string_lossy().to_string());
    let (job_tx, job_rx) = mpsc::channel::<Node>();
    let job_rx = Arc::new(Mutex::new(job_rx));
    let (res_tx, res_rx) = mpsc::channel::<WorkerMsg>();
    let stopping = Arc::new(AtomicBool::new(false));
    for slot in 0..worker_count {
        let rx = Arc::clone(&job_rx);
        let tx = res_tx.clone();
        let stopping = Arc::clone(&stopping);
        let target_dir = shm_target_env.clone();
        thread::spawn(move || {
            loop {
                // Its own statement, so that the lock is free again while the job runs.
                let next = rx.lock().unwrap().recv();
                let Ok(node) = next else { break };
                if stopping.load(Ordering::Relaxed) {
                    break;
                }
                let _ = tx.send(WorkerMsg::Started { id: node.id, slot });
                let t0 = Instant::now();
                let mut cmd = Command::new("sh");
                cmd.arg("-c").arg(&node.cmd);
                if let Some(ref dir) = target_dir {
                    cmd.env("HT_SHM_TARGET", dir);
                }
                let output = cmd.output();
                let elapsed = t0.elapsed();
                let msg = match output {
                    Ok(out) => WorkerMsg::Finished {
                        id: node.id,
                        slot,
                        ok: out.status.success(),
                        elapsed,
                        log: if out.status.success() {
                            String::new()
                        } else {
                            // cargo test reports failures on stdout.
                            [out.stdout, out.stderr]
                                .iter()
                                .map(|b| String::from_utf8_lossy(b).trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                                .join("\n")
                        },
                    },
                    Err(e) => WorkerMsg::Finished {
                        id: node.id,
                        slot,
                        ok: false,
                        elapsed,
                        log: e.to_string(),
                    },
                };
                if tx.send(msg).is_err() {
                    break;
                }
            }
        });
    }
    drop(res_tx);
    // Never wait for a listener that does not keep up.
    let sock = UnixDatagram::unbound()
        .and_then(|s| s.set_nonblocking(true).map(|()| s))
        .ok();
    let is_tty = io::stdout().is_terminal();
    let mut drawn_lines = 0;
    let start = Instant::now();
    let mut slot_busy = vec![false; worker_count];
    let mut ready: VecDeque<usize> = cone
        .iter()
        .copied()
        .filter(|&id| indegree[id] == 0)
        .collect();
    let mut dep_outputs: HashMap<String, Digest> = HashMap::new();
    let mut pending_causal: HashMap<usize, Digest> = HashMap::new();
    let mut in_flight = 0usize;
    let mut completed = 0usize;
    let total_cone = cone.len();
    let mut failure_msg: Option<String> = None;
    let mut failure_log = String::new();
    while completed < total_cone && failure_msg.is_none() {
        while let Some(id) = ready.pop_front() {
            let node = &graph.nodes[id];
            let causal = match compute_causal_hash(node, &dep_outputs) {
                Ok(h) => h,
                Err(err) => {
                    telemetry[id].state = QuantumState::Decoherence;
                    telemetry[id].note = err.clone();
                    failure_msg = Some(format!("[{}] {}", node.name, err));
                    break;
                }
            };
            if let Some(prev) = ledger.get(&node.name) {
                // Outputs that are gone or were edited since do not count as built.
                let intact = || compute_output_hash(node, causal) == Ok(prev.output_hash);
                if prev.causal_hash == causal && intact() {
                    telemetry[id].state = QuantumState::Interference;
                    telemetry[id].hash = prev.output_hash;
                    telemetry[id].note = "(cached: nothing changed)".into();
                    dep_outputs.insert(node.name.clone(), prev.output_hash);
                    completed += 1;
                    for &next_id in &dependents[id] {
                        indegree[next_id] -= 1;
                        if indegree[next_id] == 0 {
                            ready.push_back(next_id);
                        }
                    }
                    continue;
                }
            }
            telemetry[id].state = QuantumState::Collapsing;
            telemetry[id].hash = causal;
            pending_causal.insert(id, causal);
            in_flight += 1;
            let _ = job_tx.send(node.clone());
        }
        render_ui(
            is_tty,
            &mut drawn_lines,
            &spec,
            &slot_busy,
            start,
            &graph.nodes,
            &telemetry,
            None,
            failure_msg.as_deref(),
            sock.as_ref(),
        );
        if failure_msg.is_some() || in_flight == 0 {
            continue;
        }
        match res_rx.recv() {
            Ok(WorkerMsg::Started { id, slot }) => {
                telemetry[id].slot = Some(slot);
                if slot < slot_busy.len() {
                    slot_busy[slot] = true;
                }
            }
            Ok(WorkerMsg::Finished {
                id,
                slot,
                ok,
                elapsed,
                log,
            }) => {
                in_flight -= 1;
                if slot < slot_busy.len() {
                    slot_busy[slot] = false;
                }
                let node = &graph.nodes[id];
                telemetry[id].elapsed_ms = elapsed.as_millis();
                if !ok {
                    telemetry[id].state = QuantumState::Decoherence;
                    failure_msg = Some(format!("[{}] command failed", node.name));
                    failure_log = log;
                    break;
                }
                let causal = pending_causal.remove(&id).unwrap();
                let out_hash = match compute_output_hash(node, causal) {
                    Ok(h) => h,
                    Err(err) => {
                        telemetry[id].state = QuantumState::Decoherence;
                        failure_msg = Some(format!("[{}] {}", node.name, err));
                        break;
                    }
                };
                let early_cutoff = ledger
                    .get(&node.name)
                    .map(|prev| prev.output_hash == out_hash)
                    .unwrap_or(false);
                telemetry[id].state = if early_cutoff {
                    telemetry[id].note = "(collapsed: identical output)".into();
                    QuantumState::Interference
                } else {
                    QuantumState::Collapsed
                };
                telemetry[id].hash = out_hash;
                ledger.insert(
                    node.name.clone(),
                    LedgerEntry {
                        causal_hash: causal,
                        output_hash: out_hash,
                    },
                );
                dep_outputs.insert(node.name.clone(), out_hash);
                completed += 1;
                for &next_id in &dependents[id] {
                    indegree[next_id] -= 1;
                    if indegree[next_id] == 0 {
                        ready.push_back(next_id);
                    }
                }
            }
            Err(_) => break,
        }
    }
    // Let running commands end, but start no more.
    stopping.store(true, Ordering::Relaxed);
    drop(job_tx);
    res_rx.iter().for_each(drop);
    // Also after a failure: what was built stays built.
    if let Err(e) = ledger.save(ledger_path) {
        eprintln!("ht-qbuild: cannot save {}: {}", ledger_path.display(), e);
    }
    let root_hash = if failure_msg.is_none() {
        let mut h = Hasher::new();
        let mut sorted_cone: Vec<usize> = cone.iter().copied().collect();
        sorted_cone.sort();
        for id in sorted_cone {
            let name = &graph.nodes[id].name;
            h.update_str(name);
            h.update(&dep_outputs[name].0.to_le_bytes());
        }
        Some(h.finish())
    } else {
        None
    };
    render_ui(
        is_tty,
        &mut drawn_lines,
        &spec,
        &slot_busy,
        start,
        &graph.nodes,
        &telemetry,
        root_hash,
        failure_msg.as_deref(),
        sock.as_ref(),
    );
    if failure_msg.is_some() {
        if !failure_log.is_empty() {
            eprintln!("{}", failure_log);
        }
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
