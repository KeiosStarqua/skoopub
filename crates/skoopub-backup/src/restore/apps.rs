//! What each snapshot is merged into. Every function takes the staged snapshot
//! folder and writes into the live profile, keeping `.bak.<stamp>` copies unless
//! `--no-backup` was passed.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use skoopub_windows::{processes_named, terminate};

use super::copy;
use super::Merge;
use crate::cleanup::Log;
use crate::App;

pub(crate) fn restore(
    app: App,
    stage: &Path,
    stamp: &str,
    options: &Merge,
    log: &Log,
) -> Result<(), String> {
    match app {
        App::Firefox => firefox(stage, stamp, options, log),
        App::Vicinae => vicinae(stage, stamp, options, log),
        App::Atuin => atuin(stage, stamp, options, log),
        App::Pear => pear(stage, stamp, options, log),
        App::OpenCode => opencode(stage, stamp, options, log),
        App::Ssh => ssh_keys(stage, stamp, options, log),
        App::Repos => repos(stage, stamp, options, log),
        App::Claude => Err("Claude Code has no automatic restore".to_string()),
    }
}

fn env_dir(name: &str) -> Result<PathBuf, String> {
    env::var_os(name)
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} is not set"))
}

fn source(stage: &Path, app: App) -> PathBuf {
    stage.join(app.dir_name())
}

fn require_source(stage: &Path, app: App) -> Result<PathBuf, String> {
    let root = source(stage, app);
    if root.is_dir() {
        Ok(root)
    } else {
        Err(format!(
            "downloaded snapshot has no {} folder",
            app.dir_name()
        ))
    }
}

fn firefox(stage: &Path, stamp: &str, options: &Merge, log: &Log) -> Result<(), String> {
    let root = require_source(stage, App::Firefox)?;
    let ini = root.join("profiles.ini");
    if !ini.is_file() {
        return Err("downloaded Firefox snapshot has no profiles.ini".to_string());
    }
    let base = env_dir("APPDATA")?.join("Mozilla").join("Firefox");
    if options.dry_run {
        log.line("DRYRUN would merge the snapshot profiles and profiles.ini into %APPDATA%\\Mozilla\\Firefox");
        return Ok(());
    }
    fs::create_dir_all(&base)
        .map_err(|err| format!("could not create {}: {err}", base.display()))?;

    for section in copy::ini_sections(&ini) {
        let Some(path) = copy::section_value(&section, "Path") else {
            continue;
        };
        let relative = path.replace('/', "\\").trim_start_matches('\\').to_string();
        let dest = if copy::section_value(&section, "IsRelative") == Some("1") {
            base.join(&relative)
        } else {
            PathBuf::from(&relative)
        };
        let leaf = Path::new(&relative)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let src = root.join(&leaf);
        if !src.is_dir() {
            log.warn(format!("profile folder missing from snapshot: {leaf}"));
            continue;
        }
        log.line(format!("restore profile: {leaf} -> {}", dest.display()));
        copy::restore_tree(&src, &dest, log)?;
    }

    for name in ["profiles.ini", "installs.ini"] {
        let src = root.join(name);
        if !src.is_file() {
            continue;
        }
        let dest = base.join(name);
        copy::restore_file(&src, &dest, stamp, options.no_backup, log)?;
        log.line(format!("restore {name} -> {}", dest.display()));
    }

    // The snapshot came from another install, so Firefox would open (and create)
    // a different profile than the one just restored.
    match env::current_exe() {
        Ok(exe) => match Command::new(&exe)
            .args(["firefox", "repair-profiles"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
        {
            Ok(output) if output.status.success() => {}
            Ok(_) => log.warn("skoopub firefox repair-profiles failed (non-fatal)"),
            Err(err) => log.warn(format!("could not run repair-profiles: {err}")),
        },
        Err(err) => log.warn(format!("could not locate skoopub.exe: {err}")),
    }
    Ok(())
}

fn vicinae(stage: &Path, stamp: &str, options: &Merge, log: &Log) -> Result<(), String> {
    let root = require_source(stage, App::Vicinae)?;
    if options.dry_run {
        log.line("DRYRUN would stop vicinae-server and merge the snapshot into %LOCALAPPDATA%\\vicinae");
        return Ok(());
    }
    let exe = env::current_exe().map_err(|err| format!("could not locate skoopub.exe: {err}"))?;
    let mut command = Command::new(exe);
    command
        .args(["vicinae", "restore", "--snapshot"])
        .arg(&root)
        .args(["--stamp", stamp]);
    if options.no_backup {
        command.arg("--no-backup");
    }
    let output = command
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|err| format!("could not run vicinae restore: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "skoopub vicinae restore failed (exit {:?})",
            output.status.code()
        ));
    }
    Ok(())
}

fn atuin(stage: &Path, stamp: &str, options: &Merge, log: &Log) -> Result<(), String> {
    let root = require_source(stage, App::Atuin)?;
    let home = env_dir("USERPROFILE")?.join(".atuin");
    if options.dry_run {
        log.line("DRYRUN would merge the snapshot into %USERPROFILE%\\.atuin");
        return Ok(());
    }
    fs::create_dir_all(&home)
        .map_err(|err| format!("could not create {}: {err}", home.display()))?;

    for name in ["config.toml", "server.toml"] {
        let src = root.join(name);
        if !src.is_file() {
            continue;
        }
        let dest = home.join(name);
        copy::restore_file(&src, &dest, stamp, options.no_backup, log)?;
        log.line(format!("restore atuin/{name} -> {}", dest.display()));
    }

    let src = root.join("data");
    if !src.is_dir() {
        return Ok(());
    }
    let dest = home.join("data");
    fs::create_dir_all(&dest)
        .map_err(|err| format!("could not create {}: {err}", dest.display()))?;
    if !options.no_backup {
        copy::backup_tree(&dest, stamp, log)?;
    }
    // A stale journal replayed against the restored databases corrupts history.
    if let Ok(entries) = fs::read_dir(&dest) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".db-wal") || name.ends_with(".db-shm") {
                let _ = fs::remove_file(entry.path());
                log.line(format!("removed stale SQLite sidecar: {}", entry.path().display()));
            }
        }
    }
    log.line(format!("restore atuin/data -> {}", dest.display()));
    copy::restore_tree(&src, &dest, log)?;
    log.warn("Close other shells with active Atuin sessions before using the restored history.");
    Ok(())
}

fn pear(stage: &Path, stamp: &str, options: &Merge, log: &Log) -> Result<(), String> {
    let root = require_source(stage, App::Pear)?;
    if options.dry_run {
        log.line("DRYRUN would stop Pear Desktop and merge its userData back");
        return Ok(());
    }
    for name in ["YouTube Music.exe", "Pear Desktop.exe"] {
        for process in processes_named(name) {
            log.line(format!("stopping {name} ({})", process.pid));
            let _ = terminate(process.pid);
        }
    }
    sleep(Duration::from_secs(1));

    let scopes = [
        ("roaming", env_dir("APPDATA")?),
        ("local", env_dir("LOCALAPPDATA")?),
    ];
    let mut restored = 0;
    for (scope, base) in scopes {
        for app in ["YouTube Music", "Pear Desktop"] {
            let src = root.join(scope).join(app);
            if !src.is_dir() {
                continue;
            }
            let dest = base.join(app);
            restored += 1;
            if !options.no_backup {
                copy::backup_tree(&dest, stamp, log)?;
            }
            log.line(format!("restore pear/{scope}/{app} -> {}", dest.display()));
            copy::restore_tree(&src, &dest, log)?;
            // A copied Chromium lockfile points at a dead process.
            let lock = dest.join("lockfile");
            if lock.is_file() {
                let _ = fs::remove_file(&lock);
                log.line(format!("removed stale {}", lock.display()));
            }
        }
    }
    if restored == 0 {
        log.warn("Pear Desktop folders are missing from the snapshot; nothing restored.");
    }
    Ok(())
}

struct OpenCodePaths {
    config: PathBuf,
    data: PathBuf,
    state: PathBuf,
    local_appdata: PathBuf,
}

fn opencode_paths() -> OpenCodePaths {
    let home = env_dir("USERPROFILE").unwrap_or_default();
    let mut paths = OpenCodePaths {
        config: home.join(".config").join("opencode"),
        data: home.join(".local").join("share").join("opencode"),
        state: home.join(".local").join("state").join("opencode"),
        local_appdata: env_dir("LOCALAPPDATA").unwrap_or_default().join("opencode"),
    };
    let Some(opencode) = super::source::program("opencode") else {
        return paths;
    };
    let output = Command::new("cmd")
        .args(["/d", "/c"])
        .arg(format!("\"{}\" debug paths 2>nul", opencode.display()))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = output else {
        return paths;
    };
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((label, value)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match label {
            "config" => paths.config = PathBuf::from(value),
            "data" => paths.data = PathBuf::from(value),
            "state" => paths.state = PathBuf::from(value),
            _ => {}
        }
    }
    paths
}

fn opencode(stage: &Path, stamp: &str, options: &Merge, log: &Log) -> Result<(), String> {
    let root = require_source(stage, App::OpenCode)?;
    let paths = opencode_paths();
    if options.dry_run {
        log.line("DRYRUN would merge the OpenCode config/state and import the snapshot credentials");
        return Ok(());
    }

    for (name, target) in [("config", &paths.config), ("state", &paths.state)] {
        let src = root.join(name);
        if !src.is_dir() {
            continue;
        }
        if !options.no_backup {
            copy::backup_tree(target, stamp, log)?;
        }
        fs::create_dir_all(target)
            .map_err(|err| format!("could not create {}: {err}", target.display()))?;
        log.line(format!("restore opencode/{name} -> {}", target.display()));
        copy::restore_tree(&src, target, log)?;
    }

    let export = root.join("auth").join("export.json");
    if export.is_file() {
        match super::source::program("opencode") {
            None => log.warn(
                "opencode CLI not found - credentials were not imported; re-run `skoopub backup restore --app opencode` after installing it.",
            ),
            Some(opencode) => {
                log.line("importing opencode credentials");
                let mut imported = false;
                let mut failure = String::new();
                for standalone in [true, false] {
                    let args = import_args(standalone, &export);
                    let output = Command::new(&opencode)
                        .args(&args)
                        .output()
                        .map_err(|err| format!("could not run opencode auth import: {err}"))?;
                    if output.status.success() {
                        imported = true;
                        break;
                    }
                    failure = output_detail(&output.stdout, &output.stderr);
                    log.warn(format!(
                        "{} {} failed ({}): {failure}",
                        opencode.display(),
                        args.join(" "),
                        output.status
                    ));
                }
                if !imported {
                    return Err(format!(
                        "opencode auth import failed ({failure}); run it manually with the snapshot auth/export.json"
                    ));
                }
                log.line("opencode credentials imported");
            }
        }
    }

    for (name, target) in [
        ("config-auth.json", paths.config.join("auth.json")),
        ("data-auth.json", paths.data.join("auth.json")),
        ("localappdata-auth.json", paths.local_appdata.join("auth.json")),
    ] {
        let src = root.join("auth").join(name);
        if !src.is_file() {
            continue;
        }
        log.line(format!("restore opencode/auth/{name} -> {}", target.display()));
        copy::restore_file(&src, &target, stamp, true, log)?;
    }
    Ok(())
}

/// Arguments for one import attempt. `--standalone` goes first: the restore has
/// just replaced the OpenCode config and database, so a background server that
/// is still running holds the pre-restore state.
///
/// The program is spawned directly instead of through `cmd /c "<line>"`: Rust
/// quotes the whole line for `CreateProcess`, and `cmd` does not understand the
/// backslash-escaped quotes, so every attempt died with "not recognized as an
/// internal or external command".
fn import_args(standalone: bool, export: &Path) -> Vec<String> {
    let mut args = Vec::new();
    if standalone {
        args.push("--standalone".to_string());
    }
    args.push("auth".to_string());
    args.push("import".to_string());
    args.push(export.display().to_string());
    args
}

/// The last non-empty stderr (or stdout) line, so a failed import names its
/// reason in the install log instead of silently exiting 1.
fn output_detail(stdout: &[u8], stderr: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let stdout = String::from_utf8_lossy(stdout);
    let text = if stderr.trim().is_empty() {
        stdout.as_ref()
    } else {
        stderr.as_ref()
    };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .last()
        .map(|line| line.chars().take(200).collect())
        .unwrap_or_else(|| "no output".to_string())
}

fn ssh_keys(stage: &Path, stamp: &str, options: &Merge, log: &Log) -> Result<(), String> {
    let root = require_source(stage, App::Ssh)?;
    let home = env_dir("USERPROFILE")?.join(".ssh");
    if options.dry_run {
        log.line("DRYRUN would merge the SSH keys into %USERPROFILE%\\.ssh");
        return Ok(());
    }
    fs::create_dir_all(&home)
        .map_err(|err| format!("could not create {}: {err}", home.display()))?;
    let entries = fs::read_dir(&root).map_err(|err| format!("could not read {}: {err}", root.display()))?;
    let mut copied = 0;
    for entry in entries.flatten() {
        if !entry.path().is_file() {
            continue;
        }
        let name = entry.file_name();
        let dest = home.join(&name);
        copy::restore_file(&entry.path(), &dest, stamp, options.no_backup, log)?;
        log.line(format!("restore ssh/{} -> {}", name.to_string_lossy(), dest.display()));
        copied += 1;
    }
    if copied == 0 {
        // A backup only bundles ssh when a key was staged, so an empty snapshot
        // is a broken download: fail rather than mark the machine restored.
        return Err("SSH snapshot is empty; nothing was restored".to_string());
    }
    log.warn("Private SSH key restored - keep it secret; never leave it on a public PC.");
    Ok(())
}

fn repos(stage: &Path, stamp: &str, options: &Merge, log: &Log) -> Result<(), String> {
    let src = require_source(stage, App::Repos)?.join("repos.json");
    if !src.is_file() {
        return Err("downloaded snapshot has no repos/repos.json".to_string());
    }
    let dir = env_dir("LOCALAPPDATA")?.join("skoop");
    let target = dir.join("repos.json");
    if options.dry_run {
        log.line(format!(
            "DRYRUN would restore the registered repo list to {}",
            target.display()
        ));
        return Ok(());
    }
    fs::create_dir_all(&dir).map_err(|err| format!("could not create {}: {err}", dir.display()))?;
    copy::restore_file(&src, &target, stamp, options.no_backup, log)?;
    log.line(format!("restore repos/repos.json -> {}", target.display()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_import_tries_the_private_server_first() {
        let export = Path::new(r"C:\tmp\export.json");
        assert_eq!(
            import_args(true, export),
            ["--standalone", "auth", "import", r"C:\tmp\export.json"]
        );
        assert_eq!(
            import_args(false, export),
            ["auth", "import", r"C:\tmp\export.json"]
        );
    }

    #[test]
    fn a_failed_import_names_its_reason() {
        assert_eq!(
            output_detail(b"", b"\n  database is locked \n"),
            "database is locked"
        );
        assert_eq!(
            output_detail(b"Imported 0 credentials\n", b""),
            "Imported 0 credentials"
        );
        assert_eq!(output_detail(b"", b""), "no output");
    }
}
