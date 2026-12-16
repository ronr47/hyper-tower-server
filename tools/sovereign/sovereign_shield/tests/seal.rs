//! --seal and --verify, run as shipped in a folder of their own: both work on ./bin,
//! ./tools/sovereign and ./.bastion.seal relative to where they are started.
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;
use std::process::{Command, Output};

struct Tree(PathBuf);

impl Tree {
    fn new(name: &str) -> Tree {
        let root = std::env::temp_dir().join(format!("shield-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("tools/sovereign")).unwrap();
        fs::write(root.join("bin/tool"), b"#!/bin/sh\necho hi\n").unwrap();
        fs::write(
            root.join("tools/sovereign/src.c"),
            b"int main(void) { return 0; }\n",
        )
        .unwrap();
        for f in ["bin/tool", "tools/sovereign/src.c"] {
            fs::set_permissions(root.join(f), fs::Permissions::from_mode(0o644)).unwrap();
        }
        Tree(root)
    }

    fn run(&self, arg: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sovereign_shield"))
            .arg(arg)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn seal_lines(&self) -> Vec<String> {
        fs::read_to_string(self.path(".bastion.seal"))
            .unwrap()
            .lines()
            .map(String::from)
            .collect()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn ok(out: &Output) -> bool {
    out.status.success()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn a_fresh_seal_verifies_and_any_change_is_caught() {
    let t = Tree::new("drift");
    assert!(ok(&t.run("--seal")));
    assert_eq!(t.seal_lines().len(), 2);
    let mode = fs::metadata(t.path(".bastion.seal"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    assert!(ok(&t.run("--verify")), "{}", text(&t.run("--verify")));

    fs::write(t.path("bin/tool"), b"#!/bin/sh\necho pwned\n").unwrap();
    let out = t.run("--verify");
    assert!(!ok(&out) && text(&out).contains("Drift"), "{}", text(&out));

    assert!(ok(&t.run("--seal")));
    fs::set_permissions(t.path("bin/tool"), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!ok(&t.run("--verify")));

    assert!(ok(&t.run("--seal")));
    fs::remove_file(t.path("tools/sovereign/src.c")).unwrap();
    let out = t.run("--verify");
    assert!(
        !ok(&out) && text(&out).contains("Missing sealed artifact"),
        "{}",
        text(&out)
    );
}

#[test]
fn an_empty_seal_file_does_not_verify() {
    let t = Tree::new("empty");
    fs::write(t.path(".bastion.seal"), b"").unwrap();
    let out = t.run("--verify");
    assert!(!ok(&out), "an empty seal checks nothing: {}", text(&out));
}

#[test]
fn a_seal_line_that_cannot_be_read_is_a_violation_not_skipped() {
    let t = Tree::new("garbled");
    assert!(ok(&t.run("--seal")));
    let mut lines = t.seal_lines();
    lines[0] = "garbage".to_string();
    fs::write(t.path(".bastion.seal"), lines.join("\n") + "\n").unwrap();
    let out = t.run("--verify");
    assert!(!ok(&out), "a damaged entry must not pass: {}", text(&out));
}

#[test]
fn a_failed_write_of_the_seal_is_an_error() {
    let t = Tree::new("full");
    symlink("/dev/full", t.path(".bastion.seal")).unwrap();
    let out = t.run("--seal");
    assert!(!ok(&out), "nothing was written, yet: {}", text(&out));
}

#[test]
fn a_symlink_loop_seals_each_file_once() {
    let t = Tree::new("loop");
    symlink("..", t.path("bin/up")).unwrap();
    let out = t.run("--seal");
    let lines = t.seal_lines();
    let paths: Vec<&str> = lines
        .iter()
        .filter_map(|l| l.splitn(4, ' ').nth(3))
        .collect();
    // The two files once each, and the link itself as a link: nothing sealed through it.
    assert_eq!(
        paths,
        ["bin/tool", "bin/up", "tools/sovereign/src.c"],
        "{}",
        text(&out)
    );
    assert!(ok(&t.run("--verify")), "{}", text(&t.run("--verify")));
}

#[test]
fn a_symlink_out_of_the_tree_is_not_followed() {
    let outside = std::env::temp_dir().join(format!("shield-outside-{}", std::process::id()));
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret"), b"not ours").unwrap();
    let t = Tree::new("escape");
    symlink(&outside, t.path("bin/elsewhere")).unwrap();
    assert!(ok(&t.run("--seal")));
    let lines = t.seal_lines();
    fs::remove_dir_all(&outside).unwrap();
    assert!(!lines.iter().any(|l| l.contains("secret")), "{lines:?}");
}

#[test]
fn a_file_added_after_the_seal_is_caught() {
    let t = Tree::new("added");
    assert!(ok(&t.run("--seal")));
    fs::write(t.path("bin/sudo"), b"#!/bin/sh\nevil\n").unwrap();
    let out = t.run("--verify");
    assert!(
        !ok(&out),
        "a new file in bin/ went unnoticed: {}",
        text(&out)
    );
}

#[test]
fn a_changed_symlink_target_is_caught() {
    let t = Tree::new("relink");
    symlink("tool", t.path("bin/alias")).unwrap();
    assert!(ok(&t.run("--seal")));
    assert!(ok(&t.run("--verify")), "{}", text(&t.run("--verify")));
    fs::remove_file(t.path("bin/alias")).unwrap();
    symlink("/bin/sh", t.path("bin/alias")).unwrap();
    assert!(!ok(&t.run("--verify")));
}
