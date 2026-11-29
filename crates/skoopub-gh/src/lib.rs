//! `skoopub gh`: is an account stored for the GitHub CLI, answered offline.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use skoopub_core::{field, find_program, path_dirs};

const DEFAULT_HOST: &str = "github.com";

const GH_HELP: &str = "\
skoopub gh - is gh logged in, answered from its own config (no network)

Usage:
  skoopub gh status [--hostname <host>] [--quiet]
  skoopub gh --help

status reads the account gh stored for <host> (default github.com) instead of
asking GitHub: `gh auth status` tests the token against the API, so a network
hiccup or a token that is merely due for its hourly refresh exits 1 and reads
as \"not logged in\" - the installer then asks for a login that already exists.
Config lookup: GH_CONFIG_DIR, then %AppData%\\GitHub CLI (XDG_CONFIG_HOME/gh or
~/.config/gh elsewhere). When hosts.yml names no user, `gh auth token` decides.

Exit codes: 0 an account is stored, 1 none (run `gh auth login`), 2 bad usage.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("status") => status(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{GH_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub gh` command `{other}` (try `skoopub gh --help`)"
        )),
    }
}

fn status(args: &[String]) -> Result<ExitCode, String> {
    let mut host = DEFAULT_HOST.to_string();
    let mut quiet = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-h" | "--help" => {
                println!("{GH_HELP}");
                return Ok(ExitCode::SUCCESS);
            }
            "--quiet" => quiet = true,
            "--hostname" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or("`--hostname` needs a value (try `skoopub gh --help`)")?;
                host = value.clone();
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub gh status` (try `skoopub gh --help`)"
                ))
            }
        }
        index += 1;
    }

    let account = stored_account(&host).or_else(|| token_account(&host));
    if !quiet {
        println!("gh");
        field("host", &host);
        field(
            "account",
            account.as_deref().unwrap_or("not logged in (run `gh auth login`)"),
        );
    }
    Ok(match account {
        Some(_) => ExitCode::SUCCESS,
        None => ExitCode::from(1),
    })
}

/// `GH_CONFIG_DIR` wins, then the platform default gh itself uses.
fn config_path() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("GH_CONFIG_DIR") {
        return Some(PathBuf::from(dir).join("hosts.yml"));
    }
    if let Some(appdata) = env::var_os("APPDATA") {
        return Some(PathBuf::from(appdata).join("GitHub CLI").join("hosts.yml"));
    }
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(xdg).join("gh").join("hosts.yml"));
    }
    env::var_os("HOME").map(|home| PathBuf::from(home).join(".config").join("gh").join("hosts.yml"))
}

fn stored_account(host: &str) -> Option<String> {
    let text = fs::read_to_string(config_path()?).ok()?;
    account_from_hosts(&text, host)
}

/// The active `user:` inside the requested host block. Host keys sit at column
/// zero, everything they own is indented, so the next flat key ends the block.
fn account_from_hosts(text: &str, host: &str) -> Option<String> {
    let mut inside = false;
    let mut account = None;
    for line in text.lines() {
        let body = line.trim_end();
        let trimmed = body.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !body.starts_with(' ') && !body.starts_with('\t') {
            inside = trimmed.strip_suffix(':') == Some(host);
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        if key.trim() == "user" && !value.trim().is_empty() {
            account = Some(value.trim().to_string());
        }
    }
    account
}

/// A hosts.yml without `user:` still proves the login if gh can hand out a
/// token. Offline in practice: gh only calls GitHub to refresh near-expiry.
fn token_account(host: &str) -> Option<String> {
    let gh = find_program("gh", &path_dirs())?;
    let output = Command::new(gh)
        .args(["auth", "token", "--hostname", host])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let token = String::from_utf8_lossy(&output.stdout);
    (!token.trim().is_empty()).then(|| "(stored token)".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOSTS: &str = "\
github.com:
    git_protocol: https
    users:
        KeiosStarqua:
    user: KeiosStarqua
";

    #[test]
    fn reads_the_active_user_of_the_requested_host() {
        assert_eq!(
            account_from_hosts(HOSTS, "github.com").as_deref(),
            Some("KeiosStarqua")
        );
        assert_eq!(account_from_hosts(HOSTS, "ghe.example.com"), None);
    }

    #[test]
    fn a_host_without_a_user_is_not_logged_in() {
        let text = "github.com:\n    git_protocol: https\n";
        assert_eq!(account_from_hosts(text, "github.com"), None);
        assert_eq!(account_from_hosts("", "github.com"), None);
    }

    #[test]
    fn a_user_of_another_host_does_not_leak() {
        let text = "github.com:\n    user: KeiosStarqua\nghe.example.com:\n    user: someone\n";
        assert_eq!(
            account_from_hosts(text, "ghe.example.com").as_deref(),
            Some("someone")
        );
        assert_eq!(
            account_from_hosts(text, "github.com").as_deref(),
            Some("KeiosStarqua")
        );
        let other = "ghe.example.com:\n    user: someone\n";
        assert_eq!(account_from_hosts(other, "github.com"), None);
    }

    #[test]
    fn a_bad_usage_is_reported() {
        assert!(run(&["status".into(), "--hostname".into()]).is_err());
        assert!(run(&["statuss".into()]).is_err());
    }
}
