//! `skoopub komorebi apply`: deploy the repo-managed `whkdrc` and
//! `komorebi.json`, start or reconfigure Komorebi, and then run
//! `komorebic enforce-workspace-rules` so windows that were already open move
//! into the workspaces the rules assign them.
//!
//! `initial_workspace_rules` only place a window when Komorebi first manages it;
//! a window opened before Komorebi started stays on whatever workspace it was
//! created on until the rules are enforced.
//!
//! A start is verified with `komorebic state`, never with the process list: the
//! process exists while its socket is dead, and a second instance exits at once.
//!
//! `skoopub komorebi pin` is the Rio-left/Firefox-right column watcher (see
//! `pin.rs`), `taskbar-autohide` the stock taskbar byte.

mod json;
mod pin;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::thread::sleep;
use std::time::Duration;

use skoopub_core::{find_program, path_dirs, scoop_roots};
use skoopub_windows::{
    local_stamp, processes_named, reg_get_binary, reg_set_binary, spawn_detached_silent, terminate,
};

/// The repo's config files, so a piped install needs no checkout on disk.
const WHKDRC: &[u8] = include_bytes!("../../../apps/komorebi/whkdrc");
const KOMOREBI_JSON: &[u8] = include_bytes!("../../../apps/komorebi/komorebi.json");

const KOMOREBI_HELP: &str = "\
skoopub komorebi - deploy the tiling config and arrange the open windows

Usage:
  skoopub komorebi apply [--dir <config>] [--no-backup] [--no-start] [--restart]
  skoopub komorebi taskbar-autohide [--disable] [--no-restart]
  skoopub komorebi pin [--once | --watch] [--stop] [--interval-ms <ms>]
  skoopub komorebi --help

apply writes ~/.config/whkdrc and ~/.config/komorebi.json from apps/komorebi
(a changed file gets a timestamped .bak), starts `komorebi --ffm` when it is not
running and otherwise applies the config with `komorebic replace-configuration`,
then runs `komorebic enforce-workspace-rules` so already-open windows move into
the workspaces the rules assign them. whkd is started, and restarted when the
hotkeys changed or --restart is given.

taskbar-autohide sets byte 8 of StuckRects3\\Settings to 0x03 (auto-hide) or,
with --disable, back to 0x02 (always-on-top). It writes and restarts Explorer
only when the state actually changes; --no-restart defers the restart.

A start counts only when `komorebic state` answers: the process list lies for a
second instance and for a daemon whose socket is dead (that one is restarted).
When it does not come up apply exits 1 and names the command to debug it.

pin keeps the Terminal workspace with Rio on the left and Firefox on the right.
Komorebi orders columns by window creation and komorebi.json cannot express an
order, so the watcher polls `komorebic state` and moves Rio back left. `pin`
alone starts that watcher detached (log in %TEMP%\\skoop-komorebi-pin.log) and
arms the \"Skoop Komorebi Pin\" Startup shortcut; --watch is what the watcher and
the shortcut run, --once arranges the columns now and exits, --stop stops the
recorded watcher. It is the only implementation.";

const TASKBAR_KEY: &str =
    "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StuckRects3";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("apply") => apply(&args[1..]),
        Some("taskbar-autohide") => taskbar_autohide(&args[1..]),
        Some("pin") => pin::run(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{KOMOREBI_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub komorebi` command `{other}` (try `skoopub komorebi --help`)"
        )),
    }
}

fn apply(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{KOMOREBI_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut dir = config_dir();
    let mut no_backup = false;
    let mut no_start = false;
    let mut restart = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dir" => dir = PathBuf::from(value(args, &mut index, "--dir")?),
            "--no-backup" => no_backup = true,
            "--no-start" => no_start = true,
            "--restart" => restart = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub komorebi apply` (try `skoopub komorebi --help`)"
                ))
            }
        }
        index += 1;
    }

    fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let whkdrc = dir.join("whkdrc");
    let config = dir.join("komorebi.json");
    let hotkeys_changed = deploy(&whkdrc, WHKDRC, no_backup)?;
    deploy(&config, KOMOREBI_JSON, no_backup)?;

    if no_start {
        println!("  not starting anything (--no-start)");
        return Ok(ExitCode::SUCCESS);
    }

    let mut running = !processes_named("komorebi.exe").is_empty();
    if running && !daemon_responds() {
        // A killed or doubled start leaves the process alive behind a socket
        // that refuses connections, so the process list alone is not health.
        println!("  Komorebi is running but not answering - restarting it");
        for process in processes_named("komorebi.exe") {
            terminate(process.pid);
        }
        sleep(Duration::from_millis(500));
        running = false;
    }

    if running {
        if config.is_file() {
            println!("  applying {}", config.display());
            run_komorebic(&["replace-configuration", &config.display().to_string()]);
        } else {
            println!(
                "  {} is missing - Komorebi not reconfigured",
                config.display()
            );
        }
    } else {
        start_komorebi(&config);
    }

    let up = daemon_responds();
    if up {
        // Runs on a fresh start too: windows that existed before Komorebi managed
        // them keep their old workspace until the rules are enforced.
        println!("  moving open windows into their workspaces");
        run_komorebic(&["enforce-workspace-rules"]);
    }

    ensure_whkd(hotkeys_changed, restart, &whkdrc);
    if up {
        Ok(ExitCode::SUCCESS)
    } else {
        println!("  Komorebi is not running - tiling and hotkeys stay inactive");
        Ok(ExitCode::FAILURE)
    }
}

fn start_komorebi(config: &Path) {
    let Some(exe) = tool("komorebi") else {
        println!("  komorebi.exe not found - cannot start Komorebi");
        return;
    };
    // Start komorebi.exe directly: `komorebic start` has no --ffm and would
    // leave native X-Mouse on, which steals focus from YASB popups.
    let mut args = vec!["--ffm".to_string()];
    if config.is_file() {
        args.push("-c".to_string());
        args.push(config.display().to_string());
    }
    if let Err(err) = spawn_detached_silent(&exe, &args) {
        println!("  cannot start Komorebi: {err}");
        return;
    }

    // Binding the socket takes ~1.5 s, so wait for the daemon itself rather
    // than for the process: a second instance exits and a dead socket stays up.
    for _ in 0..20 {
        sleep(Duration::from_millis(500));
        if daemon_responds() {
            println!("  started Komorebi with --ffm (managed windows only)");
            return;
        }
        if processes_named("komorebi.exe").is_empty() {
            break;
        }
    }
    println!(
        "  Komorebi did not answer - run `komorebi --ffm -c {}` in a console to see why",
        config.display()
    );
}

/// The daemon's own liveness check. Without `komorebic` (an old install) the
/// process list is all there is.
fn daemon_responds() -> bool {
    match tool("komorebic") {
        Some(exe) => Command::new(exe)
            .arg("state")
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false),
        None => !processes_named("komorebi.exe").is_empty(),
    }
}

fn ensure_whkd(hotkeys_changed: bool, restart: bool, whkdrc: &Path) {
    if !processes_named("whkd.exe").is_empty() && (hotkeys_changed || restart) {
        println!("  restarting whkd to load the new hotkeys");
        for process in processes_named("whkd.exe") {
            terminate(process.pid);
        }
        sleep(Duration::from_millis(500));
    }

    if processes_named("whkd.exe").is_empty() {
        let Some(exe) = tool("whkd") else {
            println!("  whkd not found - hotkeys are not active");
            return;
        };
        match spawn_detached_silent(&exe, &[]) {
            Ok(_) => {
                sleep(Duration::from_secs(1));
                println!("  starting whkd");
            }
            Err(err) => println!("  cannot start whkd: {err}"),
        }
    }

    if processes_named("whkd.exe").is_empty() {
        println!(
            "  whkd did not stay running - check {} for syntax errors",
            whkdrc.display()
        );
    } else {
        println!("  hotkeys are active (whkdrc: {})", whkdrc.display());
    }
}

fn run_komorebic(args: &[&str]) {
    let Some(exe) = tool("komorebic") else {
        println!("  komorebic not found - Komorebi not reconfigured");
        return;
    };
    match Command::new(exe).args(args).output() {
        Ok(out) => {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if !line.trim().is_empty() {
                    println!("    {line}");
                }
            }
            if !out.status.success() {
                for line in String::from_utf8_lossy(&out.stderr).lines() {
                    if !line.trim().is_empty() {
                        println!("    {line}");
                    }
                }
                println!("  komorebic {} failed ({})", args[0], out.status);
            }
        }
        Err(err) => println!("  cannot run komorebic: {err}"),
    }
}

/// `PATH` first, then the Scoop shims.
fn tool(name: &str) -> Option<PathBuf> {
    find_program(name, &path_dirs()).or_else(|| {
        scoop_roots()
            .into_iter()
            .map(|root| root.join("shims").join(format!("{name}.exe")))
            .find(|path| path.is_file())
    })
}

/// Writes `content` unless the deployed file already matches byte for byte, and
/// keeps one timestamped `.bak` of the file it replaces. Returns whether it wrote.
fn deploy(path: &Path, content: &[u8], no_backup: bool) -> Result<bool, String> {
    if let Ok(existing) = fs::read(path) {
        if existing.as_slice() == content {
            println!("  {}: up to date", path.display());
            return Ok(false);
        }
        if !no_backup {
            let backup = PathBuf::from(format!("{}.bak.{}", path.display(), local_stamp()));
            fs::copy(path, &backup).map_err(|err| format!("{}: {err}", backup.display()))?;
            println!("  backed up {}", backup.display());
        }
    }
    fs::write(path, content).map_err(|err| format!("{}: {err}", path.display()))?;
    println!("  installed {}", path.display());
    Ok(true)
}

/// `[--flag <value>]` at `index`, advancing past the value.
fn value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value (try `skoopub komorebi --help`)"))
}

fn config_dir() -> PathBuf {
    match env::var_os("USERPROFILE") {
        Some(home) => PathBuf::from(home).join(".config"),
        None => env::var_os("APPDATA")
            .map(|appdata| PathBuf::from(appdata).join("Komorebi"))
            .unwrap_or_else(|| PathBuf::from(".")),
    }
}

/// The new `Settings` bytes when byte 8 has to change, or `None` when the
/// layout is unexpected or already at `desired`.
pub fn taskbar_settings(settings: &[u8], desired: u8) -> Option<Vec<u8>> {
    if settings.len() <= 8 || settings[8] == desired {
        return None;
    }
    let mut updated = settings.to_vec();
    updated[8] = desired;
    Some(updated)
}

fn taskbar_autohide(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{KOMOREBI_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut disable = false;
    let mut no_restart = false;
    for arg in args {
        match arg.as_str() {
            "--disable" => disable = true,
            "--no-restart" => no_restart = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub komorebi taskbar-autohide` (try `skoopub komorebi --help`)"
                ))
            }
        }
    }
    let desired = if disable { 0x02 } else { 0x03 };
    let settings = match reg_get_binary(TASKBAR_KEY, "Settings") {
        Ok(Some(settings)) => settings,
        Ok(None) => {
            println!("  taskbar: StuckRects3\\Settings not found - skipping");
            return Ok(ExitCode::SUCCESS);
        }
        // Still non-fatal, but a read error is not "not found".
        Err(err) => {
            println!("  taskbar: could not read StuckRects3\\Settings ({err}) - skipping");
            return Ok(ExitCode::SUCCESS);
        }
    };
    let Some(updated) = taskbar_settings(&settings, desired) else {
        if settings.len() <= 8 {
            println!("  taskbar: unexpected StuckRects3 Settings layout - not changing it");
        } else if disable {
            println!("  taskbar: already always-on-top");
        } else {
            println!("  taskbar: already set to auto-hide");
        }
        return Ok(ExitCode::SUCCESS);
    };
    reg_set_binary(TASKBAR_KEY, "Settings", &updated)
        .map_err(|err| format!("could not write the taskbar setting: {err}"))?;
    if disable {
        println!("  taskbar: auto-hide disabled (always-on-top restored)");
    } else {
        println!("  taskbar: set to auto-hide");
    }
    if no_restart {
        println!("  taskbar: Explorer not restarted (--no-restart); applies at next sign-in");
        return Ok(ExitCode::SUCCESS);
    }
    restart_explorer();
    Ok(ExitCode::SUCCESS)
}

/// Explorer reads the value at startup, so restart it to apply the change.
fn restart_explorer() {
    println!("  taskbar: restarting Explorer");
    for process in processes_named("explorer.exe") {
        terminate(process.pid);
    }
    sleep(Duration::from_secs(2));
    if processes_named("explorer.exe").is_empty() {
        Command::new("explorer.exe").spawn().ok();
        sleep(Duration::from_secs(2));
    }
    if processes_named("explorer.exe").is_empty() {
        println!("  taskbar: Explorer did not come back - sign out/in to apply the setting");
    } else {
        println!("  taskbar: Explorer restarted; the setting is active");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-komorebi-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn deploy_writes_once_then_leaves_the_file_alone() {
        let dir = scratch("deploy");
        let file = dir.join("komorebi.json");

        assert!(deploy(&file, KOMOREBI_JSON, false).unwrap());
        assert_eq!(fs::read(&file).unwrap(), KOMOREBI_JSON);
        assert!(!deploy(&file, KOMOREBI_JSON, false).unwrap());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn deploy_backs_up_a_changed_file_once() {
        let dir = scratch("backup");
        let file = dir.join("whkdrc");
        fs::write(&file, b"old hotkeys").unwrap();

        assert!(deploy(&file, WHKDRC, false).unwrap());
        let backups: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.to_string_lossy().contains(".bak."))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0]).unwrap(), b"old hotkeys");

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_backup_overwrites_in_place() {
        let dir = scratch("nobackup");
        let file = dir.join("whkdrc");
        fs::write(&file, b"old hotkeys").unwrap();

        assert!(deploy(&file, WHKDRC, true).unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn taskbar_settings_only_changes_byte_eight_when_needed() {
        let mut bytes = vec![0u8; 12];
        bytes[8] = 0x02;
        let updated = taskbar_settings(&bytes, 0x03).unwrap();
        assert_eq!(updated[8], 0x03);
        assert_eq!(&updated[..8], &bytes[..8]);
        assert_eq!(taskbar_settings(&updated, 0x03), None);
        assert_eq!(taskbar_settings(&bytes[..8], 0x03), None);
    }
}
