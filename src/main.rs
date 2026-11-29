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
use std::time::{SystemTime, UNIX_EPOCH};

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
        Some("sharex") => sharex(&args[1..]),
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
  skoopub sharex      ShareX hotkeys for a keyboard without PrtSc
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

fn scoop_root() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = env::var_os("SCOOP") {
        candidates.push(PathBuf::from(dir));
    }
    if let Some(home) = env::var_os("USERPROFILE") {
        candidates.push(PathBuf::from(home).join("scoop"));
    }
    if let Some(program_data) = env::var_os("ProgramData") {
        candidates.push(PathBuf::from(program_data).join("scoop"));
    }
    candidates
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
}
