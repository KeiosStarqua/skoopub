//! `skoopub rio`: deploy the repo-managed Rio config from apps/rio/configure.ps1.
//! Rio hot-reloads config.toml, so no restart is needed.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use skoopub_core::field;
use skoopub_windows::{local_stamp, processes_named};

const RIO_CONFIG: &str = include_str!("../../../apps/rio/config.toml");

const RIO_HELP: &str = "\
skoopub rio - deploy the repo-managed Rio config (font size / zoom 16)

Usage:
  skoopub rio [--no-backup] [--config-dir <dir>]
  skoopub rio --help

Copies apps/rio/config.toml to %LOCALAPPDATA%\\rio\\config.toml (UTF-8 without a
BOM), keeping a timestamped .bak of a changed original. Rio hot-reloads the
file, so new windows pick up the font size without a restart.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{RIO_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut override_dir = None;
    let mut no_backup = false;
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].to_ascii_lowercase();
        match flag.as_str() {
            "--config-dir" => {
                index += 1;
                override_dir = Some(PathBuf::from(
                    args.get(index)
                        .ok_or("`--config-dir` needs a value (try `skoopub rio --help`)")?,
                ));
            }
            "--no-backup" => no_backup = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub rio` (try `skoopub rio --help`)"
                ))
            }
        }
        index += 1;
    }

    let destination = override_dir.unwrap_or_else(config_dir).join("config.toml");
    deploy(&destination, RIO_CONFIG, no_backup)?;
    field(
        "rio",
        &format!("{} (font size / zoom 16)", destination.display()),
    );
    if !processes_named("rio.exe").is_empty() {
        println!("  Rio is running; new windows already use zoom 16.");
    }
    Ok(ExitCode::SUCCESS)
}

fn config_dir() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            env::var_os("USERPROFILE")
                .or_else(|| env::var_os("HOME"))
                .map(|home| PathBuf::from(home).join("AppData").join("Local"))
                .unwrap_or_default()
        })
        .join("rio")
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").trim_end().to_string()
}

fn deploy(path: &Path, text: &str, no_backup: bool) -> Result<bool, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
    }
    if let Ok(existing) = fs::read_to_string(path) {
        if normalize(&existing) == normalize(text) {
            println!("  {}: up to date", path.display());
            return Ok(false);
        }
        if !no_backup {
            let backup = PathBuf::from(format!("{}.bak.{}", path.display(), local_stamp()));
            fs::copy(path, &backup).map_err(|err| format!("{}: {err}", backup.display()))?;
            println!("  backed up {}", backup.display());
        }
    }
    fs::write(path, text.as_bytes()).map_err(|err| format!("{}: {err}", path.display()))?;
    println!("  installed {}", path.display());
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-test-rio-{}-{tag}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn embedded_config_sets_font_size_16() {
        assert!(RIO_CONFIG.contains("[fonts]"));
        assert!(RIO_CONFIG.contains("size = 16"));
    }

    #[test]
    fn normalize_ignores_line_endings_and_trailing_whitespace() {
        assert_eq!(normalize("[fonts]\r\nsize = 16\r\n"), "[fonts]\nsize = 16");
    }

    #[test]
    fn deploy_is_idempotent_and_backs_up_only_a_change() {
        let dir = scratch("deploy");
        let path = dir.join("config.toml");
        assert!(deploy(&path, RIO_CONFIG, false).unwrap());
        assert!(!deploy(&path, RIO_CONFIG, false).unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert!(deploy(&path, "changed\n", true).unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
