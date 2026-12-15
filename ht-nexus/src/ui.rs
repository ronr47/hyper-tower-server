//! `ht ui`: the tools as a list, their output beside it, and live numbers above.
//! `App` holds the state and `draw` turns it into lines; only `run` touches the terminal.

use std::env;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::jobs::{clean, Job, State};
use crate::meters::Meters;
use crate::term::{Event, Terminal};

struct Entry {
    name: String,
    about: &'static str,
    program: String,
    args: Vec<String>,
    job: Option<Job>,
    /// The first row on screen, or `None` to follow the newest output.
    top: Option<usize>,
    /// Tables are cut at the edge and read from the top. Logs are wrapped and followed.
    table: bool,
}

impl Entry {
    fn new(name: &str, about: &'static str, program: &str, args: &[&str]) -> Self {
        Self {
            name: name.into(),
            about,
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            job: None,
            top: None,
            table: false,
        }
    }

    fn table(mut self) -> Self {
        self.table = true;
        self
    }

    fn is_running(&self) -> bool {
        self.job.as_ref().is_some_and(Job::is_running)
    }

    fn start(&mut self, dir: &Path) {
        if !self.is_running() {
            self.top = self.table.then_some(0);
            self.job = Some(Job::start(&self.program, &self.args, dir));
        }
    }
}

fn tools(ht: &str) -> Vec<Entry> {
    vec![
        Entry::new("Health check", "Checks that every tool, key and folder is in place.", "ht-ops", &["preflight"]).table(),
        Entry::new("Network check", "Lists outgoing connections and flags unknown programs.", "ht-sentry", &["--once"]).table(),
        Entry::new("Build", "Builds what changed since the last time.", ht, &["build"]),
        Entry::new("Tests", "Runs the tests of det-topo-evo.", ht, &["test"]),
        Entry::new("App size", "Shows what takes up room in the built program.", ht, &["forge"]).table(),
        Entry::new("Solver", "Solves a random 1,024-spin puzzle.", "ht-qoracle", &[]).table(),
        Entry::new("Git changes", "Shows files that are not committed yet.", "git", &["status", "--short", "--branch"]).table(),
        Entry::new("Git history", "Shows the last 30 commits.", "git", &["log", "--oneline", "--decorate", "-30"]).table(),
    ]
}

enum Mode {
    Browse,
    Typing(String),
    ConfirmQuit,
}

struct App {
    host: String,
    dir: PathBuf,
    entries: Vec<Entry>,
    selected: usize,
    mode: Mode,
    meters: Meters,
    size: (usize, usize),
    done: bool,
}

// ---------------------------------------------------------------------------
// What keys do
// ---------------------------------------------------------------------------

impl App {
    fn handle(&mut self, event: Event) {
        match &mut self.mode {
            Mode::Typing(text) => match event {
                Event::Char(c) => text.push(c),
                // A pasted line break must not start anything.
                Event::Paste(pasted) => text.push_str(&clean(pasted.replace(['\r', '\n'], " ").as_bytes())),
                Event::Backspace => {
                    text.pop();
                }
                Event::Escape | Event::Interrupt => self.mode = Mode::Browse,
                Event::Enter => {
                    let command = text.trim().to_owned();
                    self.mode = Mode::Browse;
                    if !command.is_empty() {
                        self.run_command(command);
                    }
                }
                _ => {}
            },
            Mode::ConfirmQuit => match event {
                Event::Char('y' | 'Y') => self.done = true,
                // The screen may have been asked to close for good reason; twice is clear.
                Event::Interrupt => self.done = true,
                Event::Char(_) | Event::Escape | Event::Enter => self.mode = Mode::Browse,
                _ => {}
            },
            Mode::Browse => self.browse(event),
        }
    }

    fn browse(&mut self, event: Event) {
        let page = self.layout().output_rows.saturating_sub(2).max(1) as isize;
        match event {
            Event::Char('q') | Event::Interrupt => {
                if self.running() > 0 {
                    self.mode = Mode::ConfirmQuit;
                } else {
                    self.done = true;
                }
            }
            Event::Up | Event::Char('k') => self.selected = self.selected.saturating_sub(1),
            Event::Down | Event::Char('j') => self.selected = (self.selected + 1).min(self.entries.len() - 1),
            Event::Enter | Event::Char(' ') => self.entries[self.selected].start(&self.dir),
            Event::Char('x') => {
                if let Some(job) = &mut self.entries[self.selected].job {
                    job.stop();
                }
            }
            Event::Char(':') => self.mode = Mode::Typing(String::new()),
            Event::Char('w') => {
                let entry = &mut self.entries[self.selected];
                entry.table = !entry.table;
            }
            Event::PageUp => self.scroll(-page),
            Event::PageDown => self.scroll(page),
            Event::Home => self.scroll(isize::MIN / 2),
            Event::End => self.scroll(isize::MAX / 2),
            Event::Click(x, y) => {
                if let Some(index) = self.entry_at(x, y) {
                    // The first click chooses, the next one runs.
                    if index == self.selected {
                        self.entries[index].start(&self.dir);
                    }
                    self.selected = index;
                }
            }
            Event::WheelUp(..) => self.scroll(-3),
            Event::WheelDown(..) => self.scroll(3),
            _ => {}
        }
    }

    /// Each typed command gets its own place in the list, and keeps it.
    fn run_command(&mut self, command: String) {
        let same = |e: &Entry| e.program == "sh" && e.args.get(1) == Some(&command);
        self.selected = self.entries.iter().position(same).unwrap_or_else(|| {
            self.entries.push(Entry::new(&format!("$ {command}"), "A command you typed.", "sh", &["-c", &command]));
            self.entries.len() - 1
        });
        self.entries[self.selected].start(&self.dir);
    }

    fn scroll(&mut self, by: isize) {
        let layout = self.layout();
        let total = self.output(layout.output_width).len();
        let last = total.saturating_sub(layout.output_rows);
        let entry = &mut self.entries[self.selected];
        let top = entry.top.unwrap_or(last).min(last) as isize;
        let top = top.saturating_add(by).clamp(0, last as isize) as usize;
        entry.top = (top < last).then_some(top);
    }

    fn running(&self) -> usize {
        self.entries.iter().filter(|e| e.is_running()).count()
    }
}

// ---------------------------------------------------------------------------
// The picture
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Plain,
    Strong,
    Quiet,
    Accent,
    Good,
    Warn,
    Bad,
    Selected,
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

    fn join(mut self, other: Line) -> Self {
        self.0.extend(other.0);
        self
    }

    fn width(&self) -> usize {
        self.0.iter().map(|(_, text)| text.chars().count()).sum()
    }

    /// Exactly `width` characters.
    fn fit(mut self, width: usize) -> Self {
        let mut left = width;
        for (_, text) in &mut self.0 {
            *text = text.chars().take(left).collect();
            left -= text.chars().count();
        }
        self.add(Ink::Plain, " ".repeat(left))
    }

    fn paint(&self, color: bool) -> String {
        let mut out = String::new();
        for (ink, text) in &self.0 {
            let code = match ink {
                Ink::Plain => "",
                Ink::Strong => "1",
                Ink::Quiet => "2",
                Ink::Selected => "7",
                _ if !color => "",
                Ink::Accent => "38;5;39",
                Ink::Good => "38;5;41",
                Ink::Warn => "38;5;214",
                Ink::Bad => "38;5;203",
            };
            if code.is_empty() {
                out += text;
            } else {
                out += &format!("\x1b[{code}m{text}\x1b[0m");
            }
        }
        out
    }
}

/// Where things are. Drawing and clicking both ask here, so they cannot disagree.
struct Layout {
    side_by_side: bool,
    menu_width: usize,
    menu_rows: usize,
    output_width: usize,
    output_rows: usize,
}

/// Title, meters and a line.
const HEAD: usize = 3;
/// A line and the keys.
const FOOT: usize = 2;
/// The name of the chosen tool, and what it runs.
const PANE_HEAD: usize = 2;
const MENU_WIDTH: usize = 26;

const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

fn bars(shares: impl Iterator<Item = f64>) -> String {
    shares.map(|s| BARS[((s * 8.0) as usize).min(7)]).collect()
}

fn heat(share: f64) -> Ink {
    match share {
        s if s >= 0.9 => Ink::Bad,
        s if s >= 0.7 => Ink::Warn,
        _ => Ink::Accent,
    }
}

fn rate(bytes: f64) -> String {
    match bytes {
        b if b >= 1e6 => format!("{:.1} MB/s", b / 1e6),
        b => format!("{:.0} KB/s", b / 1e3),
    }
}

fn seconds(time: Duration) -> String {
    match time.as_secs() {
        s if s >= 60 => format!("{}m{:02}s", s / 60, s % 60),
        _ => format!("{:.1}s", time.as_secs_f64()),
    }
}

/// Colour only helps to find a line; the words always say the same.
fn tint(line: &str) -> Ink {
    let has = |words: &[&str]| words.iter().any(|w| line.contains(w));
    if has(&["[✗]", "FAILED", "panicked", "fatal:"]) || line.starts_with("error") || line.starts_with("ht: cannot") {
        Ink::Bad
    } else if line.trim_start().starts_with("warning") || has(&["[!]"]) {
        Ink::Warn
    } else if has(&["[✓]", "test result: ok"]) || line.ends_with("... ok") {
        Ink::Good
    } else if line.starts_with("-----") {
        Ink::Quiet
    } else {
        Ink::Plain
    }
}

impl App {
    fn layout(&self) -> Layout {
        let (columns, rows) = self.size;
        let middle = rows.saturating_sub(HEAD + FOOT);
        let side_by_side = columns >= 70;
        if side_by_side {
            Layout {
                side_by_side,
                menu_width: MENU_WIDTH,
                menu_rows: middle,
                output_width: columns - MENU_WIDTH - 3,
                output_rows: middle.saturating_sub(PANE_HEAD),
            }
        } else {
            let menu_rows = self.entries.len().min(middle / 2);
            Layout {
                side_by_side,
                menu_width: columns,
                menu_rows,
                output_width: columns.max(1),
                output_rows: middle.saturating_sub(menu_rows + 1 + PANE_HEAD),
            }
        }
    }

    /// The first entry on screen, when the list is longer than its space.
    fn first_entry(&self, menu_rows: usize) -> usize {
        (self.selected + 1).saturating_sub(menu_rows)
    }

    fn entry_at(&self, x: usize, y: usize) -> Option<usize> {
        let layout = self.layout();
        let row = y.checked_sub(HEAD).filter(|r| *r < layout.menu_rows && x < layout.menu_width)?;
        Some(row + self.first_entry(layout.menu_rows)).filter(|i| *i < self.entries.len())
    }

    fn head(&self, width: usize) -> [Line; 2] {
        let mut title = Line::new(Ink::Strong, " HT ").add(Ink::Plain, format!(" {}", self.host));
        if self.running() > 0 {
            title = title.add(Ink::Accent, format!("   {} running", self.running()));
        }
        let m = &self.meters;
        let average = m.average();
        let mut items = vec![Line::new(Ink::Quiet, " CPU ")
            .add(Ink::Accent, bars(m.history.iter().copied()))
            .add(heat(average), format!(" {:>3.0}%", average * 100.0))];
        if m.ram_total_gb > 0.0 {
            let share = m.ram_used_gb / m.ram_total_gb;
            let filled = ((share * 10.0).round() as usize).min(10);
            items.push(
                Line::new(Ink::Quiet, "RAM ")
                    .add(heat(share), "█".repeat(filled))
                    .add(Ink::Quiet, "░".repeat(10 - filled))
                    .add(Ink::Plain, format!(" {:.0} of {:.0} GB", m.ram_used_gb, m.ram_total_gb)),
            );
        }
        if let Some(percent) = m.battery {
            let ink = if percent <= 20 { Ink::Bad } else { Ink::Plain };
            items.push(Line::new(Ink::Quiet, "battery ").add(ink, format!("{percent}%")));
        }
        let mut cores = Line::new(Ink::Quiet, "cores ");
        for share in &m.cores {
            cores = cores.add(heat(*share), bars(std::iter::once(*share)));
        }
        items.push(cores);
        if let Some((down, up)) = m.net {
            items.push(Line::new(Ink::Quiet, "net ").add(Ink::Plain, format!("↓ {}  ↑ {}", rate(down), rate(up))));
        }
        // What does not fit is left out whole, not cut in half.
        let mut meters = Line::default();
        for item in items {
            if meters.width() + 3 + item.width() <= width {
                let gap = if meters.0.is_empty() { "" } else { "   " };
                meters = meters.add(Ink::Plain, gap).join(item);
            }
        }
        [title, meters]
    }

    fn menu(&self, layout: &Layout) -> Vec<Line> {
        const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let width = layout.menu_width;
        let shown = self.entries.iter().enumerate().skip(self.first_entry(layout.menu_rows)).take(layout.menu_rows);
        shown
            .map(|(i, entry)| {
                let (ink, mark, time) = match entry.job.as_ref().map(|j| (j, &j.state)) {
                    None => (Ink::Quiet, "·", String::new()),
                    Some((job, State::Running)) => {
                        let time = job.running_for();
                        (Ink::Accent, SPINNER[(time.as_millis() / 100) as usize % SPINNER.len()], seconds(time))
                    }
                    Some((_, State::Ended { code: 0, took })) => (Ink::Good, "✓", seconds(*took)),
                    Some((_, State::Ended { took, .. })) => (Ink::Bad, "✗", seconds(*took)),
                    Some((_, State::NotStarted)) => (Ink::Bad, "✗", String::new()),
                };
                let name_width = width.saturating_sub(5 + time.len());
                let name = Line::new(Ink::Plain, entry.name.clone()).fit(name_width).0.remove(0).1;
                let rest = format!(" {name:<name_width$} {time} ");
                let ink_rest = if i == self.selected { Ink::Selected } else { Ink::Plain };
                Line::new(Ink::Plain, " ").add(ink, mark).add(ink_rest, rest).fit(width)
            })
            .collect()
    }

    /// All output of the chosen entry, broken to fit.
    fn output(&self, width: usize) -> Vec<Line> {
        let entry = &self.entries[self.selected];
        let Some(job) = &entry.job else {
            return vec![
                Line::new(Ink::Plain, entry.about),
                Line::default(),
                Line::new(Ink::Quiet, "Press Enter to run it."),
            ];
        };
        let output = job.output();
        let mut rows = Vec::new();
        if output.dropped > 0 {
            rows.push(Line::new(Ink::Quiet, format!("({} older lines are gone)", output.dropped)));
        }
        let open = output.open_line();
        for line in output.lines.iter().chain(&open) {
            let ink = tint(line);
            let chars: Vec<char> = line.chars().collect();
            if chars.is_empty() {
                rows.push(Line::default());
            } else if entry.table && chars.len() > width {
                let part: String = chars[..width.saturating_sub(1)].iter().collect();
                rows.push(Line::new(ink, part).add(Ink::Quiet, "…"));
                continue;
            }
            rows.extend(chars.chunks(width.max(1)).map(|part| Line::new(ink, part.iter().collect::<String>())));
        }
        if rows.is_empty() && !job.is_running() {
            rows.push(Line::new(Ink::Quiet, "(no output)"));
        }
        rows
    }

    fn pane(&self, layout: &Layout) -> Vec<Line> {
        let entry = &self.entries[self.selected];
        let (ink, state) = match entry.job.as_ref().map(|j| (j, &j.state)) {
            None => (Ink::Quiet, "not run yet".to_owned()),
            Some((job, State::Running)) => (Ink::Accent, format!("running for {}", seconds(job.running_for()))),
            Some((_, State::Ended { code: 0, took })) => (Ink::Good, format!("done in {}", seconds(*took))),
            Some((_, State::Ended { code, took })) => {
                (Ink::Bad, format!("ended with code {code} after {}", seconds(*took)))
            }
            Some((_, State::NotStarted)) => (Ink::Bad, "could not start".to_owned()),
        };
        let rows = self.output(layout.output_width);
        let last = rows.len().saturating_sub(layout.output_rows);
        let top = entry.top.unwrap_or(last).min(last);

        let mut status = Line::new(ink, format!("  {state}"));
        if last > 0 {
            let end = (top + layout.output_rows).min(rows.len());
            status = status.add(Ink::Quiet, format!("  lines {}-{end} of {}", top + 1, rows.len()));
        }
        // A long command gives way to how it is going.
        let room = layout.output_width.saturating_sub(status.width());
        let mut name = entry.name.clone();
        if name.chars().count() > room {
            name = name.chars().take(room.saturating_sub(1)).chain(['…']).collect();
        }
        let title = Line::new(Ink::Strong, name).join(status);
        let mut lines = vec![title, Line::default()];
        lines.extend(rows.into_iter().skip(top).take(layout.output_rows));
        lines
    }

    fn foot(&self) -> Line {
        match &self.mode {
            Mode::Typing(text) => Line::new(Ink::Accent, " run: ")
                .add(Ink::Plain, text.clone())
                .add(Ink::Selected, " ")
                .add(Ink::Quiet, "   Enter runs it, Esc cancels"),
            Mode::ConfirmQuit => Line::new(Ink::Warn, format!(" {} still running.", self.running()))
                .add(Ink::Plain, " Stop and quit? ")
                .add(Ink::Strong, "y")
                .add(Ink::Plain, " yes, any other key no"),
            Mode::Browse => {
                let mut line = Line::default();
                for (key, what) in
                    [("↑↓", "choose"), ("Enter", "run"), ("x", "stop"), (":", "any command"), ("q", "quit"), ("PgUp/PgDn", "scroll"), ("w", "wrap")]
                {
                    line = line.add(Ink::Strong, format!(" {key}")).add(Ink::Quiet, format!(" {what}  "));
                }
                line
            }
        }
    }

    /// At most as many lines as the screen has rows, each at most as wide as the screen.
    fn draw(&self, color: bool) -> Vec<String> {
        let (columns, rows) = self.size;
        let layout = self.layout();
        let rule = |joint: &str| {
            let left = "─".repeat(MENU_WIDTH + 1);
            let right = "─".repeat(columns.saturating_sub(MENU_WIDTH + 2));
            let text = if layout.side_by_side { format!("{left}{joint}{right}") } else { "─".repeat(columns) };
            Line::new(Ink::Quiet, text)
        };
        let mut lines = Vec::from(self.head(columns));
        lines.push(rule("┬"));
        let (mut menu, pane) = (self.menu(&layout), self.pane(&layout));
        if layout.side_by_side {
            menu.resize(layout.menu_rows, Line::new(Ink::Plain, " ".repeat(layout.menu_width)));
            for (i, left) in menu.into_iter().enumerate() {
                let right = pane.get(i).cloned().unwrap_or_default();
                lines.push(left.add(Ink::Quiet, " │ ").join(right));
            }
        } else {
            lines.extend(menu);
            lines.push(rule(""));
            lines.extend(pane);
            lines.resize(rows.saturating_sub(FOOT).max(HEAD), Line::default());
        }
        lines.push(rule("┴"));
        let foot = self.foot();
        // On a tiny screen, the last line is still the keys.
        lines.truncate(rows.saturating_sub(1));
        lines.push(foot);
        lines.into_iter().map(|l| l.fit(columns).paint(color)).collect()
    }
}

// ---------------------------------------------------------------------------

pub fn run(dir: &Path, host: &str) -> io::Result<()> {
    let ht = env::current_exe()?.to_string_lossy().into_owned();
    let color = env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let mut terminal = Terminal::open()?;
    let mut app = App {
        host: clean(host.as_bytes()),
        dir: dir.to_owned(),
        entries: tools(&ht),
        selected: 0,
        mode: Mode::Browse,
        meters: Meters::default(),
        size: terminal.size(),
        done: false,
    };
    // Both only look, and take a moment, so the screen starts with something to say.
    app.entries[0].start(dir);
    app.entries[1].start(dir);

    let mut sampled: Option<Instant> = None;
    let mut shown = Vec::new();
    while !app.done {
        if sampled.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            app.meters.sample();
            sampled = Some(Instant::now());
        }
        for job in app.entries.iter_mut().filter_map(|e| e.job.as_mut()) {
            job.check()?;
        }
        app.size = terminal.size();
        let frame = app.draw(color);
        if frame != shown {
            terminal.show(&frame)?;
            shown = frame;
        }
        let Some(events) = terminal.events(Duration::from_millis(100))? else { break };
        for event in events {
            app.handle(event);
        }
    }
    // The terminal comes back first; ending the commands may take a moment.
    drop(terminal);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(size: (usize, usize)) -> App {
        let mut meters = Meters::default();
        meters.sample();
        App {
            host: "tower".into(),
            dir: "/".into(),
            entries: tools("ht"),
            selected: 0,
            mode: Mode::Browse,
            meters,
            size,
            done: false,
        }
    }

    fn finish(app: &mut App, lines: usize) {
        let start = Instant::now();
        loop {
            let job = app.entries[app.selected].job.as_mut().unwrap();
            job.check().unwrap();
            if !job.is_running() && job.output().lines.len() >= lines {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn type_command(app: &mut App, command: &str) {
        app.handle(Event::Char(':'));
        command.chars().for_each(|c| app.handle(Event::Char(c)));
        app.handle(Event::Enter);
    }

    #[test]
    fn every_size_fits_and_keeps_the_keys() {
        let mut app = app((80, 24));
        type_command(&mut app, "seq 300; printf 'x%.0s' $(seq 500)");
        finish(&mut app, 300);
        for columns in 1..130 {
            for rows in 1..40 {
                app.size = (columns, rows);
                for _ in 0..2 {
                    let lines = app.draw(false);
                    assert!(lines.len() <= rows, "{columns} × {rows}: {} lines", lines.len());
                    let bare = |l: &String| crate::jobs::clean(l.as_bytes()).chars().count();
                    assert!(lines.iter().all(|l| bare(l) <= columns), "{columns} × {rows}");
                    assert!(columns < 10 || lines.last().unwrap().contains("choose"), "{columns} × {rows}");
                    app.handle(Event::PageUp);
                }
                app.handle(Event::End);
            }
        }
    }

    #[test]
    fn a_click_chooses_what_is_drawn_there() {
        for size in [(100, 30), (100, 9), (50, 24)] {
            let mut app = app(size);
            app.selected = app.entries.len() - 1;
            let lines = app.draw(false);
            let mut found = 0;
            for (y, line) in lines.iter().enumerate() {
                if let Some(i) = app.entry_at(3, y) {
                    assert!(line.contains(&app.entries[i].name), "{size:?}: {line}");
                    found += 1;
                }
            }
            assert!(found > 0);
            assert_eq!(app.entry_at(3, 0), None);
        }
        let mut app = app((100, 30));
        app.handle(Event::Click(3, HEAD + 4));
        assert_eq!(app.selected, 4);
        assert!(app.entries[4].job.is_none(), "one click must not run anything");
    }

    #[test]
    fn typed_commands_run_and_show_how_they_ended() {
        let mut app = app((100, 30));
        app.handle(Event::Paste("q".into()));
        app.handle(Event::Char(':'));
        app.handle(Event::Paste("echo hi;\nexit 3\n".into()));
        assert!(app.entries.iter().all(|e| e.job.is_none()), "a paste must not run anything");
        app.handle(Event::Enter);
        finish(&mut app, 1);
        let text = app.draw(false).join("\n");
        assert!(text.contains("hi") && text.contains("ended with code 3"), "{text}");
        let count = app.entries.len();
        type_command(&mut app, "echo hi; exit 3");
        assert_eq!(app.entries.len(), count, "the same command keeps its place");
    }

    #[test]
    fn tables_start_at_the_top_and_are_cut() {
        let mut app = app((100, 12));
        let wide = format!("seq 50; printf 'x%.0s' $(seq 200); echo; echo {}", "y".repeat(90));
        app.entries[0] = Entry::new("t", "", "sh", &["-c", &wide]).table();
        app.handle(Event::Enter);
        finish(&mut app, 52);
        let width = app.layout().output_width;
        assert!(app.pane(&app.layout())[0].paint(false).contains("lines 1-5 of 52"));
        assert!(app.output(width).iter().all(|l| l.width() <= width));
        app.handle(Event::Char('w'));
        assert_eq!(app.output(width).len(), 50 + 200usize.div_ceil(width) + 90usize.div_ceil(width));

        type_command(&mut app, &wide);
        let title = app.pane(&app.layout())[0].paint(false);
        assert!(title.contains("running for"), "{title}");
    }

    #[test]
    fn asks_before_it_stops_commands() {
        let mut app = app((100, 30));
        type_command(&mut app, "sleep 60");
        app.handle(Event::Char('q'));
        assert!(!app.done && app.draw(false).last().unwrap().contains("still running"));
        app.handle(Event::Escape);
        app.handle(Event::Char('x'));
        finish(&mut app, 0);
        app.handle(Event::Char('q'));
        assert!(app.done);
    }
}
