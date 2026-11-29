//! `skoopub scoop`: Scoop state without parsing `scoop list`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use skoopub_core::{find_program, path_dirs, scoop_roots};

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

pub fn run(args: &[String]) -> Result<ExitCode, String> {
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
        Some("repair") => repair(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{SCOOP_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub scoop` command `{other}` (try `skoopub scoop --help`)"
        )),
    }
}

fn repair(args: &[String]) -> Result<ExitCode, String> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-test-{}-{tag}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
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
}
