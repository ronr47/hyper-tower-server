//! Runs the real program. A stand-in for `ssh` runs the remote command here, in a throwaway home.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ht-test-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn ht() -> Command {
    Command::new(env!("CARGO_BIN_EXE_ht"))
}

fn beam(folder: &Path, file: &str, cut: Option<u32>) -> Output {
    let ssh = folder.join("ssh");
    let input = cut.map_or("cat".into(), |n| format!("head -c {n}"));
    let home = folder.join("home");
    fs::create_dir_all(&home).unwrap();
    let script = format!("#!/bin/sh\n[ \"$1 $2\" = '-- box' ] || exit 99\nexport HOME='{}'\n{input} | sh -c \"$3\"\n", home.display());
    fs::write(&ssh, script).unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", folder.display(), std::env::var("PATH").unwrap());
    ht().args(["beam", "box", file])
        .current_dir(folder)
        .env("PATH", path)
        .output()
        .unwrap()
}

#[test]
fn beam_installs_whole_files_only() {
    let folder = Folder::new("beam");
    let bin = folder.0.join("home/.local/bin");
    let name = "it's; touch PWNED $(touch PWNED)";
    for (name, content) in [("app", vec![7u8; 200_000]), (name, vec![8u8; 10])] {
        fs::write(folder.0.join(name), &content).unwrap();
        assert!(beam(&folder.0, name, None).status.success());
        assert_eq!(fs::read(bin.join(name)).unwrap(), content);
        assert_eq!(
            fs::metadata(bin.join(name)).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
    assert!(!folder.0.join("PWNED").exists());

    fs::write(folder.0.join("app"), vec![9u8; 200_000]).unwrap();
    let dropped = beam(&folder.0, "app", Some(1000));
    assert_eq!(dropped.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&dropped.stderr).contains("cut off"));
    assert_eq!(fs::read(bin.join("app")).unwrap(), vec![7u8; 200_000]);
    assert_eq!(
        fs::read_dir(&bin).unwrap().count(),
        2,
        "a temporary file was left"
    );
}

#[test]
fn ram_passes_on_the_exit_code_and_cleans_up() {
    let out = ht()
        .args(["ram", "pwd; stat -c %a .; exit 7"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7));
    let text = String::from_utf8(out.stdout).unwrap();
    let (dir, mode) = text.trim().split_once('\n').unwrap();
    assert_eq!(mode, "700");
    assert!(!Path::new(dir).exists());
}

#[test]
fn ram_cleans_up_when_it_is_stopped() {
    // Ctrl+C goes to the whole group; the others only to `ht`.
    for (signal, group, code) in [("INT", "-", 130), ("TERM", "", 143), ("HUP", "", 129)] {
        let folder = Folder::new(signal);
        let ready = folder.0.join("ready");
        let command = format!(
            "pwd > '{0}.new' && mv '{0}.new' '{0}' && exec sleep 20",
            ready.display()
        );
        let mut child = ht()
            .args(["ram", &command])
            .process_group(0)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let start = Instant::now();
        while !ready.exists() {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        let dir = fs::read_to_string(&ready).unwrap();
        let target = format!("{group}{}", child.id());
        assert!(Command::new("kill")
            .args(["-s", signal, "--", &target])
            .status()
            .unwrap()
            .success());
        assert_eq!(child.wait().unwrap().code(), Some(code), "{signal}");
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{signal} did not stop the command"
        );
        assert!(!Path::new(dir.trim()).exists(), "{signal} left the folder");
    }
}

#[test]
fn a_wrong_workspace_is_refused() {
    let out = ht().env("HT_ROOT", "/nonexistent").output().unwrap();
    assert_eq!(out.status.code(), Some(1));
}
