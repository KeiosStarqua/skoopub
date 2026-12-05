//! `skoopub storage`: pick, rank and persist the Scoop installation drive.
//! The behaviour comes from `core/storage/select.ps1` and `core/setup/store.ps1`.

mod config;
mod init;
mod selection;

use std::path::PathBuf;
use std::process::ExitCode;

pub use config::{config_path, path_map, StorageConfig};
use selection::PROBE_BYTES;
pub use selection::{discover, probe_write, score_volumes, Scored, Volume};

const STORAGE_HELP: &str = "\
skoopub storage - choose and persist the Scoop installation drive

Usage:
  skoopub storage select [--root <path>] [--min-free-gb <n>] [--allow-game-drives]
                         print the chosen root and persist storage.json
  skoopub storage init  [--root <path>] [--min-free-gb <n>] [--allow-game-drives]
                         [--migrate | --partial-migrate | --reuse] [--force]
                         [--scoop-dir <path>] [--scoop-global-dir <path>] [--diagnose]
                         pick or reuse the root and make the install use it
  skoopub storage diagnose [--min-free-gb <n>] [--allow-game-drives]
                         ranked table of all volumes; changes nothing
  skoopub storage path     print the persisted NAME=value env map
  skoopub storage --help

Defaults: --min-free-gb 30. Only fixed NTFS, healthy, online and writable
volumes qualify; game-labelled volumes are excluded unless allowed. A volume
off the system disk or named `userdisk` scores higher, but only while it has at
least as much free space as the system drive - a smaller one never wins. The
choice is cached in
%LOCALAPPDATA%\\skoop\\storage.json so the disk never changes mid-install.

`init` reuses an existing Scoop (no --migrate/--partial-migrate), starts a fresh
install at the new root with --migrate (the old tree is left untouched), or
keeps the old root usable and sends only missing apps to the new one with
--partial-migrate. --reuse cancels a migration stored in storage.json, --force
re-scores instead of trusting the stored root. It never deletes or moves an
existing Scoop tree. Its last lines are `storage-mode=<fresh|partial|reuse>`
and one `storage-env NAME=value` per variable for the caller to apply to its
own process.";

/// `0` ok, `1` a check failed (no usable volume, bad config), `2` bad usage
/// (returned as `Err` and turned into exit 2 by `skoopub-cli`).
pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("-h" | "--help") | None => {
            println!("{STORAGE_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some("select") => select(&args[1..]),
        Some("init") => init::run_init(&args[1..]),
        Some("diagnose") => diagnose(&args[1..]),
        Some("path") => path(&args[1..]),
        Some(other) => Err(format!(
            "unknown `skoopub storage` command `{other}` (try `skoopub storage --help`)"
        )),
    }
}

#[derive(Default)]
struct Options {
    min_free_gb: u64,
    allow_game_drives: bool,
    root: Option<PathBuf>,
}

fn parse_options(args: &[String], allow_root: bool) -> Result<Options, String> {
    let mut options = Options {
        min_free_gb: 30,
        ..Options::default()
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--allow-game-drives" => options.allow_game_drives = true,
            "--min-free-gb" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or("`--min-free-gb` needs a value (try `skoopub storage --help`)")?;
                options.min_free_gb = value.parse().map_err(|_| {
                    format!("bad --min-free-gb `{value}` (try `skoopub storage --help`)")
                })?;
            }
            "--root" if allow_root => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or("`--root` needs a value (try `skoopub storage --help`)")?;
                options.root = Some(PathBuf::from(value));
            }
            other => {
                return Err(format!(
                "unknown argument `{other}` for `skoopub storage` (try `skoopub storage --help`)"
            ))
            }
        }
        index += 1;
    }
    Ok(options)
}

fn select(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{STORAGE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let options = parse_options(args, true)?;

    let root = match options.root {
        Some(root) => {
            // A manual override is checked at the drive root, as `select.ps1`
            // does with OverrideRoot.Substring(0,2).
            let drive = root.ancestors().last().unwrap_or(&root);
            if probe_write(drive, PROBE_BYTES).is_err() {
                eprintln!("storage root drive is not writable: {}", drive.display());
                return Ok(ExitCode::from(1));
            }
            // The override skipped the ranking, so apply its free-space floor
            // here too: a full drive only fails later, as an unexplained
            // msiexec/7zip extraction error.
            let free_bytes = discover()
                .into_iter()
                .find(|volume| volume.path == drive)
                .map(|volume| volume.free_bytes);
            if !init::has_room(free_bytes, options.min_free_gb) {
                eprintln!(
                    "storage root {} has {} GB free (minimum {}) - pass `--min-free-gb <n>` to accept it",
                    drive.display(),
                    free_bytes.unwrap_or_default() / (1024 * 1024 * 1024),
                    options.min_free_gb
                );
                return Ok(ExitCode::from(1));
            }
            root
        }
        None => {
            // A reported free-space number is not proof that files can be
            // written, so probe every volume before ranking it.
            let mut candidates = Vec::new();
            for volume in discover() {
                if probe_write(&volume.path, PROBE_BYTES).is_ok() {
                    candidates.push(volume);
                }
            }
            let ranked = score_volumes(&candidates, options.min_free_gb, options.allow_game_drives);
            let Some(best) = ranked.first() else {
                eprintln!(
                    "no suitable installation drive found (minimum {} GB free on a writable fixed NTFS volume)",
                    options.min_free_gb
                );
                return Ok(ExitCode::from(1));
            };
            best.root.clone()
        }
    };

    let config = StorageConfig::new(root.clone(), true);
    if let Err(err) = config.save() {
        eprintln!("could not persist storage config: {err}");
        return Ok(ExitCode::from(1));
    }
    println!("{}", root.display());
    Ok(ExitCode::SUCCESS)
}

fn diagnose(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{STORAGE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let options = parse_options(args, false)?;
    diagnose_table(options.min_free_gb, options.allow_game_drives)
}

/// The ranked report behind `storage diagnose` and `storage init --diagnose`.
pub(crate) fn diagnose_table(
    min_free_gb: u64,
    allow_game_drives: bool,
) -> Result<ExitCode, String> {
    let options = Options {
        min_free_gb,
        allow_game_drives,
        root: None,
    };
    let volumes = discover();
    if volumes.is_empty() {
        println!("no volumes found (volume discovery runs on Windows only)");
        return Ok(ExitCode::from(1));
    }

    let mut rows: Vec<(u64, u64, String)> = Vec::new();
    for volume in &volumes {
        let mut reasons: Vec<&str> = Vec::new();
        if !volume.fixed {
            reasons.push("not fixed");
        }
        if !volume.ntfs {
            reasons.push("not NTFS");
        }
        if !volume.healthy {
            reasons.push("unhealthy");
        }
        if !volume.online {
            reasons.push("offline");
        }
        if volume.free_bytes < options.min_free_gb.saturating_mul(1024 * 1024 * 1024) {
            reasons.push("under minimum free");
        }
        if volume.label.to_ascii_lowercase().contains("game") && !options.allow_game_drives {
            reasons.push("game drive excluded");
        }
        let writable = probe_write(&volume.path, PROBE_BYTES).is_ok();
        if !writable {
            reasons.push("not writable");
        }
        let score = score_volumes(
            std::slice::from_ref(volume),
            options.min_free_gb,
            options.allow_game_drives,
        )
        .first()
        .map(|ranked| ranked.score);
        rows.push((
            score.unwrap_or(0),
            volume.free_bytes,
            format!(
                "{:<8} {:<16} {:>7} {:>8} {:>5} {}",
                volume.path.display(),
                if volume.label.is_empty() {
                    "-"
                } else {
                    &volume.label
                },
                volume.free_bytes / (1024 * 1024 * 1024),
                if writable { "yes" } else { "no" },
                score
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "-".into()),
                reasons.join(", "),
            ),
        ));
    }
    rows.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    println!(
        "{:<8} {:<16} {:>7} {:>8} {:>5} reasons",
        "drive", "label", "free_gb", "writable", "score"
    );
    for (_, _, line) in rows {
        println!("{line}");
    }
    Ok(ExitCode::SUCCESS)
}

fn path(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{STORAGE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(other) = args.first() {
        return Err(format!(
            "unknown argument `{other}` for `skoopub storage path` (try `skoopub storage --help`)"
        ));
    }
    match StorageConfig::load() {
        Ok(Some(config)) => {
            for (name, value) in &config.paths {
                println!("{name}={}", value.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Ok(None) => {
            eprintln!(
                "no storage config at {} (run `skoopub storage select` first)",
                config_path().display()
            );
            Ok(ExitCode::from(1))
        }
        Err(err) => {
            eprintln!("{err}");
            Ok(ExitCode::from(1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_help_and_bad_usage() {
        assert_eq!(run(&["--help".into()]).unwrap(), ExitCode::SUCCESS);
        assert_eq!(
            run(&["select".into(), "--help".into()]).unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run(&["init".into(), "--help".into()]).unwrap(),
            ExitCode::SUCCESS
        );
        assert!(run(&["nope".into()]).is_err());
        assert!(run(&["select".into(), "--root".into()]).is_err());
        assert!(run(&["diagnose".into(), "--root".into(), "D:\\".into()]).is_err());
        assert!(run(&["init".into(), "--root".into()]).is_err());
        assert!(run(&["init".into(), "--nope".into()]).is_err());
    }

    #[test]
    fn parse_options_applies_the_documented_defaults() {
        let options = parse_options(&[], true).unwrap();
        assert_eq!(options.min_free_gb, 30);
        assert!(!options.allow_game_drives);
        assert_eq!(options.root, None);

        let options = parse_options(
            &[
                "--min-free-gb".into(),
                "50".into(),
                "--allow-game-drives".into(),
                "--root".into(),
                "D:\\skoopub".into(),
            ],
            true,
        )
        .unwrap();
        assert_eq!(options.min_free_gb, 50);
        assert!(options.allow_game_drives);
        assert_eq!(options.root, Some(PathBuf::from("D:\\skoopub")));
    }
}
