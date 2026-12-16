mod ai;
mod jobs;
mod json;
mod meters;
mod signals;
mod term;
mod topo;
mod ui;

use std::env;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use topo::SiliconTopo;

/// RAII user-private execution sandbox in /dev/shm (mode 0700).
struct RamRealm(PathBuf);

impl RamRealm {
    fn enter() -> Result<Self, String> {
        let base = if Path::new("/dev/shm").is_dir() {
            PathBuf::from("/dev/shm")
        } else {
            env::temp_dir()
        };
        let dir = base.join(format!("ht-realm-{}", std::process::id()));
        // Private from the start, and never a folder that was already there.
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("create {}: {}", dir.display(), e))?;
        Ok(Self(dir))
    }
}

impl Drop for RamRealm {
    // Always remove ephemeral RAM scratch on exit so child failures do not leak state.
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("ht: could not remove {}: {}", self.0.display(), e);
        }
    }
}

fn resolve_workspace() -> Result<PathBuf, String> {
    if let Ok(custom) = env::var("HT_ROOT") {
        let p = PathBuf::from(custom);
        if p.is_dir() {
            return Ok(p);
        }
        return Err(format!("HT_ROOT is not a folder: {}", p.display()));
    }
    if let Ok(home) = env::var("HOME") {
        let candidate = Path::new(&home).join("src/linum/hyper-tower-server");
        if candidate.is_dir() {
            return Ok(candidate);
        }
    }
    env::current_dir().map_err(|e| format!("no current folder: {}", e))
}

fn bin_installed(name: &str) -> bool {
    if let Ok(home) = env::var("HOME") {
        if Path::new(&home).join(".cargo/bin").join(name).is_file() {
            return true;
        }
    }
    Command::new("which")
        .arg(name)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn render_dashboard(topo: &SiliconTopo, ws: &Path) {
    println!(
        "HT NEXUS :: host={} :: cores={} :: threads={} :: RAM={}/{}GB free :: SHM={}MB free",
        topo.hostname,
        topo.physical_cores,
        topo.logical_cpus,
        topo.ram_avail_gb,
        topo.ram_total_gb,
        topo.shm_avail_mb
    );
    println!("--------------------------------------------------------------------------------");

    print!("TOPOLOGY   : ");
    for (idx, (core_id, threads)) in topo.core_siblings.iter().take(8).enumerate() {
        if idx > 0 {
            print!(" ");
        }
        let t_list: Vec<String> = threads.iter().map(|t| format!("T{}", t)).collect();
        print!("C{}[{}]", core_id, t_list.join(","));
    }
    if topo.core_siblings.len() > 8 {
        print!(" +{} cores", topo.core_siblings.len() - 8);
    }
    println!();

    let ws_tag = if ws.join("det-topo-evo").is_dir() {
        "ANCHORED"
    } else {
        "LOCAL"
    };
    println!("WORKSPACE  : {} [{}]", ws.display(), ws_tag);

    let tools = ["ht-qbuild", "ht-qforge", "ht-qoracle", "ht-qsnap"];
    print!("ARSENAL    : ");
    for t in tools {
        let mark = if bin_installed(t) { "✓" } else { "·" };
        print!("[{}] {:<12}", mark, t);
    }
    println!();

    println!("--------------------------------------------------------------------------------");
    println!("VERBS      : ht ui | ht topo | ht build [node] | ht test | ht forge [bin] | ht ram <cmd> | ht beam <host> <bin> | ht ai <prompt>");
}

/// The command's own exit code, or 128 plus the signal that ended it, as in a shell.
pub(crate) fn exit_code(status: ExitStatus) -> ExitCode {
    let code = status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
    ExitCode::from(code as u8)
}

/// Quotes `text` as one word for a POSIX shell.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// What the remote host runs. A dropped connection looks like the normal end of the file,
/// so the size has to match before anything is replaced.
fn install_script(name: &str, size: u64) -> String {
    let script = format!(
        r#"set -e
dir=~/.local/bin
mkdir -p "$dir"
tmp=$(mktemp "$dir/.ht-beam.XXXXXX")
trap 'rm -f "$tmp"' EXIT
cat > "$tmp"
if [ "$(wc -c < "$tmp")" -ne {size} ]; then
    echo "ht: the transfer was cut off; nothing was installed" >&2
    exit 1
fi
chmod 755 "$tmp"
mv -f "$tmp" "$dir"/{}"#,
        quote(name)
    );
    format!("sh -c {}", quote(&script))
}

fn run_in_dir(dir: &Path, prog: &str, args: &[&str]) -> ExitCode {
    match Command::new(prog).args(args).current_dir(dir).status() {
        Ok(s) => exit_code(s),
        Err(e) => {
            eprintln!("ht: failed executing '{}': {}", prog, e);
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    let topo = SiliconTopo::probe();
    let ws = match resolve_workspace() {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("ht: {}", e);
            return ExitCode::FAILURE;
        }
    };

    let verb = args.get(1).map(String::as_str).unwrap_or("status");

    match verb {
        "status" | "topo" | "help" | "--help" | "-h" => {
            render_dashboard(&topo, &ws);
            ExitCode::SUCCESS
        }
        "ui" => match ui::run(&ws, &topo.hostname) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("ht: {}", e);
                ExitCode::FAILURE
            }
        },
        "build" => {
            let mut sub_args: Vec<&str> = Vec::new();
            if let Some(target) = args.get(2) {
                sub_args.push(target.as_str());
            }
            if bin_installed("ht-qbuild") && ws.join("Hyperfile").is_file() {
                run_in_dir(&ws, "ht-qbuild", &sub_args)
            } else {
                run_in_dir(
                    &ws,
                    "cargo",
                    &[
                        "build",
                        "--release",
                        "--manifest-path",
                        "det-topo-evo/Cargo.toml",
                    ],
                )
            }
        }
        "test" => run_in_dir(
            &ws,
            "cargo",
            &["test", "--manifest-path", "det-topo-evo/Cargo.toml"],
        ),
        "forge" => {
            let default_bin = ws
                .join("det-topo-evo/target/release/det-topo-evo")
                .to_string_lossy()
                .to_string();
            // A path is relative to where the user is, and only then to the workspace.
            let target = match args.get(2) {
                Some(arg) => fs::canonicalize(arg)
                    .map_or_else(|_| arg.clone(), |p| p.to_string_lossy().into_owned()),
                None => default_bin,
            };
            if bin_installed("ht-qforge") {
                run_in_dir(&ws, "ht-qforge", &[&target])
            } else {
                eprintln!("ht: ht-qforge not installed yet");
                ExitCode::FAILURE
            }
        }
        "ram" => {
            if args.len() < 3 {
                eprintln!("usage: ht ram <shell-command>");
                return ExitCode::FAILURE;
            }
            let realm = match RamRealm::enter() {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("ht: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            let joined = args[2..].join(" ");
            eprintln!(
                "HT REALM   : executing inside {} (auto-vaporizes on exit)",
                realm.0.display()
            );
            let mut command = Command::new("sh");
            command.args(["-c", &joined]).current_dir(&realm.0);
            match signals::run(&mut command) {
                Ok(s) => exit_code(s),
                Err(e) => {
                    eprintln!("ht: failed executing 'sh': {}", e);
                    ExitCode::FAILURE
                }
            }
        }
        "ai" => ai::dispatch(&ws, &args[2..]),
        "beam" => {
            let (Some(host), Some(bin_arg)) = (args.get(2), args.get(3)) else {
                eprintln!("usage: ht beam <user@host> <path/to/binary>");
                return ExitCode::FAILURE;
            };
            let bin_path = Path::new(bin_arg);
            if !bin_path.is_file() {
                eprintln!("ht: binary not found: {}", bin_path.display());
                return ExitCode::FAILURE;
            }
            let Some(bin_name) = bin_path.file_name().and_then(|n| n.to_str()) else {
                eprintln!(
                    "ht: the file name is not valid text: {}",
                    bin_path.display()
                );
                return ExitCode::FAILURE;
            };

            let opened = fs::File::open(bin_path).and_then(|f| Ok((f.metadata()?.len(), f)));
            let (size, file) = match opened {
                Ok(opened) => opened,
                Err(e) => {
                    eprintln!("ht: cannot open {}: {}", bin_path.display(), e);
                    return ExitCode::FAILURE;
                }
            };
            let remote_cmd = install_script(bin_name, size);

            println!(
                "HT BEAM    : {} -> {}:~/.local/bin/{}",
                bin_path.display(),
                host,
                bin_name
            );
            match Command::new("ssh")
                .args(["--", host.as_str(), &remote_cmd])
                .stdin(Stdio::from(file))
                .status()
            {
                Ok(s) => exit_code(s),
                Err(e) => {
                    eprintln!("ht: ssh failed: {}", e);
                    ExitCode::FAILURE
                }
            }
        }
        other => {
            eprintln!("ht: unknown verb '{}'", other);
            render_dashboard(&topo, &ws);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_realm_creates_and_cleans_up_automatically() {
        let path_copy = {
            let realm = RamRealm::enter().expect("enter ram realm");
            assert!(realm.0.is_dir());
            realm.0.clone()
        };
        assert!(
            !path_copy.exists(),
            "RamRealm leaked {}",
            path_copy.display()
        );
    }

    #[test]
    fn topology_probe_detects_at_least_one_core() {
        let t = SiliconTopo::probe();
        assert!(t.logical_cpus >= 1);
        assert!(t.physical_cores >= 1);
    }
}
