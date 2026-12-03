//! `skoopub desktop`: pick the desktop shell.
//!
//! Seelen UI is a full shell (taskbar, tiling, workspaces), so it cannot run
//! beside Komorebi + whkd + YASB: the two sides would both tile and both draw a
//! bar. This command stops the other side, swaps the Skoop-owned Startup
//! shortcuts and starts the chosen one. It never uninstalls anything, so
//! switching back is one command.
//!
//! Seelen UI is installed on first use (`scoop install seelen-ui`). It is the
//! bootstrap default: `install.ps1` calls `skoopub desktop default`, which
//! applies `DEFAULT_SHELL` below. Flip that one value to change the default.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::thread::sleep;
use std::time::Duration;

use skoopub_core::{find_program, path_dirs, scoop_roots};
use skoopub_windows::registry::{RegKey, HKEY_CURRENT_USER};
use skoopub_windows::system::is_elevated;
use skoopub_windows::{create_shortcut, processes_named, spawn_detached_silent, terminate};

const DESKTOP_HELP: &str = "\
skoopub desktop - switch the desktop shell between Seelen UI and Komorebi + YASB

Usage:
  skoopub desktop status
  skoopub desktop seelen [--no-install] [--no-start]
  skoopub desktop komorebi [--no-start]
  skoopub desktop default [--no-install] [--no-start]
  skoopub desktop --help

seelen installs extras/seelen-ui when it is not installed (--no-install skips
that), stops Komorebi, whkd and YASB, removes their Skoop Startup shortcuts,
registers a \"Skoop Seelen\" shortcut instead, auto-hides the Windows taskbar
and starts Seelen UI (which draws its own bar in that space). When skoopub
itself runs elevated, Seelen is started through Explorer so it gets the normal
user token and does not show its \"Running as Administrator\" warning.

komorebi stops Seelen UI and removes its shortcut, registers the Skoop Komorebi
and Skoop YASB Startup shortcuts, auto-hides the Windows taskbar (restarting
Explorer once), then runs `skoopub komorebi apply` and `skoopub yasb deploy`.

default applies DEFAULT_SHELL, the shell a fresh install gets: install.ps1 calls
it after the Komorebi/YASB config steps, so the bootstrap default lives in Rust
instead of the installer. It takes the same flags as `seelen`.

--no-start only changes what starts at the next sign-in; nothing is stopped or
launched now. The Rio/Firefox pin watcher belongs to Komorebi only: `komorebi`
arms it, `seelen` stops it and removes its startup shortcut.";

/// Which side of the switch a call is for.
#[derive(Clone, Copy)]
enum Side {
    Seelen,
    Komorebi,
}

impl Side {
    fn label(self) -> &'static str {
        match self {
            Side::Seelen => "Seelen UI",
            Side::Komorebi => "Komorebi + YASB",
        }
    }

    /// Startup shortcuts this side owns.
    fn startup_names(self) -> &'static [&'static str] {
        match self {
            Side::Seelen => &["Skoop Seelen.lnk"],
            Side::Komorebi => &["Skoop Komorebi.lnk", "Skoop YASB.lnk"],
        }
    }

    /// The other side's shortcuts, removed when this one takes over.
    fn stale_names(self) -> &'static [&'static str] {
        match self {
            // The pin watcher only serves Komorebi's Terminal workspace, so it
            // must not keep polling (and arming itself) under Seelen.
            Side::Seelen => &[
                "Skoop Komorebi.lnk",
                "Skoop YASB.lnk",
                "Skoop Komorebi Pin.lnk",
            ],
            Side::Komorebi => &["Skoop Seelen.lnk"],
        }
    }

    /// Processes that must not keep running when this side takes over.
    fn stop_images(self) -> &'static [&'static str] {
        match self {
            Side::Seelen => &["komorebi.exe", "whkd.exe", "yasb.exe"],
            Side::Komorebi => &["seelen-ui.exe"],
        }
    }
}

/// The shell a fresh install applies. `install.ps1` calls `desktop default`,
/// so this is the single place the bootstrap default is configured.
const DEFAULT_SHELL: Side = Side::Seelen;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("status") if args.len() == 1 => {
            status();
            Ok(ExitCode::SUCCESS)
        }
        Some("seelen") => switch(Side::Seelen, &args[1..]),
        Some("komorebi") => switch(Side::Komorebi, &args[1..]),
        Some("default") => switch(DEFAULT_SHELL, &args[1..]),
        Some("-h" | "--help") | None => {
            println!("{DESKTOP_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub desktop` command `{other}` (try `skoopub desktop --help`)"
        )),
    }
}

fn status() {
    for (image, label) in [
        ("seelen-ui.exe", "Seelen UI"),
        ("komorebi.exe", "Komorebi"),
        ("whkd.exe", "whkd"),
        ("yasb.exe", "YASB"),
    ] {
        let running = !processes_named(image).is_empty();
        println!("  {label}: {}", if running { "running" } else { "stopped" });
    }
    for name in Side::Seelen
        .startup_names()
        .iter()
        .chain(Side::Komorebi.startup_names())
    {
        let registered = startup_dir()
            .map(|dir| dir.join(name).is_file())
            .unwrap_or(false);
        println!(
            "  startup {name}: {}",
            if registered { "registered" } else { "absent" }
        );
    }
    println!(
        "  seelen-ui.exe: {}",
        tool("seelen-ui")
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "not installed".to_string())
    );
}

fn switch(side: Side, args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{DESKTOP_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut no_install = false;
    let mut no_start = false;
    for arg in args {
        match arg.as_str() {
            "--no-install" if matches!(side, Side::Seelen) => no_install = true,
            "--no-start" => no_start = true,
            other => return Err(format!(
                "unknown argument `{other}` for `skoopub desktop` (try `skoopub desktop --help`)"
            )),
        }
    }

    println!("switching the desktop shell to {}", side.label());

    let seelen = if matches!(side, Side::Seelen) {
        let exe = ensure_seelen(no_install)?;
        if exe.is_none() {
            // Refuse before touching the other side's startup shortcuts: a
            // machine with no shell registered at all is worse than a clear error.
            return Err(
                "seelen-ui.exe is not installed (drop --no-install or run `scoop install extras/seelen-ui`)"
                    .to_string(),
            );
        }
        exe
    } else {
        None
    };

    if !no_start {
        for image in side.stop_images() {
            stop(image);
        }
    }

    for name in side.stale_names() {
        remove_startup(name);
    }

    if let Some(exe) = &seelen {
        deploy_startup(
            "Skoop Seelen.lnk",
            exe,
            "",
            exe.parent().unwrap_or(Path::new(".")),
            "Seelen UI desktop shell",
        )?;
    } else if matches!(side, Side::Komorebi) {
        deploy_komorebi_startup()?;
    }

    if no_start {
        println!("  not stopping or starting anything now (--no-start)");
        return Ok(ExitCode::SUCCESS);
    }

    match side {
        Side::Seelen => {
            // Seelen draws its own taskbar; hide the Windows one the same way
            // the Komorebi side does, instead of hoping Seelen flips it in time.
            set_taskbar_autohide();
            // Nothing to pin without Komorebi: stop the poller this machine
            // may still be running from an earlier Komorebi session.
            run_self(&["komorebi", "pin", "--stop"]);
            if let Some(exe) = &seelen {
                start_seelen(exe);
            }
            Ok(ExitCode::SUCCESS)
        }
        Side::Komorebi => {
            set_taskbar_autohide();
            let ok = run_self(&["komorebi", "apply"])
                && run_self(&["yasb", "deploy"])
                && run_self(&["komorebi", "pin"]);
            Ok(if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
    }
}

/// Install `seelen-ui` through Scoop when it is missing. Returns `None` only
/// with `--no-install`.
fn ensure_seelen(no_install: bool) -> Result<Option<PathBuf>, String> {
    if let Some(exe) = tool("seelen-ui") {
        println!("  seelen-ui.exe: {}", exe.display());
        return Ok(Some(exe));
    }
    if no_install {
        println!("  seelen-ui is not installed (--no-install)");
        return Ok(None);
    }
    let provider = skoopub_scoop::detect()
        .ok_or("Scoop not found in the Scoop roots or on PATH - cannot install seelen-ui")?;
    println!("  installing extras/seelen-ui");
    // The shim is a .cmd, so it needs cmd /c.
    let status = Command::new("cmd")
        .arg("/c")
        .arg(&provider.shim)
        .args(["install", "extras/seelen-ui"])
        .status()
        .map_err(|err| format!("could not start {}: {err}", provider.shim.display()))?;
    if !status.success() {
        return Err("scoop install extras/seelen-ui failed".to_string());
    }
    tool("seelen-ui").map(Some).ok_or_else(|| {
        "scoop reported success but seelen-ui.exe is not in the Scoop shims".to_string()
    })
}

fn stop(image: &str) {
    let processes = processes_named(image);
    if processes.is_empty() {
        return;
    }
    for process in &processes {
        terminate(process.pid);
    }
    println!("  stopped {image} ({} process(es))", processes.len());
}

fn start_seelen(exe: &Path) {
    if is_elevated() {
        // A child inherits this process's token, and Seelen warns when it runs
        // elevated. Explorer owns the normal-user token, so it starts the exe
        // for us; a Seelen started earlier by this elevated process is replaced.
        for process in processes_named("seelen-ui.exe") {
            terminate(process.pid);
        }
        sleep(Duration::from_millis(500));
        if let Err(err) = Command::new("explorer.exe").arg(exe).spawn() {
            println!("  cannot start Seelen UI through Explorer: {err}");
            return;
        }
        println!("  starting Seelen UI without elevation (through Explorer)");
    } else if let Err(err) = spawn_detached_silent(exe, &[]) {
        println!("  cannot start Seelen UI: {err}");
        return;
    }
    sleep(Duration::from_secs(2));
    if processes_named("seelen-ui.exe").is_empty() {
        println!("  Seelen UI did not stay running - start it from the Start Menu to see why");
    } else {
        println!("  started Seelen UI");
    }
}

/// Reuse the tested deploy path instead of duplicating it here.
fn run_self(args: &[&str]) -> bool {
    let Ok(exe) = env::current_exe() else {
        println!("  cannot locate skoopub.exe to run `{}`", args.join(" "));
        return false;
    };
    println!("  skoopub {}", args.join(" "));
    match Command::new(exe).args(args).status() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            println!("  skoopub {} failed ({status})", args.join(" "));
            false
        }
        Err(err) => {
            println!("  cannot run {}: {err}", args.join(" "));
            false
        }
    }
}

fn deploy_komorebi_startup() -> Result<(), String> {
    let home = env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .ok_or("USERPROFILE is not set - no ~/.config")?;
    let config = home.join(".config").join("komorebi.json");

    match tool("komorebi") {
        Some(exe) => {
            let args = format!("--ffm -c \"{}\"", config.display());
            let workdir = exe.parent().unwrap_or(Path::new("."));
            deploy_startup(
                "Skoop Komorebi.lnk",
                &exe,
                &args,
                workdir,
                "Komorebi tiling window manager",
            )?;
        }
        None => println!("  komorebi.exe not found - no Skoop Komorebi startup shortcut"),
    }

    match tool("yasb") {
        Some(exe) => {
            let workdir = exe.parent().unwrap_or(Path::new("."));
            deploy_startup("Skoop YASB.lnk", &exe, "", workdir, "YASB status bar")?;
        }
        None => println!("  yasb.exe not found - no Skoop YASB startup shortcut"),
    }
    Ok(())
}

fn deploy_startup(
    name: &str,
    target: &Path,
    args: &str,
    workdir: &Path,
    description: &str,
) -> Result<(), String> {
    let dir = startup_dir()?;
    fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let path = dir.join(name);
    create_shortcut(&path, target, args, workdir, description, 7)?;
    println!("  startup: {}", path.display());
    Ok(())
}

fn remove_startup(name: &str) {
    let Ok(dir) = startup_dir() else {
        return;
    };
    let path = dir.join(name);
    match fs::remove_file(&path) {
        Ok(()) => println!("  removed {}", path.display()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => println!("  could not remove {}: {err}", path.display()),
    }
}

fn startup_dir() -> Result<PathBuf, String> {
    env::var_os("APPDATA")
        .map(|appdata| {
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("Startup")
        })
        .ok_or_else(|| "APPDATA is not set - no per-user Startup folder".to_string())
}

/// `PATH`, then the Scoop shims, then a versioned Scoop app folder.
fn tool(name: &str) -> Option<PathBuf> {
    if let Some(found) = find_program(name, &path_dirs()) {
        return Some(found);
    }
    for root in scoop_roots() {
        let shim = root.join("shims").join(format!("{name}.exe"));
        if shim.is_file() {
            return Some(shim);
        }
        let app = root
            .join("apps")
            .join(name)
            .join("current")
            .join(format!("{name}.exe"));
        if app.is_file() {
            return Some(app);
        }
    }
    None
}

const TASKBAR_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StuckRects3";

/// Hide the Windows taskbar the way `skoopub komorebi taskbar-autohide`
/// does: `StuckRects3\Settings` byte 8 is 0x02 always-on-top, 0x03 auto-hide.
fn set_taskbar_autohide() {
    let result = RegKey::open(HKEY_CURRENT_USER, TASKBAR_KEY, true).and_then(|key| {
        let mut settings = key
            .binary("Settings")?
            .ok_or("StuckRects3\\Settings is missing")?;
        if !enable_autohide(&mut settings)? {
            println!("  taskbar already auto-hides");
            return Ok(false);
        }
        key.set_binary("Settings", &settings)?;
        Ok(true)
    });
    match result {
        Ok(false) => return,
        Ok(true) => println!("  taskbar set to auto-hide"),
        Err(err) => {
            println!("  taskbar auto-hide failed (non-fatal): {err}");
            return;
        }
    }

    // Explorer reads the value at startup, so restart it to apply it now.
    for process in processes_named("explorer.exe") {
        terminate(process.pid);
    }
    sleep(Duration::from_secs(2));
    if processes_named("explorer.exe").is_empty() {
        let _ = Command::new("explorer.exe").spawn();
        sleep(Duration::from_secs(2));
    }
}

/// Set byte 8 to auto-hide; returns whether the buffer changed. Kept pure so
/// the byte offset is testable without touching this machine's registry.
fn enable_autohide(settings: &mut [u8]) -> Result<bool, String> {
    if settings.len() <= 8 {
        return Err(format!(
            "unexpected StuckRects3\\Settings size ({} bytes)",
            settings.len()
        ));
    }
    if settings[8] == 0x03 {
        return Ok(false);
    }
    settings[8] = 0x03;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autohide_flips_only_byte_eight_and_is_idempotent() {
        let mut settings = vec![0x28, 0, 0, 0, 0x02, 0, 0, 0, 0x02, 0, 0, 0];
        assert!(enable_autohide(&mut settings).unwrap());
        assert_eq!(settings[8], 0x03);
        assert_eq!(&settings[..8], &[0x28, 0, 0, 0, 0x02, 0, 0, 0]);
        assert_eq!(&settings[9..], &[0, 0, 0]);
        assert!(!enable_autohide(&mut settings).unwrap());
    }

    #[test]
    fn an_unknown_layout_is_reported_not_guessed() {
        assert!(enable_autohide(&mut [0u8; 8]).is_err());
    }

    #[test]
    fn bootstrap_default_is_seelen() {
        assert!(matches!(DEFAULT_SHELL, Side::Seelen));
    }

    #[test]
    fn each_side_owns_its_own_startup_and_stops_the_other() {
        assert!(Side::Seelen
            .startup_names()
            .iter()
            .all(|name| !Side::Komorebi.startup_names().contains(name)));
        assert_eq!(
            Side::Seelen.stop_images(),
            ["komorebi.exe", "whkd.exe", "yasb.exe"]
        );
        assert_eq!(Side::Komorebi.stop_images(), ["seelen-ui.exe"]);
        // Komorebi-only machinery: the pin watcher must go with the Komorebi
        // shortcuts when Seelen takes over.
        for name in [
            "Skoop Komorebi.lnk",
            "Skoop YASB.lnk",
            "Skoop Komorebi Pin.lnk",
        ] {
            assert!(Side::Seelen.stale_names().contains(&name), "{name}");
        }
    }
}
