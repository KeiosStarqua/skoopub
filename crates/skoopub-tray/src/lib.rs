//! `skoopub tray`: the notification-area icon for backup and cleanup.
//!
//! One icon per
//! session, started at login from a per-user Startup shortcut, whose right-click
//! menu runs `skoopub backup cleanup` in a console of its own. Nothing is wiped
//! without the confirmation in the menu, and the backup verified before it.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::Duration;

use skoopub_core::{field, find_program, path_dirs};
use skoopub_windows::tray;

/// The per-user mutex `tray.ps1` also holds, so the icon and its PowerShell
/// fallback can never both run.
const MUTEX: &str = "Local\\skoop-tray";
const SHORTCUT: &str = "Skoop Tray";
const SHORTCUT_ARGS: &str = "tray start";
const TOOLTIP: &str = "skoop backup and cleanup";
const QUESTION: &str = "Upload the backup to acer-ubuntu, then sign out of GitHub, Tailscale, Firefox, Pear Desktop and OpenCode on this PC?\n\nNothing is removed until the backup is verified.";

const TRAY_HELP: &str = "\
skoopub tray - notification-area icon for backup and cleanup

Usage:
  skoopub tray install [--no-launch]
  skoopub tray start
  skoopub tray status
  skoopub tray remove
  skoopub tray --help

install writes the per-user Startup shortcut \"Skoop Tray\" (it runs
`skoopub tray start` at login) and starts the icon in this session; --no-launch
only writes the shortcut. The shortcut is rewritten on every run, so an outdated
one is repaired.

start runs the icon in this session. Right-click the shield for
  Backup now (keep sign-ins)   -> skoopub backup cleanup --backup-only
  Backup + sign out            -> skoopub backup cleanup (asks first)
  Exit                         -> closes the icon until the next login
Each action opens its own console window, so progress is visible and an uncached
SSH user is still prompted for. One icon runs per session: a second launch exits.

status prints whether the icon is running and whether the Startup shortcut
exists, and exits 1 when either is missing.

remove deletes the Startup shortcut and closes a running icon.

The icon needs Windows; there is no PowerShell fallback.
fallback.";

/// One right-click action: the menu label and the `skoopub` arguments it runs.
struct Action {
    label: &'static str,
    args: &'static [&'static str],
    confirm: bool,
}

const ACTIONS: &[Action] = &[
    Action {
        label: "Backup now (keep sign-ins)",
        args: &["backup", "cleanup", "--backup-only"],
        confirm: false,
    },
    Action {
        label: "Backup + sign out",
        args: &["backup", "cleanup"],
        confirm: true,
    },
];

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{TRAY_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    match args.first().map(String::as_str) {
        Some("install") => install(&args[1..]),
        Some("start") => start(),
        Some("status") => status(),
        Some("remove") => remove(),
        Some(other) => Err(format!(
            "unknown subcommand `{other}` for `skoopub tray` (try `skoopub tray --help`)"
        )),
        None => {
            println!("{TRAY_HELP}");
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn install(args: &[String]) -> Result<ExitCode, String> {
    let mut no_launch = false;
    for arg in args {
        match arg.as_str() {
            "--no-launch" => no_launch = true,
            other => return Err(format!(
                "unknown argument `{other}` for `skoopub tray install` (try `skoopub tray --help`)"
            )),
        }
    }

    let exe = env::current_exe().map_err(|err| format!("cannot resolve this executable: {err}"))?;
    let working_dir = exe
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", exe.display()))?
        .to_path_buf();
    let link = startup_link()?;
    fs::create_dir_all(link.parent().unwrap_or(&working_dir)).map_err(|err| err.to_string())?;
    skoopub_windows::create_shortcut(
        &link,
        &exe,
        SHORTCUT_ARGS,
        &working_dir,
        "skoop backup and cleanup tray icon",
        7,
    )?;
    println!("    startup shortcut: {}", link.display());

    if no_launch {
        println!("    skipped launching (right-click the icon after the next login)");
        return Ok(ExitCode::SUCCESS);
    }
    if tray::instance_running(MUTEX) {
        println!("    Skoop tray is already running");
        return Ok(ExitCode::SUCCESS);
    }

    println!("==> Starting the skoop backup and cleanup tray icon");
    let arguments = ["tray".to_string(), "start".to_string()];
    if let Err(err) = skoopub_windows::spawn_detached_silent(&exe, &arguments) {
        return Err(format!("could not start {}: {err}", exe.display()));
    }
    // The icon claims the mutex as it starts; give it two seconds to do so.
    let mut running = false;
    for _ in 0..20 {
        if tray::instance_running(MUTEX) {
            running = true;
            break;
        }
        sleep(Duration::from_millis(100));
    }
    if running {
        println!("    tray started - right-click the shield icon for backup and cleanup");
    } else {
        println!("    the tray did not stay running; run `skoopub tray start` to see the error");
    }
    println!();
    println!("Skoop tray will start at login; its menu backs up or cleans up without a terminal.");
    Ok(ExitCode::SUCCESS)
}

fn start() -> Result<ExitCode, String> {
    let Some(_instance) = tray::single_instance(MUTEX) else {
        println!("==> Skoop tray is already running");
        return Ok(ExitCode::SUCCESS);
    };

    let exe = skoopub_exe();
    let labels: Vec<&str> = ACTIONS.iter().map(|action| action.label).collect();
    // Started detached with no console, so a failed write must not panic:
    // `println!` panics when stdout has no handle.
    let _ = writeln!(
        io::stdout(),
        "==> Skoop tray: right-click the shield icon for backup and cleanup"
    );
    // Sits in the notification area only: no console window of its own.
    tray::detach_console();

    let mut on_select = |index: usize| {
        let Some(action) = ACTIONS.get(index) else {
            return;
        };
        if action.confirm && !tray::confirm("skoop cleanup", QUESTION) {
            return;
        }
        let args: Vec<String> = action.args.iter().map(|arg| (*arg).to_string()).collect();
        if let Err(err) = tray::spawn_console(&exe, &args) {
            let _ = writeln!(io::stderr(), "skoopub tray: {err}");
        }
    };
    tray::run_icon(TOOLTIP, &labels, &mut on_select)?;
    Ok(ExitCode::SUCCESS)
}

fn status() -> Result<ExitCode, String> {
    let running = tray::instance_running(MUTEX);
    let link = startup_link()?;
    let registered = link.is_file();
    let startup = if registered {
        link.display().to_string()
    } else {
        "not registered".to_string()
    };
    field("icon", if running { "running" } else { "stopped" });
    field("startup", &startup);
    Ok(if running && registered {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn remove() -> Result<ExitCode, String> {
    let link = startup_link()?;
    match fs::remove_file(&link) {
        Ok(()) => println!(
            "    removed {} (the tray will not start at login)",
            link.display()
        ),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            println!("    no Skoop Tray Startup shortcut to remove")
        }
        Err(err) => return Err(format!("could not remove {}: {err}", link.display())),
    }
    if tray::close_running() {
        println!("    stopped the running tray");
    }
    Ok(ExitCode::SUCCESS)
}

/// `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\Skoop Tray.lnk`.
fn startup_link() -> Result<PathBuf, String> {
    let appdata =
        env::var_os("APPDATA").ok_or("APPDATA is not set - no per-user Startup folder")?;
    let folder = Path::new(&appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Startup");
    Ok(folder.join(format!("{SHORTCUT}.lnk")))
}

/// The `skoopub.exe` the menu runs: on `PATH` (or in the Scoop shims) when it
/// resolves, otherwise this very executable.
fn skoopub_exe() -> PathBuf {
    find_program("skoopub", &path_dirs())
        .or_else(|| env::current_exe().ok())
        .unwrap_or_else(|| PathBuf::from("skoopub"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_runs_the_native_cleanup() {
        assert_eq!(ACTIONS[0].args, ["backup", "cleanup", "--backup-only"]);
        assert_eq!(ACTIONS[1].args, ["backup", "cleanup"]);
        assert!(ACTIONS[0].confirm == false && ACTIONS[1].confirm);
        // J5: the entries call the native command, never the .ps1 scripts.
        assert!(ACTIONS
            .iter()
            .flat_map(|action| action.args)
            .all(|arg| !arg.ends_with(".ps1")));
    }

    #[test]
    fn each_menu_label_is_distinct_and_spoken_for() {
        assert!(ACTIONS.iter().all(|action| !action.label.is_empty()));
        let mut labels: Vec<&str> = ACTIONS.iter().map(|action| action.label).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), ACTIONS.len());
    }

    #[test]
    fn install_rejects_an_unknown_flag() {
        assert!(install(&["--force".to_string()]).is_err());
    }

    #[test]
    fn unknown_subcommand_is_a_usage_error() {
        assert!(run(&["restart".to_string()]).is_err());
    }

    #[test]
    fn help_lists_every_subcommand() {
        for subcommand in ["install", "start", "status", "remove"] {
            assert!(TRAY_HELP.contains(subcommand), "{subcommand} missing");
        }
    }
}
