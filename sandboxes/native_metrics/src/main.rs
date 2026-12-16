// MODE: Deterministic Memory Safety.
mod http;
mod metrics;
// The same file as in the emitter, so the two cannot disagree. Writing is the emitter's side.
#[allow(dead_code)]
#[path = "../../../det-topo-evo/src/snapshot.rs"]
mod snapshot;
mod topology;

use http::{run_http_server, StackBuf};
use metrics::AsyncMetricsDaemon;
use std::env;
use std::fmt::Write as FmtWrite;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

/// What the command line asked for. Anything not understood is refused, never guessed at.
struct Options {
    serve: bool,
    shm: bool,
    bind: StackBuf<BIND_CAP>,
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let bind = String::from_utf8_lossy(self.bind.as_bytes());
        f.debug_struct("Options").field("serve", &self.serve).field("shm", &self.shm).field("bind", &bind).finish()
    }
}

const BIND_CAP: usize = 64;
const DEFAULT_BIND: &str = "127.0.0.1:9100";
const USAGE: &str = "usage: telemetry_server [--serve] [--shm] [--bind HOST:PORT]";

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut bind = StackBuf::<BIND_CAP>::new();
    let _ = bind.write_str(DEFAULT_BIND);
    let mut options = Options { serve: false, shm: false, bind };

    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--serve" => options.serve = true,
            "--shm" => options.shm = true,
            "--bind" => {
                let value = args.next().ok_or("--bind needs a HOST:PORT value")?;
                if value.is_empty() {
                    return Err("--bind needs a HOST:PORT value".into());
                }
                options.bind.len = 0;
                // A cut-short address could be a different, valid one, so it is an error.
                if options.bind.write_str(&value).is_err() {
                    return Err(format!("--bind value is longer than {BIND_CAP} bytes"));
                }
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(options)
}

#[tokio::main]
async fn main() {
    let options = match parse_args(env::args().skip(1)) {
        Ok(options) => options,
        Err(e) => {
            eprintln!("error: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    let (serve_mode, shm_mode) = (options.serve, options.shm);
    // Only whole &str values were written, so the bytes are valid UTF-8.
    let bind_addr = core::str::from_utf8(options.bind.as_bytes()).unwrap_or(DEFAULT_BIND);

    println!("=== Initializing Tokio Native Async Metrics Engine ===");
    let shared_counter = Arc::new(AtomicU64::new(0));
    let mut daemon = AsyncMetricsDaemon::with_shm_mode(shared_counter.clone(), shm_mode);
    println!("Async Daemon worker initialized safely onto multi-threaded runtime.");

    if serve_mode {
        // Separate from the packet ring: neither can delay or stop the other.
        let topology = topology::watch(snapshot::SHM_NAME);
        tokio::select! {
            res = daemon.run_metrics_watcher_loop() => {
                if let Err(e) = res { eprintln!("[CRITICAL] Daemon loop aborted: {}", e); }
            }
            res = run_http_server(bind_addr, shared_counter.clone(), topology) => {
                if let Err(e) = res { eprintln!("[CRITICAL] Telemetry HTTP server failed: {}", e); }
            }
        }
        return;
    }

    println!("Awaiting memory-mapped metric registers context loops...");
    tokio::select! {
        res = daemon.run_metrics_watcher_loop() => {
            if let Err(e) = res { eprintln!("[CRITICAL] Daemon loop aborted: {}", e); }
        }
        _ = tokio::time::sleep(tokio::time::Duration::from_secs(2)) => {
            println!("Engine verification bootstrap trace successfully ran for 2 seconds. Exiting cleanly.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        parse_args(args.iter().map(|a| a.to_string()))
    }

    fn bind_of(o: &Options) -> &str {
        core::str::from_utf8(o.bind.as_bytes()).unwrap()
    }

    #[test]
    fn defaults_without_arguments() {
        let o = parse(&[]).unwrap();
        assert!(!o.serve && !o.shm);
        assert_eq!(bind_of(&o), DEFAULT_BIND);
    }

    #[test]
    fn flags_and_bind_in_any_order() {
        let o = parse(&["--bind", "0.0.0.0:9200", "--shm", "--serve"]).unwrap();
        assert!(o.serve && o.shm);
        assert_eq!(bind_of(&o), "0.0.0.0:9200");
        // The last --bind wins, without leftovers from a longer earlier value.
        let o = parse(&["--bind", "[::1]:12345", "--bind", "a:1"]).unwrap();
        assert_eq!(bind_of(&o), "a:1");
    }

    #[test]
    fn bind_at_exactly_the_limit_is_kept_whole() {
        let value = format!("{}:1", "h".repeat(BIND_CAP - 2));
        assert_eq!(value.len(), BIND_CAP);
        assert_eq!(bind_of(&parse(&["--bind", &value]).unwrap()), value);
    }

    // Regression: these used to be truncated or ignored without a word.
    #[test]
    fn overlong_bind_is_refused_not_truncated() {
        let value = format!("{}:9100", "h".repeat(BIND_CAP));
        let err = parse(&["--bind", &value]).unwrap_err();
        assert!(err.contains("longer than 64"), "{err}");
    }

    #[test]
    fn bind_without_a_value_is_refused() {
        assert!(parse(&["--bind"]).is_err());
        assert!(parse(&["--serve", "--bind", ""]).is_err());
    }

    #[test]
    fn unknown_arguments_are_refused() {
        for bad in ["--serv", "-s", "serve", "--SHM", ""] {
            let err = parse(&["--serve", bad]).unwrap_err();
            assert!(err.starts_with("unknown argument"), "{bad}: {err}");
        }
    }
}
