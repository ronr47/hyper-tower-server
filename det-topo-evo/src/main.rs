//! det-topo-evo: watch a deterministic evolution live, or prove what it showed.

mod http;
mod publish;
mod run;
// Shared with telemetry_server, which is the side that reads.
#[allow(dead_code)]
mod snapshot;
mod tui;

use std::error::Error;
use std::io::IsTerminal;
use std::net::TcpListener;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use det_topo_evo::Ruleset;
use publish::Publisher;
use run::{Params, Run, Stage, MAX_SPEED};

const MAX_NODES: usize = 64;
const MAX_CANDIDATES: usize = 1024;

const HELP: &str = "\
Watch a deterministic topology evolution in the terminal and over HTTP.

Usage: det-topo-evo [options]

The run
  --seed N          decimal or 0x hex (default 0x5eed2026)
  --nodes N         2 to 64 (default 12)
  --candidates N    tried per generation, 1 to 1024 (default 8)
  --rules N         equal scores: 1 = larger hash wins (default), 2 = heavier graph wins

Watching it
  --speed N         generations per second, 1 to 1000 (default 20)
  --bind ADDR       HTTP address (default 127.0.0.1:9177); there is no login
  --publish         also share the state with telemetry_server (shared memory)
  --headless        HTTP only; automatic when not run in a terminal

Proving it
  --replay N        recompute the state after N generations, print it and exit
  --expect HASH     with --replay: exit with 1 if the hash differs

Set NO_COLOR to show weights as digits instead of colours.
";

struct Options {
    params: Params,
    speed: u32,
    bind: String,
    headless: bool,
    publish: bool,
    replay: Option<u64>,
    expect: Option<u64>,
}

fn parse_u64(text: &str) -> Option<u64> {
    match text.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}

/// `None` means the user asked for help.
fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Options>, String> {
    let mut options = Options {
        params: Params { seed: 0x5EED_2026, nodes: 12, candidates: 8, rules: Ruleset::V1Legacy },
        speed: 20,
        bind: "127.0.0.1:9177".into(),
        headless: false,
        publish: false,
        replay: None,
        expect: None,
    };
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        let mut value = || args.next().ok_or(format!("{flag} needs a value"));
        let number = |text: String, min: u64, max: u64| {
            parse_u64(&text)
                .filter(|n| (min..=max).contains(n))
                .ok_or(format!("{flag} must be a number from {min} to {max}, not {text:?}"))
        };
        match flag.as_str() {
            "--seed" => options.params.seed = number(value()?, 0, u64::MAX)?,
            "--nodes" => options.params.nodes = number(value()?, 2, MAX_NODES as u64)? as usize,
            "--candidates" => {
                options.params.candidates = number(value()?, 1, MAX_CANDIDATES as u64)? as usize;
            }
            "--rules" => options.params.rules = Ruleset::from_number(number(value()?, 1, 2)? as u32)?,
            "--speed" => options.speed = number(value()?, 1, MAX_SPEED.into())? as u32,
            "--bind" => options.bind = value()?,
            "--headless" => options.headless = true,
            "--publish" => options.publish = true,
            "--replay" => options.replay = Some(number(value()?, 0, u64::MAX)?),
            "--expect" => options.expect = Some(number(value()?, 0, u64::MAX)?),
            "--help" | "-h" => return Ok(None),
            _ => return Err(format!("unknown option {flag:?}")),
        }
    }
    if options.expect.is_some() && options.replay.is_none() {
        return Err("--expect only works with --replay".into());
    }
    Ok(Some(options))
}

fn summary(run: &Run) -> String {
    format!(
        "generation {}  score {} of {}  edges {}  hash {:#018x}",
        run.generation, run.score, run.ceiling, run.genome.edges.len(), run.hash
    )
}

/// Set by SIGINT, SIGTERM and SIGHUP, so that every exit restores the terminal.
static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn request_stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn stop_on_signals() {
    let handler = request_stop as extern "C" fn(libc::c_int);
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic, which is allowed in a signal handler.
        unsafe { libc::signal(signal, handler as libc::sighandler_t) };
    }
}

fn live(options: &Options) -> Result<(), Box<dyn Error>> {
    let run = Run::new(options.params).map_err(|e| format!("cannot start the run: {e:?}"))?;
    let listener = TcpListener::bind(&options.bind)
        .map_err(|e| format!("cannot listen on {}: {e}", options.bind))?;
    let url = format!("http://{}", listener.local_addr()?);
    let stage = Arc::new(Stage::new(&run, options.speed));

    let publisher = options
        .publish
        .then(|| Publisher::start(&stage, snapshot::SHM_NAME))
        .transpose()
        .map_err(|e| format!("cannot publish the state: {e}"))?;

    stop_on_signals();
    http::serve(listener, &stage)?;
    let engine = thread::Builder::new().name("engine".into()).spawn({
        let stage = Arc::clone(&stage);
        move || stage.drive(run)
    })?;
    // The engine ends by itself only when the run is finished or has failed.
    let failed = || engine.is_finished() && !stage.view().run.is_finished();
    let should_stop = || STOP.load(Ordering::Relaxed) || failed();

    let in_terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let watched = if options.headless || !in_terminal {
        println!("serving {url} (stop with Ctrl-C)");
        while !should_stop() {
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    } else {
        let color = std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
        tui::watch(&stage, &url, color, should_stop)
    };

    stage.quit();
    let engine = engine.join();
    if let Some(publisher) = publisher {
        publisher.finish()?;
    }
    match engine {
        Ok(result) => result.map_err(|e| format!("the evolution failed: {e:?}"))?,
        Err(_) => return Err("the evolution thread panicked".into()),
    }
    watched?;

    let run = stage.view().run;
    println!("{}\n{}", summary(&run), run.replay_command());
    Ok(())
}

fn replay(params: Params, generation: u64, expect: Option<u64>) -> Result<(), Box<dyn Error>> {
    let run = Run::replay(params, generation).map_err(|e| format!("cannot replay: {e:?}"))?;
    println!("{}", summary(&run));
    match expect {
        Some(hash) if hash != run.hash => Err(format!("MISMATCH: expected {hash:#018x}").into()),
        Some(_) => {
            println!("verified: the hash matches");
            Ok(())
        }
        None => Ok(()),
    }
}

fn main() -> ExitCode {
    let options = match parse(std::env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            print!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(problem) => {
            eprintln!("det-topo-evo: {problem}\nTry --help.");
            return ExitCode::from(2);
        }
    };
    let result = match options.replay {
        Some(generation) => replay(options.params, generation, options.expect),
        None => live(&options),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("det-topo-evo: {problem}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &str) -> Result<Option<Options>, String> {
        parse(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn a_replay_command_parses_back_to_the_same_run() {
        for rules in [Ruleset::V1Legacy, Ruleset::V2WeightFirst] {
            let params = Params { seed: u64::MAX, nodes: 5, candidates: 3, rules };
            let run = Run::replay(params, 77).unwrap();
            let command = run.replay_command();
            let options = parse_line(command.strip_prefix("det-topo-evo ").unwrap()).unwrap().unwrap();
            assert_eq!(options.params, run.params);
            assert_eq!((options.replay, options.expect), (Some(77), Some(run.hash)));
            assert!(replay(options.params, 77, Some(run.hash)).is_ok());
            assert!(replay(options.params, 77, Some(run.hash ^ 1)).is_err());
        }
    }

    #[test]
    fn bad_options_are_refused() {
        for line in [
            "--nodes 1", "--nodes 65", "--nodes x", "--nodes", "--candidates 0", "--speed 0",
            "--speed 1001", "--seed -1", "--expect 0x1", "--rules 0", "--rules 3", "--wat", "12",
        ] {
            assert!(parse_line(line).is_err(), "{line}");
        }
        assert!(parse_line("--help").unwrap().is_none());
    }
}
