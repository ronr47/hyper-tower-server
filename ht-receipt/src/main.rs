use ht_receipt::{generate_receipt, BuildReceipt, VerifyStatus};
use std::env;
use std::fs;
use std::process;

fn print_usage() {
    eprintln!("Usage:");
    eprintln!("  ht-receipt sign <artifact_path> <receipt_out_path> [--key <secret> | HT_RECEIPT_KEY]");
    eprintln!("  ht-receipt verify <receipt_path> [--allow-dirty] [--key <secret> | HT_RECEIPT_KEY]");
}

fn resolve_key(args: &[String]) -> Result<Vec<u8>, String> {
    if let Some(pos) = args.iter().position(|a| a == "--key") {
        let val = args
            .get(pos + 1)
            .ok_or_else(|| "--key requires a value".to_string())?;
        return Ok(val.as_bytes().to_vec());
    }
    if let Ok(env_key) = env::var("HT_RECEIPT_KEY") {
        if !env_key.is_empty() {
            return Ok(env_key.into_bytes());
        }
    }
    Err("missing signing key: pass --key <secret> or set HT_RECEIPT_KEY".to_string())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        process::exit(1);
    }

    match args[0].as_str() {
        "sign" => {
            if args.len() < 3 {
                print_usage();
                process::exit(1);
            }
            let artifact = &args[1];
            let out_path = &args[2];
            let key = match resolve_key(&args[3..]) {
                Ok(k) => k,
                Err(e) => {
                    eprintln!("error: {e}");
                    process::exit(1);
                }
            };
            let receipt = match generate_receipt(artifact, &key) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("failed to generate receipt for '{artifact}': {e}");
                    process::exit(2);
                }
            };
            if let Err(e) = fs::write(out_path, receipt.to_kv_string()) {
                eprintln!("failed to write receipt '{out_path}': {e}");
                process::exit(2);
            }
            println!(
                "SIGNED // artifact={} sha256={} commit={}",
                receipt.artifact_path, receipt.artifact_sha256, receipt.git_commit
            );
        }
        "verify" => {
            if args.len() < 2 {
                print_usage();
                process::exit(1);
            }
            let receipt_path = &args[1];
            let allow_dirty = args.iter().any(|a| a == "--allow-dirty");
            let key = match resolve_key(&args[2..]) {
                Ok(k) => k,
                Err(e) => {
                    eprintln!("error: {e}");
                    process::exit(1);
                }
            };
            let raw = match fs::read_to_string(receipt_path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("failed reading receipt '{receipt_path}': {e}");
                    process::exit(2);
                }
            };
            let receipt = match BuildReceipt::from_kv_str(&raw) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("invalid receipt format: {e}");
                    process::exit(2);
                }
            };
            match receipt.verify(&key, allow_dirty) {
                VerifyStatus::Verified => {
                    println!(
                        "VERIFIED // artifact={} sha256={} commit={}",
                        receipt.artifact_path, receipt.artifact_sha256, receipt.git_commit
                    );
                }
                status => {
                    eprintln!("VERIFY_FAILED ({status:?}) for {}", receipt.artifact_path);
                    process::exit(3);
                }
            }
        }
        _ => {
            print_usage();
            process::exit(1);
        }
    }
}
