use ht_flight::{read_flight_log, FlightRecorder, SubsystemId, EventKind};
use std::env;
use std::process;

fn print_usage() {
    eprintln!("Usage:");
    eprintln!("  ht-flight-dump <path> [--json]");
    eprintln!("  ht-flight-dump --demo <path>");
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        process::exit(1);
    }

    if args[0] == "--demo" {
        let path = args.get(1).map(String::as_str).unwrap_or("/dev/shm/ht_flight_demo.bin");
        let rec = match FlightRecorder::open_or_create(path) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("failed to open flight log '{path}': {e}");
                process::exit(2);
            }
        };
        let _ = rec.record(SubsystemId::Veil, EventKind::KnockEvent, 10_000, 140, "v2 knock verified 203.0.113.42:22");
        let _ = rec.record(SubsystemId::Metrics, EventKind::MetricSample, 12_500, 88, "http accept ok queue=2/128");
        let _ = rec.record(SubsystemId::Agent, EventKind::ShadowSnapshot, 15_000, 310, "git stash create -> a59cb7c");
        println!("Wrote 3 sample records to {}", rec.path().display());
        return;
    }

    let path = &args[0];
    let as_json = args.iter().any(|a| a == "--json");

    let (summary, records) = match read_flight_log(path) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("failed to read flight log '{path}': {e}");
            process::exit(2);
        }
    };

    if as_json {
        println!(
            "{{\"published\":{},\"drops\":{},\"valid_slots\":{},\"corrupt_slots\":{},\"max_latency_us\":{},\"count\":{}}}",
            summary.total_published,
            summary.total_drops,
            summary.valid_slots,
            summary.corrupt_slots,
            summary.max_latency_us,
            records.len()
        );
        for r in &records {
            let escaped = r.message.replace('\\', "\\\\").replace('"', "\\\"");
            println!(
                "{{\"seq\":{},\"mono_ns\":{},\"wall_ns\":{},\"latency_us\":{},\"subsystem\":\"{}\",\"kind\":\"{}\",\"crc_valid\":{},\"message\":\"{}\"}}",
                r.seq,
                r.mono_ns,
                r.wall_ns,
                r.latency_us,
                r.subsystem.as_str(),
                r.kind.as_str(),
                r.crc_valid,
                escaped
            );
        }
    } else {
        println!(
            "FLIGHT SUMMARY // published={} drops={} valid={} corrupt={} max_lat={}us",
            summary.total_published,
            summary.total_drops,
            summary.valid_slots,
            summary.corrupt_slots,
            summary.max_latency_us
        );
        for r in &records {
            println!(
                "#{:<6} mono={:<12} lat={:>5}us [{}] {:<16} crc={} :: {}",
                r.seq,
                r.mono_ns,
                r.latency_us,
                r.subsystem.as_str(),
                r.kind.as_str(),
                if r.crc_valid { "OK" } else { "BAD" },
                r.message
            );
        }
    }
}
