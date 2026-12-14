//! Runs the real program in a new folder for every test.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

struct Project(PathBuf);

impl Project {
    fn new(name: &str, hyperfile: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ht-qbuild-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let project = Self(dir);
        project.write("Hyperfile", hyperfile);
        project
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.join(file)).unwrap_or_default()
    }

    fn build(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ht-qbuild")).current_dir(&self.0).output().unwrap()
    }

    fn build_ok(&self) -> String {
        let out = self.build();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn independent_jobs_run_at_the_same_time_on_all_cores() {
    let p = Project::new(
        "parallel",
        "node a\ncmd: sleep 1; grep Cpus_allowed: /proc/self/status > cores\nnode b\ncmd: sleep 1\n",
    );
    if std::thread::available_parallelism().unwrap().get() < 2 {
        return;
    }
    let began = Instant::now();
    p.build_ok();
    assert!(began.elapsed() < Duration::from_millis(1900), "{:?}", began.elapsed());
    let ours = fs::read_to_string("/proc/self/status").unwrap();
    assert!(ours.contains(p.read("cores").trim()));
}

const CHAIN: &str = "node gen\nin: in\nout: out\ncmd: cut -c1 in > out; echo x >> gen.log\n\
                     node use\ndeps: gen\ncmd: echo x >> use.log\n";

#[test]
fn work_is_skipped_only_while_nothing_relevant_changed() {
    let p = Project::new("cache", CHAIN);
    let runs = || (p.read("gen.log").len() / 2, p.read("use.log").len() / 2);
    p.write("in", "a1");
    p.build_ok();
    assert_eq!(runs(), (1, 1));
    assert!(p.build_ok().contains("2/2 cached"));
    assert_eq!(runs(), (1, 1));
    // The output stays the same, so `use` has nothing to do.
    p.write("in", "a2");
    p.build_ok();
    assert_eq!(runs(), (2, 1));
    p.write("in", "b");
    p.build_ok();
    assert_eq!(runs(), (3, 2));
    // Outputs that were edited or deleted are made again.
    p.write("out", "edited");
    p.build_ok();
    assert_eq!((p.read("out").as_str(), runs()), ("b\n", (4, 2)));
    fs::remove_file(p.0.join("out")).unwrap();
    p.build_ok();
    assert_eq!((p.read("out").as_str(), runs()), ("b\n", (5, 2)));
}

#[test]
fn a_failure_shows_the_output_and_keeps_what_was_built() {
    let p = Project::new(
        "failure",
        "node ok\ncmd: echo x >> ok.log\nnode bad\ndeps: ok\ncmd: echo line 42; echo why >&2; exit 1\n\
         node after\ndeps: bad\ncmd: touch after\n",
    );
    for _ in 0..2 {
        let out = p.build();
        let log = String::from_utf8(out.stderr).unwrap();
        assert!(!out.status.success() && log.contains("line 42") && log.contains("why"), "{log}");
    }
    assert_eq!(p.read("ok.log"), "x\n");
    assert!(!p.0.join("after").exists());
}

#[test]
fn bad_manifests_are_refused() {
    for (i, text) in [
        "", "cmd: true\n", "node a\n", "node a\ncmd: true\nnode a\ncmd: true\n", "node a\nwat: 1\ncmd: true\n",
        "node a\ndeps: b\ncmd: true\n", "node a\ndeps: b\ncmd: true\nnode b\ndeps: a\ncmd: true\n",
        "node a\nin: missing\ncmd: true\n", "node a\nout: missing\ncmd: true\n",
    ]
    .iter()
    .enumerate()
    {
        assert!(!Project::new(&format!("bad{i}"), text).build().status.success(), "{text:?}");
    }
}
