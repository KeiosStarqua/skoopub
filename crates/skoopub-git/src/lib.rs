//! `skoopub git`: the author identity set by apps/git/setup-identity.ps1.

use std::path::PathBuf;
use std::process::{Command, ExitCode};

use skoopub_core::{field, find_program, path_dirs, scoop_roots};

const DEFAULT_NAME: &str = "Keios";
const DEFAULT_EMAIL: &str = "git@taquangkhoi.com";

const GIT_HELP: &str = "\
skoopub git - set the git author identity

Usage:
  skoopub git [--name <name>] [--email <email>] [--local]
  skoopub git --help

Writes user.name (default Keios) and user.email (default git@taquangkhoi.com) to
the global git config, or to the current repository with --local. A value that
already matches is left untouched. Exit codes: 0 ok, 2 bad usage.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{GIT_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let (name, email, local) = parse(args)?;

    let git = find_git().ok_or("git not found on PATH or in a Scoop root")?;
    let scope = if local { "--local" } else { "--global" };
    let label = if local { "repository" } else { "global" };

    for (key, value) in [("user.name", name.as_str()), ("user.email", email.as_str())] {
        let current = git_config(&git, scope, key);
        if !needs_write(current.as_deref(), value) {
            field(&format!("git {label} {key}"), &format!("already {value}"));
            continue;
        }
        let status = Command::new(&git)
            .args(["config", scope, key, value])
            .status()
            .map_err(|err| format!("could not run git config: {err}"))?;
        if !status.success() {
            return Err(format!(
                "git config {scope} {key} {value} failed with exit code {}",
                status.code().unwrap_or(-1)
            ));
        }
        field(&format!("git {label} {key}"), &format!("set {value}"));
    }
    field("commits", &format!("{name} <{email}>"));
    Ok(ExitCode::SUCCESS)
}

/// PowerShell switches are case-insensitive and accept one dash; keep both
/// spellings so the documented `-Name` / `-Email` / `-Local` still work.
fn parse(args: &[String]) -> Result<(String, String, bool), String> {
    let mut name = DEFAULT_NAME.to_string();
    let mut email = DEFAULT_EMAIL.to_string();
    let mut local = false;
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].to_ascii_lowercase();
        match flag.as_str() {
            "-name" | "--name" => {
                index += 1;
                name = args
                    .get(index)
                    .cloned()
                    .ok_or("`--name` needs a value (try `skoopub git --help`)")?;
            }
            "-email" | "--email" => {
                index += 1;
                email = args
                    .get(index)
                    .cloned()
                    .ok_or("`--email` needs a value (try `skoopub git --help`)")?;
            }
            "-local" | "--local" => local = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub git` (try `skoopub git --help`)"
                ))
            }
        }
        index += 1;
    }
    Ok((name, email, local))
}

fn needs_write(current: Option<&str>, desired: &str) -> bool {
    current != Some(desired)
}

fn git_config(git: &PathBuf, scope: &str, key: &str) -> Option<String> {
    let output = Command::new(git)
        .args(["config", scope, "--get", key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn find_git() -> Option<PathBuf> {
    find_program("git", &path_dirs()).or_else(|| {
        scoop_roots()
            .iter()
            .find_map(|root| find_program("git", &[root.join("shims")]))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn defaults_match_the_powershell_script() {
        assert_eq!(
            parse(&[]).unwrap(),
            (DEFAULT_NAME.into(), DEFAULT_EMAIL.into(), false)
        );
    }

    #[test]
    fn accepts_documented_switches_in_either_spelling() {
        let (name, email, local) = parse(&args(&[
            "-Name",
            "Ada",
            "--email",
            "ada@example.com",
            "-local",
        ]))
        .unwrap();
        assert_eq!(name, "Ada");
        assert_eq!(email, "ada@example.com");
        assert!(local);
    }

    #[test]
    fn rejects_unknown_arguments_and_missing_values() {
        assert!(parse(&args(&["--scope", "x"])).is_err());
        assert!(parse(&args(&["--name"])).is_err());
    }

    #[test]
    fn only_writes_a_value_that_differs() {
        assert!(!needs_write(Some("Keios"), "Keios"));
        assert!(needs_write(None, "Keios"));
        assert!(needs_write(Some("Someone"), "Keios"));
    }
}
