//! `skoopub vicinae configure|autostart`: deploy the repo-managed Ctrl+Space
//! import and keep the launcher running with a clean environment.
//!
//! The `.lnk` calls are cfg(windows) and expect `shortcut_target` and
//! `create_shortcut` in `skoopub-windows`; everything else is pure or uses the
//! process helpers that crate already exposes.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::Duration;

use skoopub_core::{find_program, path_dirs, scoop_roots};
use skoopub_windows::{
    credential_write, local_stamp, processes_named, spawn_detached_silent, terminate,
};

/// Repo-managed import, so a piped install needs no checkout on disk.
const KEYBINDS: &str = include_str!("../../../apps/vicinae/keybinds.json");
const IMPORT_FILE: &str = "./keybinds.json";
/// Vicinae's QKeychain entry, and the length SQLCipher expects.
const MASTER_KEY: &str = "vicinae-master-key";
const MASTER_KEY_LEN: usize = 32;

/// Every Herdr pane marker that must not reach a long-lived launcher process.
pub(crate) const HERDR_ENV: [&str; 6] = [
    "HERDR_ENV",
    "HERDR_PANE_ID",
    "HERDR_TAB_ID",
    "HERDR_WORKSPACE_ID",
    "HERDR_SOCKET_PATH",
    "HERDR_BIN_PATH",
];

const VICINAE_HELP: &str = "\
skoopub vicinae - deploy the Ctrl+Space shortcut and start the server at login

Usage:
  skoopub vicinae configure [--config-dir <dir>] [--no-backup] [--restart]
  skoopub vicinae autostart [--no-launch] [--remove] [--restart]
  skoopub vicinae restore --snapshot <dir> [--stamp <s>] [--no-backup] [--dry-run]
  skoopub vicinae --help

configure copies apps/vicinae/keybinds.json into the config directory and adds
\"./keybinds.json\" to settings.json's imports without overwriting GUI edits.
autostart creates or repairs the per-user Startup shortcut to the Scoop server
and launches it with the HERDR_* markers cleared, so terminals opened from
Vicinae are not nested Herdr panes.
restore stops vicinae-server and its node.exe helper, writes the snapshot's
keychain/vicinae-master-key to Credential Manager, then copies config, data and
state. Without a usable key an encrypted snapshot database is left out, so the
local database is kept instead of replacing it with one that cannot be opened.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("configure") => configure(&args[1..]),
        Some("autostart") => autostart(&args[1..]),
        Some("restore") => restore(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{VICINAE_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub vicinae` command `{other}` (try `skoopub vicinae --help`)"
        )),
    }
}

fn configure(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{VICINAE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut dir = config_dir();
    let mut no_backup = false;
    let mut restart = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--config-dir" => dir = PathBuf::from(value(args, &mut index, "--config-dir")?),
            "--no-backup" => no_backup = true,
            "--restart" => restart = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub vicinae configure` (try `skoopub vicinae --help`)"
                ))
            }
        }
        index += 1;
    }

    fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let keybinds = dir.join("keybinds.json");
    let existing = if keybinds.exists() {
        fs::read_to_string(&keybinds).map_err(|err| format!("{}: {err}", keybinds.display()))?
    } else {
        String::new()
    };
    if existing.trim() == KEYBINDS.trim() {
        println!("    {}: already up to date", keybinds.display());
    } else {
        fs::write(&keybinds, KEYBINDS).map_err(|err| format!("{}: {err}", keybinds.display()))?;
        println!(
            "    copied keybinds.json -> {} (Ctrl+Space toggles the launcher)",
            keybinds.display()
        );
    }

    let settings = dir.join("settings.json");
    if !settings.exists() {
        fs::write(&settings, initial_settings())
            .map_err(|err| format!("{}: {err}", settings.display()))?;
        println!(
            "    created {} with the keybinds import",
            settings.display()
        );
    } else {
        let raw = fs::read_to_string(&settings)
            .map_err(|err| format!("{}: {err}", settings.display()))?;
        let updated = match merge_imports(&raw, IMPORT_FILE) {
            Ok(updated) => updated,
            Err(message) => {
                println!("    {message}");
                return Ok(ExitCode::from(1));
            }
        };
        match updated {
            None => println!("    settings.json already imports keybinds.json"),
            Some(updated) => {
                if !no_backup {
                    backup(&settings)?;
                }
                fs::write(&settings, updated)
                    .map_err(|err| format!("{}: {err}", settings.display()))?;
                println!("    added the keybinds import to {}", settings.display());
            }
        }
    }

    if restart {
        restart_server();
    } else {
        println!("    Restart Vicinae (or sign out/in) to register Ctrl+Space; use --restart to do it now");
    }
    println!("Vicinae global shortcut: Ctrl+Space");
    Ok(ExitCode::SUCCESS)
}

/// The settings.json a fresh Vicinae profile gets, byte for byte as the
/// PowerShell script writes it (CRLF, no BOM).
fn initial_settings() -> String {
    format!(
        "{{\r\n   \"$schema\": \"https://vicinae.com/schemas/config.json\",\r\n   \"imports\": [\"{IMPORT_FILE}\"]\r\n}}\r\n"
    )
}

/// Add `import` to the root `imports` array, preserving every other setting.
/// `None` means nothing changed; an error means the file has no root object.
/// This is the dependency-free equivalent of the script's regex edit.
fn merge_imports(text: &str, import: &str) -> Result<Option<String>, String> {
    if let Some((start, items_start, items_end)) = imports_span(text) {
        let items = &text[items_start..items_end];
        if items.to_ascii_lowercase().contains("keybinds.json") {
            return Ok(None);
        }
        let trimmed = items.trim();
        let replacement = if trimmed.is_empty() {
            format!("\"imports\": [\"{import}\"]")
        } else {
            format!(
                "\"imports\": [{},\r\n    \"{import}\"\r\n]",
                trimmed.trim_end()
            )
        };
        let mut out = String::with_capacity(text.len() + replacement.len());
        out.push_str(&text[..start]);
        out.push_str(&replacement);
        out.push_str(&text[items_end..]); // keep the closing bracket
        return Ok(Some(out));
    }

    let Some(open) = text.find('{') else {
        return Err("Could not find the root object in settings.json".to_string());
    };
    let mut out = String::with_capacity(text.len() + 64);
    out.push_str(&text[..open + 1]);
    out.push_str(&format!("\r\n   \"imports\": [\"{import}\"],"));
    out.push_str(&text[open + 1..]);
    Ok(Some(out))
}

/// Byte offsets of the `"imports": [ ... ]` key, its items and its closing `]`.
fn imports_span(text: &str) -> Option<(usize, usize, usize)> {
    const KEY: &str = "\"imports\"";
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(rel) = text[from..].find(KEY) {
        let key_at = from + rel;
        let mut at = key_at + KEY.len();
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if bytes.get(at) != Some(&b':') {
            from = key_at + 1;
            continue;
        }
        at += 1;
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if bytes.get(at) == Some(&b'[') {
            let items_start = at + 1;
            if let Some(rel_end) = text[items_start..].find(']') {
                return Some((key_at, items_start, items_start + rel_end));
            }
        }
        from = key_at + 1;
    }
    None
}

fn autostart(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{VICINAE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut no_launch = false;
    let mut remove = false;
    let mut restart = false;
    for arg in args {
        match arg.as_str() {
            "--no-launch" => no_launch = true,
            "--remove" => remove = true,
            "--restart" => restart = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub vicinae autostart` (try `skoopub vicinae --help`)"
                ))
            }
        }
    }

    let link = startup_dir().join("Vicinae.lnk");
    if remove {
        if link.exists() {
            fs::remove_file(&link).map_err(|err| format!("{}: {err}", link.display()))?;
            println!(
                "    removed {} (Vicinae will not auto-start at login)",
                link.display()
            );
        } else {
            println!("    no Vicinae Startup shortcut to remove");
        }
        return Ok(ExitCode::SUCCESS);
    }

    let Some(exe) = vicinae_server() else {
        println!("    vicinae-server.exe not found. Install Vicinae first (scoop install extras/vicinae).");
        return Ok(ExitCode::from(1));
    };
    println!("    server: {}", exe.display());
    fs::create_dir_all(link.parent().unwrap_or(Path::new(".")))
        .map_err(|err| format!("{}: {err}", link.display()))?;

    let target = lnk_target(&link);
    if shortcut_matches(target.as_deref(), &exe) {
        println!("    already enabled: {}", link.display());
    } else {
        lnk_write(
            &link,
            &exe,
            exe.parent().unwrap_or(Path::new(".")),
            "Start the Vicinae server at login",
        )?;
        println!("    created {} -> {}", link.display(), exe.display());
    }

    if no_launch {
        println!("    skipped launching (use your Vicinae shortcut once the server is running)");
        return Ok(ExitCode::SUCCESS);
    }
    if restart {
        let running = processes_named("vicinae-server.exe");
        if !running.is_empty() {
            println!("==> Restarting the Vicinae server with a clean environment");
            for process in &running {
                terminate(process.pid);
            }
            sleep(Duration::from_secs(2));
        }
    }

    if !processes_named("vicinae-server.exe").is_empty() {
        println!("    Vicinae server is already running");
        if env::var("HERDR_ENV").as_deref() == Ok("1") {
            println!("    It was started with HERDR_* set; run with --restart so terminals");
            println!("    opened from Vicinae do not think they are inside Herdr.");
        }
    } else {
        println!("==> Starting the Vicinae server");
        clear_herdr_env();
        // No stdio inheritance: `skoopub install` runs this step with piped
        // stdout and joins the reader threads, so a server holding the pipe
        // would stall the install until it exits.
        match spawn_detached_silent(&exe, &[]) {
            Ok(_) => {
                sleep(Duration::from_secs(2));
                if processes_named("vicinae-server.exe").is_empty() {
                    println!("    Server did not stay running; check `vicinae logs`.");
                } else {
                    println!("    Vicinae server started");
                }
            }
            Err(err) => println!("    Could not start Vicinae (non-fatal): {err}"),
        }
    }
    println!("Vicinae will now start when you sign in.");
    Ok(ExitCode::SUCCESS)
}

/// What to do with the snapshot's `data\vicinae.db*`:
/// copy them only when the snapshot key was applied (or they are plaintext).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DbAction {
    Copy,
    Keep,
}

fn db_action(encrypted: bool, key_ready: bool) -> DbAction {
    if !encrypted || key_ready {
        DbAction::Copy
    } else {
        DbAction::Keep
    }
}

fn restore(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{VICINAE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut snapshot = None;
    let mut stamp = local_stamp();
    let mut no_backup = false;
    let mut dry_run = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--snapshot" => snapshot = Some(PathBuf::from(value(args, &mut index, "--snapshot")?)),
            "--stamp" => stamp = value(args, &mut index, "--stamp")?,
            "--no-backup" => no_backup = true,
            "--dry-run" => dry_run = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub vicinae restore` (try `skoopub vicinae --help`)"
                ))
            }
        }
        index += 1;
    }
    let Some(snapshot) = snapshot else {
        return Err(
            "`skoopub vicinae restore` needs --snapshot <dir> (the extracted vicinae folder)"
                .to_string(),
        );
    };
    if !snapshot.is_dir() {
        return Err(format!(
            "Vicinae snapshot not found: {}",
            snapshot.display()
        ));
    }

    // Write the key before the copy: a database restored without its key is
    // unreadable, which is how a failed copy used to leave Vicinae dead.
    let key_ready = apply_key(&snapshot, dry_run);
    let encrypted = is_encrypted(&snapshot.join("data").join("vicinae.db"));
    let action = db_action(encrypted, key_ready);
    if action == DbAction::Keep {
        println!("    keeping the local Vicinae database (the snapshot has no usable key)");
    }

    // The extension manager leaves a node.exe running under data\node; that is
    // what blocked robocopy from overwriting the live tree.
    let stopped = stop_app();
    if stopped && !dry_run {
        println!("    stopped vicinae-server and its helper processes");
    }

    let base = data_base();
    let mut restored = 0;
    for name in ["config", "data", "state"] {
        let src = snapshot.join(name);
        if !src.is_dir() {
            continue;
        }
        let dest = base.join(name);
        restored += 1;
        if dry_run {
            println!("    would restore vicinae/{name} -> {}", dest.display());
            continue;
        }
        if dest.exists() && !no_backup {
            backup_tree(&dest, &stamp)?;
        }
        let skip_db = name == "data" && action == DbAction::Keep;
        copy_tree(&src, &dest, skip_db)?;
        println!("    restore vicinae/{name} -> {}", dest.display());
    }
    if restored == 0 {
        println!(
            "    nothing to restore: {} has no config, data or state folder",
            snapshot.display()
        );
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

/// Apply `keychain/vicinae-master-key`. `true` means the database in the
/// snapshot can be opened with the key now in Credential Manager.
fn apply_key(snapshot: &Path, dry_run: bool) -> bool {
    let key_file = snapshot.join("keychain").join(MASTER_KEY);
    if !key_file.is_file() {
        println!("    snapshot has no Vicinae master key (older snapshot)");
        return false;
    }
    let key = match fs::read(&key_file) {
        Ok(key) => key,
        Err(err) => {
            println!("    could not read {}: {err}", key_file.display());
            return false;
        }
    };
    if key.len() != MASTER_KEY_LEN {
        println!(
            "    snapshot master key has {} bytes (expected {MASTER_KEY_LEN}); leaving the keychain alone",
            key.len()
        );
        return false;
    }
    if dry_run {
        println!("    would restore the Vicinae master key");
        return true;
    }
    match credential_write(MASTER_KEY, &key) {
        Ok(()) => {
            println!("    restored the Vicinae master key");
            true
        }
        Err(err) => {
            println!("    could not write the Vicinae master key: {err}");
            false
        }
    }
}

/// Stop `vicinae-server.exe` and the extension-manager `node.exe` under
/// `data\node`; returns whether anything was stopped.
fn stop_app() -> bool {
    let node_root = data_base()
        .join("data")
        .join("node")
        .to_string_lossy()
        .to_ascii_lowercase();
    let mut stopped = false;
    for process in processes_named("node.exe") {
        let path = process.path.to_ascii_lowercase();
        if !path.is_empty() && path.starts_with(&node_root) && terminate(process.pid) {
            stopped = true;
        }
    }
    for process in processes_named("vicinae-server.exe") {
        if terminate(process.pid) {
            stopped = true;
        }
    }
    if stopped {
        sleep(Duration::from_millis(800));
    }
    stopped
}

/// A SQLCipher database does not start with the plaintext SQLite header.
fn is_encrypted(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 16];
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    match file.read_exact(&mut head) {
        Ok(()) => head != *b"SQLite format 3\0",
        Err(_) => false,
    }
}

fn is_db_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "vicinae.db"
        || lower.starts_with("vicinae.db-")
        || lower == "clipboard.db"
        || lower.starts_with("clipboard.db-")
}

fn copy_tree(src: &Path, dst: &Path, skip_db: bool) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|err| format!("{}: {err}", dst.display()))?;
    let entries = fs::read_dir(src).map_err(|err| format!("{}: {err}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("{}: {err}", src.display()))?;
        let name = entry.file_name();
        if skip_db && is_db_file(&name.to_string_lossy()) {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        let kind = entry
            .file_type()
            .map_err(|err| format!("{}: {err}", from.display()))?;
        if kind.is_dir() {
            copy_tree(&from, &to, skip_db)?;
        } else {
            fs::copy(&from, &to)
                .map_err(|err| format!("{} -> {}: {err}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

fn backup_tree(path: &Path, stamp: &str) -> Result<(), String> {
    let dest = PathBuf::from(format!("{}.bak.{stamp}", path.display()));
    if dest.exists() {
        println!("    backup already exists: {}", dest.display());
        return Ok(());
    }
    copy_tree(path, &dest, false)?;
    println!("    backed up {} -> {}", path.display(), dest.display());
    Ok(())
}

fn data_base() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("AppData").join("Local"))
        })
        .unwrap_or_else(|| PathBuf::from("."))
        .join("vicinae")
}

fn restart_server() {
    let running = processes_named("vicinae-server.exe");
    if !running.is_empty() {
        println!("==> Restarting the Vicinae server");
        for process in &running {
            terminate(process.pid);
        }
        sleep(Duration::from_secs(2));
    }
    let Some(exe) = vicinae_server() else {
        println!("    vicinae-server.exe not found; restart it yourself to apply the shortcut");
        return;
    };
    clear_herdr_env();
    match spawn_detached_silent(&exe, &[]) {
        Ok(_) => {
            sleep(Duration::from_secs(2));
            println!("    Vicinae server restarted");
        }
        Err(err) => println!("    Could not start Vicinae (non-fatal): {err}"),
    }
}

/// Scoop's stable `current` folder wins over a versioned path and over PATH.
fn vicinae_server() -> Option<PathBuf> {
    let roots = scoop_roots();
    if let Some(exe) = server_in_roots(&roots) {
        return Some(exe);
    }
    let shim = find_program("vicinae", &path_dirs())?;
    let as_windows = shim.to_string_lossy().replace('/', "\\");
    if !as_windows
        .to_ascii_lowercase()
        .ends_with("\\shims\\vicinae.exe")
    {
        return None;
    }
    // shims/vicinae.exe -> the Scoop root two directories up.
    let root = shim.parent()?.parent()?;
    server_in_roots(std::slice::from_ref(&root.to_path_buf()))
}

fn server_in_roots(roots: &[PathBuf]) -> Option<PathBuf> {
    for root in roots {
        let exe = root
            .join("apps")
            .join("vicinae")
            .join("current")
            .join("bin")
            .join("vicinae-server.exe");
        if exe.is_file() {
            return Some(exe);
        }
    }
    None
}

/// Remove exactly the six markers a Herdr pane sets, in this process before a
/// long-lived child is spawned.
pub(crate) fn clear_herdr_env() {
    for name in HERDR_ENV {
        env::remove_var(name);
    }
}

/// A versioned Scoop path is stale after `scoop update vicinae`.
fn shortcut_matches(current: Option<&str>, exe: &Path) -> bool {
    current
        .map(|target| target.eq_ignore_ascii_case(&exe.to_string_lossy()))
        .unwrap_or(false)
}

fn backup(path: &Path) -> Result<(), String> {
    let backup = PathBuf::from(format!("{}.bak.{}", path.display(), local_stamp()));
    fs::copy(path, &backup).map_err(|err| format!("{}: {err}", backup.display()))?;
    println!("    backed up {} -> {}", path.display(), backup.display());
    Ok(())
}

fn config_dir() -> PathBuf {
    data_base().join("config")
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
        .ok_or_else(|| format!("{flag} needs a value (try `skoopub vicinae --help`)"))
}

// The shell link COM object lives in skoopub-windows: no `unsafe` here.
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
        let dir = env::temp_dir().join(format!("skoopub-vicinae-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fresh_settings_have_the_schema_and_one_import() {
        let text = initial_settings();
        assert!(text.starts_with("{\r\n   \"$schema\":"));
        assert!(text.contains("\"imports\": [\"./keybinds.json\"]"));
        assert!(text.ends_with("}\r\n"));
        assert!(!text.as_bytes().starts_with(&[0xEF, 0xBB, 0xBF]));
    }

    #[test]
    fn an_existing_keybinds_import_is_left_alone() {
        let text = "{\r\n   \"imports\": [\"./keybinds.json\"],\r\n   \"theme\": \"dark\"\r\n}\r\n";
        assert_eq!(merge_imports(text, IMPORT_FILE).unwrap(), None);
        let upper = text.replace("keybinds", "KEYBINDS");
        assert_eq!(merge_imports(&upper, IMPORT_FILE).unwrap(), None);
    }

    #[test]
    fn an_import_is_appended_to_a_populated_array() {
        let text = "{\r\n   \"imports\": [\"./other.json\"],\r\n   \"theme\": \"dark\"\r\n}\r\n";
        let merged = merge_imports(text, IMPORT_FILE).unwrap().unwrap();
        assert!(merged.contains("\"./other.json\",\r\n    \"./keybinds.json\"\r\n]"));
        assert!(merged.contains("\"theme\": \"dark\""));
        assert_eq!(merge_imports(&merged, IMPORT_FILE).unwrap(), None);
    }

    #[test]
    fn an_empty_imports_array_is_filled() {
        let text = "{\r\n   \"imports\": [ ]\r\n}\r\n";
        let merged = merge_imports(text, IMPORT_FILE).unwrap().unwrap();
        assert!(merged.contains("\"imports\": [\"./keybinds.json\"]"));
        assert_eq!(merge_imports(&merged, IMPORT_FILE).unwrap(), None);
    }

    #[test]
    fn a_file_without_imports_gets_one_just_inside_the_root() {
        let text = "{\r\n   \"theme\": \"dark\"\r\n}\r\n";
        let merged = merge_imports(text, IMPORT_FILE).unwrap().unwrap();
        assert!(merged.starts_with("{\r\n   \"imports\": [\"./keybinds.json\"],\r\n   \"theme\""));
        assert_eq!(merge_imports(&merged, IMPORT_FILE).unwrap(), None);
    }

    #[test]
    fn a_file_without_a_root_object_is_rejected() {
        assert_eq!(
            merge_imports("[]", IMPORT_FILE).unwrap_err(),
            "Could not find the root object in settings.json"
        );
    }

    #[test]
    fn all_six_herdr_markers_are_cleared() {
        for name in HERDR_ENV {
            env::set_var(name, "1");
        }
        clear_herdr_env();
        for name in HERDR_ENV {
            assert!(env::var_os(name).is_none(), "{name} survived");
        }
    }

    #[test]
    fn a_stale_versioned_shortcut_is_repaired() {
        let exe = PathBuf::from(r"C:\Users\me\scoop\apps\vicinae\current\bin\vicinae-server.exe");
        assert!(shortcut_matches(Some(&exe.to_string_lossy()), &exe));
        assert!(shortcut_matches(
            Some(r"c:\USERS\ME\SCOOP\APPS\VICINAE\CURRENT\BIN\VICINAE-SERVER.EXE"),
            &exe
        ));
        assert!(!shortcut_matches(
            Some(r"C:\Users\me\scoop\apps\vicinae\1.2.3\bin\vicinae-server.exe"),
            &exe
        ));
        assert!(!shortcut_matches(None, &exe));
    }

    #[test]
    fn server_resolution_prefers_the_current_folder() {
        let dir = scratch("server");
        let root = dir.join("scoop");
        let exe = root
            .join("apps")
            .join("vicinae")
            .join("current")
            .join("bin")
            .join("vicinae-server.exe");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"x").unwrap();
        assert_eq!(server_in_roots(&[root.clone()]), Some(exe.clone()));
        assert_eq!(server_in_roots(&[dir.join("empty")]), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_encrypted_database_without_a_key_is_kept() {
        assert_eq!(db_action(true, false), DbAction::Keep);
        assert_eq!(db_action(true, true), DbAction::Copy);
        assert_eq!(db_action(false, false), DbAction::Copy);
    }

    #[test]
    fn database_files_include_the_sqlite_sidecars() {
        for name in [
            "vicinae.db",
            "vicinae.db-wal",
            "vicinae.db-shm",
            "clipboard.db",
            "CLIPBOARD.DB-WAL",
        ] {
            assert!(is_db_file(name), "{name}");
        }
        assert!(!is_db_file("vicinae.db.bak"));
        assert!(!is_db_file("metadata.json"));
    }

    #[test]
    fn an_encrypted_header_is_detected() {
        let dir = scratch("enc");
        let plain = dir.join("plain.db");
        fs::write(&plain, b"SQLite format 3\0rest").unwrap();
        let cipher = dir.join("cipher.db");
        fs::write(&cipher, b"not a plaintext header").unwrap();
        assert!(!is_encrypted(&plain));
        assert!(is_encrypted(&cipher));
        assert!(!is_encrypted(&dir.join("missing.db")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keeping_the_database_leaves_its_files_out_of_the_copy() {
        let dir = scratch("copy");
        let src = dir.join("data");
        let dst = dir.join("dest");
        fs::create_dir_all(src.join("node")).unwrap();
        fs::write(src.join("vicinae.db"), b"x").unwrap();
        fs::write(src.join("vicinae.db-wal"), b"x").unwrap();
        fs::write(src.join("metadata.json"), b"{}").unwrap();
        fs::write(src.join("node").join("keep.txt"), b"x").unwrap();

        copy_tree(&src, &dst, true).unwrap();
        assert!(!dst.join("vicinae.db").exists());
        assert!(!dst.join("vicinae.db-wal").exists());
        assert!(dst.join("metadata.json").exists());
        assert!(dst.join("node").join("keep.txt").exists());

        let full = dir.join("full");
        copy_tree(&src, &full, false).unwrap();
        assert!(full.join("vicinae.db").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
