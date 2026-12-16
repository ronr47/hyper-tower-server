//! The terminal dashboard. `draw` turns a view into lines and touches nothing else;
//! `Terminal` is the only part that knows about the real screen and keyboard.

use std::io::{self, Write};
use std::mem::MaybeUninit;
use std::time::Duration;

use crate::run::{Change, History, Stage, View};

// ---------------------------------------------------------------------------
// Lines of styled text
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Plain,
    Strong,
    Quiet,
    /// An entry of the 256-colour palette.
    Color(u8),
}

#[derive(Clone, Default)]
struct Line(Vec<(Ink, String)>);

impl Line {
    fn new(ink: Ink, text: impl Into<String>) -> Self {
        Self::default().add(ink, text)
    }

    fn add(mut self, ink: Ink, text: impl Into<String>) -> Self {
        self.0.push((ink, text.into()));
        self
    }

    /// Every character used here is one column wide.
    fn width(&self) -> usize {
        self.0.iter().map(|(_, text)| text.chars().count()).sum()
    }

    fn pad_to(self, width: usize) -> Self {
        let gap = width.saturating_sub(self.width());
        self.add(Ink::Plain, " ".repeat(gap))
    }

    fn join(mut self, other: Line) -> Self {
        self.0.extend(other.0);
        self
    }

    fn paint(&self, max_width: usize, color: bool) -> String {
        let mut left = max_width;
        let mut out = String::new();
        for (ink, text) in &self.0 {
            let shown: String = text.chars().take(left).collect();
            left -= shown.chars().count();
            match ink {
                Ink::Strong => out += &format!("\x1b[1m{shown}\x1b[0m"),
                Ink::Quiet => out += &format!("\x1b[2m{shown}\x1b[0m"),
                Ink::Color(c) if color => out += &format!("\x1b[38;5;{c}m{shown}\x1b[0m"),
                _ => out += &shown,
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// The picture
// ---------------------------------------------------------------------------

/// Weak to strong. Blue is positive and red is negative, as on the web page.
const POSITIVE: [u8; 4] = [24, 25, 32, 39];
const NEGATIVE: [u8; 4] = [52, 88, 160, 203];
const ACCENT: u8 = 32;
const PANEL_WIDTH: usize = 40;
const CHART_HEIGHT: usize = 4;

/// Thousands separators, because the numbers are read, not parsed.
fn grouped(n: impl Into<i128>) -> String {
    let n: i128 = n.into();
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// Two columns per edge: a coloured block, or a sign and a digit when there is no colour.
fn cell(weight: Option<i32>, color: bool) -> (Ink, String) {
    let Some(weight) = weight else {
        return (Ink::Quiet, "· ".into());
    };
    if color {
        let level = (weight.unsigned_abs() as usize / 250).min(3);
        let arm = if weight < 0 { NEGATIVE } else { POSITIVE };
        (Ink::Color(arm[level]), "██".into())
    } else {
        let sign = if weight < 0 { '-' } else { '+' };
        (Ink::Plain, format!("{sign}{}", (weight.unsigned_abs() / 100).min(9)))
    }
}

fn matrix(view: &View, width: usize, height: usize, color: bool) -> Vec<Line> {
    const LABEL: usize = 8;
    let nodes = view.run.params.nodes;
    let columns = nodes.min(width.saturating_sub(LABEL) / 2);
    let rows = nodes.min(height.saturating_sub(3));

    let mut weights = vec![None; nodes * nodes];
    for e in &view.run.genome.edges {
        weights[e.from * nodes + e.to] = Some(e.weight_milli);
    }

    let header: String = (0..columns).map(|to| format!("{:<2}", to % 10)).collect();
    let mut lines = vec![Line::new(Ink::Quiet, format!("{:LABEL$}{header}", "     to"))];
    for from in 0..rows {
        let label = if from == 0 { "from" } else { "" };
        let mut line = Line::new(Ink::Quiet, format!("{label:<4}{from:>3} "));
        for to in 0..columns {
            let (ink, text) = cell(weights[from * nodes + to], color);
            line = line.add(ink, text);
        }
        lines.push(line);
    }
    if rows < nodes || columns < nodes {
        let note = format!("{:LABEL$}showing {rows} × {columns} of {nodes} × {nodes}", "");
        lines.push(Line::new(Ink::Quiet, note));
    } else if color {
        let mut key = Line::new(Ink::Quiet, format!("{:LABEL$}-1000 ", ""));
        for c in NEGATIVE.into_iter().rev().chain(POSITIVE) {
            key = key.add(Ink::Color(c), "█");
        }
        lines.push(key.add(Ink::Quiet, " +1000"));
    }
    lines
}

/// The whole run, drawn on the fixed scale from zero to the ceiling.
fn chart(history: &History, ceiling: i64, width: usize) -> Vec<Line> {
    const STEPS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let points = &history.points;
    let drawn = points.len().min(width);
    let heights: Vec<usize> = (0..drawn)
        .map(|x| {
            let point = points[((x + 1) * points.len() / drawn) - 1].max(0) as usize;
            point * CHART_HEIGHT * 8 / ceiling.max(1) as usize
        })
        .collect();
    (0..CHART_HEIGHT)
        .rev()
        .map(|row| {
            let bar = heights.iter().map(|h| STEPS[h.saturating_sub(row * 8).min(8)]).collect::<String>();
            Line::new(Ink::Color(ACCENT), bar)
        })
        .collect()
}

fn describe(change: &Change) -> String {
    let weight = |w: Option<i32>| w.map_or("none".to_owned(), |w| format!("{w:+}"));
    format!(
        "#{:<8} {:>2} → {:<2}  {} → {}",
        change.generation, change.from, change.to, weight(change.before), weight(change.after)
    )
}

fn panel(view: &View, width: usize) -> Vec<Line> {
    let run = &view.run;
    let fact = |name: &str, value: String| {
        Line::new(Ink::Quiet, format!("{name:<13}")).add(Ink::Plain, value)
    };
    let mut lines = vec![Line::new(Ink::Quiet, "score since generation 0")];
    lines.extend(chart(&run.history, run.ceiling, width));
    lines.extend([
        Line::default(),
        fact("generation", grouped(run.generation)),
        fact("accepted", grouped(run.accepted)),
        fact("last change", format!("{} generations ago", grouped(run.since_last_change()))),
        fact("edges", format!("{} of {}", run.genome.edges.len(), run.edge_limit())),
        fact("nodes reached", format!(" {} of {}", run.nodes_reached, run.params.nodes)),
        Line::default(),
    ]);
    lines.extend(run.changes.newest_first().take(4).enumerate().map(|(i, change)| {
        Line::new(if i == 0 { Ink::Plain } else { Ink::Quiet }, describe(change))
    }));
    lines
}

fn title(view: &View, url: &str, width: usize) -> Line {
    let state = match view.phase() {
        "finished" => "■ finished: maximum reached".to_owned(),
        "paused" => "‖ paused".to_owned(),
        _ => match view.measured_speed {
            Some(real) => format!("▶ running at {}/s (measured {real:.0})", view.speed),
            None => format!("▶ running at {}/s", view.speed),
        },
    };
    let left = Line::new(Ink::Strong, "det-topo-evo").add(Ink::Plain, format!("  {state}"));
    if left.width() + 2 + url.len() > width {
        return left;
    }
    left.pad_to(width - url.len()).add(Ink::Quiet, url)
}

fn progress(view: &View, width: usize) -> Line {
    let run = &view.run;
    let score = format!("{} of {}  ", grouped(run.score), grouped(run.ceiling));
    let percent = format!("  {:.1}% of maximum", run.percent_of_ceiling());
    let bar = width.saturating_sub(score.len() + percent.len()).min(60);
    let filled = (run.score.max(0) as usize * bar) / run.ceiling.max(1) as usize;
    Line::new(Ink::Strong, score)
        .add(Ink::Color(ACCENT), "█".repeat(filled))
        .add(Ink::Quiet, "░".repeat(bar - filled))
        .add(Ink::Plain, percent)
}

fn receipt(view: &View, width: usize) -> Vec<Line> {
    let mut lines = vec![Line::new(Ink::Quiet, "replay this exact state with")];
    let mut current = String::new();
    for word in view.run.replay_command().split(" --") {
        let word = if current.is_empty() && lines.len() == 1 { word.to_owned() } else { format!("--{word}") };
        if !current.is_empty() && current.len() + 1 + word.len() + 2 > width {
            lines.push(Line::new(Ink::Plain, format!("{current} \\")));
            current = format!("  {word}");
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current += &word;
        }
    }
    lines.push(Line::new(Ink::Plain, current));
    lines
}

/// Draws at most `rows` lines of at most `columns` characters. The header and keys always
/// survive; the middle gives way first.
fn draw(view: &View, url: &str, columns: usize, rows: usize, color: bool) -> Vec<String> {
    const MARGIN: usize = 1;
    let width = columns.saturating_sub(2 * MARGIN);

    let mut top = vec![title(view, url, width), progress(view, width), Line::default()];
    let mut bottom = vec![Line::default()];
    bottom.extend(receipt(view, width));
    bottom.push(Line::new(Ink::Quiet, "space pause   s step   +/- speed   q quit"));

    if rows < 12 {
        bottom.drain(..bottom.len() - 1);
    }
    let middle_rows = rows.saturating_sub(top.len() + bottom.len());

    let side_by_side = width >= 8 + 2 * 8 + 3 + PANEL_WIDTH;
    let mut middle = if side_by_side {
        let grid = matrix(view, width - PANEL_WIDTH - 3, middle_rows, color);
        let grid_width = grid.iter().map(Line::width).max().unwrap_or(0) + 3;
        let panel = panel(view, PANEL_WIDTH);
        (0..grid.len().max(panel.len()))
            .map(|i| {
                let left = grid.get(i).cloned().unwrap_or_default().pad_to(grid_width);
                left.join(panel.get(i).cloned().unwrap_or_default())
            })
            .collect()
    } else {
        let mut stacked = matrix(view, width, middle_rows, color);
        stacked.push(Line::default());
        stacked.extend(panel(view, width));
        stacked
    };
    middle.truncate(middle_rows);

    top.append(&mut middle);
    let gap = rows.saturating_sub(top.len() + bottom.len());
    // Keep the foot near the content on tall screens instead of pinning it far below.
    top.extend(std::iter::repeat_n(Line::default(), gap.min(1)));
    top.append(&mut bottom);
    // On a tiny screen, the last line is still the keys.
    while top.len() > rows.max(1) {
        top.remove(top.len().saturating_sub(2));
    }
    top.iter().map(|l| format!("{}{}", " ".repeat(MARGIN.min(columns)), l.paint(width, color))).collect()
}

// ---------------------------------------------------------------------------
// The real terminal
// ---------------------------------------------------------------------------

/// Puts the terminal back on drop, which includes errors and panics.
struct Terminal {
    original: libc::termios,
}

enum Input {
    Key(u8),
    Nothing,
    Closed,
}

impl Terminal {
    fn open() -> io::Result<Self> {
        let mut original = MaybeUninit::<libc::termios>::uninit();
        // SAFETY: tcgetattr fills the struct when it returns 0.
        let original = unsafe {
            if libc::tcgetattr(libc::STDIN_FILENO, original.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            original.assume_init()
        };
        let mut raw = original;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        // Ctrl-C still works as a signal. Ctrl-Z would leave the shell with a broken screen.
        raw.c_cc[libc::VSUSP] = libc::_POSIX_VDISABLE;
        // SAFETY: `raw` is a valid termios.
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let terminal = Self { original };
        let mut out = io::stdout();
        out.write_all(b"\x1b[?1049h\x1b[?25l")?;
        out.flush()?;
        Ok(terminal)
    }

    fn size(&self) -> (usize, usize) {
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

    fn show(&self, lines: &[String]) -> io::Result<()> {
        // The 2026 marks make terminals that know them swap the frame in one go.
        let frame = format!("\x1b[?2026h\x1b[H{}\x1b[K\x1b[J\x1b[?2026l", lines.join("\x1b[K\r\n"));
        let mut out = io::stdout().lock();
        out.write_all(frame.as_bytes())?;
        out.flush()
    }

    fn wait_for_key(&self, patience: Duration) -> io::Result<Input> {
        let mut stdin = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
        let interrupted = |e: io::Error| match e.kind() {
            io::ErrorKind::Interrupted => Ok(Input::Nothing),
            _ => Err(e),
        };
        // SAFETY: one valid pollfd, then a one-byte buffer.
        unsafe {
            match libc::poll(&mut stdin, 1, patience.as_millis() as libc::c_int) {
                0 => return Ok(Input::Nothing),
                n if n < 0 => return interrupted(io::Error::last_os_error()),
                _ => {}
            }
            let mut key = 0u8;
            match libc::read(libc::STDIN_FILENO, (&mut key as *mut u8).cast(), 1) {
                1 => Ok(Input::Key(key)),
                0 => Ok(Input::Closed),
                _ => interrupted(io::Error::last_os_error()),
            }
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let mut out = io::stdout();
        // If the screen is already gone there is nobody left to tell.
        let _ = out.write_all(b"\x1b[?25h\x1b[?1049l").and_then(|()| out.flush());
        // SAFETY: `original` came from tcgetattr.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.original) };
    }
}

/// Shows the run until the user quits or `should_stop` says so.
pub fn watch(stage: &Stage, url: &str, color: bool, should_stop: impl Fn() -> bool) -> io::Result<()> {
    const FRAME: Duration = Duration::from_millis(50);
    let terminal = Terminal::open()?;
    let mut shown = (Vec::new(), (0, 0));
    while !should_stop() {
        let (columns, rows) = terminal.size();
        let next = (draw(&stage.view(), url, columns, rows, color), (columns, rows));
        if next != shown {
            terminal.show(&next.0)?;
            shown = next;
        }
        match terminal.wait_for_key(FRAME)? {
            Input::Key(b' ') => stage.toggle_pause(),
            Input::Key(b's') => stage.single_step(),
            Input::Key(b'+' | b'=') => stage.faster(),
            Input::Key(b'-') => stage.slower(),
            Input::Key(b'q') | Input::Closed => break,
            Input::Key(_) | Input::Nothing => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::{tests::PARAMS, Params, Run};

    const URL: &str = "http://127.0.0.1:9177";

    fn view(params: Params, generation: u64) -> View {
        Stage::new(&Run::replay(params, generation).unwrap(), 20).view()
    }

    fn plain(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                let mut parts = line.split('\x1b');
                let first = parts.next().unwrap_or_default().to_owned();
                parts.fold(first, |text, part| text + part.split_once('m').unwrap().1)
            })
            .collect()
    }

    #[test]
    fn every_size_fits_and_keeps_the_keys() {
        for params in [PARAMS, Params { nodes: 2, ..PARAMS }, Params { nodes: 64, ..PARAMS }] {
            for generation in [0, 1, 40] {
                let view = view(params, generation);
                for columns in (1..140).step_by(7) {
                    for rows in 1..50 {
                        let lines = plain(&draw(&view, URL, columns, rows, true));
                        assert!(lines.len() <= rows, "{columns} × {rows}: {} lines", lines.len());
                        assert!(lines.iter().all(|l| l.chars().count() <= columns), "{columns} × {rows}");
                        if columns > 50 {
                            assert!(lines.last().unwrap().contains("q quit"), "{columns} × {rows}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_screen_shows_the_truth() {
        let view = view(PARAMS, 500);
        let text = plain(&draw(&view, URL, 100, 40, true)).join("\n");
        for part in ["11,644 of 12,900", "90.2% of maximum", "130 of 132", "12 of 12", URL, "--replay 500"] {
            assert!(text.contains(part), "{part} is missing from:\n{text}");
        }
        let joined = text.replace("\\\n", "").split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(joined.contains(&view.run.replay_command()), "{joined}");
    }

    #[test]
    fn cells_carry_sign_and_strength_without_colour() {
        for (weight, want) in [(Some(1000), "+9"), (Some(-250), "-2"), (Some(0), "+0"), (None, "· ")] {
            assert_eq!(cell(weight, false).1, want);
        }
        let shown = draw(&view(PARAMS, 100), URL, 100, 40, false).join("");
        assert!(!shown.contains("38;5"));
    }

    #[test]
    fn numbers_are_grouped() {
        for (n, want) in [(0, "0"), (999, "999"), (1000, "1,000"), (-1234567, "-1,234,567")] {
            assert_eq!(grouped(n), want);
        }
    }
}
