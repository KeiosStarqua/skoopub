//! `skoopub backup cleanup`: the shutdown snapshot and sign-in wipe the
//! scheduled task runs.
//!
//! Order is behaviour: stage and upload every snapshot, verify each remote copy,
//! and only then touch local credentials. A failed upload returns before any
//! wipe.

mod args;
pub(crate) mod claude;
mod guard;
mod json;
pub(crate) mod line;
pub(crate) mod shutdown;
mod stage;
mod tailscale;
pub(crate) mod upload;
mod wipe;

use std::env;
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use skoopub_windows::local_stamp;

use crate::plans::LocalPaths;
use crate::{backup_user_path, cloudflare, read_firefox_profiles, App, Transport};

/// `yyyyMMdd-HHmmss` from `local_stamp` as the scripts' `yyyy-MM-dd-HHmmss`
/// snapshot folder name.
pub(crate) fn snapshot_stamp(compact: &str) -> String {
    if compact.len() >= 15 && compact.as_bytes()[8] == b'-' {
        format!(
            "{}-{}-{}-{}",
            &compact[0..4],
            &compact[4..6],
            &compact[6..8],
            &compact[9..]
        )
    } else {
        compact.to_string()
    }
}

/// `HH:mm:ss` for the `[hh:mm:ss]` log prefix.
pub(crate) fn clock(compact: &str) -> String {
    if compact.len() >= 15 {
        format!(
            "{}:{}:{}",
            &compact[9..11],
            &compact[11..13],
            &compact[13..15]
        )
    } else {
        compact.to_string()
    }
}

pub(crate) struct Log {
    path: PathBuf,
}

impl Log {
    pub(crate) fn new(path: PathBuf) -> Self {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        // The script truncated the log before the first line.
        let _ = fs::write(&path, b"");
        Self { path }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn line(&self, message: impl AsRef<str>) {
        let line = format!("[{}] {}", clock(&local_stamp()), message.as_ref());
        println!("{line}");
        let appended = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut file| writeln!(file, "{line}"));
        if let Err(err) = appended {
            println!("[cleanup] WARNING: could not write log file: {err}");
        }
    }

    pub(crate) fn warn(&self, message: impl AsRef<str>) {
        self.line(format!("warning: {}", message.as_ref()));
    }
}

/// `Remove-Path`: log-only on a dry run, a no-op when it is already gone.
pub(crate) fn remove_path(path: &Path, recurse: bool, dry_run: bool, log: &Log) -> bool {
    if !path.exists() {
        log.line(format!("not present: {}", path.display()));
        return true;
    }
    if dry_run {
        log.line(format!("DRYRUN remove: {}", path.display()));
        return true;
    }
    let removed = if path.is_dir() {
        if recurse {
            fs::remove_dir_all(path)
        } else {
            fs::remove_dir(path)
        }
    } else {
        fs::remove_file(path)
    };
    match removed {
        Ok(()) => {
            log.line(format!("removed: {}", path.display()));
            true
        }
        Err(err) => {
            log.warn(format!("could not remove {}: {err}", path.display()));
            false
        }
    }
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{}", args::HELP);
        return Ok(ExitCode::SUCCESS);
    }
    let options = args::parse(args)?;
    Ok(execute(&options))
}

fn execute(options: &args::Options) -> ExitCode {
    let paths = LocalPaths::from_env();
    let base_dir = options
        .staging_dir
        .clone()
        .unwrap_or_else(|| paths.local_appdata.join("skoop/backup"));
    let stamp = snapshot_stamp(&local_stamp());

    // The guard half of the old pair: the task passes --max-age-minutes 10 so a
    // manual cleanup that just finished is not repeated during shutdown.
    if options.max_age_minutes > 0 {
        let marker = guard::last_cleanup_path(&base_dir);
        let age = guard::age_minutes(&marker);
        if !options.force {
            if let Some(minutes) = age {
                if minutes < options.max_age_minutes as f64 {
                    guard::log_line(&format!(
                        "skip cleanup: last success {minutes:.1} min ago ({})",
                        marker.display()
                    ));
                    return ExitCode::SUCCESS;
                }
            }
        }
        match age {
            Some(minutes) if !options.force => guard::log_line(&format!(
                "last success is {minutes:.1} min old; running cleanup"
            )),
            Some(_) => guard::log_line("force requested; running cleanup"),
            None => guard::log_line("no last-cleanup stamp; running cleanup"),
        }
    }

    let log_path = options
        .log_path
        .clone()
        .unwrap_or_else(|| base_dir.join(format!("cleanup-{stamp}.log")));
    let log = Log::new(log_path);
    log.line(format!("log file: {}", log.path().display()));

    if options.skip_backup && !options.dry_run && !options.force {
        log.line("Refusing to remove auth without a verified backup. Re-run with --force or omit --skip-backup.");
        return ExitCode::from(1);
    }

    let mut remote_backups: Vec<String> = Vec::new();
    let mut staging_removed = true;
    // A stale `profiles.ini` entry is dropped before staging, as the script did:
    // a profile without `prefs.js` is not a profile Firefox is using.
    let profiles: Vec<PathBuf> = if options.skip_backup {
        Vec::new()
    } else {
        read_firefox_profiles(&paths)
            .into_iter()
            .filter(|profile| profile.join("prefs.js").is_file())
            .collect()
    };
    if !options.skip_backup {
        let user = match options.transport {
            Transport::Tailscale => {
                let Some(user) = resolve_user(options, &log) else {
                    return ExitCode::from(1);
                };
                log.line(format!("backup target: {user}@{}", options.target_host));
                if !options.dry_run && !tailscale::ensure(&options.target_host, &log) {
                    log.line("Tailscale is not running / target host does not resolve - backup aborted");
                    return ExitCode::from(1);
                }
                user
            }
            Transport::R2 => {
                log.line("backup target: Cloudflare R2 (wrangler)");
                String::new()
            }
        };

        if options.dry_run {
            log.line("DRYRUN would stage Firefox + Vicinae + Atuin + Pear Desktop + OpenCode + Claude Code + LINE + any --backup-path targets locally, upload each, verify, then delete staging");
        } else {
            if options.transport == Transport::Tailscale {
                if let Err(message) = upload::check_tools() {
                    log.line(message);
                    return ExitCode::from(1);
                }
            }
            let staging = base_dir.join(&stamp);
            let outcome = upload_all(
                options,
                &paths,
                &profiles,
                &staging,
                &stamp,
                &user,
                &log,
                &mut remote_backups,
            );
            if let Err(message) = outcome {
                log.line(message);
                return ExitCode::from(1);
            }
            log.line("remote backups verified - auth cleanup may proceed");
            // The staging copy holds sign-in tokens, so a failed delete is a
            // failed cleanup, not a warning.
            staging_removed = remove_path(&staging, true, false, &log);
        }
    }

    let mut wiped = staging_removed;
    if options.backup_only {
        log.line("BackupOnly: skipping all auth removal");
    } else {
        wiped &= wipe::github(&log, options.dry_run);
        if !options.no_ssh {
            wiped &= wipe::ssh(&log, options.dry_run);
        }
        wiped &= wipe::herdr(&log, options.dry_run);
        if !options.no_opencode {
            wiped &= wipe::opencode(&log, options.dry_run);
        }
        if options.wipe_storage_auth {
            wiped &= wipe::storage_root(&log, options.dry_run);
        }
        wiped &= wipe::tailscale(&log, options.dry_run);
        if !options.no_pear {
            wiped &= wipe::pear(&paths, &log, options.dry_run);
        }
        if !options.no_line {
            wiped &= wipe::line(&paths, &log, options.dry_run);
        }
        if !options.keep_firefox_logins {
            wiped &= wipe::firefox_logins(&profiles, &log, options.dry_run);
        }
    }

    if !skoopub_windows::processes_named("firefox.exe").is_empty() {
        log.line(
            "Firefox is running - close it and reopen before use so the login changes take effect",
        );
    }
    if !skoopub_windows::processes_named("YouTube Music.exe").is_empty() {
        log.line("Pear Desktop is running - close it and reopen before use so the login changes take effect");
    }
    if options.dry_run {
        log.line("DRYRUN complete; nothing was changed");
        return ExitCode::SUCCESS;
    }

    let backups = if remote_backups.is_empty() {
        "(none)".to_string()
    } else {
        remote_backups.join(", ")
    };
    log.line(format!("done. Remote backups: {backups}"));
    log.line(format!("log saved: {}", log.path().display()));

    if !options.backup_only {
        // The guard reads this stamp's age to skip a duplicate cleanup.
        let marker = guard::last_cleanup_path(&base_dir);
        let host = env::var("COMPUTERNAME").unwrap_or_default();
        let body = guard::marker_json(
            &guard::iso_local(&stamp),
            &remote_backups,
            &log.path().to_string_lossy(),
            &host,
        );
        if let Some(parent) = marker.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                log.warn(format!("could not create {}: {err}", parent.display()));
            }
        }
        if let Err(err) = fs::write(&marker, body) {
            log.warn(format!(
                "could not write the last-cleanup stamp {}: {err}",
                marker.display()
            ));
        }
        log.line(format!("last cleanup stamp: {}", marker.display()));

        let history = base_dir.join(guard::HISTORY);
        let entry = format!(
            "{}\tOK\tauth-removed\tbackups={}",
            guard::iso_local(&stamp),
            remote_backups.join("; ")
        );
        let _ = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&history)
            .and_then(|mut file| writeln!(file, "{entry}"));
    }

    if wiped {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn resolve_user(options: &args::Options, log: &Log) -> Option<String> {
    if let Some(user) = &options.user {
        let user = user.trim();
        if !user.is_empty() {
            return Some(user.to_string());
        }
    }
    if let Ok(user) = env::var("SKOOP_BACKUP_USER") {
        let user = user.trim();
        if !user.is_empty() {
            return Some(user.to_string());
        }
    }
    let paths = LocalPaths::from_env();
    if let Ok(cached) = fs::read_to_string(backup_user_path(&paths.markers_dir())) {
        if let Some(first) = cached.lines().next() {
            let first = first.trim();
            if !first.is_empty() {
                return Some(first.to_string());
            }
        }
    }
    if options.dry_run {
        return Some("USER".to_string());
    }
    if !std::io::stdin().is_terminal() {
        log.line("SSH user is required in a non-interactive shell. Re-run with --user <username>.");
        return None;
    }
    print!("SSH user for {}: ", options.target_host);
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return None;
    }
    let answer = answer.trim();
    if answer.is_empty() {
        log.line("SSH user cannot be empty.");
        return None;
    }
    Some(answer.to_string())
}

fn required_paths(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect()
}

fn bundle(app: App, remote_path: &str, required: Vec<String>, min_files: usize) -> upload::Bundle {
    upload::Bundle {
        folder: app.dir_name().to_string(),
        remote_path: remote_path.to_string(),
        required,
        min_files,
    }
}

#[allow(clippy::too_many_arguments)]
fn upload_all(
    options: &args::Options,
    paths: &LocalPaths,
    profiles: &[PathBuf],
    staging: &Path,
    stamp: &str,
    user: &str,
    log: &Log,
    remote_backups: &mut Vec<String>,
) -> Result<(), String> {
    let peer = format!("{user}@{}", options.target_host);
    // Every snapshot is staged first, then travels in one compressed stream.
    let mut bundles: Vec<upload::Bundle> = Vec::new();

    let firefox_root = staging.join("firefox");
    stage::ensure_dir(&firefox_root)?;
    let firefox = App::Firefox.snapshot_plan(paths, stamp, profiles);
    stage::firefox(&firefox, &firefox_root, log)?;
    let firefox_files = stage::count_files(&firefox_root).unwrap_or_else(|err| {
        log.warn(err);
        0
    });
    log.line(format!(
        "local staging complete: {} files, {:.1} MB",
        firefox_files,
        stage::dir_size(&firefox_root) as f64 / 1_048_576.0
    ));
    bundles.push(bundle(
        App::Firefox,
        &options.remote_path,
        required_paths(&firefox.required),
        firefox.min_files,
    ));

    for custom in &options.backup_paths {
        let leaf = custom
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "custom".to_string());
        if !custom.exists() {
            // An explicitly requested path that is not there is a failed backup,
            // not something to skip while the auth wipe goes ahead.
            return Err(format!(
                "custom backup path not found: {}",
                custom.display()
            ));
        }
        let custom_root = staging.join(format!("custom-{leaf}"));
        stage::ensure_dir(&custom_root)?;
        if custom.is_dir() {
            for entry in fs::read_dir(custom)
                .map_err(|err| format!("could not read {}: {err}", custom.display()))?
                .flatten()
            {
                stage::copy_entry(&entry.path(), &custom_root.join(entry.file_name()), log);
            }
        } else {
            stage::copy_entry(custom, &custom_root.join(&leaf), log);
        }
        let custom_files = stage::count_files(&custom_root).unwrap_or_else(|err| {
            log.warn(err);
            0
        });
        log.line(format!(
            "staged custom path: {} -> {} ({} files)",
            custom.display(),
            custom_root.display(),
            custom_files
        ));
        bundles.push(upload::Bundle {
            folder: format!("custom-{leaf}"),
            remote_path: options.backup_remote_path.clone(),
            required: Vec::new(),
            min_files: 1,
        });
    }

    if !options.no_vicinae {
        let root = staging.join("vicinae");
        let plan = App::Vicinae.snapshot_plan(paths, stamp, &[]);
        if stage::vicinae(&options.vicinae_data_dir, &root, log) {
            bundles.push(bundle(
                App::Vicinae,
                &options.vicinae_remote_path,
                required_paths(&plan.required),
                plan.min_files,
            ));
        }
    }

    if !options.no_atuin {
        let root = staging.join("atuin");
        if stage::atuin(&options.atuin_home, &root, log) {
            let plan = App::Atuin.snapshot_plan(paths, stamp, &[]);
            bundles.push(bundle(
                App::Atuin,
                &options.atuin_remote_path,
                vec!["data/history.db".to_string()],
                plan.min_files,
            ));
        }
    }

    if !options.no_pear {
        let root = staging.join("pear");
        if stage::pear(paths, &root, log)? {
            bundles.push(bundle(
                App::Pear,
                &options.pear_remote_path,
                Vec::new(),
                App::Pear.snapshot_plan(paths, stamp, &[]).min_files,
            ));
        }
    }

    if !options.no_opencode {
        let root = staging.join("opencode");
        if stage::opencode(paths, &root, log)? {
            let required = if root.join("auth/export.json").is_file() {
                vec!["auth/export.json".to_string()]
            } else {
                Vec::new()
            };
            bundles.push(bundle(
                App::OpenCode,
                &options.opencode_remote_path,
                required,
                App::OpenCode.snapshot_plan(paths, stamp, &[]).min_files,
            ));
        }
    }

    if !options.no_claude {
        if let Some(bundle) = claude::stage_snapshot(paths, staging, stamp, log)? {
            bundles.push(bundle);
        }
    }

    if !options.no_line {
        if let Some(bundle) = line::stage_snapshot(paths, staging, log)? {
            bundles.push(bundle);
        }
    }

    if !options.no_ssh {
        let root = staging.join("ssh");
        let plan = App::Ssh.snapshot_plan(paths, stamp, &[]);
        if stage::ssh(&plan, &root, log)? {
            bundles.push(bundle(
                App::Ssh,
                &options.ssh_remote_path,
                Vec::new(),
                plan.min_files,
            ));
        }
    }

    if !options.no_repos {
        let root = staging.join("repos");
        let plan = App::Repos.snapshot_plan(paths, stamp, &[]);
        if stage::repos(&plan, &root, log) {
            bundles.push(bundle(
                App::Repos,
                &options.repos_remote_path,
                required_paths(&plan.required),
                plan.min_files,
            ));
        }
    }

    if bundles.is_empty() {
        return Err(
            "nothing was staged; refusing to remove auth without a verified backup".to_string(),
        );
    }
    match options.transport {
        Transport::Tailscale => {
            remote_backups.extend(upload::send_all(staging, stamp, &peer, &bundles, log)?);
        }
        Transport::R2 => {
            let wrangler = cloudflare::check(log)?;
            let config = cloudflare::Config::from_env();
            remote_backups.extend(cloudflare::upload_package(
                &config, &wrangler, staging, stamp, &bundles, log,
            )?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_convert_to_the_script_formats() {
        assert_eq!(snapshot_stamp("20261129-120000"), "2026-11-29-120000");
        assert_eq!(snapshot_stamp("2026-11-29-120000"), "2026-11-29-120000");
        assert_eq!(snapshot_stamp("weird"), "weird");
        assert_eq!(clock("20261129-120000"), "12:00:00");
        assert_eq!(clock("bad"), "bad");
    }

    #[test]
    fn required_paths_use_posix_separators_for_the_remote_check() {
        assert_eq!(
            required_paths(&[
                PathBuf::from("profiles.ini"),
                PathBuf::from("data").join("history.db"),
            ]),
            vec!["profiles.ini".to_string(), "data/history.db".to_string()]
        );
    }
}
