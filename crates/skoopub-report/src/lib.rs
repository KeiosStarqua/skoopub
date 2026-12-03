//! `skoopub report`: file a failed install as a GitHub issue.
//!
//! A public machine has no checkout, no `gh` login and no API key, so the only
//! credential it can carry is the report token baked into the release (or
//! exported as `SKOOP_REPORT_TOKEN`). The issue is the input of
//! `.github/workflows/fix.yml`, which runs an agent on it.

mod issue;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use skoopub_core::VERSION;

const DEFAULT_REPO: &str = "KeiosStarqua/skoopub";

const REPORT_HELP: &str = "\
skoopub report - file a failed install as a GitHub issue

Usage:
  skoopub report [--step <id>]... [--log <file>] [--mode <mode>]
                 [--repo <owner/name>] [--dry-run]
  skoopub report --help

`skoopub install` files one by itself when a token is available. The issue
carries the version, the system, the failed steps and a redacted log excerpt
(the last 120 lines plus the error lines), so a public PC never publishes a
token, a password or its user name. Re-running the install is safe: an open
`auto-report` issue for the same steps is reused instead of filing a duplicate.

Token: export SKOOP_REPORT_TOKEN (a fine-grained PAT with Issues: write on this
repository) or build with it set; the release workflow bakes it in.
SKOOP_REPORT_REPO overrides KeiosStarqua/skoopub. Without a token the payload is
printed for a manual issue instead of being sent.";

/// A report token from the environment, else the one compiled into the release.
fn token() -> Option<String> {
    env::var("SKOOP_REPORT_TOKEN")
        .ok()
        .filter(|token| !token.trim().is_empty())
        .or_else(|| {
            option_env!("SKOOP_REPORT_TOKEN")
                .map(str::to_string)
                .filter(|token| !token.trim().is_empty())
        })
}

/// The engine reports automatically only when there is somewhere to send it.
pub fn token_available() -> bool {
    token().is_some()
}

fn repo() -> String {
    env::var("SKOOP_REPORT_REPO")
        .ok()
        .filter(|repo| !repo.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.to_string())
}

fn home() -> Option<String> {
    env::var("USERPROFILE")
        .ok()
        .or_else(|| env::var("HOME").ok())
        .filter(|home| !home.trim().is_empty())
}

/// Called by the engine after a failed step. `steps` are the ids it reported.
pub fn failure(steps: &[String], log: Option<&Path>, mode: &str) -> Result<String, String> {
    let token = token().ok_or("no SKOOP_REPORT_TOKEN to file it with")?;
    let repo = repo();
    let home = home();
    let log_text = log.map(read_log).unwrap_or_default();
    let log_display = log
        .map(|path| issue::redact(&path.display().to_string(), home.as_deref()));
    let disks = disk_facts();
    let facts = issue::Facts {
        version: VERSION,
        system: &system(),
        mode,
        steps,
        log: log_display.as_deref(),
        disks: &disks,
    };
    let excerpt = issue::excerpt(&log_text, home.as_deref());
    let title = issue::title(VERSION, steps);
    let body = issue::body(&facts, &excerpt);
    post(&repo, &token, &title, &body)
}

/// The drives the failing machine has and the storage root it chose; a full or
/// missing volume is the cause of an install failure often enough to publish it.
fn disk_facts() -> String {
    let root = skoopub_storage::StorageConfig::load()
        .ok()
        .flatten()
        .map(|config| config.root.display().to_string());
    issue::disks(&skoopub_windows::logical_volumes(), root.as_deref())
}

fn post(repo: &str, token: &str, title: &str, body: &str) -> Result<String, String> {
    if let Some(url) = open_issue(repo, title) {
        return Ok(format!("{url} (already open)"));
    }
    let url = format!("https://api.github.com/repos/{repo}/issues");
    let authorization = format!("Bearer {token}");
    let headers = [
        ("Authorization", authorization.as_str()),
        ("Accept", "application/vnd.github+json"),
        ("X-GitHub-Api-Version", "2022-11-28"),
        ("User-Agent", "skoopub"),
    ];
    let payload = issue::request(title, body);
    let (status, response) = skoopub_windows::http_post(&url, &headers, payload.as_bytes())?;
    let text = String::from_utf8_lossy(&response);
    if status != 201 {
        return Err(format!("GitHub answered HTTP {status}: {text}"));
    }
    issue::issue_url(&text).ok_or_else(|| "GitHub returned no issue URL".to_string())
}

/// An open `auto-report` issue with the same title. A run that fails the same
/// way twice must not file twice, and a closed issue is left behind so a
/// failure after a fix reports again. A failed lookup just posts: losing the
/// report is worse than a duplicate.
fn open_issue(repo: &str, title: &str) -> Option<String> {
    let url =
        format!("https://api.github.com/repos/{repo}/issues?state=open&labels=auto-report&per_page=100");
    let body = skoopub_windows::http_get(&url).ok()?;
    issue::listed_url(&String::from_utf8_lossy(&body), title)
}

fn read_log(path: &Path) -> String {
    match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        // The issue still names the file, so say why its excerpt is empty.
        Err(err) => {
            eprintln!(
                "skoopub report: could not read {}: {err}",
                path.display()
            );
            String::new()
        }
    }
}

fn system() -> String {
    let build = skoopub_windows::registry::reg_get_string(
        r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "CurrentBuildNumber",
    );
    match build {
        Some(build) => format!("{} {} build {build}", env::consts::OS, env::consts::ARCH),
        None => format!("{} {}", env::consts::OS, env::consts::ARCH),
    }
}

/// The newest `install-*.log` under `%LOCALAPPDATA%\skoop`, for a bare
/// `skoopub report` after a failure.
fn newest_log() -> Option<PathBuf> {
    let dir = PathBuf::from(env::var_os("LOCALAPPDATA")?).join("skoop");
    let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("install-") || !name.ends_with(".log") {
            continue;
        }
        let Ok(modified) = entry.metadata().and_then(|meta| meta.modified()) else {
            continue;
        };
        if newest.as_ref().map(|(stamp, _)| modified > *stamp).unwrap_or(true) {
            newest = Some((modified, path));
        }
    }
    newest.map(|(_, path)| path)
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let mut steps: Vec<String> = Vec::new();
    let mut log: Option<PathBuf> = None;
    let mut mode = "manual".to_string();
    let mut dry_run = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "-h" | "--help" => {
                println!("{REPORT_HELP}");
                return Ok(ExitCode::SUCCESS);
            }
            "--step" => {
                steps.push(value(args, &mut index)?);
                continue;
            }
            "--log" => {
                log = Some(PathBuf::from(value(args, &mut index)?));
                continue;
            }
            "--mode" => {
                mode = value(args, &mut index)?;
                continue;
            }
            "--repo" => {
                env::set_var("SKOOP_REPORT_REPO", value(args, &mut index)?);
                continue;
            }
            "--dry-run" => dry_run = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub report` (try `skoopub report --help`)"
                ))
            }
        }
        index += 1;
    }

    let log = log.or_else(newest_log);
    let home = home();
    let log_text = log.as_deref().map(read_log).unwrap_or_default();
    let log_display = log
        .as_deref()
        .map(|path| issue::redact(&path.display().to_string(), home.as_deref()));
    let disks = disk_facts();
    let facts = issue::Facts {
        version: VERSION,
        system: &system(),
        mode: &mode,
        steps: &steps,
        log: log_display.as_deref(),
        disks: &disks,
    };
    let excerpt = issue::excerpt(&log_text, home.as_deref());
    let title = issue::title(VERSION, &steps);
    let body = issue::body(&facts, &excerpt);

    if dry_run {
        println!("title: {title}");
        println!();
        println!("{body}");
        return Ok(ExitCode::SUCCESS);
    }

    let Some(token) = token() else {
        println!("No SKOOP_REPORT_TOKEN - nothing was sent.");
        println!("Create the issue yourself at https://github.com/{}/issues/new", repo());
        println!();
        println!("title: {title}");
        println!();
        println!("{body}");
        return Ok(ExitCode::from(1));
    };

    match post(&repo(), &token, &title, &body) {
        Ok(url) => {
            println!("Filed {url}");
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => {
            eprintln!("skoopub report: {err}");
            Ok(ExitCode::from(1))
        }
    }
}

fn value(args: &[String], index: &mut usize) -> Result<String, String> {
    let flag = args[*index].clone();
    let value = args
        .get(*index + 1)
        .cloned()
        .ok_or_else(|| format!("`{flag}` needs a value (try `skoopub report --help`)"))?;
    *index += 2;
    Ok(value)
}
