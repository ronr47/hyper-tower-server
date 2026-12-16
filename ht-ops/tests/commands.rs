//! Runs the real program in a throwaway home.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ht-ops-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let home = Self(dir);
        home.passphrase("correct horse");
        home
    }

    /// GnuPG reads it from a file here, where it would otherwise ask.
    fn passphrase(&self, text: &str) {
        let file = self.0.join("pass");
        fs::write(&file, text).unwrap();
        let conf = format!(
            "batch\npinentry-mode loopback\npassphrase-file {}\n",
            file.display()
        );
        fs::write(self.0.join("gpg.conf"), conf).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ht-ops"))
            .args(args)
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env("GNUPGHOME", &self.0)
            .env("HT_ROOT", &self.0)
            .env("USER", "someone")
            .output()
            .unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = Command::new("gpgconf")
            .args(["--kill", "all"])
            .env("GNUPGHOME", &self.0)
            .output();
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn sealed_files_open_only_unchanged_and_with_the_passphrase() {
    let home = Home::new("vault");
    let path = |name: &str| home.0.join(name);
    fs::write(path("key"), "secret").unwrap();
    for out in ["a", "b"] {
        let sealed = home.run(&["seal", "key", out]);
        assert!(
            sealed.status.success(),
            "{}",
            String::from_utf8_lossy(&sealed.stderr)
        );
    }
    let sealed = fs::read(path("a")).unwrap();
    assert_ne!(
        sealed,
        fs::read(path("b")).unwrap(),
        "two seals must not be alike"
    );

    assert!(home.run(&["unseal", "a", "back"]).status.success());
    assert_eq!(fs::read(path("back")).unwrap(), b"secret");
    let mode = fs::metadata(path("back")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    // An existing file is never replaced.
    assert_eq!(home.run(&["seal", "back", "key"]).status.code(), Some(1));
    assert_eq!(fs::read(path("key")).unwrap(), b"secret");

    let mut altered = sealed.clone();
    *altered.last_mut().unwrap() ^= 1;
    fs::write(path("altered"), altered).unwrap();
    fs::write(path("cut"), &sealed[..sealed.len() - 5]).unwrap();
    for bad in ["altered", "cut", "key"] {
        assert_eq!(
            home.run(&["unseal", bad, "x"]).status.code(),
            Some(1),
            "{bad}"
        );
        assert!(!path("x").exists(), "{bad} left a file");
    }
    // Files that GnuPG opens without a passphrase.
    let gpg = |args: &[&str]| {
        let mut command = Command::new("gpg");
        let status = command
            .args(["--quiet", "--trust-model", "always"])
            .args(args);
        assert!(status
            .current_dir(&home.0)
            .env("GNUPGHOME", &home.0)
            .status()
            .unwrap()
            .success());
    };
    gpg(&["--store", "-o", "stored", "key"]);
    gpg(&[
        "--quick-gen-key",
        "t@example.invalid",
        "default",
        "default",
        "never",
    ]);
    gpg(&[
        "-r",
        "t@example.invalid",
        "-o",
        "public",
        "--encrypt",
        "key",
    ]);
    for forged in ["stored", "public"] {
        assert_eq!(
            home.run(&["unseal", forged, "x"]).status.code(),
            Some(1),
            "{forged}"
        );
        assert!(!path("x").exists(), "{forged} left a file");
    }
    home.passphrase("wrong");
    assert_eq!(home.run(&["unseal", "a", "x"]).status.code(), Some(1));
    assert!(!path("x").exists());
}

#[test]
fn root_does_not_run_a_program_from_the_home_folder() {
    let home = Home::new("units");
    assert!(home.run(&["systemd"]).status.success());
    let unit = fs::read_to_string(home.0.join("systemd/ht-veil.service")).unwrap();
    assert!(unit.contains("\nExecStart=/usr/local/bin/ht-veil guard\n"));
    assert!(unit.contains("\nExecStopPost=-/usr/local/bin/ht-veil uncloak\n"));
    let unit = fs::read_to_string(home.0.join("systemd/ht-sentry.service")).unwrap();
    assert!(unit.contains("\nUser=someone\n"));
}
