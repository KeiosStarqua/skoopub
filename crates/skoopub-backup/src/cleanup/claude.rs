//! `skoopub backup claude`: snapshot Claude Code data only, with nothing wiped,
//! and the per-user scheduled task that repeats it.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use skoopub_windows::local_stamp;

use super::{args, required_paths, resolve_user, snapshot_stamp, stage, tailscale, upload, Log};
use crate::plans::LocalPaths;
use crate::App;

const TASK_NAME: &str = "SkoopClaudeBackup";
const DEFAULT_HOURS: u32 = 4;

const HELP: &str = "\
skoopub backup claude - back up Claude Code data to acer-ubuntu (nothing is removed)

Usage:
  skoopub backup claude [options]

Options:
  --user <name>         SSH user on the backup machine (default: SKOOP_BACKUP_USER,
                        then %LOCALAPPDATA%\\skoop\\backup-user, then a prompt)
  --target-host <host>  tailnet machine that receives the snapshot (acer-ubuntu)
  --install             create or update the SkoopClaudeBackup scheduled task
  --every-hours <n>     task interval for --install, 1-23 (default 4)
  --remove              delete the scheduled task
  --dry-run             print what would happen; copy, upload and change nothing
  --help                show this help

The snapshot goes to ~/skoop-backups/claude/<stamp>/claude and contains the
Claude Code login token (.credentials.json); protect the backup machine.
`skoopub backup plan claude` lists what is copied.";

#[derive(Debug, Default, Eq, PartialEq)]
struct Request {
    user: Option<String>,
    target_host: Option<String>,
    install: bool,
    remove: bool,
    every_hours: Option<u32>,
    dry_run: bool,
}

fn parse(list: &[String]) -> Result<Request, String> {
    let mut request = Request::default();
    let mut iter = list.iter();
    while let Some(flag) = iter.next() {
        let mut value = || {
            iter.next()
                .cloned()
                .ok_or_else(|| format!("`{flag}` needs a value"))
        };
        match flag.as_str() {
            "--user" => request.user = Some(value()?),
            "--target-host" => request.target_host = Some(value()?),
            "--every-hours" => {
                let raw = value()?;
                let hours = raw
                    .parse()
                    .ok()
                    .filter(|hours| (1..=23).contains(hours))
                    .ok_or_else(|| format!("`--every-hours` needs 1-23, got `{raw}`"))?;
                request.every_hours = Some(hours);
            }
            "--install" => request.install = true,
            "--remove" => request.remove = true,
            "--dry-run" => request.dry_run = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub backup claude` (try `--help`)"
                ))
            }
        }
    }
    if request.install && request.remove {
        return Err("`--install` and `--remove` cannot be combined".to_string());
    }
    if request.every_hours.is_some() && !request.install {
        return Err("`--every-hours` only applies to `--install`".to_string());
    }
    Ok(request)
}

pub fn run(list: &[String]) -> Result<ExitCode, String> {
    if list.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let request = parse(list)?;
    if request.remove {
        let args = ["/Delete", "/F", "/TN", TASK_NAME].map(String::from);
        return schtasks(&args, request.dry_run);
    }

    let mut options = args::Options::new();
    options.user = request.user;
    options.dry_run = request.dry_run;
    if let Some(host) = request.target_host {
        options.target_host = host;
    }
    let base_dir = LocalPaths::from_env().local_appdata.join("skoop/backup");
    // One log, rewritten each run, so a frequent task does not pile up files.
    let log = Log::new(base_dir.join("claude-backup.log"));
    let Some(user) = resolve_user(&options, &log) else {
        return Ok(ExitCode::from(1));
    };

    if request.install {
        // The task runs unattended, so the user is written into its command.
        let exe =
            env::current_exe().map_err(|err| format!("could not locate skoopub.exe: {err}"))?;
        let args = create_args(
            &exe,
            &user,
            &options.target_host,
            request.every_hours.unwrap_or(DEFAULT_HOURS),
        );
        return schtasks(&args, request.dry_run);
    }

    match back_up(&options, &user, &base_dir, &log) {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(message) => {
            log.line(message);
            Ok(ExitCode::from(1))
        }
    }
}

fn back_up(options: &args::Options, user: &str, base_dir: &Path, log: &Log) -> Result<(), String> {
    let peer = format!("{user}@{}", options.target_host);
    log.line(format!("backup target: {peer}"));
    if options.dry_run {
        log.line(
            "DRYRUN would stage Claude Code data, upload it, verify over ssh, then delete staging",
        );
        return Ok(());
    }
    if !tailscale::ensure(&options.target_host, log) {
        return Err(
            "Tailscale is not running / target host does not resolve - backup aborted".to_string(),
        );
    }
    upload::check_tools()?;
    let stamp = snapshot_stamp(&local_stamp());
    // Its own staging root: a shutdown cleanup may be running at the same time.
    let staging = base_dir.join(format!("claude-{stamp}"));
    let result = send(&LocalPaths::from_env(), &staging, &stamp, &peer, log);
    // The staged copy holds the login token, so it goes even after a failure.
    let _ = fs::remove_dir_all(&staging);
    match result? {
        Some(remote) => log.line(format!("done. Remote backup: {remote}")),
        None => return Err("no Claude Code data found; nothing was backed up".to_string()),
    }
    Ok(())
}

/// Stage one snapshot; `None` when there is nothing to save. Shared with the
/// shutdown cleanup, which uploads every staged folder in one stream.
pub(super) fn stage_snapshot(
    paths: &LocalPaths,
    staging: &Path,
    stamp: &str,
    log: &Log,
) -> Result<Option<upload::Bundle>, String> {
    let app = App::Claude;
    let root = staging.join(app.dir_name());
    let plan = app.snapshot_plan(paths, stamp, &[]);
    if !stage::claude(&plan, &root, log)? {
        return Ok(None);
    }
    // The remote check must see the login and account files that were staged.
    let required: Vec<PathBuf> = [".claude.json", ".claude/.credentials.json"]
        .into_iter()
        .map(PathBuf::from)
        .filter(|file| root.join(file).is_file())
        .collect();
    Ok(Some(upload::Bundle {
        folder: app.dir_name().to_string(),
        remote_path: format!("skoop-backups/{}", app.dir_name()),
        required: required_paths(&required),
        min_files: plan.min_files,
    }))
}

/// Stage and upload one snapshot on its own; `None` when there is nothing to save.
pub(super) fn send(
    paths: &LocalPaths,
    staging: &Path,
    stamp: &str,
    peer: &str,
    log: &Log,
) -> Result<Option<String>, String> {
    let Some(bundle) = stage_snapshot(paths, staging, stamp, log)? else {
        return Ok(None);
    };
    upload::send_all(staging, stamp, peer, std::slice::from_ref(&bundle), log)
        .map(|mut labels| labels.pop())
}

fn create_args(exe: &Path, user: &str, target_host: &str, hours: u32) -> Vec<String> {
    let command = format!(
        "\"{}\" backup claude --user \"{user}\" --target-host \"{target_host}\"",
        exe.display()
    );
    let hours = hours.to_string();
    [
        "/Create", "/F", "/TN", TASK_NAME, "/SC", "HOURLY", "/MO", &hours, "/RL", "LIMITED", "/TR",
        &command,
    ]
    .map(String::from)
    .to_vec()
}

fn schtasks(args: &[String], dry_run: bool) -> Result<ExitCode, String> {
    if dry_run {
        println!("DRYRUN schtasks {}", args.join(" "));
        return Ok(ExitCode::SUCCESS);
    }
    let status = Command::new("schtasks")
        .args(args)
        .status()
        .map_err(|err| format!("schtasks could not start: {err}"))?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args_of(list: &[&str]) -> Vec<String> {
        list.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn flags_parse_and_bad_combinations_are_errors() {
        let request = parse(&args_of(&[
            "--install",
            "--every-hours",
            "6",
            "--user",
            "u",
        ]))
        .unwrap();
        assert!(request.install);
        assert_eq!(request.every_hours, Some(6));
        assert_eq!(request.user.as_deref(), Some("u"));
        for bad in [
            &["--bogus"][..],
            &["--user"],
            &["--install", "--remove"],
            &["--every-hours", "4"],
            &["--install", "--every-hours", "0"],
            &["--install", "--every-hours", "24"],
        ] {
            assert!(parse(&args_of(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_task_runs_only_the_claude_backup_unattended() {
        let args = create_args(Path::new("C:\\a b\\skoopub.exe"), "u", "peer", 4);
        assert_eq!(&args[2..8], ["/TN", TASK_NAME, "/SC", "HOURLY", "/MO", "4"]);
        assert_eq!(
            args.last().unwrap(),
            "\"C:\\a b\\skoopub.exe\" backup claude --user \"u\" --target-host \"peer\""
        );
    }
}
