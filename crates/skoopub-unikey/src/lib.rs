//! `skoopub unikey`: apply the repo's DWORD baseline under
//! `HKCU\SOFTWARE\PkLong\UniKey`, enforce Unicode/VNI/Telex, scrub stale
//! `MacroPath`, and export/restore sanitized (DWORD-only) `.reg` files.
//!
//! The registry and `.lnk` calls are cfg(windows) and expect the value-level
//! helpers listed at the bottom of this file in `skoopub-windows`. Parsing,
//! rendering and the desired-value table stay pure and are tested here.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::Duration;

use skoopub_core::{find_program, path_dirs, scoop_roots};
use skoopub_windows::{local_stamp, processes_named, spawn_detached, terminate};

/// The machine-independent baseline, so a piped install needs no checkout.
const REG_FILE: &str = include_str!("../../../apps/unikey/unikey.reg");
const PRIMARY: &str = r"HKEY_CURRENT_USER\SOFTWARE\PkLong\UniKey";
const LEGACY: &str = r"HKEY_CURRENT_USER\SOFTWARE\UniKey";

const UNIKEY_HELP: &str = "\
skoopub unikey - apply the no-GUI Unicode + VNI Vietnamese typing setup

Usage:
  skoopub unikey [--input-method VNI|Telex] [--no-autostart] [--remove-autostart]
                 [--no-launch] [--force]
  skoopub unikey --export [--path <file>]
  skoopub unikey --restore [--path <file>]
  skoopub unikey --help

Imports the DWORDs from apps/unikey/unikey.reg, then enforces Unicode,
Vietnamese typing on, no startup dialog and Scoop-owned updates. A stale
MacroPath is removed and a per-user Startup shortcut is created. VNI is the
default input method; --input-method Telex sets InputMethod to 0. --export
writes a DWORD-only .reg backup; --restore imports one and re-enforces settings.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{UNIKEY_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut method = 1u32;
    let mut force = false;
    let mut no_autostart = false;
    let mut remove_autostart = false;
    let mut no_launch = false;
    let mut export = false;
    let mut restore = false;
    let mut path: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--input-method" => {
                let value = value(args, &mut index, "--input-method")?;
                method = match value.as_str() {
                    "VNI" => 1,
                    "Telex" => 0,
                    other => {
                        return Err(format!("invalid input method `{other}` (use VNI or Telex)"))
                    }
                };
            }
            "--path" => path = Some(PathBuf::from(value(args, &mut index, "--path")?)),
            "--force" => force = true,
            "--no-autostart" => no_autostart = true,
            "--remove-autostart" => remove_autostart = true,
            "--no-launch" => no_launch = true,
            "--export" => export = true,
            "--restore" => restore = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub unikey` (try `skoopub unikey --help`)"
                ))
            }
        }
        index += 1;
    }
    if export && restore {
        return Err("--export and --restore cannot be combined".to_string());
    }

    let link = startup_dir().join("UniKey.lnk");
    if remove_autostart {
        if link.exists() {
            fs::remove_file(&link).map_err(|err| format!("{}: {err}", link.display()))?;
            println!(
                "    removed {} (UniKey will not start at login)",
                link.display()
            );
        } else {
            println!("    no UniKey Startup shortcut to remove");
        }
        return Ok(ExitCode::SUCCESS);
    }

    if export {
        let destination = path.unwrap_or_else(|| {
            local_app_data()
                .join("skoop")
                .join("unikey")
                .join("backups")
                .join(format!("unikey-{}.reg", local_stamp()))
        });
        return export_reg(&destination);
    }

    let exe = find_unikey();
    let exe = if force || exe.is_none() {
        if let Err(message) = install_from_scoop() {
            println!("    {message}");
            return Ok(ExitCode::from(1));
        }
        find_unikey()
    } else {
        exe
    };
    let Some(exe) = exe else {
        println!(
            "    UniKey was not found after installation. Check `scoop list unikey` and your PATH."
        );
        return Ok(ExitCode::from(1));
    };
    println!("    UniKey: {}", exe.display());

    // UniKey writes its settings on exit: stop it before touching the values.
    stop_unikey();

    let imported = if restore {
        match path {
            Some(source) => {
                let text = fs::read_to_string(&source)
                    .map_err(|err| format!("{}: {err}", source.display()))?;
                let values = parse_reg_dwords(&text);
                if values.is_empty() {
                    println!(
                        "    {} has no DWORD values to import; settings were left alone",
                        source.display()
                    );
                    return Ok(ExitCode::from(1));
                }
                println!("    imported {}", source.display());
                values
            }
            // The embedded baseline is always there; a backup is only needed
            // when the operator names one explicitly.
            None => {
                println!("    imported the apps/unikey/unikey.reg baseline");
                parse_reg_dwords(REG_FILE)
            }
        }
    } else {
        parse_reg_dwords(REG_FILE)
    };
    if let Err(message) = apply_settings(&imported, method) {
        println!("    {message}");
        return Ok(ExitCode::from(1));
    }

    if !no_autostart {
        if let Err(message) = enable_autostart(&exe) {
            println!("    {message}");
            return Ok(ExitCode::from(1));
        }
    }
    if no_launch {
        println!("    skipped starting UniKey in this session (--no-launch)");
    } else if running_process_count() > 0 {
        println!("    UniKey is already running");
    } else {
        println!("==> Starting UniKey");
        let mut command = Command::new(&exe);
        command.current_dir(exe.parent().unwrap_or(Path::new(".")));
        // The tray outlives this command: with the caller's stdio inherited it
        // would keep `skoopub install`'s output pipe open and stall the install.
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match spawn_detached(&mut command) {
            Ok(_) => {
                sleep(Duration::from_millis(800));
                if running_process_count() > 0 {
                    println!("    UniKey started");
                } else {
                    println!(
                        "    UniKey did not stay running; start it from the Start Menu to check for an error."
                    );
                }
            }
            Err(err) => println!("    Could not start UniKey (non-fatal): {err}"),
        }
    }

    let name = if method == 1 { "VNI" } else { "Telex" };
    println!(
        "UniKey ready: Unicode, {name}, Vietnamese typing on, no startup dialog, starts at login."
    );
    println!("Backup with `skoopub unikey --export`; restore with --restore [--path <file>].");
    Ok(ExitCode::SUCCESS)
}

/// The five values the engine needs, on top of the full baseline import.
fn desired_dwords(method: u32) -> [(&'static str, u32); 5] {
    [
        ("ShowDlg", 0),
        ("Vietnamese", 1),
        ("CodeTable", 0),
        ("InputMethod", method),
        ("AutoUpdate", 0),
    ]
}

fn apply_settings(imported: &[(String, u32)], method: u32) -> Result<(), String> {
    set_dwords(PRIMARY, imported)?;
    let mut paths = vec![PRIMARY];
    // 4.6 RC2 uses PkLong\UniKey; never invent the older key on a new machine.
    if reg_key_exists(LEGACY) {
        paths.push(LEGACY);
    }
    let desired: Vec<(String, u32)> = desired_dwords(method)
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    for key in paths {
        set_dwords(key, &desired)?;
        if is_stale_macro_path(reg_get_string(key, "MacroPath").as_deref()) {
            reg_delete_value(key, "MacroPath")?;
            println!("    removed stale MacroPath");
        }
    }
    Ok(())
}

fn set_dwords(key: &str, values: &[(String, u32)]) -> Result<(), String> {
    for (name, value) in values {
        reg_set_dword(key, name, *value)?;
    }
    Ok(())
}

/// Only DWORD values belong in a backup: REG_SZ MacroPath is machine-specific.
fn render_reg(values: &[(String, u32)]) -> String {
    let mut text = format!("Windows Registry Editor Version 5.00\r\n\r\n[{PRIMARY}]\r\n");
    for (name, value) in values {
        text.push_str(&format!("\"{name}\"=dword:{value:08X}\r\n"));
    }
    text
}

/// Parse `"Name"=dword:XXXXXXXX`, skipping the header, comments and REG_SZ.
fn parse_reg_dwords(text: &str) -> Vec<(String, u32)> {
    let mut values = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with(';')
            || line.starts_with('[')
            || line.eq_ignore_ascii_case("Windows Registry Editor Version 5.00")
        {
            continue;
        }
        let Some((left, right)) = line.split_once('=') else {
            continue;
        };
        let Some(name) = left
            .trim()
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
        else {
            continue;
        };
        let value = right.trim();
        let Some(prefix) = value.get(..6) else {
            continue;
        };
        if !prefix.eq_ignore_ascii_case("dword:") {
            continue;
        }
        if let Ok(number) = u32::from_str_radix(&value[6..], 16) {
            values.push((name.to_string(), number));
        }
    }
    values
}

fn is_stale_macro_path(value: Option<&str>) -> bool {
    value
        .map(|text| !text.is_empty() && !Path::new(text).exists())
        .unwrap_or(false)
}

fn export_reg(destination: &Path) -> Result<ExitCode, String> {
    if !reg_key_exists(PRIMARY) {
        println!("    No UniKey settings found at {PRIMARY}");
        return Ok(ExitCode::from(1));
    }
    let values = reg_dword_values(PRIMARY)?;
    if values.is_empty() {
        println!("    No UniKey DWORD values found at {PRIMARY}; nothing was exported");
        return Ok(ExitCode::from(1));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
    }
    fs::write(destination, render_reg(&values))
        .map_err(|err| format!("{}: {err}", destination.display()))?;
    println!("UniKey settings exported to {}", destination.display());
    Ok(ExitCode::SUCCESS)
}

fn enable_autostart(exe: &Path) -> Result<(), String> {
    let link = startup_dir().join("UniKey.lnk");
    fs::create_dir_all(link.parent().unwrap_or(Path::new(".")))
        .map_err(|err| format!("{}: {err}", link.display()))?;
    if shortcut_matches(lnk_target(&link).as_deref(), exe) {
        println!("    already enabled: {}", link.display());
    } else {
        lnk_write(
            &link,
            exe,
            exe.parent().unwrap_or(Path::new(".")),
            "Start UniKey (Vietnamese IME) at login",
        )?;
        println!("    created {} -> {}", link.display(), exe.display());
    }
    Ok(())
}

fn shortcut_matches(current: Option<&str>, exe: &Path) -> bool {
    current
        .map(|target| target.eq_ignore_ascii_case(&exe.to_string_lossy()))
        .unwrap_or(false)
}

/// Running process paths first, then Scoop, PATH, uninstall metadata and the
/// usual install folders, exactly in that order of trust.
fn find_unikey() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for name in ["UniKeyNT.exe", "UniKey.exe"] {
        for process in processes_named(name) {
            if !process.path.is_empty() {
                candidates.push(PathBuf::from(process.path));
            }
        }
    }
    for root in scoop_roots() {
        candidates.push(
            root.join("apps")
                .join("unikey")
                .join("current")
                .join("UniKeyNT.exe"),
        );
        candidates.push(root.join("shims").join("UniKey.exe"));
    }
    for name in ["UniKeyNT.exe", "UniKey.exe"] {
        if let Some(path) = find_program(name, &path_dirs()) {
            candidates.push(path);
        }
    }
    for path in reg_uninstall_exe_paths("UniKey") {
        candidates.push(PathBuf::from(path));
    }
    for base in [
        env::var_os("ProgramFiles"),
        env::var_os("ProgramFiles(x86)"),
        env::var_os("LOCALAPPDATA"),
    ]
    .into_iter()
    .flatten()
    {
        candidates.push(PathBuf::from(base).join("UniKey").join("UniKeyNT.exe"));
    }
    first_existing(&candidates)
}

fn first_existing(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|path| path.is_file()).cloned()
}

/// A UniKey that is already installed, so the installer does not add a second
/// copy from Scoop (a public PC often ships its own).
pub fn existing_install() -> Option<PathBuf> {
    find_unikey()
}

fn install_from_scoop() -> Result<(), String> {
    let source = find_program("scoop", &path_dirs()).or_else(|| {
        for root in scoop_roots() {
            let candidate = root.join("shims").join("scoop.cmd");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        None
    });
    let Some(source) = source else {
        return Err("Scoop was not found; install Scoop before running this script.".to_string());
    };
    println!("==> Installing UniKey with Scoop (zeldrisho bucket)");
    let script = matches!(
        source.extension().and_then(|ext| ext.to_str()),
        Some("cmd" | "bat" | "ps1")
    );
    let status = if script {
        Command::new("cmd")
            .arg("/c")
            .arg(format!("\"{}\" install unikey", source.display()))
            .status()
    } else {
        Command::new(&source).args(["install", "unikey"]).status()
    }
    .map_err(|err| format!("could not start {}: {err}", source.display()))?;
    if !status.success() {
        return Err(format!("scoop install unikey failed (exit {status})"));
    }
    Ok(())
}

fn stop_unikey() {
    let mut found = false;
    for name in ["UniKeyNT.exe", "UniKey.exe"] {
        let processes = processes_named(name);
        if !processes.is_empty() {
            found = true;
            for process in processes {
                terminate(process.pid);
            }
        }
    }
    if found {
        sleep(Duration::from_millis(800));
    }
}

fn running_process_count() -> usize {
    processes_named("UniKeyNT.exe").len() + processes_named("UniKey.exe").len()
}

fn local_app_data() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("AppData").join("Local"))
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

fn startup_dir() -> PathBuf {
    env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE")
                .map(|home| PathBuf::from(home).join("AppData").join("Roaming"))
        })
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Startup")
}

/// `[--flag <value>]` at `index`, advancing past the value.
fn value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value (try `skoopub unikey --help`)"))
}

// Registry and shell-link COM work belongs in skoopub-windows. Non-Windows
// stubs keep this crate's pure logic testable on a dev machine.
#[cfg(windows)]
fn reg_key_exists(path: &str) -> bool {
    skoopub_windows::reg_key_exists(path)
}
#[cfg(not(windows))]
fn reg_key_exists(_path: &str) -> bool {
    false
}

#[cfg(windows)]
fn reg_dword_values(path: &str) -> Result<Vec<(String, u32)>, String> {
    skoopub_windows::reg_dword_values(path)
}
#[cfg(not(windows))]
fn reg_dword_values(_path: &str) -> Result<Vec<(String, u32)>, String> {
    Err("reading the registry requires Windows".to_string())
}

#[cfg(windows)]
fn reg_set_dword(path: &str, name: &str, value: u32) -> Result<(), String> {
    skoopub_windows::reg_set_dword(path, name, value)
}
#[cfg(not(windows))]
fn reg_set_dword(_path: &str, _name: &str, _value: u32) -> Result<(), String> {
    Err("writing the registry requires Windows".to_string())
}

#[cfg(windows)]
fn reg_get_string(path: &str, name: &str) -> Option<String> {
    skoopub_windows::reg_get_string(path, name)
}
#[cfg(not(windows))]
fn reg_get_string(_path: &str, _name: &str) -> Option<String> {
    None
}

#[cfg(windows)]
fn reg_delete_value(path: &str, name: &str) -> Result<(), String> {
    skoopub_windows::reg_delete_value(path, name)
}
#[cfg(not(windows))]
fn reg_delete_value(_path: &str, _name: &str) -> Result<(), String> {
    Err("writing the registry requires Windows".to_string())
}

#[cfg(windows)]
fn reg_uninstall_exe_paths(name_contains: &str) -> Vec<String> {
    skoopub_windows::reg_uninstall_exe_paths(name_contains)
}
#[cfg(not(windows))]
fn reg_uninstall_exe_paths(_name_contains: &str) -> Vec<String> {
    Vec::new()
}

#[cfg(windows)]
fn lnk_target(path: &Path) -> Option<String> {
    skoopub_windows::shortcut_target(path)
}
#[cfg(not(windows))]
fn lnk_target(_path: &Path) -> Option<String> {
    None
}

#[cfg(windows)]
fn lnk_write(
    path: &Path,
    target: &Path,
    working_dir: &Path,
    description: &str,
) -> Result<(), String> {
    skoopub_windows::create_shortcut(path, target, "", working_dir, description, 7)
}
#[cfg(not(windows))]
fn lnk_write(
    _path: &Path,
    _target: &Path,
    _working_dir: &Path,
    _description: &str,
) -> Result<(), String> {
    Err("creating .lnk shortcuts requires Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-unikey-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn baseline_has_the_documented_dwords() {
        let values = parse_reg_dwords(REG_FILE);
        assert_eq!(values.len(), 22);
        let get = |name: &str| {
            values
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| *value)
        };
        assert_eq!(get("CodeTable"), Some(0)); // Unicode
        assert_eq!(get("InputMethod"), Some(1)); // VNI
        assert_eq!(get("Vietnamese"), Some(1));
        assert_eq!(get("ShowDlg"), Some(0));
        assert_eq!(get("AutoUpdate"), Some(0));
        assert!(values.iter().all(|(name, _)| name != "MacroPath"));
    }

    #[test]
    fn parsing_skips_comments_headers_and_non_dwords() {
        let text = "\
Windows Registry Editor Version 5.00

; a comment
[HKEY_CURRENT_USER\\SOFTWARE\\PkLong\\UniKey]
\"ShowDlg\"=dword:00000000
\"MacroPath\"=\"C:\\\\scoop\\\\unikey\"
\"Upper\"=DWORD:0000000A
\"Bad\"=dword:nothex
";
        assert_eq!(
            parse_reg_dwords(text),
            vec![("ShowDlg".to_string(), 0), ("Upper".to_string(), 10),]
        );
    }

    #[test]
    fn a_reg_file_without_dwords_imports_nothing() {
        // `--restore --path` must fail on this instead of reporting "imported".
        let text = "Windows Registry Editor Version 5.00\r\n\r\n\
[HKEY_CURRENT_USER\\SOFTWARE\\PkLong\\UniKey]\r\n\
\"MacroPath\"=\"C:\\\\macro.txt\"\r\n";
        assert!(parse_reg_dwords(text).is_empty());
    }

    #[test]
    fn export_round_trips_without_machine_specific_values() {
        let values = parse_reg_dwords(REG_FILE);
        let text = render_reg(&values);
        assert!(text.starts_with("Windows Registry Editor Version 5.00\r\n\r\n"));
        assert!(text.contains(&format!("[{PRIMARY}]\r\n")));
        assert!(text.contains("\"ShowDlg\"=dword:00000000\r\n"));
        assert!(!text.contains("\"Upper\"=dword:0000000A\r\n"));
        assert_eq!(parse_reg_dwords(&text), values);
        assert!(!text.as_bytes().starts_with(&[0xEF, 0xBB, 0xBF]));
    }

    #[test]
    fn telex_only_changes_input_method() {
        let vni = desired_dwords(1);
        let telex = desired_dwords(0);
        assert_eq!(vni[3], ("InputMethod", 1));
        assert_eq!(telex[3], ("InputMethod", 0));
        assert_eq!(&vni[..3], &telex[..3]);
        assert_eq!(vni[4], ("AutoUpdate", 0));
    }

    #[test]
    fn only_a_missing_macro_path_is_stale() {
        let dir = scratch("macro");
        let existing = dir.join("macro.txt");
        fs::write(&existing, b"x").unwrap();
        assert!(!is_stale_macro_path(None));
        assert!(!is_stale_macro_path(Some("")));
        assert!(!is_stale_macro_path(Some(existing.to_str().unwrap())));
        assert!(is_stale_macro_path(Some(
            dir.join("gone.txt").to_str().unwrap()
        )));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn resolution_takes_the_first_real_file() {
        let dir = scratch("exe");
        fs::write(dir.join("UniKeyNT.exe"), b"x").unwrap();
        let candidates = vec![
            dir.join("missing.exe"),
            dir.join("UniKeyNT.exe"),
            dir.join("also.exe"),
        ];
        assert_eq!(first_existing(&candidates), Some(candidates[1].clone()));
        assert_eq!(first_existing(&candidates[..1]), None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
