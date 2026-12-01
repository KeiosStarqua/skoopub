//! `skoopub firefox`: back up and restore the open tabs and tab groups, and
//! repoint stale shell classes at the installed browser.

use std::path::PathBuf;
use std::process::ExitCode;

mod json;
mod lz4;
mod policy;
mod profiles;
mod recovery;
mod reinstall;
mod session_view;
mod sessions;

const FIREFOX_HELP: &str = "\
skoopub firefox - back up and restore Firefox tabs and tab groups

Usage:
  skoopub firefox status [--profile <dir>]     list sessions with their tabs
  skoopub firefox backup [--out <dir>] [--profile <dir>]
  skoopub firefox restore [--from <file>] [--profile <dir>]
  skoopub firefox repair [--dry-run]           repoint stale shell classes
  skoopub firefox repair-profiles [--dry-run]  open the restored profile after a restore
  skoopub firefox policy [--no-backup]         deploy the enterprise policy, set as default
  skoopub firefox reinstall [--script <restore-backup.ps1>] [--stamp <s>] [--user <u>]
                            [--no-restore] [--no-start]
                                               reinstall the pinned build, restore the profile
  skoopub firefox --help

Firefox stores the open windows, tabs and tab groups in mozLz4 session files.
backup copies every session file into a timestamped folder next to a readable
tabs.txt, so the tabs survive any profile move. restore copies a session into
the profile Firefox actually opens and sets browser.startup.page=3 so it
reopens the windows and tabs. Close Firefox before restoring: it rewrites its
session on exit.

repair-profiles fixes the profile selection after a snapshot restore, which
brings profiles.ini and installs.ini from another install: their Install
entries name profiles that are not here, so Firefox creates a fresh empty
profile instead of opening the restored one (no logins, no extensions). The
profiles whose folder is missing are dropped, one restored profile becomes the
default and every Install entry points at it. Close Firefox first.

reinstall is the native apps/firefox/reinstall.ps1: it stops Firefox, uninstalls
the Scoop package and its leftover tree, installs the version pinned in
manifests/scoop.json, deploys the policy, restores the newest profile snapshot
(core/restore-backup.ps1 -Only firefox), repairs the profile selection and
starts Firefox. Back up first: the restore overwrites the profiles.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.is_empty() || args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{FIREFOX_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if args[0] == "policy" {
        return policy::run(&args[1..]);
    }
    if args[0] == "reinstall" {
        return reinstall::run(&args[1..]);
    }
    if args[0] == "repair-profiles" {
        if let Some(bad) = args[1..].iter().find(|arg| arg.as_str() != "--dry-run") {
            return Err(format!(
                "unknown argument `{bad}` for `skoopub firefox repair-profiles` (try `skoopub firefox --help`)"
            ));
        }
        let root = profiles::firefox_root()
            .ok_or("no Firefox profile folder (%APPDATA%\\Mozilla\\Firefox)")?;
        return profiles::repair_selection(&root, args[1..].iter().any(|arg| arg == "--dry-run"));
    }
    let command = args[0].as_str();
    let (profile_arg, rest) = take_option(&args[1..], "--profile");
    let root = profiles::firefox_root()
        .ok_or("no Firefox profile folder (%APPDATA%\\Mozilla\\Firefox)")?;
    let profile = || -> Result<PathBuf, String> {
        let dir = match profile_arg.clone() {
            Some(dir) => PathBuf::from(dir),
            None => profiles::active_profile(&root)
                .ok_or_else(|| format!("no Firefox profile found in {}", root.display()))?,
        };
        if dir.is_dir() {
            Ok(dir)
        } else {
            Err(format!("{} is not a profile directory", dir.display()))
        }
    };
    match command {
        "status" => sessions::status(&profile()?),
        "backup" => {
            let (out_arg, _) = take_option(&rest, "--out");
            let out = match out_arg {
                Some(dir) => PathBuf::from(dir),
                None => sessions::default_backup_dir(),
            };
            sessions::backup(&profile()?, &out)
        }
        "restore" => {
            let (from_arg, _) = take_option(&rest, "--from");
            let from = from_arg.map(PathBuf::from);
            sessions::restore(&profile()?, from.as_deref())
        }
        "repair" => {
            if let Some(bad) = rest.iter().find(|arg| arg.as_str() != "--dry-run") {
                return Err(format!(
                    "unknown argument `{bad}` for `skoopub firefox repair` (try `skoopub firefox --help`)"
                ));
            }
            recovery::repair(rest.iter().any(|arg| arg == "--dry-run"))
        }
        other => Err(format!(
            "unknown `skoopub firefox` command `{other}` (try `skoopub firefox --help`)"
        )),
    }
}

/// `--name value` or `--name=value`; returns the value and the leftover args.
fn take_option(args: &[String], name: &str) -> (Option<String>, Vec<String>) {
    let mut value = None;
    let mut rest = Vec::new();
    let mut at = 0;
    while at < args.len() {
        if args[at] == name && at + 1 < args.len() {
            value = Some(args[at + 1].clone());
            at += 2;
        } else if let Some(inline) = args[at].strip_prefix(&format!("{name}=")) {
            value = Some(inline.to_string());
            at += 1;
        } else {
            rest.push(args[at].clone());
            at += 1;
        }
    }
    (value, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_option_accepts_both_spellings_and_keeps_the_rest() {
        let args = vec![
            "--profile".to_string(),
            "C:/p".to_string(),
            "extra".to_string(),
        ];
        let (value, rest) = take_option(&args, "--profile");
        assert_eq!(value.as_deref(), Some("C:/p"));
        assert_eq!(rest, vec!["extra".to_string()]);

        let args = vec!["--profile=C:/q".to_string()];
        let (value, rest) = take_option(&args, "--profile");
        assert_eq!(value.as_deref(), Some("C:/q"));
        assert!(rest.is_empty());
    }
}
