//! `skoopub marimo`: merge the repo's display theme into ~/.marimo.toml,
//! like the deleted apps/marimo/configure.ps1. Every other section and key is preserved.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use skoopub_core::field;
use skoopub_windows::local_stamp;

const MARIMO_CONFIG: &str = include_str!("../../../apps/marimo/config.toml");

const MARIMO_HELP: &str = "\
skoopub marimo - set the marimo display theme permanently

Usage:
  skoopub marimo [--no-backup]
  skoopub marimo --help

Reads the desired theme from apps/marimo/config.toml and merges only [display]
theme into ~/.marimo.toml, leaving all other settings untouched. A changed file
gets a timestamped .bak unless --no-backup is given; files are UTF-8 without a
BOM and an already-matching theme is a no-op.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{MARIMO_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut no_backup = false;
    for arg in args {
        match arg.to_ascii_lowercase().as_str() {
            "--no-backup" | "-nobackup" => no_backup = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub marimo` (try `skoopub marimo --help`)"
                ))
            }
        }
    }

    let Some(theme) = display_theme(MARIMO_CONFIG) else {
        return Err(
            "apps/marimo/config.toml has no [display] theme - nothing to apply".to_string(),
        );
    };
    let target = home().join(".marimo.toml");
    let target_exists = target.is_file();
    let base = if target_exists {
        fs::read_to_string(&target).map_err(|err| format!("{}: {err}", target.display()))?
    } else {
        MARIMO_CONFIG.to_string()
    };
    let desired = merge_display_theme(&base, &theme);
    if target_exists && normalize(&base) == normalize(&desired) {
        field(
            "marimo",
            &format!("theme already '{theme}' in {}", target.display()),
        );
        return Ok(ExitCode::SUCCESS);
    }
    if target_exists && !no_backup {
        let backup = PathBuf::from(format!("{}.bak.{}", target.display(), local_stamp()));
        fs::copy(&target, &backup).map_err(|err| format!("{}: {err}", backup.display()))?;
        println!("  backed up {}", backup.display());
    }
    fs::write(&target, desired.as_bytes()).map_err(|err| format!("{}: {err}", target.display()))?;
    field("marimo", &format!("set display theme to '{theme}'"));
    Ok(ExitCode::SUCCESS)
}

fn home() -> PathBuf {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").trim_end().to_string()
}

/// The `[section]` header a line opens, or None for a non-header line.
fn section(line: &str) -> Option<&str> {
    let text = line.trim_start();
    let inner = text.strip_prefix('[')?;
    let end = inner.find(']')?;
    Some(inner[..end].trim())
}

fn is_theme_line(line: &str) -> bool {
    line.trim_start()
        .strip_prefix("theme")
        .is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// Reads `theme` from the `[display]` section, stripping quotes and comments.
fn display_theme(text: &str) -> Option<String> {
    let mut in_display = false;
    for line in text.lines() {
        if let Some(name) = section(line) {
            in_display = name == "display";
            continue;
        }
        if !in_display || !is_theme_line(line) {
            continue;
        }
        let after_eq = line
            .trim_start()
            .strip_prefix("theme")?
            .trim_start()
            .strip_prefix('=')?
            .trim_start();
        let unquoted = after_eq
            .strip_prefix('"')
            .or_else(|| after_eq.strip_prefix('\''))
            .unwrap_or(after_eq);
        let value: String = unquoted
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '"' && *c != '\'' && *c != '#')
            .collect();
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

/// Updates or adds `[display] theme` and leaves every other line as it was.
fn merge_display_theme(text: &str, value: &str) -> String {
    let theme_line = format!("theme = \"{value}\"");
    let mut result: Vec<String> = Vec::new();
    let mut in_display = false;
    let mut has_display = false;
    let mut done = false;
    for line in text.lines() {
        if let Some(name) = section(line) {
            if in_display && !done {
                result.push(theme_line.clone());
                done = true;
            }
            in_display = name == "display";
            has_display |= in_display;
            result.push(line.to_string());
            continue;
        }
        if in_display && !done && is_theme_line(line) {
            result.push(theme_line.clone());
            done = true;
            continue;
        }
        result.push(line.to_string());
    }
    if in_display && !done {
        result.push(theme_line.clone());
    }
    if !has_display {
        if result.last().is_some_and(|last| !last.trim().is_empty()) {
            result.push(String::new());
        }
        result.push("[display]".to_string());
        result.push(theme_line);
    }
    format!("{}\r\n", result.join("\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_theme_from_the_repo_template() {
        assert_eq!(display_theme(MARIMO_CONFIG).as_deref(), Some("dark"));
        assert_eq!(
            display_theme("[display]\ntheme = 'light'\n").as_deref(),
            Some("light")
        );
        assert_eq!(display_theme("[other]\ntheme = 'dark'\n"), None);
        assert_eq!(
            display_theme("[display]\ntheme = \"system\" # x\n").as_deref(),
            Some("system")
        );
    }

    #[test]
    fn replaces_only_the_display_theme() {
        let original =
            "[server]\nport = 2718\n\n[display]\ntheme = \"light\"\nfull_screen = true\n";
        let merged = merge_display_theme(original, "dark");
        assert_eq!(
            normalize(&merged),
            "[server]\nport = 2718\n\n[display]\ntheme = \"dark\"\nfull_screen = true"
        );
        assert_eq!(
            normalize(&merge_display_theme(&merged, "dark")),
            normalize(&merged)
        );
    }

    #[test]
    fn appends_a_display_section_when_missing() {
        let merged = merge_display_theme("[server]\nport = 2718\n", "dark");
        assert_eq!(
            normalize(&merged),
            "[server]\nport = 2718\n\n[display]\ntheme = \"dark\""
        );
    }

    #[test]
    fn adds_a_theme_to_an_empty_display_section_at_the_end() {
        let merged = merge_display_theme("[display]\n", "dark");
        assert_eq!(normalize(&merged), "[display]\ntheme = \"dark\"");
    }
}
