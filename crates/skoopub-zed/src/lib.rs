//! `skoopub zed`: deploy the repo-managed settings, keymap and tasks into the
//! user's Zed config folder. Changed originals get a timestamped `.bak`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use skoopub_windows::{local_stamp, processes_named};

/// Repo-managed files, so a piped install needs no checkout on disk.
const FILES: [(&str, &str); 3] = [
    (
        "settings.json",
        include_str!("../../../apps/zed/settings.json"),
    ),
    ("keymap.json", include_str!("../../../apps/zed/keymap.json")),
    ("tasks.json", include_str!("../../../apps/zed/tasks.json")),
];

const ZED_HELP: &str = "\
skoopub zed - deploy the repo-managed Zed settings, keymap and tasks

Usage:
  skoopub zed [--dir <config>] [--no-backup]
  skoopub zed --help

Copies settings.json, keymap.json and tasks.json from apps/zed into %APPDATA%\\Zed
and creates the themes/ and snippets/ folders. A changed original is kept as
<file>.bak.<stamp> unless --no-backup is given. Never writes credentials.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{ZED_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut dir = config_dir();
    let mut no_backup = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dir" => dir = PathBuf::from(value(args, &mut index, "--dir")?),
            "--no-backup" => no_backup = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub zed` (try `skoopub zed --help`)"
                ))
            }
        }
        index += 1;
    }

    fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    for (name, content) in FILES {
        deploy(&dir.join(name), content, no_backup)?;
    }
    // Zed expects these folders even when the repo has nothing to put in them.
    for name in ["themes", "snippets"] {
        fs::create_dir_all(dir.join(name))
            .map_err(|err| format!("{}: {err}", dir.join(name).display()))?;
    }

    println!("Zed config applied to {}", dir.display());
    if !processes_named("zed.exe").is_empty() {
        println!("Zed is running - restart it to load the new settings and extensions.");
    } else {
        println!(
            "Declared extensions (PowerShell, HTML, Dockerfile, Compose, TOML, Nix, SQL) install on Zed's first start."
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// Compares CRLF/LF and trailing whitespace as equal, but writes the repo file
/// byte for byte (UTF-8 without a BOM) just as `Copy-Item` does.
fn deploy(path: &Path, desired: &str, no_backup: bool) -> Result<bool, String> {
    let wanted = comparable(desired);
    if path.exists() {
        let existing =
            fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
        if comparable(&existing) == wanted {
            println!("    {}: up to date", path.display());
            return Ok(false);
        }
        if !no_backup {
            let backup = PathBuf::from(format!("{}.bak.{}", path.display(), local_stamp()));
            fs::copy(path, &backup).map_err(|err| format!("{}: {err}", backup.display()))?;
            println!("    Backed up {} -> {}", path.display(), backup.display());
        }
    }
    fs::write(path, desired.as_bytes()).map_err(|err| format!("{}: {err}", path.display()))?;
    println!("    Installed {}", path.display());
    Ok(true)
}

/// The script's `($Text -replace "`r`n", "`n").TrimEnd()`.
fn comparable(text: &str) -> String {
    text.replace("\r\n", "\n").trim_end().to_string()
}

fn config_dir() -> PathBuf {
    env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE")
                .map(|home| PathBuf::from(home).join("AppData").join("Roaming"))
        })
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Zed")
}

/// `[--flag <value>]` at `index`, advancing past the value.
fn value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value (try `skoopub zed --help`)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-zed-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn embedded_configs_have_no_bom() {
        for (name, content) in FILES {
            assert!(!name.is_empty());
            assert!(!content.is_empty(), "{name} is empty");
            assert!(
                !content.as_bytes().starts_with(&[0xEF, 0xBB, 0xBF]),
                "{name} has a BOM"
            );
        }
    }

    #[test]
    fn deploy_writes_once_then_leaves_the_file_alone() {
        let dir = scratch("deploy");
        let file = dir.join("settings.json");
        assert!(deploy(&file, FILES[0].1, false).unwrap());
        assert_eq!(fs::read(&file).unwrap(), FILES[0].1.as_bytes());
        assert!(!deploy(&file, FILES[0].1, false).unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn line_endings_and_trailing_whitespace_are_not_a_change() {
        let dir = scratch("normalized");
        let file = dir.join("keymap.json");
        let content = "[\r\n  []\r\n]\r\n\r\n";
        fs::write(&file, content).unwrap();
        assert!(!deploy(&file, "[\n  []\n]\n", false).unwrap());
        assert!(fs::read_dir(&dir).unwrap().count() == 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_changed_original_is_backed_up_once() {
        let dir = scratch("backup");
        let file = dir.join("tasks.json");
        fs::write(&file, b"old tasks").unwrap();

        assert!(deploy(&file, FILES[2].1, false).unwrap());
        let backups: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.to_string_lossy().contains(".bak."))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read(&backups[0]).unwrap(), b"old tasks");

        assert!(!deploy(&file, FILES[2].1, false).unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().filter(|e| e.is_ok()).count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_backup_overwrites_in_place() {
        let dir = scratch("nobackup");
        let file = dir.join("settings.json");
        fs::write(&file, b"old settings").unwrap();
        assert!(deploy(&file, FILES[0].1, true).unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn comparison_normalizes_crlf() {
        assert_eq!(comparable("a\r\nb\r\n\r\n"), "a\nb");
        assert_eq!(comparable("a\nb\n"), "a\nb");
        assert_ne!(comparable("a\nb"), comparable("a  b"));
    }
}
