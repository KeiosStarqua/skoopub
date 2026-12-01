//! `skoopub backup restore`: run `core/restore-backup.ps1` for the requested
//! snapshots. This is the once-per-machine restore the installer runs after
//! Tailscale connects: it owns the markers, closes Firefox for its copy and
//! fails only for the apps the caller marked mandatory. The snapshot copy
//! itself stays in the PowerShell script until it is ported.

use std::env;
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use skoopub_core::{find_program, path_dirs};
use skoopub_windows::{local_stamp, processes_named, terminate};

use crate::{backup_user_path, marker_path, markers_dir, App};

const HELP: &str = "\
skoopub backup restore - restore snapshots from acer-ubuntu

Usage:
  skoopub backup restore --script <restore-backup.ps1> --app <name> [options]

Options:
  --script <path>    core/restore-backup.ps1 (required)
  --app <name>       snapshot to restore, repeatable (vicinae pear firefox atuin opencode)
  --user <name>      SSH user on acer-ubuntu (default: SKOOP_BACKUP_USER, then the
                     cached %LOCALAPPDATA%\\skoop\\backup-user)
  --force <name>     restore even when the once-per-machine marker exists
  --fail-on <name>   exit 1 when that snapshot could not be restored
  --help             show this help

OpenCode is copied alongside the others; the caller waits for this command
before `gh auth`, so its credentials are in place first either way. A snapshot
that is already restored (marker present) is skipped; a failure is a warning
unless it is named by --fail-on.";

/// Restore order for the output; the copies themselves run in parallel.
const ORDER: [App; 5] = [
    App::OpenCode,
    App::Vicinae,
    App::Pear,
    App::Firefox,
    App::Atuin,
];

struct Options {
    script: PathBuf,
    apps: Vec<App>,
    user: Option<String>,
    force: Vec<App>,
    fail_on: Vec<App>,
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let options = parse(args)?;
    Ok(restore(&options))
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut script: Option<PathBuf> = None;
    let mut apps = Vec::new();
    let mut user = None;
    let mut force = Vec::new();
    let mut fail_on = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].clone();
        if flag == "--script" {
            index += 1;
            let value = args.get(index).ok_or("`--script` needs a value")?;
            script = Some(PathBuf::from(value));
        } else if flag == "--app" {
            index += 1;
            apps.push(app(args.get(index).ok_or("`--app` needs a value")?)?);
        } else if flag == "--user" {
            index += 1;
            user = Some(args.get(index).ok_or("`--user` needs a value")?.clone());
        } else if flag == "--force" {
            index += 1;
            force.push(app(args.get(index).ok_or("`--force` needs a value")?)?);
        } else if flag == "--fail-on" {
            index += 1;
            fail_on.push(app(args.get(index).ok_or("`--fail-on` needs a value")?)?);
        } else {
            return Err(format!(
                "unknown argument `{flag}` for `skoopub backup restore` (try `--help`)"
            ));
        }
        index += 1;
    }
    let Some(script) = script else {
        return Err("`skoopub backup restore` needs `--script <restore-backup.ps1>`".to_string());
    };
    if !script.is_file() {
        return Err(format!("restore script not found: {}", script.display()));
    }
    if apps.is_empty() {
        return Err("`skoopub backup restore` needs at least one `--app <name>`".to_string());
    }
    Ok(Options {
        script,
        apps,
        user: user.or_else(cached_user),
        force,
        fail_on,
    })
}

fn app(name: &str) -> Result<App, String> {
    App::parse(name).ok_or_else(|| {
        format!("unknown app: {name} (expected vicinae, pear, firefox, atuin, opencode)")
    })
}

fn cached_user() -> Option<String> {
    if let Ok(value) = env::var("SKOOP_BACKUP_USER") {
        let value = value.trim();
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    let cached = fs::read_to_string(backup_user_path(&markers_dir())).ok()?;
    let first = cached.lines().next()?.trim();
    (!first.is_empty()).then(|| first.to_string())
}

fn restore(options: &Options) -> ExitCode {
    let interactive = std::io::stdin().is_terminal();
    let mut requested: Vec<(App, bool)> = Vec::new();
    let mut skipped_mandatory = false;

    for app in ORDER
        .into_iter()
        .filter(|candidate| options.apps.contains(candidate))
    {
        let mandatory = options.fail_on.contains(&app);
        if let Some(marker) = app.restore_marker() {
            let path = marker_path(marker);
            if path.is_file() && !options.force.contains(&app) {
                println!(
                    "    {} already restored - skipping (pass `--force {}` to repeat)",
                    app.label(),
                    app.dir_name()
                );
                continue;
            }
        }
        if options.user.is_none() && !interactive {
            println!(
                "    no SSH user for acer-ubuntu - set `--user` / SKOOP_BACKUP_USER to restore {}.",
                app.label()
            );
            skipped_mandatory |= mandatory;
            continue;
        }
        requested.push((app, mandatory));
    }
    if requested.is_empty() {
        return if skipped_mandatory {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        };
    }

    // Firefox locks its profile files; close it before the copy starts and
    // remember where it was so it can be reopened afterwards.
    let firefox_state = if requested.iter().any(|(app, _)| *app == App::Firefox) {
        close_firefox()
    } else {
        None
    };

    let mut jobs: Vec<(App, bool, Option<Child>)> = requested
        .into_iter()
        .map(|(app, mandatory)| {
            let child = match spawn(&options.script, options.user.as_deref(), app) {
                Ok(child) => Some(child),
                Err(err) => {
                    println!("    {} restore could not start: {err}", app.label());
                    None
                }
            };
            (app, mandatory, child)
        })
        .collect();

    let mut failed_mandatory = false;
    for (app, mandatory, child) in jobs.iter_mut() {
        let Some(child) = child else {
            failed_mandatory |= *mandatory;
            continue;
        };
        let status = skoopub_core::progress::wait(child, &format!("{} restore", app.label()));
        if matches!(status, Ok(status) if status.success()) {
            write_marker(*app);
            println!("    {} restore finished", app.label());
        } else {
            let code = status.as_ref().map_or(-1, |s| s.code().unwrap_or(-1));
            println!("    {} auto-restore failed (exit {code})", app.label());
            failed_mandatory |= *mandatory;
        }
    }
    relaunch_firefox(firefox_state);

    if failed_mandatory {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn spawn(script: &Path, user: Option<&str>, app: App) -> Result<Child, String> {
    let shell = shell_exe()?;
    let mut command = Command::new(shell);
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script)
        .args(["-Only", app.dir_name()]);
    if let Some(user) = user {
        command.args(["-User", user]);
    }
    command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|err| err.to_string())
}

/// pwsh when it is installed, otherwise the Windows PowerShell the installer
/// already runs on; the restore script is 5.1-compatible by contract.
fn shell_exe() -> Result<PathBuf, String> {
    if let Some(found) = find_program("pwsh", &path_dirs()) {
        return Ok(found);
    }
    let system = env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or_else(|| "SystemRoot is not set".to_string())?;
    let powershell = system.join("System32/WindowsPowerShell/v1.0/powershell.exe");
    powershell
        .is_file()
        .then_some(powershell)
        .ok_or_else(|| "neither pwsh nor powershell.exe was found".to_string())
}

struct FirefoxState {
    exe: Option<PathBuf>,
    was_running: bool,
}

/// Close Firefox politely (`taskkill` without `/F` posts WM_CLOSE), then
/// forcibly after the grace period. A profile still in use must not be copied.
fn close_firefox() -> Option<FirefoxState> {
    let running = processes_named("firefox.exe");
    if running.is_empty() {
        return None;
    }
    let exe = running
        .iter()
        .map(|process| process.path.as_str())
        .find(|path| !path.is_empty())
        .map(PathBuf::from);
    println!("==> Closing Firefox for a clean profile restore");
    for process in &running {
        let _ = Command::new("taskkill")
            .arg("/PID")
            .arg(process.pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    if !wait_for_firefox_exit(Duration::from_secs(10)) {
        println!("    Firefox did not exit on its own - stopping the remaining processes.");
        for process in processes_named("firefox.exe") {
            let _ = terminate(process.pid);
        }
        let _ = wait_for_firefox_exit(Duration::from_secs(5));
    }
    Some(FirefoxState {
        exe,
        was_running: true,
    })
}

fn wait_for_firefox_exit(limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if processes_named("firefox.exe").is_empty() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(Duration::from_millis(500));
    }
}

fn relaunch_firefox(state: Option<FirefoxState>) {
    let Some(state) = state else { return };
    if !state.was_running {
        return;
    }
    let Some(exe) = state.exe else { return };
    match Command::new(&exe).spawn() {
        Ok(_) => println!("    Firefox relaunched after the profile restore"),
        Err(err) => println!("    could not relaunch Firefox ({}): {err}", exe.display()),
    }
}

fn write_marker(app: App) {
    let Some(name) = app.restore_marker() else {
        return;
    };
    let path = marker_path(name);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(path, local_stamp());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn restore_requires_a_script_and_one_app() {
        assert!(parse(&args(&["--app", "firefox"])).is_err());
        assert!(parse(&args(&["--script", "missing.ps1"])).is_err());
    }

    #[test]
    fn restore_runs_opencode_first_whatever_the_argument_order() {
        let script = env::temp_dir().join(format!("skoopub-restore-{}.ps1", std::process::id()));
        fs::write(&script, "").unwrap();
        let script_text = script.to_string_lossy().to_string();
        let parsed = parse(&args(&[
            "--script",
            &script_text,
            "--app",
            "firefox",
            "--app",
            "opencode",
        ]))
        .unwrap();
        let ordered: Vec<App> = ORDER
            .into_iter()
            .filter(|app| parsed.apps.contains(app))
            .collect();
        assert_eq!(ordered, vec![App::OpenCode, App::Firefox]);
        let _ = fs::remove_file(script);
    }

    #[test]
    fn restore_rejects_an_unknown_app() {
        assert!(app("bogus").is_err());
        assert_eq!(app("pear-desktop"), Ok(App::Pear));
    }
}
