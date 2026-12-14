//! Encrypts files with a passphrase, using GnuPG. It asks for the passphrase itself, so that
//! it never appears in the process list or the shell history. A sealed file can be opened on
//! any machine with `gpg --decrypt`, also when this one is lost.

use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

pub fn seal(input: &Path, output: &Path) -> Result<(), String> {
    // The highest count makes guessing the passphrase as slow as GnuPG can.
    let args = [
        "--symmetric",
        "--cipher-algo",
        "AES256",
        "--s2k-digest-algo",
        "SHA512",
        "--s2k-count",
        "65011712",
    ];
    gpg(&args, input, output)
}

pub fn unseal(input: &Path, output: &Path) -> Result<(), String> {
    gpg(&["--decrypt"], input, output)
}

/// GnuPG also "decrypts" files that were never encrypted, or that anybody encrypted to a public
/// key. Only a file sealed with a passphrase, and unchanged since, is what we expect.
fn is_sealed_with_passphrase(status: &str) -> bool {
    let has = |word: &str| {
        let mut words = status.lines().filter_map(|l| l.split(' ').nth(1));
        words.any(|w| w == word)
    };
    has("NEED_PASSPHRASE_SYM") && has("DECRYPTION_OKAY") && has("GOODMDC") && !has("ENC_TO")
}

/// Writes to a new private file, and removes it again if anything goes wrong.
fn gpg(args: &[&str], input: &Path, output: &Path) -> Result<(), String> {
    let source =
        File::open(input).map_err(|e| format!("cannot read {}: {}", input.display(), e))?;
    let target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(output)
        .map_err(|e| format!("cannot create {}: {}", output.display(), e))?;
    let result = run(args, source, &target).and_then(|()| {
        target
            .sync_all()
            .map_err(|e| format!("cannot write {}: {}", output.display(), e))
    });
    if result.is_err() {
        if let Err(e) = fs::remove_file(output) {
            eprintln!(
                "ht-ops: could not remove the incomplete {}: {}",
                output.display(),
                e
            );
        }
    }
    result
}

fn run(args: &[&str], source: File, target: &File) -> Result<(), String> {
    let mut command = Command::new("gpg");
    command
        .args(["--quiet", "--no-symkey-cache", "--status-fd", "2"])
        .args(args);
    // Where to ask, if there is no desktop. The input file takes the place of the terminal.
    if io::stdin().is_terminal() {
        if let Ok(tty) = fs::read_link("/proc/self/fd/0") {
            command.env("GPG_TTY", tty);
        }
    }
    let stdout = target.try_clone().map_err(|e| e.to_string())?;
    let result = command
        .stdin(Stdio::from(source))
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("cannot run gpg: {}", e))?;
    let messages = String::from_utf8_lossy(&result.stderr);
    let (status, other): (Vec<&str>, Vec<&str>) =
        messages.lines().partition(|l| l.starts_with("[GNUPG:] "));
    for line in other {
        eprintln!("{}", line);
    }
    let decrypting = args.contains(&"--decrypt");
    if result.status.success() && decrypting && !is_sealed_with_passphrase(&status.join("\n")) {
        Err("this file was not sealed with a passphrase; nothing was written".into())
    } else if result.status.success() {
        Ok(())
    } else {
        Err("gpg refused (wrong passphrase, altered file or cancelled); nothing was written".into())
    }
}
