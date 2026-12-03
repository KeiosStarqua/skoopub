//! `skoopub komorebi pin`: keep the Terminal workspace arranged with Rio on the
//! left and Firefox on the right.
//!
//! Komorebi orders columns by the order the windows were created, which cannot
//! be expressed in `komorebi.json`. So a watcher polls `komorebic state` and
//! moves Rio back to the first column when Firefox grew up in front of it.
//!
//! `pin` alone starts that watcher detached and arms its Startup shortcut;
//! `--watch` is the loop the watcher process and the shortcut run.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::thread::sleep;
use std::time::Duration;

use skoopub_windows::system::{foreground_window, set_foreground_window};
use skoopub_windows::{
    create_startup_shortcut, hide_console, local_stamp, process_alive, processes_named,
    spawn_detached_silent, terminate,
};

use super::json;

const WORKSPACE: &str = "Terminal";
const LEFT: &str = "rio.exe";
const RIGHT: &str = "firefox.exe";
const MAX_MOVES: usize = 8;
const MOVE_PAUSE: Duration = Duration::from_millis(150);

pub(crate) fn run(args: &[String]) -> Result<ExitCode, String> {
    let mut watch = false;
    let mut once = false;
    let mut stop = false;
    let mut interval = 1000u64;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-h" | "--help" => {
                println!("{}", super::KOMOREBI_HELP);
                return Ok(ExitCode::SUCCESS);
            }
            "--watch" => watch = true,
            "--once" => once = true,
            "--stop" => stop = true,
            "--interval-ms" => {
                index += 1;
                interval = args
                    .get(index)
                    .and_then(|value| value.parse().ok())
                    .ok_or("--interval-ms needs a number of milliseconds")?;
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub komorebi pin` (try `skoopub komorebi --help`)"
                ))
            }
        }
        index += 1;
    }

    let Some(komorebic) = super::tool("komorebic") else {
        log("komorebic not found - nothing to do");
        println!("  komorebic not found - nothing to do");
        return Ok(ExitCode::SUCCESS);
    };

    if stop {
        stop_watcher();
        return Ok(ExitCode::SUCCESS);
    }
    if watch {
        let _ = fs::write(pid_file(), std::process::id().to_string());
        log(&format!(
            "watcher started (pid {}, interval {interval}ms)",
            std::process::id()
        ));
        loop {
            if let Err(err) = reorder(&komorebic) {
                log(&format!("error: {err}"));
            }
            sleep(Duration::from_millis(interval));
        }
    }
    if once {
        reorder(&komorebic)?;
        return Ok(ExitCode::SUCCESS);
    }

    match running_pid() {
        Some(pid) => println!("  Terminal layout watcher is already running (pid {pid})"),
        None => {
            let exe =
                env::current_exe().map_err(|err| format!("cannot locate skoopub.exe: {err}"))?;
            let child = vec![
                "komorebi".to_string(),
                "pin".to_string(),
                "--watch".to_string(),
            ];
            match spawn_detached_silent(&exe, &child) {
                Ok(pid) => {
                    sleep(Duration::from_millis(300));
                    println!(
                        "  started the Terminal layout watcher (pid {pid}): Rio left, Firefox right"
                    );
                }
                Err(err) => println!("  cannot start the Terminal layout watcher: {err}"),
            }
        }
    }
    if let Err(err) = register_startup() {
        println!("    pin watcher autostart shortcut failed (non-fatal): {err}");
    }
    Ok(ExitCode::SUCCESS)
}

fn reorder(komorebic: &Path) -> Result<(), String> {
    if !needs_reorder(&terminal_exes(komorebic)?) {
        return Ok(());
    }
    let foreground = foreground_window();
    run_komorebic(komorebic, &["eager-focus", LEFT])?;
    for _ in 0..MAX_MOVES {
        if left_position(&terminal_exes(komorebic)?) <= 0 {
            break;
        }
        run_komorebic(komorebic, &["move", "left"])?;
        sleep(MOVE_PAUSE);
    }
    let exes = terminal_exes(komorebic)?;
    if foreground != 0 {
        set_foreground_window(foreground);
    }
    // A failed move used to be swallowed and still logged as "reordered".
    if needs_reorder(&exes) {
        return Err(format!(
            "Rio is still behind Firefox after {MAX_MOVES} moves ({})",
            exes.join(", ")
        ));
    }
    let line = format!("reordered Terminal: {}", exes.join(", "));
    log(&line);
    println!("  {line}");
    Ok(())
}

/// The exe of the first window in every container of the Terminal workspace, in
/// column order. An empty list when komorebi is not running or the JSON moved.
fn terminal_exes(komorebic: &Path) -> Result<Vec<String>, String> {
    let mut command = Command::new(komorebic);
    command.arg("state");
    // The watcher runs without a console; without this every poll pops one.
    hide_console(&mut command);
    let output = command
        .output()
        .map_err(|err| format!("cannot run {}: {err}", komorebic.display()))?;
    state_exes(
        output.status.success(),
        &String::from_utf8_lossy(&output.stdout),
    )
}

/// A stopped Komorebi (failed `state`, or no output) means "nothing to do"; a
/// successful `state` whose output is not JSON is reported instead of idling.
fn state_exes(state_ok: bool, stdout: &str) -> Result<Vec<String>, String> {
    if !state_ok || stdout.trim().is_empty() {
        return Ok(Vec::new());
    }
    if json::parse(stdout).is_none() {
        return Err("komorebic state returned output that is not JSON".to_string());
    }
    Ok(terminal_exes_from(stdout))
}

pub(crate) fn terminal_exes_from(state: &str) -> Vec<String> {
    let Some(state) = json::parse(state) else {
        return Vec::new();
    };
    let Some(monitors) = state.get("monitors") else {
        return Vec::new();
    };
    for monitor in monitors.elements() {
        let Some(workspaces) = monitor.get("workspaces") else {
            continue;
        };
        for workspace in workspaces.elements() {
            if workspace.get("name").and_then(json::Json::as_str) != Some(WORKSPACE) {
                continue;
            }
            let Some(containers) = workspace.get("containers") else {
                return Vec::new();
            };
            return containers
                .elements()
                .iter()
                .filter_map(|container| {
                    container
                        .get("windows")
                        .and_then(|windows| windows.elements().first())
                })
                .filter_map(|window| window.get("exe").and_then(json::Json::as_str))
                .map(str::to_string)
                .collect();
        }
    }
    Vec::new()
}

/// Both windows share the workspace and Firefox sits in front of Rio.
pub(crate) fn needs_reorder(exes: &[String]) -> bool {
    left_position(exes) > 0 && exes.iter().any(|exe| exe == RIGHT)
}

fn left_position(exes: &[String]) -> i64 {
    exes.iter()
        .position(|exe| exe == LEFT)
        .map(|at| at as i64)
        .unwrap_or(-1)
}

fn run_komorebic(komorebic: &Path, args: &[&str]) -> Result<(), String> {
    let output = Command::new(komorebic)
        .args(args)
        .output()
        .map_err(|err| format!("cannot run komorebic {}: {err}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "komorebic {} failed ({})",
            args.join(" "),
            output.status
        ));
    }
    Ok(())
}

/// The watcher records its own pid, so `--stop` and the "already running" check
/// never depend on a command line scan.
fn pid_file() -> PathBuf {
    env::temp_dir().join("skoop-komorebi-pin.pid")
}

fn running_pid() -> Option<u32> {
    let pid: u32 = fs::read_to_string(pid_file()).ok()?.trim().parse().ok()?;
    if !process_alive(pid) {
        return None;
    }
    // A reused pid would otherwise point at an unrelated process.
    processes_named(&own_image())
        .iter()
        .any(|process| process.pid == pid)
        .then_some(pid)
}

fn own_image() -> String {
    env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "skoopub.exe".to_string())
}

fn stop_watcher() {
    match running_pid() {
        Some(pid) => {
            terminate(pid);
            println!("  stopped the Terminal layout watcher (pid {pid})");
        }
        None => println!("  no Terminal layout watcher is running"),
    }
    let _ = fs::remove_file(pid_file());
    log("watcher stopped");
}

fn register_startup() -> Result<(), String> {
    let exe = env::current_exe().map_err(|err| err.to_string())?;
    let working_dir = exe
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    create_startup_shortcut(
        "Skoop Komorebi Pin",
        &exe,
        "komorebi pin --watch",
        &working_dir,
        "Keep Rio on the left and Firefox on the right in Komorebi Terminal",
    )?;
    Ok(())
}

fn log(message: &str) {
    use std::io::Write;
    let stamp = local_stamp(); // yyyyMMdd-HHmmss
    let clock = if stamp.len() >= 15 {
        format!("{}:{}:{}", &stamp[9..11], &stamp[11..13], &stamp[13..15])
    } else {
        stamp
    };
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(env::temp_dir().join("skoop-komorebi-pin.log"))
    {
        let _ = writeln!(file, "{clock} {message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exes(list: &[&str]) -> Vec<String> {
        list.iter().map(|exe| exe.to_string()).collect()
    }

    const STATE: &str = r#"{
        "monitors": {"elements": [
            {"workspaces": {"elements": [
                {"name": "Terminal", "containers": {"elements": [
                    {"windows": {"elements": [{"exe": "firefox.exe", "hwnd": 1}]}},
                    {"windows": {"elements": [{"exe": "rio.exe"}, {"exe": "pwsh.exe"}]}}
                ]}},
                {"name": "Web", "containers": {"elements": [
                    {"windows": {"elements": [{"exe": "firefox.exe"}]}}
                ]}}
            ]}},
            {"workspaces": {"elements": [
                {"name": "Terminal", "containers": {"elements": [
                    {"windows": {"elements": [{"exe": "wezterm.exe"}]}}
                ]}}
            ]}}
        ]}
    }"#;

    #[test]
    fn reads_the_terminal_columns_in_order() {
        assert_eq!(terminal_exes_from(STATE), exes(&["firefox.exe", "rio.exe"]));
    }

    #[test]
    fn a_state_without_a_terminal_workspace_or_json_yields_nothing() {
        assert!(terminal_exes_from(r#"{"monitors":{"elements":[]}}"#).is_empty());
        assert!(terminal_exes_from("").is_empty());
        assert!(terminal_exes_from("not json at all").is_empty());
        assert!(terminal_exes_from(
            r#"{"monitors":{"elements":[{"workspaces":{"elements":[{"name":"Web"}]}}]}}"#
        )
        .is_empty());
    }

    #[test]
    fn a_stopped_daemon_idles_but_unparseable_state_is_an_error() {
        assert_eq!(state_exes(false, "").unwrap(), Vec::<String>::new());
        assert_eq!(state_exes(true, "  ").unwrap(), Vec::<String>::new());
        assert!(state_exes(true, "not json at all").is_err());
        assert_eq!(
            state_exes(true, STATE).unwrap(),
            exes(&["firefox.exe", "rio.exe"])
        );
    }

    #[test]
    fn reorders_only_when_firefox_sits_in_front_of_rio() {
        assert!(needs_reorder(&exes(&["firefox.exe", "rio.exe"])));
        assert!(!needs_reorder(&exes(&["rio.exe", "firefox.exe"])));
        assert!(!needs_reorder(&exes(&["firefox.exe"])));
        assert!(!needs_reorder(&exes(&["rio.exe"])));
        assert!(!needs_reorder(&[]));
    }
}
