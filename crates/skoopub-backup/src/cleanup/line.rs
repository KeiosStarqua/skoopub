//! `skoopub backup line`: snapshot the LINE desktop profile without wiping it.
//! The wxSQLite3 chat database under `%LOCALAPPDATA%\LINE\Data` is the only copy
//! of the desktop history, so it is copied with LINE closed; the shutdown
//! cleanup signs the account out after the upload is verified.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use skoopub_windows::local_stamp;

use super::{args, resolve_user, snapshot_stamp, stage, tailscale, upload, Log};
use crate::plans::LocalPaths;

const HELP: &str = "\
skoopub backup line - back up LINE desktop chat data to acer-ubuntu (nothing is removed)

Usage:
  skoopub backup line [options]

Options:
  --user <name>         SSH user on the backup machine (default: SKOOP_BACKUP_USER,
                        then %LOCALAPPDATA%\\skoop\\backup-user, then a prompt)
  --target-host <host>  tailnet machine that receives the snapshot (acer-ubuntu)
  --dry-run             print what would happen; copy, upload and change nothing
  --help                show this help

The snapshot goes to ~/skoop-backups/line/<stamp>/line and holds
%LOCALAPPDATA%\\LINE\\Data (chat database, settings and login tokens; downloaded
plugins excluded). LINE is closed for the copy. The database key comes from the
LINE server at sign-in, so restore it under the same account.";

pub fn run(list: &[String]) -> Result<ExitCode, String> {
    if list.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut options = args::Options::new();
    let mut index = 0;
    while index < list.len() {
        let flag = list[index].clone();
        let value = |index: &mut usize| -> Result<String, String> {
            *index += 1;
            list.get(*index)
                .cloned()
                .ok_or_else(|| format!("`{flag}` needs a value"))
        };
        match flag.as_str() {
            "--user" => options.user = Some(value(&mut index)?),
            "--target-host" => options.target_host = value(&mut index)?,
            "--dry-run" => options.dry_run = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub backup line` (try `--help`)"
                ))
            }
        }
        index += 1;
    }

    let base_dir = LocalPaths::from_env().local_appdata.join("skoop/backup");
    // One log, rewritten each run, like `backup claude`.
    let log = Log::new(base_dir.join("line-backup.log"));
    let Some(user) = resolve_user(&options, &log) else {
        return Ok(ExitCode::from(1));
    };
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
        log.line("DRYRUN would stop LINE, stage %LOCALAPPDATA%\\LINE\\Data, upload it, verify over ssh, then delete staging");
        return Ok(());
    }
    if !tailscale::ensure(&options.target_host, log) {
        return Err(
            "Tailscale is not running / target host does not resolve - backup aborted".to_string(),
        );
    }
    upload::check_tools()?;
    let stamp = snapshot_stamp(&local_stamp());
    let staging = base_dir.join(format!("line-{stamp}"));
    let result = send(&LocalPaths::from_env(), &staging, &stamp, &peer, log);
    // The staged copy holds the login tokens, so it goes even after a failure.
    let _ = fs::remove_dir_all(&staging);
    match result? {
        Some(remote) => log.line(format!("done. Remote backup: {remote}")),
        None => return Err("no LINE data found; nothing was backed up".to_string()),
    }
    Ok(())
}

/// Stage one snapshot; `None` when LINE was never used on this PC. Shared with
/// the shutdown cleanup, which uploads every staged folder in one stream.
pub(super) fn stage_snapshot(
    paths: &LocalPaths,
    staging: &Path,
    log: &Log,
) -> Result<Option<upload::Bundle>, String> {
    let root = staging.join("line");
    if !stage::line(paths, &root, log)? {
        return Ok(None);
    }
    let required: Vec<String> = stage::main_chat_database(&root.join("db"))
        .map(|name| vec![format!("db/{name}")])
        .unwrap_or_default();
    Ok(Some(upload::Bundle {
        folder: "line".to_string(),
        remote_path: "skoop-backups/line".to_string(),
        required,
        min_files: 1,
    }))
}

/// Stage and upload one snapshot on its own; `None` when LINE was never used.
pub(super) fn send(
    paths: &LocalPaths,
    staging: &Path,
    stamp: &str,
    peer: &str,
    log: &Log,
) -> Result<Option<String>, String> {
    let Some(bundle) = stage_snapshot(paths, staging, log)? else {
        return Ok(None);
    };
    upload::send_all(staging, stamp, peer, std::slice::from_ref(&bundle), log)
        .map(|mut labels| labels.pop())
}
