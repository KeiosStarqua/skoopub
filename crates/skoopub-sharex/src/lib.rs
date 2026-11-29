//! `skoopub sharex`: hotkeys for a keyboard that has no Print Screen key.

mod fix_printscreen;
mod platform;

use std::fs;
use std::process::{Command, ExitCode};

use skoopub_core::scoop_root_with;

/// ShareX's hotkey set, seeded unchanged on a machine that has PrtSc.
const HOTKEYS_TEMPLATE: &str = include_str!("../../../apps/sharex/hotkeys.template.json");

const SHAREX_HELP: &str = "\
skoopub sharex - write ShareX hotkeys that need no Print Screen key

Usage:
  skoopub sharex --no-printscreen   region on Ctrl+Alt+S, full screen on Ctrl+Alt+F
  skoopub sharex fix-printscreen [--force] [--no-restart] [--restart-explorer]
                                    release PrtSc from Snipping Tool and seed ShareX
  skoopub sharex --help             print this text

Without --no-printscreen nothing is changed: on a keyboard that has PrtSc the
repo template already works. fix-printscreen is check-first: an already-applied
machine is left alone unless --force or --restart-explorer is passed.";

/// Ctrl+Alt+S / Ctrl+Alt+F as ShareX writes them, for keyboards with no PrtSc key.
const NO_PRINTSCREEN_HOTKEYS: [(&str, &str); 2] = [
    ("\"PrintScreen\"", "\"S, Control, Alt\""),
    ("\"PrintScreen, Control\"", "\"F, Control, Alt\""),
];

/// `skoopub sharex --no-printscreen`: seeds ShareX's hotkey config on a laptop
/// whose keyboard has no PrtSc key. Idempotent, and it never touches a config
/// that already carries the Ctrl+Alt bindings.
pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.first().map(String::as_str) == Some("fix-printscreen") {
        return fix_printscreen::run(&args[1..], HOTKEYS_TEMPLATE);
    }
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{SHAREX_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(bad) = args.iter().find(|arg| arg.as_str() != "--no-printscreen") {
        return Err(format!(
            "unknown argument `{bad}` for `skoopub sharex` (try `skoopub sharex --help`)"
        ));
    }
    if !args.iter().any(|arg| arg == "--no-printscreen") {
        println!("this keyboard has Print Screen - nothing to change");
        println!("(apps/sharex/fix-printscreen.ps1 seeds the PrtSc hotkeys on such a machine)");
        return Ok(ExitCode::SUCCESS);
    }

    let root = scoop_root_with("sharex")
        .ok_or("no Scoop install found ($SCOOP, ~\\scoop, %ProgramData%\\scoop)")?;
    let dir = root.join("persist").join("sharex").join("ShareX");
    let file = dir.join("HotkeysConfig.json");
    // A config ShareX already wrote is only remapped, never replaced.
    let (existing, is_new) = match fs::read_to_string(&file) {
        Ok(text) if !text.trim().is_empty() => (text, false),
        _ => (HOTKEYS_TEMPLATE.to_string(), true),
    };
    let next = no_printscreen_hotkeys(&existing);
    if !is_new && next == existing {
        println!("{}: nothing to remap - left untouched", file.display());
        return Ok(ExitCode::SUCCESS);
    }

    // ShareX rewrites its config on exit, so it must not be running while we edit.
    let was_running = Command::new("taskkill")
        .args(["/IM", "ShareX.exe", "/F"])
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    fs::write(&file, &next).map_err(|err| format!("{}: {err}", file.display()))?;
    println!(
        "{}: Ctrl+Alt+S region, Ctrl+Alt+F full screen",
        file.display()
    );

    let exe = root
        .join("apps")
        .join("sharex")
        .join("current")
        .join("ShareX.exe");
    if was_running {
        match Command::new(&exe).spawn() {
            Ok(_) => println!("ShareX restarted: {}", exe.display()),
            Err(err) => println!(
                "ShareX was running but {} could not be started: {err}",
                exe.display()
            ),
        }
    } else if !exe.is_file() {
        println!("ShareX is not installed yet; the file is read on its first start");
    }
    Ok(ExitCode::SUCCESS)
}

/// Replaces the two PrtSc bindings with Ctrl+Alt ones; everything else is kept.
/// shortcut: string matching on ShareX's JSON, switch to a real parser if the
/// config layout stops being `"Hotkey": "<value>"`.
fn no_printscreen_hotkeys(text: &str) -> String {
    NO_PRINTSCREEN_HOTKEYS
        .iter()
        .fold(text.to_string(), |json, (from, to)| json.replace(from, to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_printscreen_hotkeys_swap_only_the_two_prtsc_bindings() {
        let json = no_printscreen_hotkeys(HOTKEYS_TEMPLATE);
        assert!(json.contains("\"Hotkey\": \"S, Control, Alt\""));
        assert!(json.contains("\"Hotkey\": \"F, Control, Alt\""));
        assert!(!json.contains("\"Hotkey\": \"PrintScreen\""));
        assert!(!json.contains("\"Hotkey\": \"PrintScreen, Control\""));
        // Active-window and recorder bindings are out of scope and stay as they are.
        assert!(json.contains("\"Hotkey\": \"PrintScreen, Alt\""));
        // Same number of hotkeys in, same number out: the JSON shape is untouched.
        assert_eq!(
            json.matches("\"Hotkey\"").count(),
            HOTKEYS_TEMPLATE.matches("\"Hotkey\"").count()
        );
        assert_eq!(
            json.matches("\"Job\"").count(),
            HOTKEYS_TEMPLATE.matches("\"Job\"").count()
        );
    }

    #[test]
    fn no_printscreen_hotkeys_is_idempotent() {
        let once = no_printscreen_hotkeys(HOTKEYS_TEMPLATE);
        assert_eq!(no_printscreen_hotkeys(&once), once);
    }
}
