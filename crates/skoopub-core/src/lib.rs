//! Shared foundation: the Scoop roots every command looks in, PATH program
//! lookup and the one-line `label  value` report format.

use std::env;
use std::path::PathBuf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Every command and its one-line help text, in the order they are listed.
/// `skoopub-cli` builds its clap subcommands from it and `skoopub-tui` browses
/// it, so a new command is named in one place. `doctor` is separate there
/// because it takes no forwarded arguments.
pub const COMMANDS: &[(&str, &str)] = &[
    (
        "backup",
        "snapshot layout, plan and newest-stamp lookup for backup/restore",
    ),
    (
        "default",
        "make a browser the Windows default through the Settings UI",
    ),
    ("desktop", "switch between Seelen UI and Komorebi + YASB"),
    (
        "engine",
        "DAG scheduler for install steps (library; --help only)",
    ),
    (
        "firefox",
        "back up and restore the open tabs and tab groups",
    ),
    ("gh", "is gh logged in, from its own config (no network)"),
    ("git", "set the git author identity"),
    (
        "herdr",
        "save a Tailnet machine in Herdr over Tailscale SSH",
    ),
    (
        "install",
        "run the whole ordered Windows install (native flow)",
    ),
    (
        "komorebi",
        "deploy the tiling config and arrange the open windows",
    ),
    (
        "librescoll",
        "install and start LibreScroll inertial scrolling",
    ),
    ("marimo", "set the marimo display theme permanently"),
    (
        "mouse-setup",
        "install and drive skoopub-mouse wheel diagnostics",
    ),
    ("nushell", "give cmd.exe an `n` alias for Nushell"),
    ("report", "file a failed install as a GitHub issue"),
    ("repos", "scan and clone the registered ~/repos checkouts"),
    (
        "restrictions",
        "report and clear the policies that block Task Manager",
    ),
    (
        "rio",
        "deploy the repo-managed Rio config (font size / zoom 16)",
    ),
    ("scoop", "installed apps, without parsing `scoop list`"),
    ("sharex", "ShareX hotkeys for a keyboard without PrtSc"),
    ("shell", "hook PowerShell profiles and allow local scripts"),
    (
        "starship",
        "deploy the Starship prompt config and its Clink loader",
    ),
    (
        "state",
        "persistent state: checkpoints, failures and .done markers for resume",
    ),
    ("storage", "choose and persist the Scoop installation drive"),
    ("tailscale", "keep exactly one tailscaled running"),
    ("theme", "dark mode and desktop wallpaper"),
    ("tray", "notification-area icon for backup and cleanup"),
    (
        "tui",
        "browse and run the commands in a full-screen terminal UI",
    ),
    (
        "unikey",
        "Unicode/VNI Vietnamese typing setup and sanitized .reg backups",
    ),
    (
        "vicinae",
        "deploy the Ctrl+Space import and start the server at login",
    ),
    (
        "yasb",
        "deploy the status bar theme (wallpapers clone in background)",
    ),
    (
        "zed",
        "deploy the repo-managed Zed settings, keymap and tasks",
    ),
];

pub mod progress;

const PATHEXT: [&str; 5] = ["", ".exe", ".cmd", ".bat", ".ps1"];

/// The roots to consider, in the order that decides a winner: an explicit
/// `$SCOOP`, the root `storage init` persisted, then the per-user install, then
/// the machine-wide one.
pub fn scoop_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(dir) = env::var_os("SCOOP") {
        roots.push(PathBuf::from(dir));
    }
    // A shell opened before the storage choice has no `$SCOOP` and no shims on
    // PATH, so every command that resolves a package (tailscale, firefox, ...)
    // failed on a re-run. The installer's own record of the root is the truth.
    if let Some(root) = stored_scoop_root() {
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    if let Some(home) = env::var_os("USERPROFILE") {
        roots.push(PathBuf::from(home).join("scoop"));
    }
    if let Some(program_data) = env::var_os("ProgramData") {
        roots.push(PathBuf::from(program_data).join("scoop"));
    }
    roots
}

/// `<root>\scoop` from `%LOCALAPPDATA%\skoop\storage.json`. Missing or corrupt
/// is not an error here: the other roots still apply.
fn stored_scoop_root() -> Option<PathBuf> {
    let local = env::var_os("LOCALAPPDATA")?;
    let text =
        std::fs::read_to_string(PathBuf::from(local).join("skoop").join("storage.json")).ok()?;
    Some(PathBuf::from(json_string_field(&text, "root")?).join("scoop"))
}

/// The `"key": "value"` field `storage.json` writes, without a JSON crate.
fn json_string_field(text: &str, key: &str) -> Option<String> {
    let rest = text.split_once(&format!("\"{key}\""))?.1.split_once(':')?.1;
    let mut chars = rest.trim_start().strip_prefix('"')?.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

/// The first root that has `apps/<app>/`, so an app is looked up where it is
/// installed instead of in the first root that happens to exist.
pub fn scoop_root_with(app: &str) -> Option<PathBuf> {
    scoop_roots()
        .into_iter()
        .find(|root| root.join("apps").join(app).is_dir())
}

pub fn path_dirs() -> Vec<PathBuf> {
    env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect())
        .unwrap_or_default()
}

/// First `dir/<name><ext>` that exists. Empty extension first, so a real file
/// wins over a same-named `.cmd` next to it.
pub fn find_program(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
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

/// The indented `label  value` line every command reports with.
pub fn field(label: &str, value: &str) {
    println!("  {label:<10}{value}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-test-{}-{tag}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_the_root_storage_init_wrote() {
        let text = r#"{"root": "G:\\skoopub", "migrate": false}"#;
        assert_eq!(
            json_string_field(text, "root").as_deref(),
            Some(r"G:\skoopub")
        );
        assert_eq!(json_string_field(r#"{"migrate": true}"#, "root"), None);
        assert_eq!(json_string_field("not json", "root"), None);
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
}
