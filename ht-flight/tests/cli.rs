use ht_flight::{HEADER_WIRE_BYTES, SLOT_WIRE_BYTES};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn dump_bin_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ht-flight-dump"))
}

fn unique_temp_path(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!("ht_flight_cli_{label}_{}_{}.bin", std::process::id(), nanos))
}

#[test]
fn demo_writes_records_and_json_reports_them() {
    let log_path = unique_temp_path("demo_json");

    let demo_out = Command::new(dump_bin_path())
        .args(["--demo", log_path.to_str().expect("utf8 path")])
        .output()
        .expect("run ht-flight-dump --demo");
    assert!(
        demo_out.status.success(),
        "--demo failed: {}",
        String::from_utf8_lossy(&demo_out.stderr)
    );
    assert!(log_path.exists(), "flight log should exist after --demo");

    let json_out = Command::new(dump_bin_path())
        .args([log_path.to_str().expect("utf8 path"), "--json"])
        .output()
        .expect("run ht-flight-dump --json");
    assert!(
        json_out.status.success(),
        "--json failed: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );

    let stdout = String::from_utf8_lossy(&json_out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 4, "expected 1 summary line + 3 record lines, got: {stdout}");
    assert!(
        lines[0].contains("\"published\":3")
            && lines[0].contains("\"drops\":0")
            && lines[0].contains("\"valid_slots\":3")
            && lines[0].contains("\"corrupt_slots\":0"),
        "unexpected summary line: {}",
        lines[0]
    );
    for rec_line in &lines[1..] {
        assert!(rec_line.contains("\"crc_valid\":true"), "expected valid CRC in {rec_line}");
    }

    let _ = fs::remove_file(&log_path);
}

#[test]
fn json_reports_corrupt_slot_crc_mismatch() {
    let log_path = unique_temp_path("corrupt_crc");

    let demo_out = Command::new(dump_bin_path())
        .args(["--demo", log_path.to_str().expect("utf8 path")])
        .output()
        .expect("run ht-flight-dump --demo");
    assert!(demo_out.status.success());

    let mut raw = fs::read(&log_path).expect("read demo flight log");
    let corrupt_offset = HEADER_WIRE_BYTES + SLOT_WIRE_BYTES + 48;
    assert!(corrupt_offset < raw.len());
    raw[corrupt_offset] ^= 0xA5;
    fs::write(&log_path, &raw).expect("write mutated flight log");

    let json_out = Command::new(dump_bin_path())
        .args([log_path.to_str().expect("utf8 path"), "--json"])
        .output()
        .expect("run ht-flight-dump --json on corrupt log");
    assert!(
        json_out.status.success(),
        "--json on corrupt log should still exit 0 and report corrupt_slots: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );

    let stdout = String::from_utf8_lossy(&json_out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 4);
    assert!(
        lines[0].contains("\"corrupt_slots\":1") && lines[0].contains("\"valid_slots\":2"),
        "expected 1 corrupt and 2 valid slots in summary: {}",
        lines[0]
    );
    assert!(
        stdout.contains("\"crc_valid\":false"),
        "expected at least one record with \"crc_valid\":false in: {stdout}"
    );

    let _ = fs::remove_file(&log_path);
}
