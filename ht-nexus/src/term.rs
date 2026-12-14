//! The real terminal: the full screen, the keyboard and the mouse.

use std::io::{self, IsTerminal, Write};
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

#[derive(Debug, PartialEq)]
pub enum Event {
    Char(char),
    Enter,
    Backspace,
    Escape,
    Interrupt,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    /// Column and row, counted from 0.
    Click(usize, usize),
    WheelUp(usize, usize),
    WheelDown(usize, usize),
    Paste(String),
}

/// Takes whole events from the front of `bytes` and leaves an unfinished one there.
/// `complete` says that nothing more is coming, so a lone Escape is the key itself.
pub fn parse(bytes: &mut Vec<u8>, complete: bool) -> Vec<Event> {
    let mut events = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match next(&bytes[at..]) {
            Some((used, event)) => {
                at += used;
                events.extend(event);
            }
            None if complete => {
                if bytes[at] == 0x1b {
                    events.push(Event::Escape);
                }
                at += 1;
            }
            None => break,
        }
    }
    bytes.drain(..at);
    events
}

/// One event and its length. `None` means that it is not complete.
fn next(bytes: &[u8]) -> Option<(usize, Option<Event>)> {
    let one = |event| Some((1, event));
    match bytes[0] {
        b'\r' | b'\n' => one(Some(Event::Enter)),
        0x7f | 0x08 => one(Some(Event::Backspace)),
        0x03 => one(Some(Event::Interrupt)),
        0x1b => match *bytes.get(1)? {
            b'[' => sequence(bytes),
            b'O' => Some((3, arrow(*bytes.get(2)?))),
            _ => one(Some(Event::Escape)),
        },
        0..=0x1f => one(None),
        first => {
            let length = match first {
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => 1,
            };
            let text = std::str::from_utf8(bytes.get(..length)?);
            match text.ok().and_then(|t| t.chars().next()) {
                Some(c) => Some((length, (!c.is_control()).then_some(Event::Char(c)))),
                None => one(None),
            }
        }
    }
}

fn arrow(letter: u8) -> Option<Event> {
    match letter {
        b'A' => Some(Event::Up),
        b'B' => Some(Event::Down),
        b'H' => Some(Event::Home),
        b'F' => Some(Event::End),
        _ => None,
    }
}

fn sequence(bytes: &[u8]) -> Option<(usize, Option<Event>)> {
    const PASTE_END: &[u8] = b"\x1b[201~";
    let end = 2 + bytes[2..].iter().position(|b| (b'@'..=b'~').contains(b))?;
    let (body, length) = (&bytes[2..end], end + 1);
    let event = match (body, bytes[end]) {
        (b"200", b'~') => {
            let size = bytes[length..].windows(PASTE_END.len()).position(|w| w == PASTE_END)?;
            let text = String::from_utf8_lossy(&bytes[length..length + size]).into_owned();
            return Some((length + size + PASTE_END.len(), Some(Event::Paste(text))));
        }
        (b"5", b'~') => Some(Event::PageUp),
        (b"6", b'~') => Some(Event::PageDown),
        (b"1" | b"7", b'~') => Some(Event::Home),
        (b"4" | b"8", b'~') => Some(Event::End),
        ([b'<', mouse @ ..], b'M') => {
            let text = String::from_utf8_lossy(mouse);
            let n: Vec<usize> = text.split(';').filter_map(|v| v.parse().ok()).collect();
            match n[..] {
                [0, x, y] => Some(Event::Click(x.saturating_sub(1), y.saturating_sub(1))),
                [64, x, y] => Some(Event::WheelUp(x.saturating_sub(1), y.saturating_sub(1))),
                [65, x, y] => Some(Event::WheelDown(x.saturating_sub(1), y.saturating_sub(1))),
                _ => None,
            }
        }
        (b"", letter) => arrow(letter),
        _ => None,
    };
    Some((length, event))
}

static ENDED: AtomicBool = AtomicBool::new(false);

extern "C" fn end(_: libc::c_int) {
    ENDED.store(true, SeqCst);
}

/// Puts the terminal back on drop, which includes errors and panics.
pub struct Terminal {
    original: libc::termios,
    unread: Vec<u8>,
}

impl Terminal {
    pub fn open() -> io::Result<Self> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err(io::Error::other("the screen needs a terminal"));
        }
        let mut original = MaybeUninit::<libc::termios>::uninit();
        // SAFETY: tcgetattr fills the struct when it returns 0.
        let original = unsafe {
            if libc::tcgetattr(libc::STDIN_FILENO, original.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            original.assume_init()
        };
        let handler = end as extern "C" fn(libc::c_int) as libc::sighandler_t;
        for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            // SAFETY: the handler only sets an atomic.
            unsafe { libc::signal(signal, handler) };
        }
        let mut raw = original;
        // Ctrl+C arrives as a key, so that running commands can be asked about first.
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
        raw.c_iflag &= !(libc::IXON | libc::ICRNL);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        // SAFETY: `raw` is a valid termios.
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let terminal = Self { original, unread: Vec::new() };
        // Own screen, no cursor, no line wrap, mouse clicks and wheel, marked pastes.
        write(b"\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1006h\x1b[?2004h")?;
        Ok(terminal)
    }

    pub fn size(&self) -> (usize, usize) {
        // SAFETY: winsize is plain integers, so zero is valid, and TIOCGWINSZ only writes to it.
        let size = unsafe {
            let mut size: libc::winsize = std::mem::zeroed();
            if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) != 0 {
                return (80, 24);
            }
            size
        };
        // Some pseudo-terminals report 0 × 0.
        if size.ws_col == 0 || size.ws_row == 0 {
            return (80, 24);
        }
        (size.ws_col.into(), size.ws_row.into())
    }

    pub fn show(&self, lines: &[String]) -> io::Result<()> {
        // The 2026 marks make terminals that know them swap the frame in one go.
        let frame = format!("\x1b[?2026h\x1b[H{}\x1b[K\x1b[J\x1b[?2026l", lines.join("\x1b[K\r\n"));
        write(frame.as_bytes())
    }

    /// What the user did, or `None` when the terminal is gone or we were asked to end.
    pub fn events(&mut self, patience: Duration) -> io::Result<Option<Vec<Event>>> {
        let mut wait = patience;
        loop {
            if ENDED.load(SeqCst) {
                return Ok(None);
            }
            let mut stdin = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
            let mut buffer = [0u8; 4096];
            // SAFETY: one valid pollfd, then a buffer of the given size.
            let got = unsafe {
                match libc::poll(&mut stdin, 1, wait.as_millis() as libc::c_int) {
                    0 => return Ok(Some(parse(&mut self.unread, true))),
                    n if n < 0 => -1,
                    _ => libc::read(libc::STDIN_FILENO, buffer.as_mut_ptr().cast(), buffer.len()),
                }
            };
            match got {
                0 => return Ok(None),
                n if n < 0 => {
                    let e = io::Error::last_os_error();
                    if e.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    // The window was closed.
                    return if e.raw_os_error() == Some(libc::EIO) { Ok(None) } else { Err(e) };
                }
                n => self.unread.extend_from_slice(&buffer[..n as usize]),
            }
            let events = parse(&mut self.unread, false);
            if !events.is_empty() {
                return Ok(Some(events));
            }
            // The rest of a key arrives at once, if there is any.
            wait = Duration::from_millis(30);
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // If the screen is already gone there is nobody left to tell.
        let _ = write(b"\x1b[?2004l\x1b[?1006l\x1b[?1000l\x1b[?7h\x1b[?25h\x1b[?1049l");
        // SAFETY: `original` came from tcgetattr.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.original) };
    }
}

fn write(bytes: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(bytes)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_keys_mouse_and_pastes() {
        let mut bytes = "q\x1b[A\x1bOB\x1b[5~\r\x7fé\x1b[<0;10;5M\x1b[<0;10;5m\x1b[<65;1;1M\x1b[200~rm x\n\x1b[201~\x1b[1;5C"
            .as_bytes()
            .to_vec();
        use Event::*;
        assert_eq!(
            parse(&mut bytes, false),
            [Char('q'), Up, Down, PageUp, Enter, Backspace, Char('é'), Click(9, 4), WheelDown(0, 0), Paste("rm x\n".into())]
        );
        assert!(bytes.is_empty());
    }

    #[test]
    fn waits_for_the_rest_of_a_key() {
        let whole = "\x1b[<0;10;5M".as_bytes();
        for cut in 1..whole.len() {
            let mut bytes = whole[..cut].to_vec();
            assert_eq!(parse(&mut bytes, false), []);
            bytes.extend(&whole[cut..]);
            assert_eq!(parse(&mut bytes, false), [Event::Click(9, 4)]);
        }
        let mut lone = vec![0x1b];
        assert_eq!(parse(&mut lone, false), []);
        assert_eq!(parse(&mut lone, true), [Event::Escape]);
    }

    #[test]
    fn survives_any_bytes() {
        let mut seed = 1u32;
        for _ in 0..20_000 {
            let mut bytes: Vec<u8> = (0..12)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let b = (seed >> 24) as u8;
                    if b < 90 { b"\x1b[<;0M~O2"[b as usize % 9] } else { b }
                })
                .collect();
            parse(&mut bytes, false);
            parse(&mut bytes, true);
            assert!(bytes.is_empty());
        }
    }
}
