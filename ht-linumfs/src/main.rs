use ht_linumfs::{extract_file, forge_image_v1, forge_image_v2, verify_image};
use std::env;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
ht-linumfs: 4 KiB-aligned image of files/dirs checked by FNV-1a 64 (HTLFS.01 / HTLFS.02)

  ht-linumfs mkfs [--v1] <image> <path>...          build an image (defaults to v2 with dirs + CAS)
  ht-linumfs verify <image>                         list entries; exit 1 if any file is corrupt
  ht-linumfs ls <image>                             same as verify
  ht-linumfs extract <image> <entry> <output>       copy one checked file entry out";

fn finish(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ht-linumfs: {e}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("mkfs") if args.len() >= 4 => {
            let (use_v1, out_idx, files_idx) = if args[2] == "--v1" {
                (true, 3, 4)
            } else {
                (false, 2, 3)
            };
            if args.len() <= files_idx {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
            let out = Path::new(&args[out_idx]);
            let inputs: Vec<&Path> = args[files_idx..].iter().map(Path::new).collect();
            let res = if use_v1 {
                forge_image_v1(out, &inputs)
            } else {
                forge_image_v2(out, &inputs)
            };
            finish(res.and_then(|()| verify_image(out)))
        }
        Some("verify" | "ls") if args.len() == 3 => finish(verify_image(Path::new(&args[2]))),
        Some("extract") if args.len() == 5 => {
            let (img, name, dst) = (Path::new(&args[2]), &args[3], Path::new(&args[4]));
            finish(extract_file(img, name, dst).map(|n| {
                println!(
                    "HTLFS EXTRACT :: {} -> {} ({} B checked)",
                    name,
                    dst.display(),
                    n
                );
            }))
        }
        Some("help" | "-h" | "--help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
