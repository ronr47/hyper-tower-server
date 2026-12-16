//! The three binaries, run as they are shipped.
use std::os::unix::process::ExitStatusExt;
use std::process::Command;

fn run(exe: &str, args: &[&str]) -> std::process::Output {
    Command::new(exe).args(args).output().expect("run the binary")
}

/// Pinned down until the crate is rebuilt on real mappings: `--metrics` reads the fixed address
/// 0x8000_0000 (control_plane), which nothing maps, and dies with SIGSEGV. When this test fails
/// because the process exits normally, the crash is fixed: make it expect success instead.
#[test]
fn metrics_mode_still_crashes_on_its_fixed_address() {
    let out = run(env!("CARGO_BIN_EXE_native_high_performance"), &["--metrics"]);
    assert_eq!(
        out.status.signal(),
        Some(libc_sigsegv()),
        "expected the known SIGSEGV, got {:?}; stdout: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout)
    );
}

fn libc_sigsegv() -> i32 {
    11
}

#[test]
fn scraper_mode_only_takes_a_function_address_and_exits_cleanly() {
    let out = run(env!("CARGO_BIN_EXE_native_high_performance"), &["--scraper"]);
    assert!(out.status.success(), "{:?}", out.status);
}

#[test]
fn a_missing_or_unknown_mode_is_an_error_with_usage() {
    for args in [&[][..], &["--nope"][..]] {
        let out = run(env!("CARGO_BIN_EXE_native_high_performance"), args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("Usage:"), "{args:?}");
    }
}

#[test]
fn the_mmap_metrics_binary_runs_and_exits_cleanly() {
    let out = run(env!("CARGO_BIN_EXE_native_metrics"), &[]);
    assert!(out.status.success(), "{:?}", out.status);
    assert!(String::from_utf8_lossy(&out.stdout).contains("verification passed"));
}

#[test]
fn the_scraper_binary_runs_and_exits_cleanly() {
    let out = run(env!("CARGO_BIN_EXE_native_scraper"), &[]);
    assert!(out.status.success(), "{:?}", out.status);
}
