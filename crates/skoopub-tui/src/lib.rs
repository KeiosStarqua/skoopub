//! `skoopub tui`: the command list as a full-screen terminal browser, so a
//! command and its one-line help can be found and run without remembering it.
//! The terminal is handed back to the child command (some of them are
//! interactive, e.g. `tailscale sign-in`) and the browser resumes after it.

use std::io::{self, IsTerminal};
use std::process::{Command, ExitCode};

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use ratatui::Frame;
use skoopub_core::COMMANDS;

/// `doctor` is not in the shared table because it takes no forwarded args.
const EXTRA: &[(&str, &str)] = &[("doctor", "read-only system check")];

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
            Paragraph::new("skoopub - Enter runs the highlighted command").bold(),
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
            Paragraph::new("up/down move - Enter run - Esc clears the filter, then quits")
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
            KeyCode::Char(c) => {
                app.query.push(c);
                app.selected = 0;
            }
            KeyCode::Enter => {
                let Some(&index) = matches.get(app.selected) else {
                    continue;
                };
                run_in_terminal(terminal, app.all[index].0)?;
            }
            _ => {}
        }
    }
}

/// Give the command the real terminal, then take the screen back.
fn run_in_terminal(terminal: &mut Screen, name: &str) -> Result<(), String> {
    ratatui::restore();
    let exe =
        std::env::current_exe().map_err(|error| format!("cannot find skoopub.exe: {error}"))?;
    let status = Command::new(exe)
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
