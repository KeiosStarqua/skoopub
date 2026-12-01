//! `skoopub tui`: the command list as a full-screen terminal browser. Picking a
//! command runs it *inside* the browser, so its stdout and stderr stream into a
//! scrollable log pane with a live spinner, elapsed time and the exit status.
//! `Ctrl+O` hands the terminal to the child for a command that needs stdin
//! (e.g. `gh setup`); `Esc` returns to the list once the command has finished.

use std::io::{self, BufRead, BufReader, IsTerminal, Read};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, List, ListItem, ListState, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
};
use ratatui::Frame;
use skoopub_core::COMMANDS;

/// `doctor` is not in the shared table because it takes no forwarded args.
const EXTRA: &[(&str, &str)] = &[("doctor", "read-only system check")];

/// Keep a runaway build from growing the log forever; the oldest lines go.
const MAX_LINES: usize = 20_000;

/// A braille spinner, advanced every 100 ms while the child runs.
const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn run(_args: &[String]) -> Result<ExitCode, String> {
    if !io::stdout().is_terminal() {
        return Err("tui needs an interactive terminal".into());
    }
    let commands: Vec<(&str, &str)> = EXTRA.iter().chain(COMMANDS).copied().collect();
    let mut app = App {
        all: commands,
        query: String::new(),
        selected: 0,
        state: ListState::default(),
    };
    let mut terminal = Screen(ratatui::init());
    let outcome = browse(&mut terminal, &mut app);
    drop(terminal);
    outcome
}

/// The alternate screen and raw mode, restored on every exit path (including a
/// panic, through ratatui's own hook).
struct Screen(ratatui::DefaultTerminal);

impl Drop for Screen {
    fn drop(&mut self) {
        ratatui::restore();
    }
}

struct App {
    all: Vec<(&'static str, &'static str)>,
    query: String,
    selected: usize,
    state: ListState,
}

impl App {
    fn matches(&self) -> Vec<usize> {
        filtered(&self.all, &self.query)
    }

    fn draw(&mut self, frame: &mut Frame, matches: &[usize]) {
        let [title, list, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .areas(frame.area());
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" skoopub ", Style::new().bold().fg(Color::Black).bg(Color::Cyan)),
                Span::raw(" pick a command to watch"),
            ])),
            title,
        );
        let items: Vec<ListItem> = matches
            .iter()
            .map(|&index| {
                let (name, about) = self.all[index];
                ListItem::new(Line::from(vec![
                    Span::styled(format!(" {name:<11} "), Style::new().bold()),
                    Span::raw(about),
                ]))
            })
            .collect();
        self.state.select(Some(self.selected));
        frame.render_stateful_widget(
            List::new(items)
                .highlight_symbol(">")
                .highlight_style(Style::new().reversed()),
            list,
            &mut self.state,
        );
        let [filter, keys] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(footer);
        frame.render_widget(
            Paragraph::new(format!("/ {}", self.query)).style(Style::new().cyan()),
            filter,
        );
        frame.render_widget(
            Paragraph::new(
                "up/down move - Enter watch - Ctrl+O run interactive - Esc clears, then quits",
            )
            .style(Style::new().dark_gray()),
            keys,
        );
    }
}

fn browse(terminal: &mut Screen, app: &mut App) -> Result<ExitCode, String> {
    loop {
        let matches = app.matches();
        app.selected = app.selected.min(matches.len().saturating_sub(1));
        terminal
            .0
            .draw(|frame| app.draw(frame, &matches))
            .map_err(|error| error.to_string())?;
        let Event::Key(key) = event::read().map_err(|error| error.to_string())? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Ok(ExitCode::SUCCESS)
            }
            KeyCode::Esc if app.query.is_empty() => return Ok(ExitCode::SUCCESS),
            KeyCode::Esc => app.query.clear(),
            KeyCode::Backspace => {
                app.query.pop();
            }
            KeyCode::Up => app.selected = app.selected.saturating_sub(1),
            KeyCode::Down => app.selected = (app.selected + 1).min(matches.len().saturating_sub(1)),
            KeyCode::Char('o') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(&index) = matches.get(app.selected) {
                    run_in_terminal(terminal, app.all[index].0)?;
                }
            }
            KeyCode::Char(c) => {
                app.query.push(c);
                app.selected = 0;
            }
            KeyCode::Enter => {
                let Some(&index) = matches.get(app.selected) else {
                    continue;
                };
                watch(terminal, app.all[index].0)?;
            }
            _ => {}
        }
    }
}

/// Give the command the real terminal, then take the screen back.
fn run_in_terminal(terminal: &mut Screen, name: &str) -> Result<(), String> {
    ratatui::restore();
    let status = Command::new(skoopub_exe()?)
        .arg(name)
        .status()
        .map_err(|error| format!("cannot run skoopub {name}: {error}"))?;
    println!(
        "\n[skoopub {name} {}] press Enter to return",
        match status.code() {
            Some(code) => format!("exited {code}"),
            None => "was killed".into(),
        }
    );
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    terminal.0 = ratatui::init();
    Ok(())
}

fn skoopub_exe() -> Result<std::path::PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("cannot find skoopub.exe: {error}"))
}

/// One running command and the log it is writing.
struct Watch {
    name: String,
    child: Child,
    log: Arc<Mutex<Vec<String>>>,
    /// Bumped on every line so the wrapped cache refreshes even after the log
    /// has reached its cap and the length stops changing.
    generation: Arc<AtomicUsize>,
    started: Instant,
    status: Option<ExitStatus>,
    finished: bool,
    killed: bool,
    /// Top wrapped line shown in the log pane.
    scroll: usize,
    /// Height of the log pane from the last draw, for paging.
    viewport: u16,
    /// Keep the newest line in view as output arrives.
    follow: bool,
    /// Wrapped lines, rebuilt only when the log length or the pane width moves.
    cache: Vec<String>,
    cache_key: (usize, usize),
}

impl Watch {
    fn start(name: &str) -> Result<Watch, String> {
        let mut child = Command::new(skoopub_exe()?)
            .arg(name)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("cannot run skoopub {name}: {error}"))?;
        let log = Arc::new(Mutex::new(Vec::new()));
        let generation = Arc::new(AtomicUsize::new(0));
        if let Some(stdout) = child.stdout.take() {
            let _ = pump(stdout, log.clone(), generation.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            let _ = pump(stderr, log.clone(), generation.clone());
        }
        Ok(Watch {
            name: name.to_string(),
            child,
            log,
            generation,
            started: Instant::now(),
            status: None,
            finished: false,
            killed: false,
            scroll: 0,
            viewport: 0,
            follow: true,
            cache: Vec::new(),
            cache_key: (usize::MAX, 0),
        })
    }

    fn elapsed(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Reap the child once, then let the readers drain and end.
    fn poll(&mut self) {
        if self.finished {
            return;
        }
        match self.child.try_wait() {
            Ok(Some(status)) => {
                self.status = Some(status);
                self.finish();
            }
            Ok(None) => {}
            Err(_) => self.finish(),
        }
    }

    fn finish(&mut self) {
        // Do not join the readers: a detached grandchild can keep the pipe open
        // after the command exits, and joining would freeze the UI. The log
        // simply keeps filling until the pipe closes.
        self.finished = true;
    }

    fn kill(&mut self) {
        if !self.finished {
            self.killed = true;
            let _ = self.child.kill();
        }
    }

    fn status_text(&self) -> (String, Style) {
        let secs = self.elapsed();
        if !self.finished {
            let frame = (self.started.elapsed().as_millis() / 100) as usize % SPINNER.len();
            return (
                format!("{} running {secs:.1}s", SPINNER[frame]),
                Style::new().fg(Color::Yellow),
            );
        }
        if self.killed {
            return (format!("stopped in {secs:.1}s"), Style::new().fg(Color::Magenta));
        }
        match self.status {
            Some(status) if status.success() => {
                (format!("done in {secs:.1}s"), Style::new().fg(Color::Green))
            }
            Some(status) => (
                format!("failed ({}) in {secs:.1}s", exit_label(status)),
                Style::new().fg(Color::Red),
            ),
            None => (format!("finished in {secs:.1}s"), Style::new().fg(Color::DarkGray)),
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .areas(frame.area());

        let (status, style) = self.status_text();
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" skoopub ", Style::new().bold().fg(Color::Black).bg(Color::Cyan)),
                Span::raw(" "),
                Span::styled(self.name.clone(), Style::new().bold()),
                Span::raw("  "),
                Span::styled(status, style),
            ])),
            header,
        );

        let block = Block::bordered().title(" output ");
        let inner = block.inner(body);
        self.viewport = inner.height;
        let width = inner.width.max(1) as usize;
        let generation = self.generation.load(Ordering::Relaxed);
        if self.cache_key != (generation, width) {
            self.cache = self.wrapped(width);
            self.cache_key = (generation, width);
        }
        let total = self.cache.len();
        let max_scroll = total.saturating_sub(inner.height as usize);
        if self.follow {
            self.scroll = max_scroll;
        }
        self.scroll = self.scroll.min(max_scroll);
        let items: Vec<ListItem> = self.cache.iter().map(|line| ListItem::new(line.as_str())).collect();
        let mut state = ListState::default().with_offset(self.scroll);
        frame.render_stateful_widget(List::new(items).block(block), body, &mut state);

        if max_scroll > 0 {
            let mut state = ScrollbarState::new(max_scroll)
                .position(self.scroll)
                .viewport_content_length(inner.height as usize);
            frame.render_stateful_widget(
                Scrollbar::new(ScrollbarOrientation::VerticalRight),
                body,
                &mut state,
            );
        }

        let follow = if self.follow { "follow on" } else { "follow off" };
        let position = if total == 0 {
            "0/0".to_string()
        } else {
            format!("{}/{}", (self.scroll + 1).min(total), total)
        };
        let [position_line, keys] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(footer);
        frame.render_widget(
            Paragraph::new(format!(" {follow}  {position} lines"))
                .style(Style::new().dark_gray()),
            position_line,
        );
        let hint = if self.finished {
            " up/down PgUp/PgDn scroll - f follow - r rerun - Esc/q back"
        } else {
            " up/down PgUp/PgDn scroll - f follow - k stop - Ctrl+C stop"
        };
        frame.render_widget(Paragraph::new(hint).style(Style::new().dark_gray()), keys);
    }

    /// The log pre-wrapped to `width` cells, one screen line per entry, so the
    /// scroll offset is exact. Width is measured in chars (a CJK glyph counts
    /// as one here), which is close enough for scrolling.
    fn wrapped(&self, width: usize) -> Vec<String> {
        let lines = self.log.lock().expect("log mutex");
        let mut out = Vec::with_capacity(lines.len());
        for line in lines.iter() {
            wrap_line(line, width, &mut out);
        }
        out
    }

    fn scroll_by(&mut self, delta: i64) {
        self.follow = false;
        let next = self.scroll as i64 + delta;
        self.scroll = next.max(0) as usize;
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn watch(terminal: &mut Screen, name: &str) -> Result<(), String> {
    let mut watch = Watch::start(name)?;
    loop {
        watch.poll();
        terminal
            .0
            .draw(|frame| watch.draw(frame))
            .map_err(|error| error.to_string())?;

        if !event::poll(Duration::from_millis(50)).map_err(|error| error.to_string())? {
            continue;
        }
        let Event::Key(key) = event::read().map_err(|error| error.to_string())? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if watch.finished {
                    return Ok(());
                }
                watch.kill();
            }
            KeyCode::Esc | KeyCode::Char('q') if watch.finished => return Ok(()),
            KeyCode::Char('k') => watch.kill(),
            KeyCode::Char('r') if watch.finished => watch = Watch::start(name)?,
            KeyCode::Char('f') => watch.follow = !watch.follow,
            KeyCode::Up => watch.scroll_by(-1),
            KeyCode::Down => watch.scroll_by(1),
            KeyCode::PageUp => watch.scroll_by(-(watch.viewport as i64).max(1)),
            KeyCode::PageDown => watch.scroll_by((watch.viewport as i64).max(1)),
            KeyCode::Home => {
                watch.follow = false;
                watch.scroll = 0;
            }
            KeyCode::End => watch.follow = true,
            _ => {}
        }
    }
}

fn exit_label(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit {code}"),
        None => "killed".to_string(),
    }
}

/// Read one pipe, pushing each `\n`/`\r`-separated line into the shared log.
fn pump<R: Read + Send + 'static>(
    reader: R,
    log: Arc<Mutex<Vec<String>>>,
    generation: Arc<AtomicUsize>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut chunk = Vec::new();
        loop {
            chunk.clear();
            match reader.read_until(b'\n', &mut chunk) {
                Ok(0) => break,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&chunk);
                    for part in text.split(['\r', '\n']) {
                        if !part.is_empty() {
                            push_line(&log, &generation, part.to_string());
                        }
                    }
                }
                Err(_) => break,
            }
        }
    })
}

fn push_line(log: &Arc<Mutex<Vec<String>>>, generation: &AtomicUsize, line: String) {
    let mut lines = log.lock().expect("log mutex");
    if lines.len() >= MAX_LINES {
        let overflow = lines.len() + 1 - MAX_LINES;
        lines.drain(..overflow);
    }
    lines.push(line);
    generation.fetch_add(1, Ordering::Relaxed);
}

/// Split one log line into `width`-cell chunks, so a long line wraps instead of
/// being cut off at the pane edge.
fn wrap_line(line: &str, width: usize, out: &mut Vec<String>) {
    let width = width.max(1);
    if line.is_empty() {
        out.push(String::new());
        return;
    }
    let chars: Vec<char> = line.chars().collect();
    for chunk in chars.chunks(width) {
        out.push(chunk.iter().collect());
    }
}

/// Case-insensitive substring over the name and the one-line help.
fn filtered(all: &[(&str, &str)], query: &str) -> Vec<usize> {
    let needle = query.to_lowercase();
    all.iter()
        .enumerate()
        .filter(|(_, (name, about))| {
            needle.is_empty()
                || name.to_lowercase().contains(&needle)
                || about.to_lowercase().contains(&needle)
        })
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[(&str, &str)] = &[
        ("firefox", "back up the open tabs"),
        ("scoop", "installed apps, without parsing `scoop list`"),
        ("tui", "browse the commands"),
    ];

    #[test]
    fn an_empty_query_keeps_every_command() {
        assert_eq!(filtered(SAMPLE, ""), vec![0, 1, 2]);
    }

    #[test]
    fn matching_is_case_insensitive_over_the_name_and_the_help_text() {
        assert_eq!(filtered(SAMPLE, "FIRE"), vec![0]);
        assert_eq!(filtered(SAMPLE, "tabs"), vec![0]);
        assert_eq!(filtered(SAMPLE, "scoop"), vec![1]);
        assert!(filtered(SAMPLE, "nothing").is_empty());
    }

    #[test]
    fn the_log_keeps_the_newest_lines_when_it_overflows() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let generation = AtomicUsize::new(0);
        for index in 0..MAX_LINES + 5 {
            push_line(&log, &generation, index.to_string());
        }
        let lines = log.lock().unwrap();
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines.last().unwrap(), &(MAX_LINES + 4).to_string());
        assert_eq!(lines.first().unwrap(), "5");
        assert_eq!(generation.load(Ordering::Relaxed), MAX_LINES + 5);
    }

    #[test]
    fn wrap_line_splits_long_lines_and_keeps_empty_ones() {
        let mut out = Vec::new();
        wrap_line("abcdef", 3, &mut out);
        assert_eq!(out, ["abc", "def"]);
        out.clear();
        wrap_line("abcd", 3, &mut out);
        assert_eq!(out, ["abc", "d"]);
        out.clear();
        wrap_line("", 3, &mut out);
        assert_eq!(out, [""]);
        out.clear();
        wrap_line("a", 0, &mut out);
        assert_eq!(out, ["a"]);
    }

    #[test]
    fn the_screen_shows_the_highlighted_command_and_its_help() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = App {
            all: SAMPLE.to_vec(),
            query: String::new(),
            selected: 1,
            state: ListState::default(),
        };
        let matches = app.matches();
        let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
        terminal.draw(|frame| app.draw(frame, &matches)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("scoop"));
        assert!(screen.contains("installed apps"));
        assert!(screen.contains("/ "));
    }
}
