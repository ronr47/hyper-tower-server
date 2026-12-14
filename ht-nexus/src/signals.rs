//! Keeps `ht` alive until its command has ended, so that it can clean up after it.

use std::ffi::c_int;
use std::io;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicI32, Ordering::SeqCst};

const SIGHUP: c_int = 1;
const SIGINT: c_int = 2;
const SIGQUIT: c_int = 3;
const SIGTERM: c_int = 15;
const SIG_IGN: usize = 1;

extern "C" {
    fn signal(signum: c_int, handler: usize) -> usize;
    fn kill(pid: c_int, signum: c_int) -> c_int;
}

/// The running command, or 0.
static CHILD: AtomicI32 = AtomicI32::new(0);
/// A signal that still has to be passed on, or 0.
static PENDING: AtomicI32 = AtomicI32::new(0);

/// The terminal sends Ctrl+C to the command as well, so there is nothing to pass on.
extern "C" fn stay(_: c_int) {}

extern "C" fn pass_on(signum: c_int) {
    PENDING.store(signum, SeqCst);
    deliver();
}

fn deliver() {
    let child = CHILD.load(SeqCst);
    if child > 0 {
        let signum = PENDING.swap(0, SeqCst);
        if signum > 0 {
            // SAFETY: a plain system call, which is also allowed in a signal handler.
            unsafe { kill(child, signum) };
        }
    }
}

/// Runs `command` to its end. Signals that would end `ht` end the command instead.
pub fn run(command: &mut Command) -> io::Result<ExitStatus> {
    let stay = stay as extern "C" fn(c_int) as usize;
    let pass_on = pass_on as extern "C" fn(c_int) as usize;
    for (signum, handler) in [
        (SIGINT, stay),
        (SIGQUIT, stay),
        (SIGTERM, pass_on),
        (SIGHUP, pass_on),
    ] {
        // SAFETY: the handlers only use atomics and `kill`. The command does not inherit them.
        unsafe {
            // Whoever started us may want it ignored, as `nohup` does.
            if signal(signum, handler) == SIG_IGN {
                signal(signum, SIG_IGN);
            }
        }
    }
    let mut child = command.spawn()?;
    CHILD.store(child.id() as i32, SeqCst);
    deliver();
    let status = child.wait();
    CHILD.store(0, SeqCst);
    status
}
