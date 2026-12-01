//! `skoopub nushell`: the cmd.exe `n` doskey launcher from apps/nushell/setup.ps1.
//!
//! The launcher file and the AutoRun string merge/remove are fully ported and
//! tested. Reading or writing HKCU\Software\Microsoft\Command Processor\AutoRun
//! needs Win32 FFI in skoopub-windows, which is not available here yet, so that
//! step stays in setup.ps1 until the registry helpers land.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use skoopub_core::field;

const NUSHELL_HELP: &str = "\
skoopub nushell - give cmd.exe an `n` alias for Nushell

Usage:
  skoopub nushell [--remove]
  skoopub nushell --help

Writes %LOCALAPPDATA%\\skoop\\nu-autostart.cmd (`doskey n=nu $*`) and computes the
HKCU Command Processor AutoRun entry, adding the launcher only when it is absent
and preserving other entries. --remove undoes both.

The launcher file is ported; the registry read/write stays in
apps/nushell/setup.ps1 until skoopub-windows exposes the registry FFI. Use
`powershell -File .\\apps\\nushell\\setup.ps1` to apply the AutoRun value.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{NUSHELL_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut remove = false;
    for arg in args {
        match arg.to_ascii_lowercase().as_str() {
            "--remove" | "-remove" => remove = true,
            other => {
                return Err(format!(
                "unknown argument `{other}` for `skoopub nushell` (try `skoopub nushell --help`)"
            ))
            }
        }
    }

    let launcher = launcher_path();
    if remove {
        if launcher.is_file() {
            fs::remove_file(&launcher).map_err(|err| format!("{}: {err}", launcher.display()))?;
            field("nushell", &format!("removed {}", launcher.display()));
        } else {
            field(
                "nushell",
                &format!("already absent: {}", launcher.display()),
            );
        }
        println!("  AutoRun removal stays in apps/nushell/setup.ps1 -Remove (needs registry FFI)");
        return Ok(ExitCode::SUCCESS);
    }

    let text = launcher_text();
    if let Some(parent) = launcher.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
    }
    if fs::read_to_string(&launcher).is_ok_and(|existing| existing == text) {
        field(
            "nushell",
            &format!("launcher already up to date: {}", launcher.display()),
        );
    } else {
        fs::write(&launcher, text.as_bytes())
            .map_err(|err| format!("{}: {err}", launcher.display()))?;
        field("nushell", &format!("wrote {}", launcher.display()));
    }
    // Once the FFI lands, read AutoRun, call `autorun_add`, and write it back
    // only when the value changed (the same check setup.ps1 makes today).
    println!(
        "  to finish the cmd.exe AutoRun entry, run apps/nushell/setup.ps1 (needs registry FFI)"
    );
    Ok(ExitCode::SUCCESS)
}

/// `%LOCALAPPDATA%\skoop\nu-autostart.cmd`, with a HOME fallback for tests.
pub fn launcher_path() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("skoop")
        .join("nu-autostart.cmd")
}

/// The ASCII/CRLF batch file setup.ps1 writes.
pub fn launcher_text() -> String {
    "@echo off\r\nrem skoop: `n` starts Nushell in cmd.exe (managed by setup.ps1).\r\ndoskey n=nu $*\r\n".to_string()
}

/// Append the quoted launcher only when AutoRun does not already contain it.
pub fn autorun_add(existing: &str, launcher: &str) -> String {
    let entry = format!("\"{launcher}\"");
    if existing.is_empty() {
        return entry;
    }
    if existing.contains(launcher) {
        return existing.to_string();
    }
    format!("{existing} & {entry}")
}

/// Drop the launcher entry, keeping every other AutoRun command. None means
/// the whole AutoRun value should be deleted.
pub fn autorun_remove(existing: &str, launcher: &str) -> Option<String> {
    let kept: Vec<&str> = existing
        .split('&')
        .map(str::trim)
        .filter(|part| !part.is_empty() && !part.contains(launcher))
        .collect();
    if kept.is_empty() {
        None
    } else {
        Some(kept.join(" & "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAUNCHER: &str = "C:\\Users\\me\\AppData\\Local\\skoop\\nu-autostart.cmd";

    #[test]
    fn launcher_file_has_the_doskey_macro() {
        let text = launcher_text();
        assert!(text.starts_with("@echo off\r\n"));
        assert!(text.contains("doskey n=nu $*"));
        assert!(text.ends_with("\r\n"));
    }

    #[test]
    fn autorun_add_preserves_existing_entries() {
        assert_eq!(autorun_add("", LAUNCHER), format!("\"{LAUNCHER}\""));
        assert_eq!(
            autorun_add("clink autorun run -- \"clink\"", LAUNCHER),
            format!("clink autorun run -- \"clink\" & \"{LAUNCHER}\"")
        );
    }

    #[test]
    fn autorun_add_is_idempotent() {
        let once = autorun_add("first", LAUNCHER);
        assert_eq!(autorun_add(&once, LAUNCHER), once);
    }

    #[test]
    fn autorun_remove_keeps_other_commands_and_deletes_when_empty() {
        let value = format!("first & \"{LAUNCHER}\" & clink");
        assert_eq!(
            autorun_remove(&value, LAUNCHER).as_deref(),
            Some("first & clink")
        );
        assert_eq!(autorun_remove(&format!("\"{LAUNCHER}\""), LAUNCHER), None);
        assert_eq!(autorun_remove("", LAUNCHER), None);
    }
}
