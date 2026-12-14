//! Commands that run in the background while their output is read line by line.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Older lines are let go, so that a chatty command cannot fill the memory.
const MAX_LINES: usize = 5_000;
const MAX_LINE_BYTES: usize = 16 * 1024;

#[derive(Default)]
pub struct Output {
    pub lines: VecDeque<String>,
    pub dropped: usize,
    /// The last line, while it has no end yet.
    open: Vec<u8>,
    /// Goes up with every change, so the screen knows when to draw again.
    pub version: u64,
}

impl Output {
    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == b'\n' {
                self.end_line();
            } else {
                self.open.push(b);
                if self.open.len() >= MAX_LINE_BYTES {
                    self.end_line();
                }
            }
        }
        self.version += 1;
    }

    fn end_line(&mut self) {
        let line = clean(&self.open);
        self.open.clear();
        self.lines.push_back(line);
        if self.lines.len() > MAX_LINES {
            self.lines.pop_front();
            self.dropped += 1;
        }
    }

    pub fn open_line(&self) -> Option<String> {
        (!self.open.is_empty()).then(|| clean(&self.open))
    }
}

/// Plain text only. Output may come from anywhere, and must not be able to steer the terminal.
pub fn clean(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    // A progress line is written over itself; only its last state counts.
    let text = text.trim_end_matches('\r');
    let text = text.rsplit('\r').next().unwrap_or_default();
    let mut out = String::new();
    let mut column = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {},
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\t' => {
                let gap = 8 - column % 8;
                out.extend(std::iter::repeat_n(' ', gap));
                column += gap;
            }
            // Invisible marks, including those that turn the reading direction around.
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' => {}
            c if c.is_control() => {}
            c => {
                out.push(c);
                column += 1;
            }
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    /// The exit code, or 128 plus the signal, as in a shell.
    Ended { code: i32, took: Duration },
    NotStarted,
}

pub struct Job {
    child: Option<Child>,
    output: Arc<Mutex<Output>>,
    started: Instant,
    asked_to_stop: bool,
    pub state: State,
}

impl Job {
    pub fn start(program: &str, args: &[String], dir: &Path) -> Self {
        let output = Arc::new(Mutex::new(Output::default()));
        let mut job = Self {
            child: None,
            output: Arc::clone(&output),
            started: Instant::now(),
            asked_to_stop: false,
            state: State::Running,
        };
        match spawn(program, args, dir) {
            Ok((child, mut pipe)) => {
                job.child = Some(child);
                std::thread::spawn(move || {
                    let mut buffer = [0u8; 8192];
                    loop {
                        match pipe.read(&mut buffer) {
                            Ok(0) => break,
                            Ok(n) => lock(&output).feed(&buffer[..n]),
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                            Err(e) => {
                                lock(&output).feed(format!("\nht: lost the output: {e}\n").as_bytes());
                                break;
                            }
                        }
                    }
                });
            }
            Err(e) => {
                lock(&output).feed(format!("ht: cannot start '{program}': {e}\n").as_bytes());
                job.state = State::NotStarted;
            }
        }
        job
    }

    pub fn output(&self) -> MutexGuard<'_, Output> {
        lock(&self.output)
    }

    pub fn running_for(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn is_running(&self) -> bool {
        self.state == State::Running
    }

    /// Looks whether the command has ended.
    pub fn check(&mut self) -> io::Result<()> {
        let Some(child) = self.child.as_mut() else { return Ok(()) };
        if let Some(status) = child.try_wait()? {
            let code = status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
            self.state = State::Ended { code, took: self.started.elapsed() };
            self.child = None;
        }
        Ok(())
    }

    /// Asks the command and everything it started to end. Asking again forces it.
    pub fn stop(&mut self) {
        let signal = if self.asked_to_stop { libc::SIGKILL } else { libc::SIGTERM };
        self.asked_to_stop = true;
        self.signal(signal);
    }

    fn signal(&self, signal: libc::c_int) {
        if let Some(child) = &self.child {
            // SAFETY: a plain system call. The child leads its own group, and its number
            // cannot be used again while we have not collected its exit status.
            unsafe { libc::kill(-(child.id() as i32), signal) };
        }
    }
}

impl Drop for Job {
    /// Nothing keeps running unseen after the screen is gone.
    fn drop(&mut self) {
        self.signal(libc::SIGTERM);
        let asked = Instant::now();
        while self.child.is_some() && asked.elapsed() < Duration::from_secs(2) {
            if self.check().is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.signal(libc::SIGKILL);
        if let Some(mut child) = self.child.take() {
            let _ = child.wait();
        }
    }
}

fn lock(output: &Mutex<Output>) -> MutexGuard<'_, Output> {
    output.lock().unwrap_or_else(PoisonError::into_inner)
}

fn spawn(program: &str, args: &[String], dir: &Path) -> io::Result<(Child, io::PipeReader)> {
    // One pipe for both, so that errors stay in their place between the other lines.
    let (reader, writer) = io::pipe()?;
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(writer.try_clone()?)
        .stderr(writer);
    // SAFETY: setsid is allowed between fork and exec. Without our terminal, a command that
    // wants a password says so, instead of writing over the screen and waiting.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    Ok((command.spawn()?, reader))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Job {
        Job::start("sh", &["-c".into(), script.into()], Path::new("/"))
    }

    fn finish(job: &mut Job) {
        let start = Instant::now();
        while job.is_running() {
            assert!(start.elapsed() < Duration::from_secs(10), "it did not end");
            job.check().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn output_cannot_steer_the_terminal() {
        for (raw, want) in [
            (&b"\x1b[31mred\x1b[0m \x1b[2J\x1b[Hok"[..], "red ok"),
            (b"\x1b]0;title\x07a\x1b]52;c;eA==\x1b\\b", "ab"),
            (b"10%\r50%\r100%\r", "100%"),
            (b"a\tb", "a       b"),
            (b"bad \xff byte\x08\x07", "bad \u{fffd} byte"),
            ("x\u{202e}y\u{9b}z".as_bytes(), "xyz"),
            (b"cut \x1b[3", "cut "),
        ] {
            assert_eq!(clean(raw), want);
        }
    }

    #[test]
    fn keeps_the_newest_lines() {
        let mut out = Output::default();
        for i in 0..MAX_LINES + 3 {
            out.feed(format!("{i}\n").as_bytes());
        }
        out.feed(b"half");
        assert_eq!((out.lines.len(), out.dropped), (MAX_LINES, 3));
        assert_eq!(out.lines[0], "3");
        assert_eq!(out.open_line().as_deref(), Some("half"));
    }

    #[test]
    fn reports_exit_codes_and_failed_starts() {
        let mut job = sh("echo out; echo err >&2; exit 7");
        finish(&mut job);
        assert!(matches!(job.state, State::Ended { code: 7, .. }));
        let start = Instant::now();
        while job.output().lines.len() < 2 {
            assert!(start.elapsed() < Duration::from_secs(10));
        }
        assert_eq!(job.output().lines, ["out", "err"]);

        let job = Job::start("/nonexistent", &[], Path::new("/"));
        assert_eq!(job.state, State::NotStarted);
        assert!(job.output().lines[0].contains("cannot start"));
    }

    #[test]
    fn stops_a_command_and_what_it_started() {
        let pid_of = |job: &Job| {
            let start = Instant::now();
            loop {
                if let Some(pid) = job.output().lines.front() {
                    return pid.parse::<i32>().unwrap();
                }
                assert!(start.elapsed() < Duration::from_secs(10));
            }
        };
        // Gone, or dead and not collected yet.
        let gone = |pid: i32| {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            stat.is_empty() || stat.contains(") Z ")
        };
        let mut job = sh("sleep 60 & echo $!; wait");
        let pid = pid_of(&job);
        job.stop();
        finish(&mut job);
        assert!(matches!(job.state, State::Ended { code: 143, .. }));
        std::thread::sleep(Duration::from_millis(100));
        assert!(gone(pid));

        let job = sh("sleep 60 & echo $!; wait");
        let pid = pid_of(&job);
        drop(job);
        std::thread::sleep(Duration::from_millis(100));
        assert!(gone(pid), "closing left a command behind");
    }
}
