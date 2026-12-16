mod vault;

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

fn home_dir() -> PathBuf {
    PathBuf::from(env::var("HOME").unwrap_or_else(|_| ".".into()))
}

fn workspace_root() -> PathBuf {
    // As `ht` does.
    if let Ok(custom) = env::var("HT_ROOT") {
        return PathBuf::from(custom);
    }
    let candidate = home_dir().join("src/linum/hyper-tower-server");
    if candidate.is_dir() {
        candidate
    } else {
        env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }
}

fn check_bin(name: &str) -> bool {
    home_dir().join(".cargo/bin").join(name).is_file()
        || Command::new("which")
            .arg(name)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
}

fn run_step(ws: &Path, label: &str, prog: &str, args: &[&str]) -> bool {
    println!("==> [HTS STEP] {}", label);
    let bin_path = home_dir().join(".cargo/bin").join(prog);
    let cmd_target = if bin_path.is_file() {
        bin_path.to_string_lossy().to_string()
    } else {
        prog.to_string()
    };

    match Command::new(&cmd_target)
        .args(args)
        .current_dir(ws)
        .status()
    {
        Ok(s) if s.success() => true,
        Ok(s) => {
            eprintln!("!!  [FAILED] {} (exit {:?})", label, s.code());
            false
        }
        Err(e) => {
            eprintln!("!!  [ERROR] {}: {}", label, e);
            false
        }
    }
}

fn preflight(ws: &Path) -> bool {
    let mut ok = true;
    println!("HTS PREFLIGHT :: Strict Zero-Miss Audit");
    println!("--------------------------------------------------------------------------------");

    for tool in [
        "ht",
        "ht-qbuild",
        "ht-qforge",
        "ht-veil",
        "ht-sentry",
        "ht-ops",
    ] {
        let present = check_bin(tool);
        println!("  [{}] tool: {}", if present { "✓" } else { "!" }, tool);
        if !present {
            ok = false;
        }
    }

    let shm_ok = Path::new("/dev/shm").is_dir();
    println!(
        "  [{}] /dev/shm RAM reactor mounted",
        if shm_ok { "✓" } else { "!" }
    );
    if !shm_ok {
        ok = false;
    }

    let veil_key = home_dir().join(".config/ht-veil/veil.key");
    if let Ok(meta) = fs::metadata(&veil_key) {
        let mode = meta.permissions().mode() & 0o777;
        let strict = mode == 0o600;
        println!(
            "  [{}] veil.key permissions ({:04o})",
            if strict { "✓" } else { "!" },
            mode
        );
        if !strict {
            ok = false;
        }
    } else {
        println!("  [!] veil.key missing (run `ht-veil keygen`)");
        ok = false;
    }

    let gi_path = ws.join(".gitignore");
    let gi_text = fs::read_to_string(&gi_path).unwrap_or_default();
    let required_ignores = [".ht-qbuild.ledger", ".qoracle.ground", ".qsnap/"];
    let missing: Vec<&&str> = required_ignores
        .iter()
        .filter(|pat| !gi_text.lines().any(|line| line.trim() == **pat))
        .collect();
    if missing.is_empty() {
        println!("  [✓] .gitignore covers all runtime ledgers & scratch state");
    } else {
        println!("  [!] .gitignore missing entries: {:?}", missing);
        ok = false;
    }

    let hf_ok = ws.join("Hyperfile").is_file();
    println!(
        "  [{}] Hyperfile manifest present",
        if hf_ok { "✓" } else { "!" }
    );
    if !hf_ok {
        ok = false;
    }

    println!("--------------------------------------------------------------------------------");
    ok
}

/// A copy that only root can change.
const VEIL_BIN: &str = "/usr/local/bin/ht-veil";

fn write_systemd_units(ws: &Path) -> Result<(), String> {
    let user = env::var("USER").map_err(|_| "USER is not set")?;
    let home = home_dir();
    let sys_dir = ws.join("systemd");
    fs::create_dir_all(&sys_dir).map_err(|e| e.to_string())?;

    let veil_unit = format!(
        r#"[Unit]
Description=HTS Dark-Cloak Single-Packet Authorization Firewall
RequiresMountsFor={home}
# These may clear all firewall rules when they start, including ours.
After=nftables.service ufw.service
Before=network-pre.target
Wants=network-pre.target

[Service]
Type=simple
Environment=HOME={home}
# Root must not run a program that a normal user can replace, as in ~/.cargo/bin.
ExecStart={VEIL_BIN} guard
# If the guard dies without its Drop running (SIGKILL, OOM), take its rules away, or TCP 22
# stays closed with nobody listening for knocks. "-": a failure here does not fail the unit.
ExecStopPost=-{VEIL_BIN} uncloak
Restart=always
RestartSec=1
# Change the firewall, and read the key in the home folder. Nothing else that root can do.
CapabilityBoundingSet=CAP_NET_ADMIN CAP_DAC_READ_SEARCH
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=read-only

[Install]
WantedBy=multi-user.target
"#,
        home = home.display()
    );

    let sentry_unit = format!(
        r#"[Unit]
Description=HTS Outbound Kernel Egress Anomaly Radar
After=network.target

[Service]
Type=simple
User={user}
Environment=HOME={home}
ExecStart={home}/.cargo/bin/ht-sentry
Restart=always
RestartSec=2
NoNewPrivileges=yes
ProtectSystem=strict
ReadWritePaths={home}/.local/share

[Install]
WantedBy=multi-user.target
"#,
        home = home.display()
    );

    fs::write(sys_dir.join("ht-veil.service"), veil_unit).map_err(|e| e.to_string())?;
    fs::write(sys_dir.join("ht-sentry.service"), sentry_unit).map_err(|e| e.to_string())?;
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("help");
    let ws = workspace_root();

    match cmd {
        "preflight" => {
            if preflight(&ws) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        "cycle" => {
            if !preflight(&ws) {
                eprintln!(
                    "ht-ops: preflight failed — fix flagged items before running golden cycle"
                );
                return ExitCode::FAILURE;
            }
            if !run_step(
                &ws,
                "Causal Build & Test Wave (ht-qbuild)",
                "ht-qbuild",
                &[],
            ) {
                return ExitCode::FAILURE;
            }
            let target_bin = ws.join("det-topo-evo/target/release/det-topo-evo");
            let bin_str = target_bin.to_string_lossy().to_string();
            if !run_step(
                &ws,
                "Binary ELF64 & AVX X-Ray (ht-qforge)",
                "ht-qforge",
                &[&bin_str],
            ) {
                return ExitCode::FAILURE;
            }
            if !run_step(
                &ws,
                "Outbound Egress Sweep (ht-sentry --once)",
                "ht-sentry",
                &["--once"],
            ) {
                return ExitCode::FAILURE;
            }
            println!("==> [HTS GOLDEN CYCLE COMPLETE] All steps passed.");
            ExitCode::SUCCESS
        }
        "systemd" => match write_systemd_units(&ws) {
            Ok(()) => {
                println!("Generated systemd units in {}/systemd/:", ws.display());
                println!("They are not active yet. ht-veil drops new connections to TCP 22, so keep another way in.");
                println!(
                    "  sudo install -m 755 {}/.cargo/bin/ht-veil {}",
                    home_dir().display(),
                    VEIL_BIN
                );
                println!("  sudo cp systemd/ht-veil.service systemd/ht-sentry.service /etc/systemd/system/");
                println!("  sudo systemctl daemon-reload && sudo systemctl enable --now ht-veil ht-sentry");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("ht-ops: {}", e);
                ExitCode::FAILURE
            }
        },
        "seal" | "unseal" => {
            let [_, _, input, output] = args.as_slice() else {
                eprintln!(
                    "usage: ht-ops {} <in-file> <out-file>   (it asks for the passphrase)",
                    cmd
                );
                return ExitCode::FAILURE;
            };
            let action = if cmd == "seal" {
                vault::seal
            } else {
                vault::unseal
            };
            match action(Path::new(input), Path::new(output)) {
                Ok(()) => {
                    println!("HTS VAULT :: {}ed {} -> {}", cmd, input, output);
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("ht-ops: {}", e);
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            println!("HT-OPS :: Sovereign Workstation Lifecycle Orchestrator");
            println!("  ht-ops preflight                          Verify all permissions, tools, .gitignore & /dev/shm");
            println!("  ht-ops cycle                              Run full preflight -> build -> forge -> sentry pipeline");
            println!("  ht-ops systemd                            Generate boot-time systemd units for ht-veil & ht-sentry");
            println!("  ht-ops seal <in> <out>                    Encrypt a file with a passphrase (GnuPG)");
            println!("  ht-ops unseal <in> <out>                  Check & decrypt a sealed file");
            ExitCode::SUCCESS
        }
    }
}
