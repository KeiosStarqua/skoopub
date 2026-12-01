//! `skoopub sharex fix-printscreen`: the check-first PrtSc fix. State is read
//! once, `decide` is pure, and only the missing pieces are changed.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::thread::sleep;
use std::time::Duration;

use skoopub_core::scoop_root_with;

use crate::platform;

const REG_PATH: &str = "HKCU\\Control Panel\\Keyboard";
const REG_NAME: &str = "PrintScreenKeyForSnippingEnabled";

/// Seed only the first-run flags; ShareX fills in everything else itself.
const APP_CONFIG_SEED: &str = "{\"ShowStartScreen\":false,\"ShowIconPackPrompt\":false,\"DisableHotkeys\":false,\"DisableHotkeysOnFullscreen\":false}";

#[derive(Debug, Clone, Copy)]
pub(crate) struct State {
    pub registry_ok: bool,
    pub app_config_exists: bool,
    pub hotkeys_exists: bool,
    pub template_exists: bool,
    pub scoop_found: bool,
    pub sharex_running: bool,
    pub force: bool,
    pub restart_explorer: bool,
    pub no_restart: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Actions {
    pub write_registry: bool,
    pub restart_explorer: bool,
    pub seed_app_config: bool,
    pub seed_hotkeys: bool,
    pub restart_sharex: bool,
    pub already_applied: bool,
    pub skipped_config: bool,
}

pub(crate) fn decide(state: State) -> Actions {
    let needs_app_config = !state.app_config_exists;
    let needs_hotkeys = !state.hotkeys_exists && state.template_exists;
    let configured = state.registry_ok && !needs_app_config && !needs_hotkeys;
    let already_applied = !state.force && !state.restart_explorer && configured;
    Actions {
        write_registry: state.force || !state.registry_ok,
        restart_explorer: state.restart_explorer,
        seed_app_config: state.scoop_found && (state.force || needs_app_config),
        seed_hotkeys: state.scoop_found && state.template_exists && (state.force || needs_hotkeys),
        restart_sharex: !state.no_restart
            && state.sharex_running
            && (!already_applied || state.force || state.restart_explorer),
        already_applied,
        skipped_config: !state.scoop_found,
    }
}

pub(crate) fn run(args: &[String], hotkeys_template: &str) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{}", super::SHAREX_HELP);
        return Ok(ExitCode::SUCCESS);
    }
    let force = args.iter().any(|arg| arg == "--force");
    let no_restart = args.iter().any(|arg| arg == "--no-restart");
    let restart_explorer = args.iter().any(|arg| arg == "--restart-explorer");
    if let Some(bad) = args.iter().find(|arg| {
        !matches!(
            arg.as_str(),
            "--force" | "--no-restart" | "--restart-explorer"
        )
    }) {
        return Err(format!(
            "unknown argument `{bad}` for `skoopub sharex fix-printscreen` (try `skoopub sharex --help`)"
        ));
    }

    let registry_ok = platform::registry_dword(REG_PATH, REG_NAME) == Some(0);
    let scoop = scoop_root_with("sharex");
    let personal = scoop
        .as_ref()
        .map(|root| root.join("persist/sharex/ShareX"));
    let paths = scoop.as_ref().map(|root| config_paths(root));
    let app_config = paths.as_ref().map(|(app, _)| app.clone());
    let hotkeys = paths.as_ref().map(|(_, hotkeys)| hotkeys.clone());
    let sharex_running = process_running("ShareX.exe");
    let state = State {
        registry_ok,
        app_config_exists: app_config.as_ref().is_some_and(|path| path.is_file()),
        hotkeys_exists: hotkeys.as_ref().is_some_and(|path| path.is_file()),
        // The template is compiled in with include_str!, so it is always there.
        template_exists: true,
        scoop_found: scoop.is_some(),
        sharex_running,
        force,
        restart_explorer,
        no_restart,
    };
    let actions = decide(state);

    if actions.already_applied {
        println!("ShareX PrtSc fix already applied - no changes needed.");
        if !sharex_running {
            println!("ShareX is not running; start it and it will register Print Screen.");
        }
        return Ok(ExitCode::SUCCESS);
    }

    if actions.write_registry {
        if let Err(err) = platform::set_registry_dword(REG_PATH, REG_NAME, 0) {
            return fail(&format!("could not set {REG_NAME}: {err}"));
        }
        println!("PrintScreenKeyForSnippingEnabled: 0");
    } else {
        println!("PrintScreenKeyForSnippingEnabled already 0 (no registry change).");
    }

    if actions.restart_explorer {
        let _ = Command::new("taskkill")
            .args(["/IM", "explorer.exe", "/F"])
            .status();
        sleep(Duration::from_secs(2));
        if !process_running("explorer.exe") {
            let _ = Command::new("explorer").spawn();
        }
        println!("Explorer restarted (cached PrtSc binding cleared).");
    }

    if let Some(dir) = personal.as_deref() {
        if actions.seed_app_config || actions.seed_hotkeys {
            if let Err(err) = fs::create_dir_all(dir) {
                return fail(&format!("{}: {err}", dir.display()));
            }
        }
        if let Some(path) = app_config.as_deref() {
            if actions.seed_app_config {
                if let Err(err) = fs::write(path, APP_CONFIG_SEED) {
                    return fail(&format!("{}: {err}", path.display()));
                }
                println!("Seeded {} (welcome screen skipped).", path.display());
            } else {
                println!("ShareX ApplicationConfig.json already present (left untouched).");
            }
        }
        if let Some(path) = hotkeys.as_deref() {
            if actions.seed_hotkeys {
                if let Err(err) = fs::write(path, hotkeys_template) {
                    return fail(&format!("{}: {err}", path.display()));
                }
                println!(
                    "Seeded {} (PrtSc -> full screen, Ctrl+PrtSc -> region).",
                    path.display()
                );
            } else {
                println!("ShareX HotkeysConfig.json already present (left untouched).");
            }
        }
    } else if actions.skipped_config {
        println!("Scoop/ShareX directory not found; skipped config seeding.");
    }

    if actions.restart_sharex {
        let _ = Command::new("taskkill")
            .args(["/IM", "ShareX.exe", "/F"])
            .status();
        sleep(Duration::from_millis(800));
        let exe = scoop
            .as_ref()
            .map(|root| root.join("apps/sharex/current/ShareX.exe"))
            .filter(|path| path.is_file());
        match exe {
            Some(exe) => {
                if let Err(err) = Command::new(&exe).spawn() {
                    println!(
                        "ShareX was running but {} could not be started: {err}",
                        exe.display()
                    );
                } else {
                    sleep(Duration::from_secs(3));
                    println!("ShareX restarted: {}", exe.display());
                }
            }
            None => println!("ShareX was running but its path is unknown; start it manually."),
        }
    } else if no_restart {
        println!("Skipped ShareX restart (--no-restart). Restart it manually if it is running.");
    } else if !sharex_running {
        println!("ShareX is not running; start it and it will register Print Screen.");
    }

    println!();
    println!("Test: press PrtSc, then paste into Paint (Ctrl+V) or check the Screenshots folder.");
    println!("If it still fails, try --restart-explorer, then check for Snipping Tool / OneDrive / Lightshot.");
    Ok(ExitCode::SUCCESS)
}

/// `tasklist /NH` lists `ImageName PID Session ...` per line. Avoids an FFI
/// dependency in this crate; the registry still goes through `platform`.
fn process_running(image: &str) -> bool {
    Command::new("tasklist")
        .arg("/NH")
        .output()
        .map(|output| tasklist_has(&String::from_utf8_lossy(&output.stdout), image))
        .unwrap_or(false)
}

pub(crate) fn tasklist_has(output: &str, image: &str) -> bool {
    output.lines().any(|line| {
        line.split_whitespace()
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(image))
    })
}

fn config_paths(root: &Path) -> (PathBuf, PathBuf) {
    let personal = root.join("persist/sharex/ShareX");
    (
        personal.join("ApplicationConfig.json"),
        personal.join("HotkeysConfig.json"),
    )
}

fn fail(message: &str) -> Result<ExitCode, String> {
    eprintln!("skoopub sharex fix-printscreen: {message}");
    Ok(ExitCode::from(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            registry_ok: true,
            app_config_exists: true,
            hotkeys_exists: true,
            template_exists: true,
            scoop_found: true,
            sharex_running: true,
            force: false,
            restart_explorer: false,
            no_restart: false,
        }
    }

    #[test]
    fn a_configured_machine_is_a_no_op() {
        let actions = decide(state());
        assert!(actions.already_applied);
        assert!(!actions.write_registry);
        assert!(!actions.seed_app_config);
        assert!(!actions.seed_hotkeys);
        assert!(!actions.restart_sharex);
    }

    #[test]
    fn force_reapplies_everything_and_restarts() {
        let actions = decide(State {
            force: true,
            ..state()
        });
        assert!(!actions.already_applied);
        assert!(actions.write_registry);
        assert!(actions.seed_app_config);
        assert!(actions.seed_hotkeys);
        assert!(actions.restart_sharex);
    }

    #[test]
    fn only_missing_config_is_seeded() {
        let actions = decide(State {
            app_config_exists: false,
            ..state()
        });
        assert!(actions.seed_app_config);
        assert!(!actions.seed_hotkeys);
        assert!(actions.restart_sharex);
    }

    #[test]
    fn no_scoop_skips_seeding_and_no_restart_skips_the_process() {
        let actions = decide(State {
            scoop_found: false,
            ..state()
        });
        assert!(actions.skipped_config);
        assert!(!actions.seed_app_config);
        assert!(!actions.seed_hotkeys);

        let actions = decide(State {
            no_restart: true,
            force: true,
            ..state()
        });
        assert!(!actions.restart_sharex);
    }

    #[test]
    fn tasklist_parsing_matches_image_names_case_insensitively() {
        let output = "ShareX.exe                  1234 Console                    1      20,000 K\nexplorer.exe                9876 Console                    1      90,000 K\n";
        assert!(tasklist_has(output, "ShareX.exe"));
        assert!(tasklist_has(output, "explorer.exe"));
        assert!(!tasklist_has(output, "snippingtool.exe"));
    }

    #[test]
    fn registry_value_and_config_paths_follow_the_powershell_layout() {
        assert_eq!(REG_PATH, "HKCU\\Control Panel\\Keyboard");
        assert_eq!(REG_NAME, "PrintScreenKeyForSnippingEnabled");
        let (app, hotkeys) = config_paths(Path::new("C:/scoop"));
        assert_eq!(
            app,
            PathBuf::from("C:/scoop/persist/sharex/ShareX/ApplicationConfig.json")
        );
        assert_eq!(
            hotkeys,
            PathBuf::from("C:/scoop/persist/sharex/ShareX/HotkeysConfig.json")
        );
    }
}
