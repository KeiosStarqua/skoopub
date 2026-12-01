//! `skoopub starship`: deploy the prompt config and the Clink loader for cmd.exe,
//! including the `clink autorun install` step (native).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use skoopub_core::{field, find_program, path_dirs, scoop_roots};
use skoopub_windows::local_stamp;

const STARSHIP_TOML: &str = include_str!("../../../apps/starship/starship.toml");
/// The documented `starship init cmd` loader, run by Clink for every cmd.exe.
const CLINK_LOADER: &str = "\
-- skoop: Starship prompt for cmd.exe (managed by skoopub starship).
-- Loads the Clink script that Starship prints for cmd.
load(io.popen('starship init cmd'):read('*a'))()
";

const STARSHIP_HELP: &str = "\
skoopub starship - deploy the Starship prompt config and its Clink loader

Usage:
  skoopub starship [--no-backup] [--no-cmd] [--no-autorun]
  skoopub starship --help

Writes apps/starship/starship.toml to ~/.config/starship.toml as UTF-8 without a
BOM, keeping a timestamped .bak of a changed original. When Clink is installed
it also writes %LOCALAPPDATA%\\clink\\starship.lua and runs `clink autorun install`.
--no-cmd skips the whole cmd/Clink step; --no-autorun writes the loader but skips
the autorun install. The check that the Nushell doskey survived Clink's AutoRun
write is native.";

#[derive(Default)]
struct Options {
    source: Option<PathBuf>,
    config_dir: Option<PathBuf>,
    clink_dir: Option<PathBuf>,
    no_backup: bool,
    no_cmd: bool,
    no_autorun: bool,
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{STARSHIP_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let options = parse(args)?;

    let source_text = match options.source {
        Some(path) => fs::read_to_string(&path).map_err(|err| {
            format!(
                "Starship config source not found: {}: {err}",
                path.display()
            )
        })?,
        None => STARSHIP_TOML.to_string(),
    };
    let config_dir = options.config_dir.unwrap_or_else(config_dir);
    let destination = config_dir.join("starship.toml");
    deploy(&destination, &source_text, options.no_backup)?;
    field("starship", &format!("deployed {}", destination.display()));

    if options.no_cmd {
        println!("  skipping the cmd.exe / Clink setup (--no-cmd)");
    } else if let Some(clink) = find_clink() {
        let clink_dir = options.clink_dir.unwrap_or_else(clink_scripts_dir);
        let loader = clink_dir.join("starship.lua");
        deploy(&loader, CLINK_LOADER, options.no_backup)?;
        if options.no_autorun {
            println!("  skipped `clink autorun install` (--no-autorun)");
        } else {
            let status = Command::new(&clink)
                .args(["autorun", "install"])
                .status()
                .map_err(|err| format!("could not run {}: {err}", clink.display()))?;
            if status.success() {
                println!("  clink autorun installed for cmd.exe");
                // Clink appends to the same value the Nushell launcher uses.
                let autorun = skoopub_windows::command_processor_autorun()
                    .unwrap_or_default()
                    .unwrap_or_default();
                if !autorun.is_empty() && !autorun.contains("nu-autostart.cmd") {
                    println!("  note: the `n` Nushell entry is missing from AutoRun - run `skoopub nushell`");
                }
            } else {
                println!("  clink autorun install failed - cmd.exe will not load Starship");
            }
        }
    } else {
        println!("  Clink is not installed - cmd.exe keeps its stock prompt.");
        println!("    Clink is in scoop.json; install it with: scoop install clink");
    }

    println!("  restart PowerShell and open a new cmd.exe window to see the prompt");
    Ok(ExitCode::SUCCESS)
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].to_ascii_lowercase();
        match flag.as_str() {
            "--source-file" => {
                options.source = Some(PathBuf::from(value(args, &mut index, "--source-file")?))
            }
            "--config-dir" => {
                options.config_dir = Some(PathBuf::from(value(args, &mut index, "--config-dir")?))
            }
            "--clink-scripts-dir" => {
                options.clink_dir = Some(PathBuf::from(value(
                    args,
                    &mut index,
                    "--clink-scripts-dir",
                )?))
            }
            "--no-backup" => options.no_backup = true,
            "--no-cmd" => options.no_cmd = true,
            "--no-autorun" => options.no_autorun = true,
            other => {
                return Err(format!(
                "unknown argument `{other}` for `skoopub starship` (try `skoopub starship --help`)"
            ))
            }
        }
        index += 1;
    }
    Ok(options)
}

fn value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value (try `skoopub starship --help`)"))
}

fn config_dir() -> PathBuf {
    home().join(".config")
}

fn clink_scripts_dir() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("AppData").join("Local"))
        .join("clink")
}

fn home() -> PathBuf {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn find_clink() -> Option<PathBuf> {
    find_program("clink", &path_dirs()).or_else(|| {
        scoop_roots()
            .iter()
            .find_map(|root| find_program("clink", &[root.join("shims")]))
    })
}

/// The scripts compare CRLF-normalized, trailing-whitespace-trimmed text, so
/// an unchanged deploy prints "up to date" and does not rotate a backup.
fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").trim_end().to_string()
}

/// Copies `text` over `path`, keeping one timestamped `.bak` of a changed file.
/// Returns whether anything was written (pure apart from the file I/O).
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
        let dir = env::temp_dir().join(format!(
            "skoopub-test-starship-{}-{tag}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loader_matches_the_documented_cmd_snippet() {
        assert!(CLINK_LOADER.contains("load(io.popen('starship init cmd'):read('*a'))()"));
    }

    #[test]
    fn normalize_ignores_line_endings_and_trailing_whitespace() {
        assert_eq!(normalize("a\r\nb\r\n"), "a\nb");
        assert_eq!(normalize("a\nb  \n"), "a\nb");
    }

    #[test]
    fn deploy_is_idempotent_and_backs_up_only_a_change() {
        let dir = scratch("deploy");
        let path = dir.join("starship.toml");
        assert!(deploy(&path, "theme = 'x'\n", false).unwrap());
        assert!(!deploy(&path, "theme = 'x'\r\n", false).unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert!(deploy(&path, "theme = 'y'\n", false).unwrap());
        assert!(fs::read_dir(&dir).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".bak.")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parses_all_switches() {
        let args: Vec<String> = [
            "--no-backup",
            "--no-cmd",
            "--no-autorun",
            "--config-dir",
            "/tmp/c",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let options = parse(&args).unwrap();
        assert!(options.no_backup && options.no_cmd && options.no_autorun);
        assert_eq!(options.config_dir.unwrap(), PathBuf::from("/tmp/c"));
        assert!(parse(&vec!["--config-dir".to_string()]).is_err());
    }
}
