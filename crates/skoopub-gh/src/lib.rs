//! `skoopub gh`: is an account stored for the GitHub CLI, and wire it into git.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use skoopub_core::{field, find_program, path_dirs, scoop_roots};

const DEFAULT_HOST: &str = "github.com";

const GH_HELP: &str = "\
skoopub gh - gh login state, and git wired to it

Usage:
  skoopub gh status [--hostname <host>] [--quiet]
  skoopub gh setup [--skip-login] [--force-login]
  skoopub gh --help

status reads the account gh stored for <host> (default github.com) instead of
asking GitHub: `gh auth status` tests the token against the API, so a network
hiccup or a token that is merely due for its hourly refresh exits 1 and reads
as \"not logged in\" - the installer then asks for a login that already exists.
Config lookup: GH_CONFIG_DIR, then %AppData%\\GitHub CLI (XDG_CONFIG_HOME/gh or
~/.config/gh elsewhere). When hosts.yml names no user, `gh auth token` decides.

setup is the whole `git push` fix: install gh with Scoop when it is missing, turn
on refreshable tokens, log in with `gh auth login` only when no account is
stored, run `gh auth setup-git` and check that
credential.https://github.com.helper is wired. --skip-login stops before the
interactive login (the installer passes it when there is no console),
--force-login logs in again on top of a stored account.

Exit codes: 0 ok / an account is stored, 1 not logged in or a step failed,
2 bad usage.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("status") => status(&args[1..]),
        Some("setup") => setup(&args[1..]),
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
            account
                .as_deref()
                .unwrap_or("not logged in (run `gh auth login`)"),
        );
    }
    Ok(match account {
        Some(_) => ExitCode::SUCCESS,
        None => ExitCode::from(1),
    })
}

/// The whole `git push` fix, in the order the installer used to run it.
fn setup(args: &[String]) -> Result<ExitCode, String> {
    let mut skip_login = false;
    let mut force_login = false;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{GH_HELP}");
                return Ok(ExitCode::SUCCESS);
            }
            "--skip-login" => skip_login = true,
            "--force-login" => force_login = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub gh setup` (try `skoopub gh --help`)"
                ))
            }
        }
    }
    if skip_login && force_login {
        return Err("`--skip-login` and `--force-login` cannot be combined".into());
    }

    let host = DEFAULT_HOST;
    let gh = ensure_gh()?;
    // Best effort, like before: gh refreshes these tokens on its own and an
    // older gh may not know the key.
    let _ = Command::new(&gh)
        .args(["config", "set", "expiring_credentials", "enabled"])
        .status();

    println!("gh");
    field("gh", &gh.display().to_string());
    field("host", host);

    let account = stored_account(host).or_else(|| token_from(&gh, host));
    if force_login || account.is_none() {
        if skip_login {
            field("account", "not logged in");
            println!("result: skipped the login (run `gh auth login`, then re-run this script)");
            return Ok(ExitCode::SUCCESS);
        }
        println!("logging in: gh auth login (follow the prompts)");
        let mut child = Command::new(&gh)
            .args([
                "auth",
                "login",
                "--hostname",
                host,
                "--git-protocol",
                "https",
                "--skip-ssh-key",
                "-c",
            ])
            .spawn()
            .map_err(|err| format!("could not start {}: {err}", gh.display()))?;
        let status = skoopub_core::progress::wait(&mut child, "gh auth login")
            .map_err(|err| format!("could not wait for gh auth login: {err}"))?;
        if !status.success() {
            return Err(format!(
                "gh auth login failed (exit {})",
                status.code().unwrap_or(-1)
            ));
        }
    }

    let account = match stored_account(host).or_else(|| token_from(&gh, host)) {
        Some(account) => account,
        None => {
            return Err(format!(
                "gh auth login finished but no account is stored for {host} (run `gh auth login`)"
            ))
        }
    };
    field("account", &account);

    let mut child = Command::new(&gh)
        .args(["auth", "setup-git"])
        .spawn()
        .map_err(|err| format!("could not start {}: {err}", gh.display()))?;
    let status = skoopub_core::progress::wait(&mut child, "gh auth setup-git")
        .map_err(|err| format!("could not wait for gh auth setup-git: {err}"))?;
    if !status.success() {
        return Err(format!(
            "gh auth setup-git failed (exit {})",
            status.code().unwrap_or(-1)
        ));
    }

    let helper = git_helper();
    if !helper_is_wired(&helper) {
        return Err(format!(
            "git credential helper was not configured: {helper}"
        ));
    }
    field("git", &helper);
    println!("result: ok");
    Ok(ExitCode::SUCCESS)
}

/// `gh` may be a Scoop shim or a real install; look where the installer puts it.
fn find_gh() -> Option<PathBuf> {
    let mut dirs = path_dirs();
    for root in scoop_roots() {
        dirs.push(root.join("shims"));
        dirs.push(root.join("apps").join("gh").join("current").join("bin"));
    }
    find_program("gh", &dirs)
}

/// The installer runs `skoopub gh setup` before any checkout exists, so gh may
/// not be installed yet: install it with Scoop instead of failing the step.
fn ensure_gh() -> Result<PathBuf, String> {
    if let Some(gh) = find_gh() {
        return Ok(gh);
    }
    let provider = skoopub_scoop::detect().ok_or(
        "gh is not installed and Scoop was not found (install Scoop, then `scoop install gh`)",
    )?;
    println!("  installing gh with Scoop");
    // The shim is a .cmd, so it needs cmd /c. `--no-update-scoop` keeps this
    // install from racing Scoop's own self-update.
    let mut child = Command::new("cmd")
        .arg("/c")
        .arg(&provider.shim)
        .args(gh_install_args())
        .spawn()
        .map_err(|err| format!("could not start {}: {err}", provider.shim.display()))?;
    let status = skoopub_core::progress::wait(&mut child, "scoop install gh")
        .map_err(|err| format!("could not wait for scoop install gh: {err}"))?;
    if !status.success() {
        return Err("scoop install gh failed".to_string());
    }
    find_gh().ok_or_else(|| "scoop installed gh but gh is not in the Scoop shims".to_string())
}

fn gh_install_args() -> [&'static str; 3] {
    ["install", "gh", "--no-update-scoop"]
}

fn git_helper() -> String {
    let Some(git) = find_program("git", &path_dirs()) else {
        return String::new();
    };
    let Ok(output) = Command::new(git)
        .args([
            "config",
            "--global",
            "--get",
            "credential.https://github.com.helper",
        ])
        .output()
    else {
        return String::new();
    };
    if !output.status.success() {
        return String::new();
    }
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// `gh auth setup-git` writes `... auth git-credential`; anything else (a store
/// such as manager-core) means git is still asking for a username.
fn helper_is_wired(helper: &str) -> bool {
    let words: Vec<&str> = helper.split_whitespace().collect();
    matches!(words.as_slice(), [.., "auth", "git-credential"])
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
    env::var_os("HOME").map(|home| {
        PathBuf::from(home)
            .join(".config")
            .join("gh")
            .join("hosts.yml")
    })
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
    token_from(&find_gh()?, host)
}

fn token_from(gh: &Path, host: &str) -> Option<String> {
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
        assert!(run(&["setup".into(), "--nope".into()]).is_err());
        assert!(run(&[
            "setup".into(),
            "--skip-login".into(),
            "--force-login".into()
        ])
        .is_err());
    }

    #[test]
    fn a_missing_gh_is_installed_without_a_scoop_self_update() {
        assert_eq!(gh_install_args(), ["install", "gh", "--no-update-scoop"]);
    }

    #[test]
    fn a_helper_is_wired_only_when_it_ends_in_gh_auth() {
        assert!(helper_is_wired(
            "!'C:\\Program Files\\GitHub CLI\\gh.exe' auth git-credential"
        ));
        assert!(helper_is_wired("gh auth git-credential"));
        assert!(!helper_is_wired("manager-core"));
        assert!(!helper_is_wired(""));
        assert!(!helper_is_wired("auth git-credential-manager"));
    }
}
