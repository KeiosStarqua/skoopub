//! skoopub: the executable distribution pipeline, a read-only `doctor` and the
//! ShareX hotkeys for a keyboard without a PrtSc key.
//!
//! Deliberately dependency-free — the point of this release is that the binary can
//! be built in CI, downloaded, checksum-verified and run on a public Windows PC
//! with no Rust installed. Diagnostics that need the Windows API (build number,
//! free space, privileges) arrive in v0.2.0; see docs/ROADMAP.md.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const TOOLS: [&str; 3] = ["scoop", "git", "tailscale"];
const PATHEXT: [&str; 5] = ["", ".exe", ".cmd", ".bat", ".ps1"];

/// ShareX's hotkey set, seeded unchanged on a machine that has PrtSc.
const HOTKEYS_TEMPLATE: &str = include_str!("../apps/sharex/hotkeys.template.json");

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(message) => {
            eprintln!("skoopub: {message}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<ExitCode, String> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("doctor") => Ok(doctor()),
        Some("scoop") => scoop(&args[1..]),
        Some("sharex") => sharex(&args[1..]),
        Some("tailscale") => tailscale(&args[1..]),
        Some("firefox") => firefox(&args[1..]),
        Some("-V" | "--version" | "version") => {
            println!("skoopub {VERSION}");
            Ok(ExitCode::SUCCESS)
        }
        Some("-h" | "--help" | "help") | None => {
            println!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!("unknown command `{other}` (try `skoopub --help`)")),
    }
}

const HELP: &str = "\
skoopub - Windows provisioning engine

Usage:
  skoopub doctor      read-only system check
  skoopub firefox     back up and restore the open tabs and tab groups
  skoopub scoop       installed apps, without parsing `scoop list`
  skoopub sharex      ShareX hotkeys for a keyboard without PrtSc
  skoopub tailscale   keep exactly one tailscaled running
  skoopub --version   print the version
  skoopub --help      print this text

Exit codes: 0 ok, 1 a check failed, 2 bad usage.";

const SHAREX_HELP: &str = "\
skoopub sharex - write ShareX hotkeys that need no Print Screen key

Usage:
  skoopub sharex --no-printscreen   region on Ctrl+Alt+S, full screen on Ctrl+Alt+F
  skoopub sharex --help             print this text

Without --no-printscreen nothing is changed: on a keyboard that has PrtSc the
repo template already works and apps/sharex/fix-printscreen.ps1 seeds it.";

/// Ctrl+Alt+S / Ctrl+Alt+F as ShareX writes them, for keyboards with no PrtSc key.
const NO_PRINTSCREEN_HOTKEYS: [(&str, &str); 2] = [
    ("\"PrintScreen\"", "\"S, Control, Alt\""),
    ("\"PrintScreen, Control\"", "\"F, Control, Alt\""),
];

/// `skoopub sharex --no-printscreen`: seeds ShareX's hotkey config on a laptop
/// whose keyboard has no PrtSc key. Idempotent, and it never touches a config
/// that already carries the Ctrl+Alt bindings.
fn sharex(args: &[String]) -> Result<ExitCode, String> {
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

    let root =
        scoop_root().ok_or("no Scoop install found ($SCOOP, ~\\scoop, %ProgramData%\\scoop)")?;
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

// ---------- firefox: tabs, tab groups, session backups ----------------------

const FIREFOX_HELP: &str = "\
skoopub firefox - back up and restore Firefox tabs and tab groups

Usage:
  skoopub firefox status [--profile <dir>]     list sessions with their tabs
  skoopub firefox backup [--out <dir>] [--profile <dir>]
  skoopub firefox restore [--from <file>] [--profile <dir>]
  skoopub firefox repair [--dry-run]           repoint stale shell classes
  skoopub firefox --help

Firefox stores the open windows, tabs and tab groups in mozLz4 session files.
backup copies every session file into a timestamped folder next to a readable
tabs.txt, so the tabs survive any profile move. restore copies a session into
the profile Firefox actually opens and sets browser.startup.page=3 so it
reopens the windows and tabs. Close Firefox before restoring: it rewrites its
session on exit.";

const MOZLZ4_MAGIC: &[u8; 8] = b"mozLz40\0";

fn firefox(args: &[String]) -> Result<ExitCode, String> {
    if args.is_empty() || args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{FIREFOX_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let command = args[0].as_str();
    let (profile_arg, rest) = take_option(&args[1..], "--profile");
    let root = firefox_root().ok_or("no Firefox profile folder (%APPDATA%\\Mozilla\\Firefox)")?;
    let profile = || -> Result<PathBuf, String> {
        let dir = match profile_arg.clone() {
            Some(dir) => PathBuf::from(dir),
            None => active_profile(&root)
                .ok_or_else(|| format!("no Firefox profile found in {}", root.display()))?,
        };
        if dir.is_dir() {
            Ok(dir)
        } else {
            Err(format!("{} is not a profile directory", dir.display()))
        }
    };
    match command {
        "status" => firefox_status(&profile()?),
        "backup" => {
            let (out_arg, _) = take_option(&rest, "--out");
            let out = match out_arg {
                Some(dir) => PathBuf::from(dir),
                None => default_backup_dir(),
            };
            firefox_backup(&profile()?, &out)
        }
        "restore" => {
            let (from_arg, _) = take_option(&rest, "--from");
            let from = from_arg.map(PathBuf::from);
            firefox_restore(&profile()?, from.as_deref())
        }
        "repair" => {
            if let Some(bad) = rest.iter().find(|arg| arg.as_str() != "--dry-run") {
                return Err(format!(
                    "unknown argument `{bad}` for `skoopub firefox repair` (try `skoopub firefox --help`)"
                ));
            }
            firefox_repair(rest.iter().any(|arg| arg == "--dry-run"))
        }
        other => Err(format!(
            "unknown `skoopub firefox` command `{other}` (try `skoopub firefox --help`)"
        )),
    }
}

/// `--name value` or `--name=value`; returns the value and the leftover args.
fn take_option(args: &[String], name: &str) -> (Option<String>, Vec<String>) {
    let mut value = None;
    let mut rest = Vec::new();
    let mut at = 0;
    while at < args.len() {
        if args[at] == name && at + 1 < args.len() {
            value = Some(args[at + 1].clone());
            at += 2;
        } else if let Some(inline) = args[at].strip_prefix(&format!("{name}=")) {
            value = Some(inline.to_string());
            at += 1;
        } else {
            rest.push(args[at].clone());
            at += 1;
        }
    }
    (value, rest)
}

fn firefox_root() -> Option<PathBuf> {
    let dir = PathBuf::from(env::var_os("APPDATA")?)
        .join("Mozilla")
        .join("Firefox");
    dir.is_dir().then_some(dir)
}

/// The profile holding `parent.lock` is the one Firefox opens; a stale lock from
/// a crash is not held, so the open succeeds and the profile is skipped. With
/// Firefox closed, the profile it wrote last wins: the Profile Groups database
/// can override the profiles.ini default.
fn active_profile(root: &Path) -> Option<PathBuf> {
    let profiles = root.join("Profiles");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&profiles)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    if let Some(running) = dirs.iter().find(|dir| profile_is_locked(dir)) {
        return Some(running.clone());
    }
    dirs.iter()
        .filter_map(|dir| last_activity(dir).map(|written| (written, dir.clone())))
        .max_by_key(|(written, _)| *written)
        .map(|(_, dir)| dir)
        .or_else(|| profiles_ini_default(root))
        .or_else(|| dirs.into_iter().next())
}

fn last_session_write(profile: &Path) -> Option<SystemTime> {
    let candidates = [
        profile.join("sessionstore.jsonlz4"),
        profile
            .join("sessionstore-backups")
            .join("recovery.jsonlz4"),
    ];
    candidates
        .iter()
        .filter_map(|path| fs::metadata(path).and_then(|meta| meta.modified()).ok())
        .max()
}

/// `prefs.js` is written by Firefox itself, while restoring a session only
/// touches the session files, so the prefs timestamp identifies the live profile
/// even right after a restore into the wrong one.
fn last_activity(profile: &Path) -> Option<SystemTime> {
    fs::metadata(profile.join("prefs.js"))
        .and_then(|meta| meta.modified())
        .ok()
        .or_else(|| last_session_write(profile))
}

fn profile_is_locked(profile: &Path) -> bool {
    let lock = profile.join("parent.lock");
    lock.is_file() && fs::OpenOptions::new().write(true).open(&lock).is_err()
}

/// `[Install<hash>] Default=Profiles/<name>` or the `Default=1` profile entry.
fn profiles_ini_default(root: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(root.join("profiles.ini")).ok()?;
    let mut section = String::new();
    let mut install_default = None;
    let mut first_profile = None;
    let mut default_profile = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            section = name.to_string();
            continue;
        }
        if let Some(value) = line.strip_prefix("Path=") {
            let path = if value.contains(':') {
                PathBuf::from(value)
            } else {
                root.join(value)
            };
            if section.starts_with("Install") {
                install_default = Some(path.clone());
            }
            if first_profile.is_none() {
                first_profile = Some(path);
            }
        }
        if section.starts_with("Profile") && line == "Default=1" {
            default_profile = first_profile.clone();
        }
    }
    install_default.or(default_profile)
}

fn default_backup_dir() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let base = env::var_os("LOCALAPPDATA")
        .map(|dir| PathBuf::from(dir).join("skoop").join("firefox-tabs"))
        .unwrap_or_else(env::temp_dir);
    base.join(format!("tabs-{stamp}"))
}

/// Every session file: the live one, the crash recovery copy and the backups.
fn session_files(profile: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for name in ["sessionstore.jsonlz4", "recovery.jsonlz4"] {
        let path = profile.join(name);
        if path.is_file() {
            files.push(path);
        }
    }
    let backups = profile.join("sessionstore-backups");
    if let Ok(entries) = fs::read_dir(&backups) {
        let mut dir: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        dir.sort();
        files.extend(dir);
    }
    files
}

fn firefox_status(profile: &Path) -> Result<ExitCode, String> {
    println!("profile: {}", profile.display());
    let files = session_files(profile);
    if files.is_empty() {
        println!("no session files - Firefox has not saved a session yet");
        return Ok(ExitCode::from(1));
    }
    for file in &files {
        let label = file.file_name().unwrap_or_default().to_string_lossy();
        match read_session(file).and_then(|text| parsed(&text)) {
            Ok(view) => println!(
                "  {label:<22} {} window(s), {} tab(s), {} group(s)",
                view.windows.len(),
                view.tab_count(),
                view.group_count()
            ),
            Err(err) => println!("  {label:<22} unreadable: {err}"),
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn firefox_backup(profile: &Path, out: &Path) -> Result<ExitCode, String> {
    let files = session_files(profile);
    if files.is_empty() {
        return Err(format!("no session files in {}", profile.display()));
    }
    fs::create_dir_all(out).map_err(|err| format!("{}: {err}", out.display()))?;
    let mut report = format!("profile: {}\n\n", profile.display());
    for file in &files {
        let name = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        // Raw copy: restorable byte for byte, no re-encoding involved.
        fs::copy(file, out.join(&name))
            .map_err(|err| format!("copying {}: {err}", file.display()))?;
        report.push_str(&format!("== {name}\n"));
        match read_session(file).and_then(|text| parsed(&text)) {
            Ok(view) => report.push_str(&view.render()),
            Err(err) => report.push_str(&format!("unreadable: {err}\n")),
        }
        report.push('\n');
    }
    let listing = out.join("tabs.txt");
    fs::write(&listing, &report).map_err(|err| format!("{}: {err}", listing.display()))?;
    println!("backup: {}", out.display());
    println!("tabs:   {}", listing.display());
    println!("{}", report);
    Ok(ExitCode::SUCCESS)
}

fn firefox_restore(profile: &Path, from: Option<&Path>) -> Result<ExitCode, String> {
    if firefox_running() {
        return Err("Firefox is running - close it first, it rewrites the session on exit".into());
    }
    let source = match from {
        Some(path) => path.to_path_buf(),
        None => newest_session(profile)
            .ok_or_else(|| format!("no session file to restore in {}", profile.display()))?,
    };
    read_session(&source)?;
    fs::copy(&source, profile.join("sessionstore.jsonlz4"))
        .map_err(|err| format!("{}: {err}", source.display()))?;
    let backups = profile.join("sessionstore-backups");
    fs::create_dir_all(&backups).map_err(|err| format!("{}: {err}", backups.display()))?;
    fs::copy(&source, backups.join("recovery.jsonlz4"))
        .map_err(|err| format!("{}: {err}", source.display()))?;
    ensure_startup_restore(profile)?;
    println!("restored {} into {}", source.display(), profile.display());
    println!("start Firefox - it reopens the windows, tabs and tab groups");
    Ok(ExitCode::SUCCESS)
}

/// `skoopub firefox repair`: a Scoop root move (or a second install) leaves the
/// FirefoxURL/HTML/PDF shell classes on the old firefox.exe. Links then open that
/// copy, which has its own empty profile, and it looks like the profile was lost.
fn firefox_repair(dry_run: bool) -> Result<ExitCode, String> {
    let exe = scoop_root()
        .map(|root| {
            root.join("apps")
                .join("firefox")
                .join("current")
                .join("firefox.exe")
        })
        .filter(|path| path.is_file())
        .or_else(|| find_program("firefox", &path_dirs()))
        .ok_or("no firefox.exe found (Scoop install or PATH)")?;
    let exe_text = exe.display().to_string();
    let classes = firefox_classes().unwrap_or_default();
    if classes.is_empty() {
        println!("no FirefoxURL/HTML/PDF shell classes registered - nothing to repair");
        return Ok(ExitCode::SUCCESS);
    }
    let mut changed = 0;
    for class in &classes {
        let command_key = format!("{class}\\shell\\open\\command");
        let current = reg_default_value(&command_key).unwrap_or_default();
        if current.contains(&exe_text) {
            continue;
        }
        let command = format!("\"{exe_text}\" -osint -url \"%1\"");
        println!("{class}: {current} -> {command}");
        changed += 1;
        if dry_run {
            continue;
        }
        reg_add(&command_key, &command)?;
        let icon_key = format!("{class}\\DefaultIcon");
        if reg_default_value(&icon_key).is_some() {
            reg_add(&icon_key, &format!("{exe_text},1"))?;
        }
    }
    if changed == 0 {
        println!(
            "all {} Firefox shell class(es) already point at {exe_text}",
            classes.len()
        );
    } else if dry_run {
        println!("{changed} class(es) would be repointed at {exe_text} (--dry-run)");
    } else {
        println!("repointed {changed} class(es) at {exe_text}");
    }
    Ok(ExitCode::SUCCESS)
}

fn firefox_classes() -> Option<Vec<String>> {
    let output = Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Classes",
            "/k",
            "/f",
            "Firefox*",
            "/s",
        ])
        .output()
        .ok()?;
    Some(firefox_class_names(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

fn firefox_class_names(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with(r"HKEY_CURRENT_USER\Software\Classes\"))
        .filter(|line| {
            let name = line.rsplit('\\').next().unwrap_or_default();
            ["FirefoxURL-", "FirefoxHTML-", "FirefoxPDF-"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
        .map(str::to_string)
        .collect()
}

fn reg_default_value(key: &str) -> Option<String> {
    let output = Command::new("reg")
        .args(["query", key, "/ve"])
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    reg_default_value_from(&String::from_utf8_lossy(&output.stdout))
}

/// Pulls the value out of the single `(Default)  REG_SZ  <value>` line.
fn reg_default_value_from(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        for marker in ["REG_EXPAND_SZ", "REG_SZ", "REG_MULTI_SZ"] {
            if let Some(at) = line.find(marker) {
                return Some(line[at + marker.len()..].trim().to_string());
            }
        }
        None
    })
}

fn reg_add(key: &str, value: &str) -> Result<(), String> {
    let output = Command::new("reg")
        .args(["add", key, "/ve", "/t", "REG_SZ", "/d", value, "/f"])
        .output()
        .map_err(|err| format!("reg add failed: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "reg add {key} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn newest_session(profile: &Path) -> Option<PathBuf> {
    session_files(profile)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name != "recovery.baklz4")
        })
        .max_by_key(|path| fs::metadata(path).and_then(|meta| meta.modified()).ok())
}

/// Firefox only reopens windows when `browser.startup.page` is 3.
fn ensure_startup_restore(profile: &Path) -> Result<(), String> {
    let user_js = profile.join("user.js");
    let existing = fs::read_to_string(&user_js).unwrap_or_default();
    if existing.contains("browser.startup.page") {
        return Ok(());
    }
    let mut next = existing;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str("user_pref(\"browser.startup.page\", 3);\n");
    fs::write(&user_js, next).map_err(|err| format!("{}: {err}", user_js.display()))
}

fn firefox_running() -> bool {
    Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq firefox.exe", "/NH"])
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .to_lowercase()
                .contains("firefox.exe")
        })
        .unwrap_or(false)
}

fn read_session(path: &Path) -> Result<String, String> {
    let data = fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let plain = mozlz4_decode(&data)?;
    Ok(String::from_utf8_lossy(&plain).into_owned())
}

fn parsed(text: &str) -> Result<SessionView, String> {
    let json = parse_json(text)?;
    Ok(session_view(&json))
}

/// mozLz4 is the 8-byte magic, a u32 little-endian size, then one LZ4 block.
fn mozlz4_decode(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 12 || &data[..8] != MOZLZ4_MAGIC {
        // Plain JSON is still accepted by Firefox, and by us.
        return Ok(data.to_vec());
    }
    lz4_block_decode(&data[12..])
}

fn lz4_block_decode(src: &[u8]) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(src.len().saturating_mul(4));
    let mut at = 0;
    while at < src.len() {
        let token = src[at];
        at += 1;
        let mut literals = (token >> 4) as usize;
        if literals == 15 {
            loop {
                let byte = *src.get(at).ok_or("truncated literal length")?;
                at += 1;
                literals += byte as usize;
                if byte != 255 {
                    break;
                }
            }
        }
        if at + literals > src.len() {
            return Err("truncated literals".into());
        }
        out.extend_from_slice(&src[at..at + literals]);
        at += literals;
        if at == src.len() {
            break;
        }
        let low = *src.get(at).ok_or("truncated match offset")? as usize;
        let high = *src.get(at + 1).ok_or("truncated match offset")? as usize;
        at += 2;
        let offset = low | (high << 8);
        if offset == 0 || offset > out.len() {
            return Err(format!("match offset {offset} is out of range"));
        }
        let mut length = (token & 0x0f) as usize;
        if length == 15 {
            loop {
                let byte = *src.get(at).ok_or("truncated match length")?;
                at += 1;
                length += byte as usize;
                if byte != 255 {
                    break;
                }
            }
        }
        length += 4;
        let start = out.len() - offset;
        for step in 0..length {
            let byte = out[start + step];
            out.push(byte);
        }
    }
    Ok(out)
}

// ---------- a JSON reader small enough to justify itself --------------------

#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    fn as_text(&self) -> Option<&str> {
        match self {
            Json::Text(text) => Some(text),
            _ => None,
        }
    }

    fn as_number(&self) -> Option<f64> {
        match self {
            Json::Number(number) => Some(*number),
            _ => None,
        }
    }

    /// Firefox writes ids both as strings (tab-group ids) and numbers.
    fn as_id(&self) -> Option<String> {
        match self {
            Json::Text(text) => Some(text.clone()),
            Json::Number(number) => Some(format!("{}", *number as i64)),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(items) => Some(items),
            _ => None,
        }
    }
}

fn parse_json(text: &str) -> Result<Json, String> {
    let bytes = text.as_bytes();
    let mut at = 0;
    let value = json_value(bytes, &mut at)?;
    skip_space(bytes, &mut at);
    if at != bytes.len() {
        return Err(format!("trailing data at byte {at}"));
    }
    Ok(value)
}

fn skip_space(bytes: &[u8], at: &mut usize) {
    while *at < bytes.len() && matches!(bytes[*at], b' ' | b'\t' | b'\n' | b'\r') {
        *at += 1;
    }
}

fn json_value(bytes: &[u8], at: &mut usize) -> Result<Json, String> {
    skip_space(bytes, at);
    match bytes.get(*at).copied() {
        Some(b'{') => {
            *at += 1;
            let mut fields = Vec::new();
            loop {
                skip_space(bytes, at);
                match bytes.get(*at).copied() {
                    Some(b'}') => {
                        *at += 1;
                        return Ok(Json::Object(fields));
                    }
                    Some(b',') => *at += 1,
                    Some(_) => {
                        let key = json_string(bytes, at)?;
                        skip_space(bytes, at);
                        if bytes.get(*at) != Some(&b':') {
                            return Err(format!("expected ':' at byte {at}"));
                        }
                        *at += 1;
                        fields.push((key, json_value(bytes, at)?));
                    }
                    None => return Err("unterminated object".into()),
                }
            }
        }
        Some(b'[') => {
            *at += 1;
            let mut items = Vec::new();
            loop {
                skip_space(bytes, at);
                match bytes.get(*at).copied() {
                    Some(b']') => {
                        *at += 1;
                        return Ok(Json::Array(items));
                    }
                    Some(b',') => *at += 1,
                    Some(_) => items.push(json_value(bytes, at)?),
                    None => return Err("unterminated array".into()),
                }
            }
        }
        Some(b'"') => Ok(Json::Text(json_string(bytes, at)?)),
        Some(b't') => {
            expect(bytes, at, b"true")?;
            Ok(Json::Bool(true))
        }
        Some(b'f') => {
            expect(bytes, at, b"false")?;
            Ok(Json::Bool(false))
        }
        Some(b'n') => {
            expect(bytes, at, b"null")?;
            Ok(Json::Null)
        }
        Some(_) => json_number(bytes, at),
        None => Err("unexpected end of input".into()),
    }
}

fn expect(bytes: &[u8], at: &mut usize, word: &[u8]) -> Result<(), String> {
    if bytes.len() >= *at + word.len() && &bytes[*at..*at + word.len()] == word {
        *at += word.len();
        Ok(())
    } else {
        Err(format!(
            "expected `{}` at byte {at}",
            String::from_utf8_lossy(word)
        ))
    }
}

fn json_number(bytes: &[u8], at: &mut usize) -> Result<Json, String> {
    let start = *at;
    while *at < bytes.len() && matches!(bytes[*at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
    {
        *at += 1;
    }
    let text = std::str::from_utf8(&bytes[start..*at]).map_err(|_| "bad number")?;
    text.parse::<f64>()
        .map(Json::Number)
        .map_err(|_| format!("bad number `{text}`"))
}

fn json_string(bytes: &[u8], at: &mut usize) -> Result<String, String> {
    if bytes.get(*at) != Some(&b'"') {
        return Err(format!("expected '\"' at byte {at}"));
    }
    *at += 1;
    let mut text = String::new();
    loop {
        let byte = *bytes.get(*at).ok_or("unterminated string")?;
        *at += 1;
        match byte {
            b'"' => return Ok(text),
            b'\\' => {
                let escape = *bytes.get(*at).ok_or("truncated escape")?;
                *at += 1;
                match escape {
                    b'"' => text.push('"'),
                    b'\\' => text.push('\\'),
                    b'/' => text.push('/'),
                    b'b' => text.push('\u{8}'),
                    b'f' => text.push('\u{c}'),
                    b'n' => text.push('\n'),
                    b'r' => text.push('\r'),
                    b't' => text.push('\t'),
                    b'u' => {
                        let code = json_hex4(bytes, at)?;
                        // Surrogate pairs arrive as two \u escapes.
                        let ch = if (0xD800..0xDC00).contains(&code) {
                            if bytes.get(*at) == Some(&b'\\') && bytes.get(*at + 1) == Some(&b'u') {
                                *at += 2;
                                let low = json_hex4(bytes, at)?;
                                0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00))
                            } else {
                                0xFFFD
                            }
                        } else {
                            code as u32
                        };
                        text.push(char::from_u32(ch).unwrap_or('\u{FFFD}'));
                    }
                    _ => return Err(format!("bad escape `\\{}`", escape as char)),
                }
            }
            _ => text.push(byte as char),
        }
    }
}

fn json_hex4(bytes: &[u8], at: &mut usize) -> Result<u16, String> {
    let slice = bytes.get(*at..*at + 4).ok_or("truncated \\u escape")?;
    let text = std::str::from_utf8(slice).map_err(|_| "bad \\u escape")?;
    let code = u16::from_str_radix(text, 16).map_err(|_| format!("bad \\u escape `{text}`"))?;
    *at += 4;
    Ok(code)
}

// ---------- session view ----------------------------------------------------

#[derive(Debug, Default, PartialEq)]
struct SessionView {
    windows: Vec<WindowView>,
}

#[derive(Debug, Default, PartialEq)]
struct WindowView {
    tabs: Vec<TabView>,
    groups: Vec<String>,
}

#[derive(Debug, PartialEq)]
struct TabView {
    group: Option<String>,
    title: String,
    url: String,
}

impl SessionView {
    fn tab_count(&self) -> usize {
        self.windows.iter().map(|window| window.tabs.len()).sum()
    }

    fn group_count(&self) -> usize {
        self.windows.iter().map(|window| window.groups.len()).sum()
    }

    fn render(&self) -> String {
        let mut text = String::new();
        for (index, window) in self.windows.iter().enumerate() {
            text.push_str(&format!(
                "window {}: {} tab(s)\n",
                index + 1,
                window.tabs.len()
            ));
            for tab in &window.tabs {
                let group = tab.group.as_deref().unwrap_or("-");
                text.push_str(&format!("  [{group}] {}\t{}\n", tab.title, tab.url));
            }
            if !window.groups.is_empty() {
                text.push_str(&format!("groups: {}\n", window.groups.join(", ")));
            }
        }
        if self.tab_count() == 0 {
            text.push_str("no open tabs\n");
        }
        text
    }
}

fn session_view(session: &Json) -> SessionView {
    let mut view = SessionView::default();
    let Some(windows) = session.get("windows").and_then(Json::as_array) else {
        return view;
    };
    for window in windows {
        let mut current = WindowView::default();
        // A window's tab groups are `{"id": "<string>", "name": "work", ...}`.
        let mut group_names: Vec<(String, String)> = Vec::new();
        if let Some(groups) = window.get("groups").and_then(Json::as_array) {
            for (index, group) in groups.iter().enumerate() {
                let id = group.get("id").and_then(Json::as_id).unwrap_or_default();
                let name = group
                    .get("name")
                    .or_else(|| group.get("title"))
                    .and_then(Json::as_text)
                    .filter(|name| !name.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("group {}", index + 1));
                group_names.push((id, name.clone()));
                current.groups.push(name);
            }
        }
        if let Some(tabs) = window.get("tabs").and_then(Json::as_array) {
            for tab in tabs {
                let entries = tab.get("entries").and_then(Json::as_array).unwrap_or(&[]);
                let index = tab.get("index").and_then(Json::as_number).unwrap_or(1.0);
                let entry = entries
                    .get((index.max(1.0) as usize).saturating_sub(1))
                    .or_else(|| entries.first());
                let url = entry
                    .and_then(|entry| entry.get("url"))
                    .and_then(Json::as_text)
                    .unwrap_or_default()
                    .to_string();
                if url.is_empty() {
                    continue;
                }
                let title = entry
                    .and_then(|entry| entry.get("title"))
                    .and_then(Json::as_text)
                    .unwrap_or(url.as_str())
                    .to_string();
                let group = tab.get("groupId").and_then(Json::as_id).and_then(|id| {
                    group_names
                        .iter()
                        .find(|(known, _)| *known == id)
                        .map(|(_, name)| name.clone())
                });
                current.tabs.push(TabView { group, title, url });
            }
        }
        view.windows.push(current);
    }
    view
}

// ---------- windows: processes and services --------------------------------

/// The Windows truth the installer cannot get portably: who runs `tailscaled`,
/// and whether the Tailscale service owns one of them.
mod win {
    use std::ffi::c_void;

    type Handle = *mut c_void;

    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: isize = -1;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const SC_MANAGER_CONNECT: u32 = 0x0001;
    const SERVICE_QUERY_STATUS: u32 = 0x0004;
    const SERVICE_QUERY_CONFIG: u32 = 0x0001;
    const SC_STATUS_PROCESS_INFO: u32 = 0;
    const SERVICE_RUNNING: u32 = 0x0000_0004;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        pid: u32,
        default_heap_id: usize,
        module_id: u32,
        cnt_threads: u32,
        parent_pid: u32,
        pri_class_base: i32,
        flags: u32,
        exe_file: [u16; 260],
    }

    #[repr(C)]
    struct ServiceStatusProcess {
        service_type: u32,
        current_state: u32,
        controls_accepted: u32,
        win32_exit_code: u32,
        service_specific_exit_code: u32,
        checkpoint: u32,
        wait_hint: u32,
        process_id: u32,
        service_flags: u32,
    }

    #[repr(C)]
    struct QueryServiceConfigW {
        service_type: u32,
        start_type: u32,
        error_control: u32,
        binary_path: *mut u16,
        load_order_group: *mut u16,
        tag_id: u32,
        dependencies: *mut u16,
        service_start_name: *mut u16,
        display_name: *mut u16,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn QueryFullProcessImageNameW(
            process: Handle,
            flags: u32,
            buf: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn TerminateProcess(process: Handle, code: u32) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenSCManagerW(machine: *const u16, database: *const u16, access: u32) -> Handle;
        fn OpenServiceW(scm: Handle, name: *const u16, access: u32) -> Handle;
        fn QueryServiceStatusEx(
            service: Handle,
            info: u32,
            buf: *mut u8,
            len: u32,
            needed: *mut u32,
        ) -> i32;
        fn QueryServiceConfigW(service: Handle, buf: *mut u8, len: u32, needed: *mut u32) -> i32;
        fn CloseServiceHandle(handle: Handle) -> i32;
    }

    pub struct Process {
        pub pid: u32,
        pub parent_pid: u32,
        pub path: String,
    }

    pub struct Service {
        pub running: bool,
        pub pid: u32,
        pub binary: String,
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn wide_at(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
    }

    fn image_path(pid: u32) -> String {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) } != 0;
        unsafe { CloseHandle(handle) };
        if ok {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            String::new()
        }
    }

    /// Every live process whose image is `tailscaled.exe`.
    pub fn tailscaled_processes() -> Vec<Process> {
        let mut found = Vec::new();
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot as isize == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: ProcessEntry32W = unsafe { std::mem::zeroed() };
        entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
        let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
        while more {
            let len = entry
                .exe_file
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.exe_file.len());
            if String::from_utf16_lossy(&entry.exe_file[..len])
                .eq_ignore_ascii_case("tailscaled.exe")
            {
                found.push(Process {
                    pid: entry.pid,
                    parent_pid: entry.parent_pid,
                    path: image_path(entry.pid),
                });
            }
            more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
        }
        unsafe { CloseHandle(snapshot) };
        found
    }

    pub fn query_service(name: &str) -> Option<Service> {
        let scm = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
        if scm.is_null() {
            return None;
        }
        let name = wide(name);
        let service = unsafe {
            OpenServiceW(
                scm,
                name.as_ptr(),
                SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG,
            )
        };
        unsafe { CloseServiceHandle(scm) };
        if service.is_null() {
            return None;
        }

        let mut status: ServiceStatusProcess = unsafe { std::mem::zeroed() };
        let mut needed = 0u32;
        let ok = unsafe {
            QueryServiceStatusEx(
                service,
                SC_STATUS_PROCESS_INFO,
                &mut status as *mut ServiceStatusProcess as *mut u8,
                std::mem::size_of::<ServiceStatusProcess>() as u32,
                &mut needed,
            )
        } != 0;

        // The binary path is a pointer into this buffer, so keep it alive.
        let mut config = [0u64; 512];
        let config_ok = unsafe {
            QueryServiceConfigW(
                service,
                config.as_mut_ptr() as *mut u8,
                (config.len() * 8) as u32,
                &mut needed,
            )
        } != 0;
        let binary = if config_ok {
            let config = unsafe { &*(config.as_ptr() as *const QueryServiceConfigW) };
            wide_at(config.binary_path)
        } else {
            String::new()
        };
        unsafe { CloseServiceHandle(service) };

        if !ok {
            return None;
        }
        Some(Service {
            running: status.current_state == SERVICE_RUNNING,
            pid: status.process_id,
            binary,
        })
    }

    pub fn terminate(pid: u32) -> bool {
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if handle.is_null() {
            return false;
        }
        let ok = unsafe { TerminateProcess(handle, 1) } != 0;
        unsafe { CloseHandle(handle) };
        ok
    }
}

// ---------- tailscale: keep exactly one daemon ------------------------------

const TAILSCALE_HELP: &str = "\
skoopub tailscale - keep exactly one tailscaled running

Usage:
  skoopub tailscale            stop the duplicate daemons, keep the real one
  skoopub tailscale --dry-run  report what would be stopped
  skoopub tailscale --help

Moving Scoop to another disk leaves a second tailscaled next to the service's
own. The two fight over the state file and DNS, so `tailscale status` reports
NoState and tailnet names stop resolving. The service's daemon wins, then the
one under the active Scoop root. tailscaled spawns `tailscaled /subproc`
children for DNS: those are helpers, not daemons, and are left alone.";

fn tailscale(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{TAILSCALE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(bad) = args.iter().find(|arg| arg.as_str() != "--dry-run") {
        return Err(format!(
            "unknown argument `{bad}` for `skoopub tailscale` (try `skoopub tailscale --help`)"
        ));
    }
    let dry_run = args.iter().any(|arg| arg == "--dry-run");

    let processes = win::tailscaled_processes();
    // A child named /subproc (DNS) has another tailscaled as its parent.
    let daemons: Vec<Daemon> = processes
        .iter()
        .filter(|found| {
            !processes
                .iter()
                .any(|parent| parent.pid == found.parent_pid)
        })
        .map(|found| Daemon {
            pid: found.pid,
            path: found.path.clone(),
        })
        .collect();
    let service = win::query_service("Tailscale");
    let service_pid = service
        .as_ref()
        .filter(|service| service.running)
        .map(|service| service.pid);
    let active = active_scoop_root();

    println!("tailscale");
    let service_text = match &service {
        Some(service) if service.running => format!("running (pid {})", service.pid),
        Some(_) => "installed but stopped".to_string(),
        None => "not installed (Scoop tailscaled stands in)".to_string(),
    };
    field("service", &service_text);
    field("daemons", &daemons.len().to_string());
    if let Some(index) = keeper_index(&daemons, service_pid, active.as_deref()) {
        let keeper = &daemons[index];
        field("keep", &format!("pid {} {}", keeper.pid, keeper.path));
    }

    let keep = keeper_index(&daemons, service_pid, active.as_deref());
    let mut stopped = 0;
    let mut failed = 0;
    for (index, daemon) in daemons.iter().enumerate() {
        if Some(index) == keep {
            continue;
        }
        let line = format!("pid {} {}", daemon.pid, daemon.path);
        if dry_run {
            field("stop", &format!("would stop {line}"));
        } else if win::terminate(daemon.pid) {
            stopped += 1;
            field("stopped", &line);
        } else {
            failed += 1;
            field("failed", &line);
        }
    }
    if !dry_run {
        field("stopped", &stopped.to_string());
    }

    let mut attention = false;
    println!();
    if let Some(service) = &service {
        if !service.binary.is_empty() && !Path::new(&service.binary).is_file() {
            println!("warn: the service binary is gone: {}", service.binary);
            println!("      re-register it from the active root: tailscaled install-system-daemon");
            attention = true;
        }
    }
    if daemons.is_empty() {
        println!("result: no tailscaled running");
        return Ok(ExitCode::from(1));
    }
    if failed > 0 {
        println!("result: {failed} duplicate(s) could not be stopped");
        return Ok(ExitCode::from(1));
    }
    if attention {
        println!("result: one tailscaled running, the service needs a repair");
        return Ok(ExitCode::from(1));
    }
    println!("result: one tailscaled running");
    Ok(ExitCode::SUCCESS)
}

struct Daemon {
    pid: u32,
    path: String,
}

/// The service's daemon wins, then one under the active Scoop root, then the
/// first. Never returns None for a non-empty list, so nothing is wiped out.
fn keeper_index(
    daemons: &[Daemon],
    service_pid: Option<u32>,
    active_root: Option<&Path>,
) -> Option<usize> {
    if let Some(pid) = service_pid {
        if let Some(index) = daemons.iter().position(|daemon| daemon.pid == pid) {
            return Some(index);
        }
    }
    if let Some(root) = active_root {
        let prefix = root
            .join("apps")
            .join("tailscale")
            .to_string_lossy()
            .to_lowercase();
        if let Some(index) = daemons
            .iter()
            .position(|daemon| daemon.path.to_lowercase().starts_with(&prefix))
        {
            return Some(index);
        }
    }
    if daemons.is_empty() {
        None
    } else {
        Some(0)
    }
}

// ---------- scoop: installed apps without `scoop list` ----------------------

const SCOOP_HELP: &str = "\
skoopub scoop - Scoop state without parsing `scoop list` (locale-independent)

Usage:
  skoopub scoop installed            one installed app name per line
  skoopub scoop broken               apps Scoop calls \"isn't installed correctly\"
  skoopub scoop repair [--dry-run]   install those apps again
  skoopub scoop --help

An app counts as installed when Scoop's `current` link exists, or when a shim
sits next to a version folder with content. broken means the version folder is
there and `current` is not: the state a stopped run leaves behind, which Scoop
purges before a fresh install. repair runs `scoop install` for each one, so a
killed install costs one install, not a reinstall on every later run.";

fn scoop(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("installed") if args.len() == 1 => {
            for name in installed_apps() {
                println!("{name}");
            }
            Ok(ExitCode::SUCCESS)
        }
        Some("broken") if args.len() == 1 => {
            let broken = broken_apps();
            for name in &broken {
                println!("{name}");
            }
            if broken.is_empty() {
                println!("no broken apps");
                return Ok(ExitCode::SUCCESS);
            }
            Ok(ExitCode::from(1))
        }
        Some("repair") => scoop_repair(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{SCOOP_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub scoop` command `{other}` (try `skoopub scoop --help`)"
        )),
    }
}

fn scoop_repair(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{SCOOP_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let dry_run = args.iter().any(|arg| arg == "--dry-run");
    if let Some(bad) = args.iter().find(|arg| arg.as_str() != "--dry-run") {
        return Err(format!(
            "unknown argument `{bad}` for `skoopub scoop repair` (try `skoopub scoop --help`)"
        ));
    }

    let broken = broken_apps();
    if broken.is_empty() {
        println!("no broken apps");
        return Ok(ExitCode::SUCCESS);
    }
    let scoop = scoop_exe().ok_or("scoop.cmd not found in the Scoop roots' shims or on PATH")?;

    let mut failed = 0;
    for name in &broken {
        if dry_run {
            println!("would install {name}");
            continue;
        }
        println!("installing {name}");
        // The shim is a .cmd, so it needs cmd /c; Scoop purges the broken tree
        // itself and a failed install is reported, never hidden.
        let status = Command::new("cmd")
            .arg("/c")
            .arg(format!("\"{}\" install {}", scoop.display(), name))
            .status()
            .map_err(|err| format!("could not start {}: {err}", scoop.display()))?;
        if !status.success() {
            println!("{name}: scoop install failed");
            failed += 1;
        }
    }
    if failed > 0 {
        println!("result: {failed} app(s) failed");
        return Ok(ExitCode::from(1));
    }
    if dry_run {
        println!("result: {} app(s) would be installed", broken.len());
    } else {
        println!("result: {} app(s) reinstalled", broken.len());
    }
    Ok(ExitCode::SUCCESS)
}

/// `apps\scoop` is the runner itself, and `scoop disable` renames a package to
/// `<name>.disabled`; neither is a package in the installed/broken sense.
fn is_app_dir_name(name: &str) -> bool {
    name != "scoop" && !name.ends_with(".disabled")
}

fn installed_apps() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for root in scoop_roots() {
        let apps = root.join("apps");
        let shims = root.join("shims");
        let Ok(entries) = fs::read_dir(&apps) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !is_app_dir_name(&name) || names.contains(&name) {
                continue;
            }
            if app_installed(&entry.path(), &shims, &name) {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

fn app_installed(app_dir: &Path, shims: &Path, name: &str) -> bool {
    if app_dir.join("current").exists() {
        return true;
    }
    let has_shim = ["exe", "cmd", "ps1", "bat", "shim"]
        .iter()
        .any(|ext| shims.join(format!("{name}.{ext}")).is_file());
    has_shim && version_dir_has_content(app_dir)
}

/// Version folder present, `current` link missing: what a stopped install leaves.
fn broken_apps() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for root in scoop_roots() {
        for name in broken_apps_in(&root) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

fn broken_apps_in(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root.join("apps")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            let dir = entry.path();
            if !is_app_dir_name(&name) || dir.join("current").exists() {
                return None;
            }
            version_dir_has_content(&dir).then_some(name)
        })
        .collect()
}

fn scoop_exe() -> Option<PathBuf> {
    for root in scoop_roots() {
        let shim = root.join("shims").join("scoop.cmd");
        if shim.is_file() {
            return Some(shim);
        }
    }
    find_program("scoop", &path_dirs()).filter(|found| {
        matches!(
            found.extension().and_then(|ext| ext.to_str()),
            Some("cmd" | "bat" | "exe")
        )
    })
}

fn version_dir_has_content(app_dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(app_dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.file_name().to_string_lossy() != "current"
            && entry.path().is_dir()
            && fs::read_dir(entry.path())
                .map(|mut inner| inner.next().is_some())
                .unwrap_or(false)
    })
}

fn scoop_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(dir) = env::var_os("SCOOP") {
        roots.push(PathBuf::from(dir));
    }
    if let Some(home) = env::var_os("USERPROFILE") {
        roots.push(PathBuf::from(home).join("scoop"));
    }
    if let Some(program_data) = env::var_os("ProgramData") {
        roots.push(PathBuf::from(program_data).join("scoop"));
    }
    roots
}

fn active_scoop_root() -> Option<PathBuf> {
    scoop_roots()
        .into_iter()
        .find(|root| root.join("apps").join("tailscale").is_dir())
}

fn scoop_root() -> Option<PathBuf> {
    scoop_roots()
        .into_iter()
        .find(|dir| dir.join("apps").join("sharex").is_dir())
}

fn doctor() -> ExitCode {
    println!("skoopub {VERSION}");
    println!();

    println!("system");
    field(
        "os",
        &format!("{} ({})", env::consts::OS, env::consts::ARCH),
    );
    field(
        "exe",
        &env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "?".into()),
    );

    println!();
    println!("tools");
    let dirs = path_dirs();
    for tool in TOOLS {
        match find_program(tool, &dirs) {
            Some(found) => field(tool, &found.display().to_string()),
            None => field(tool, "missing"),
        }
    }

    println!();
    println!("storage");
    let temp = env::temp_dir();
    field("temp", &temp.display().to_string());
    let writable = probe_write(&temp);
    let status = match &writable {
        Ok(()) => "ok".to_string(),
        Err(err) => format!("failed: {err}"),
    };
    field("write", &status);

    println!();
    if writable.is_err() {
        println!("result: TEMP is not writable - an installer cannot run here");
        return ExitCode::from(1);
    }
    println!("result: ok");
    ExitCode::SUCCESS
}

fn field(label: &str, value: &str) {
    println!("  {label:<10}{value}");
}

fn path_dirs() -> Vec<PathBuf> {
    env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect())
        .unwrap_or_default()
}

/// First `dir/<name><ext>` that exists. Empty extension first, so a real file
/// wins over a same-named `.cmd` next to it.
fn find_program(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        for ext in PATHEXT {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Real write + read-back probe: the public-PC failures skoop targets are
/// unwritable or silently short-writing volumes.
fn probe_write(dir: &Path) -> io::Result<()> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file = dir.join(format!("skoopub-write-{}-{stamp}.tmp", std::process::id()));
    let written = b"skoopub";
    fs::write(&file, written)?;
    let len = fs::metadata(&file)?.len();
    let _ = fs::remove_file(&file);
    if len == written.len() as u64 {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::Other, "short write"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-test-{}-{tag}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_a_program_in_the_configured_dirs_only() {
        let dir = scratch("find");
        fs::write(dir.join("skoopub-probe.exe"), b"x").unwrap();
        let dirs = vec![dir.clone()];
        assert!(find_program("skoopub-probe", &dirs).is_some());
        assert!(find_program("skoopub-absent", &dirs).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_probe_leaves_nothing_behind() {
        let dir = scratch("probe");
        probe_write(&dir).expect("temp dir must be writable");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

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

    fn daemon(pid: u32, path: &str) -> Daemon {
        Daemon {
            pid,
            path: path.to_string(),
        }
    }

    #[test]
    fn keeper_prefers_the_service_daemon_over_the_active_root_one() {
        let daemons = vec![
            daemon(
                10,
                r"B:\skoopub\scoop\apps\tailscale\current\tailscaled.exe",
            ),
            daemon(
                20,
                r"C:\Users\me\scoop\apps\tailscale\current\tailscaled.exe",
            ),
        ];
        let active = Path::new(r"B:\skoopub\scoop");
        // The service daemon wins, even when it comes from the stale root.
        assert_eq!(keeper_index(&daemons, Some(20), Some(active)), Some(1));
    }

    #[test]
    fn keeper_falls_back_to_the_active_root_then_to_the_first_daemon() {
        let daemons = vec![
            daemon(
                10,
                r"C:\Users\me\scoop\apps\tailscale\current\tailscaled.exe",
            ),
            daemon(
                20,
                r"B:\skoopub\scoop\apps\tailscale\current\tailscaled.exe",
            ),
        ];
        let active = Path::new(r"B:\skoopub\scoop");
        assert_eq!(keeper_index(&daemons, None, Some(active)), Some(1));
        // A service pid that is not a daemon must not wipe the list out.
        assert_eq!(keeper_index(&daemons, Some(999), None), Some(0));
    }

    #[test]
    fn keeper_never_leaves_the_machine_without_a_daemon() {
        let daemons = vec![daemon(7, r"D:\other\tailscaled.exe")];
        let active = Path::new(r"B:\skoopub\scoop");
        assert_eq!(keeper_index(&daemons, None, Some(active)), Some(0));
        assert_eq!(keeper_index(&[], None, None), None);
    }

    #[test]
    fn broken_apps_are_version_folders_without_a_current_link() {
        let root = scratch("broken");
        let apps = root.join("apps");
        fs::create_dir_all(&apps).unwrap();

        // Installed: `current` link.
        fs::create_dir_all(apps.join("sharex").join("current")).unwrap();
        // Broken: content, no `current` - what the killed phase 5 left behind.
        fs::create_dir_all(apps.join("kbots").join("2026.11.26.5")).unwrap();
        fs::write(
            apps.join("kbots").join("2026.11.26.5").join("kbots.exe"),
            b"x",
        )
        .unwrap();
        // Never installed: an empty app folder proves nothing.
        fs::create_dir_all(apps.join("cava")).unwrap();
        // The runner itself is not a package, and neither is a disabled one.
        fs::create_dir_all(apps.join("scoop").join("current")).unwrap();
        fs::create_dir_all(apps.join("tailscale.disabled").join("1.0.0")).unwrap();
        fs::write(
            apps.join("tailscale.disabled").join("1.0.0").join("t.exe"),
            b"x",
        )
        .unwrap();

        assert_eq!(broken_apps_in(&root), vec!["kbots".to_string()]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn installed_apps_need_current_or_a_shim_beside_real_content() {
        let root = scratch("apps");
        let shims = root.join("shims");
        fs::create_dir_all(&shims).unwrap();

        // A real Scoop app: the `current` link exists.
        let sharex = root.join("apps").join("sharex").join("current");
        fs::create_dir_all(&sharex).unwrap();
        let sharex_app = root.join("apps").join("sharex");
        assert!(app_installed(&sharex_app, &shims, "sharex"));

        // A run stopped mid-install: version folder, no shim.
        let kbots = root.join("apps").join("kbots");
        fs::create_dir_all(kbots.join("2026.11.26.5")).unwrap();
        fs::write(kbots.join("2026.11.26.5").join("kbots.exe"), b"x").unwrap();
        assert!(!app_installed(&kbots, &shims, "kbots"));
        assert!(version_dir_has_content(&kbots));

        // The same folder once its shim is there: installed, which is the
        // forced-reinstall this check exists to stop.
        fs::write(shims.join("kbots.cmd"), b"x").unwrap();
        assert!(app_installed(&kbots, &shims, "kbots"));

        // A shim beside an empty version folder proves nothing.
        let cava = root.join("apps").join("cava");
        fs::create_dir_all(cava.join("1.0.0")).unwrap();
        fs::write(shims.join("cava.cmd"), b"x").unwrap();
        assert!(!app_installed(&cava, &shims, "cava"));
        assert!(!version_dir_has_content(&cava));

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn lz4_block_reads_literals_then_an_overlapping_match() {
        // token 0x20: 2 literals, match length 0 (+4) at offset 2 -> "aaaaaa"
        let block = [0x20, b'a', b'a', 0x02, 0x00];
        assert_eq!(lz4_block_decode(&block).unwrap(), b"aaaaaa");
        // token 0x50: 5 literals, end of block -> "hello"
        let block = [0x50, b'h', b'e', b'l', b'l', b'o'];
        assert_eq!(lz4_block_decode(&block).unwrap(), b"hello");
    }

    #[test]
    fn mozlz4_decodes_the_magic_header_and_passes_plain_json_through() {
        let mut data = Vec::new();
        data.extend_from_slice(MOZLZ4_MAGIC);
        data.extend_from_slice(&5u32.to_le_bytes());
        data.extend_from_slice(&[0x50, b'h', b'e', b'l', b'l', b'o']);
        assert_eq!(mozlz4_decode(&data).unwrap(), b"hello");
        assert_eq!(mozlz4_decode(br#"{"a":1}"#).unwrap(), br#"{"a":1}"#);
    }

    #[test]
    fn json_reader_parses_escapes_numbers_and_nesting() {
        let value = parse_json(r#"{"a":[1,2],"b":"x\u0041","c":true,"d":null}"#).unwrap();
        assert_eq!(value.get("a").unwrap().as_array().unwrap().len(), 2);
        assert_eq!(value.get("b").unwrap().as_text(), Some("xA"));
        assert_eq!(value.get("c"), Some(&Json::Bool(true)));
        assert_eq!(value.get("d"), Some(&Json::Null));
    }

    #[test]
    fn session_view_reads_windows_tabs_and_groups() {
        // Shape taken from a real Firefox 161 session: string group ids, `name`.
        let session = parse_json(
            r#"{"windows":[{"groups":[{"id":"1795765535060-8","name":"work","color":"blue"}],"tabs":[
                {"entries":[{"url":"https://a.example","title":"A"},
                            {"url":"https://a2.example","title":"A2"}],"index":2,"groupId":"1795765535060-8"},
                {"entries":[{"url":"https://b.example","title":"B"}],"index":1}]}]}"#,
        )
        .unwrap();
        let view = session_view(&session);
        assert_eq!(view.windows.len(), 1);
        assert_eq!(view.tab_count(), 2);
        assert_eq!(view.group_count(), 1);
        assert_eq!(view.windows[0].tabs[0].group.as_deref(), Some("work"));
        assert_eq!(view.windows[0].tabs[0].url, "https://a2.example");
        assert_eq!(view.windows[0].tabs[1].group, None);
        assert!(view.render().contains("[work] A2\thttps://a2.example"));
        assert!(view.render().contains("groups: work"));
    }

    #[test]
    fn take_option_accepts_both_spellings_and_keeps_the_rest() {
        let args = vec![
            "--profile".to_string(),
            "C:/p".to_string(),
            "extra".to_string(),
        ];
        let (value, rest) = take_option(&args, "--profile");
        assert_eq!(value.as_deref(), Some("C:/p"));
        assert_eq!(rest, vec!["extra".to_string()]);

        let args = vec!["--profile=C:/q".to_string()];
        let (value, rest) = take_option(&args, "--profile");
        assert_eq!(value.as_deref(), Some("C:/q"));
        assert!(rest.is_empty());
    }

    #[test]
    fn firefox_class_names_keep_only_the_three_shell_classes() {
        let output = "\r\nHKEY_CURRENT_USER\\Software\\Classes\\Applications\\firefox.exe\r\n\
HKEY_CURRENT_USER\\Software\\Classes\\AppUserModelId\\FirefoxPortableToast-A38D6B81A9E5EFBA\r\n\
HKEY_CURRENT_USER\\Software\\Classes\\FirefoxHTML-3E1D9B2709F4C940\r\n\
HKEY_CURRENT_USER\\Software\\Classes\\FirefoxPDF-3E1D9B2709F4C940\r\n\
HKEY_CURRENT_USER\\Software\\Classes\\FirefoxURL-3E1D9B2709F4C940\r\n\
End of search: 5 match(es) found.\r\n";
        let names = firefox_class_names(output);
        assert_eq!(names.len(), 3);
        assert!(names[0].ends_with("FirefoxHTML-3E1D9B2709F4C940"));
        assert!(names[2].ends_with("FirefoxURL-3E1D9B2709F4C940"));
    }

    #[test]
    fn reg_default_value_reads_the_data_column() {
        let output = "\r\nHKEY_CURRENT_USER\\Software\\Classes\\FirefoxURL-3E1D9B2709F4C940\\shell\\open\\command\r\n    (Default)    REG_SZ    \"C:\\old\\firefox.exe\" -osint -url \"%1\"\r\n\r\n";
        assert_eq!(
            reg_default_value_from(output).as_deref(),
            Some("\"C:\\old\\firefox.exe\" -osint -url \"%1\"")
        );
    }

    #[test]
    fn startup_restore_is_written_once() {
        let dir = scratch("firefox-prefs");
        ensure_startup_restore(&dir).unwrap();
        ensure_startup_restore(&dir).unwrap();
        let user_js = fs::read_to_string(dir.join("user.js")).unwrap();
        assert_eq!(user_js.matches("browser.startup.page").count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn active_profile_prefers_the_one_firefox_wrote_last() {
        // A profile Firefox stopped using keeps a session file, and restoring a
        // session there refreshes it; only prefs.js proves which one is live.
        let root = scratch("firefox-root");
        let profiles = root.join("Profiles");
        let stale = profiles.join("aaa.stale");
        let live = profiles.join("bbb.live");
        fs::create_dir_all(stale.join("sessionstore-backups")).unwrap();
        fs::create_dir_all(&live).unwrap();
        let stale_session = stale.join("sessionstore-backups").join("recovery.jsonlz4");
        fs::write(&stale_session, b"{}").unwrap();
        fs::write(stale.join("prefs.js"), b"// stale").unwrap();
        fs::write(live.join("prefs.js"), b"// live").unwrap();
        let now = SystemTime::now();
        let hour = Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(&stale_session)
            .unwrap()
            .set_modified(now - hour / 2)
            .unwrap();
        fs::File::options()
            .write(true)
            .open(stale.join("prefs.js"))
            .unwrap()
            .set_modified(now - hour * 3)
            .unwrap();
        fs::File::options()
            .write(true)
            .open(live.join("prefs.js"))
            .unwrap()
            .set_modified(now - hour)
            .unwrap();
        fs::write(
            root.join("profiles.ini"),
            "[Profile0]\nPath=Profiles/aaa.stale\nDefault=1\n",
        )
        .unwrap();
        let picked = active_profile(&root).expect("a profile");
        assert_eq!(picked, live);
        fs::remove_dir_all(&root).unwrap();
    }
}
