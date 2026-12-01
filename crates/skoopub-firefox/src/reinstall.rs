//! `skoopub firefox reinstall`: the native version of `apps/firefox/reinstall.ps1`.
//! Stop Firefox, uninstall the Scoop package and its leftover tree, install the
//! pinned build, deploy the policy, restore the newest profile snapshot, repair
//! the profile selection and start Firefox.
//!
//! The snapshot copy itself is still `core/restore-backup.ps1` (ssh + tar); the
//! same boundary `skoopub backup restore` uses. Everything else is here.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::thread::sleep;
use std::time::Duration;

use skoopub_core::{find_program, path_dirs, scoop_root_with};
use skoopub_windows::{processes_named, terminate};

use crate::{policy, profiles};

const MANIFEST: &str = include_str!("../../../manifests/scoop.json");

struct Options {
    script: Option<PathBuf>,
    stamp: Option<String>,
    user: Option<String>,
    restore: bool,
    start: bool,
}

pub(crate) fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{}", crate::FIREFOX_HELP);
        return Ok(ExitCode::SUCCESS);
    }
    let options = parse(args)?;
    reinstall(&options)
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        script: None,
        stamp: None,
        user: None,
        restore: true,
        start: true,
    };
    let mut at = 0;
    while at < args.len() {
        match args[at].as_str() {
            "--script" => {
                at += 1;
                options.script = Some(PathBuf::from(value(args, at, "--script")?));
            }
            "--stamp" => {
                at += 1;
                options.stamp = Some(value(args, at, "--stamp")?.to_string());
            }
            "--user" => {
                at += 1;
                options.user = Some(value(args, at, "--user")?.to_string());
            }
            "--no-restore" => options.restore = false,
            "--no-start" => options.start = false,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub firefox reinstall` (try `skoopub firefox --help`)"
                ))
            }
        }
        at += 1;
    }
    Ok(options)
}

fn value<'a>(args: &'a [String], at: usize, flag: &str) -> Result<&'a str, String> {
    args.get(at)
        .map(String::as_str)
        .ok_or_else(|| format!("`{flag}` needs a value"))
}

fn reinstall(options: &Options) -> Result<ExitCode, String> {
    let root = scoop_root_with("firefox").ok_or(
        "no Firefox install found in the Scoop roots ($SCOOP, ~\\scoop, %ProgramData%\\scoop)",
    )?;
    let shim = scoop_shim(&root).ok_or("scoop.cmd not found in the Scoop shims or on PATH")?;

    println!("==> stopping Firefox");
    stop_firefox()?;

    println!("==> removing the Scoop Firefox package");
    scoop(&shim, &["uninstall", "firefox"])?;
    remove_app_tree(&root);

    let spec = match pinned_version() {
        Some(version) => format!("firefox@{version}"),
        None => "firefox".to_string(),
    };
    println!("==> installing {spec}");
    scoop(&shim, &["install", &spec])?;
    // The manifest pins the version; hold is what keeps Scoop from updating it.
    let _ = scoop(&shim, &["hold", "firefox"]);

    println!("==> deploying the Firefox policy");
    policy::deploy(false)?;

    if options.restore {
        let script = restore_script(options.script.as_deref())?;
        println!(
            "==> restoring the newest Firefox profile from {}",
            script.display()
        );
        restore(&script, options)?;
        println!("==> repairing the profile selection");
        let profiles_root = profiles::firefox_root()
            .ok_or("no Firefox profile folder (%APPDATA%\\Mozilla\\Firefox) after the restore")?;
        let code = profiles::repair_selection(&profiles_root, false)?;
        if code != ExitCode::SUCCESS {
            return Ok(code);
        }
    }

    let exe = root.join("apps/firefox/current/firefox.exe");
    if !exe.is_file() {
        return Err(format!(
            "Firefox was installed but {} is missing",
            exe.display()
        ));
    }
    if options.start {
        println!("==> starting Firefox");
        Command::new(&exe)
            .spawn()
            .map_err(|err| format!("could not start {}: {err}", exe.display()))?;
    }
    println!("result: ok");
    Ok(ExitCode::SUCCESS)
}

fn scoop_shim(root: &Path) -> Option<PathBuf> {
    let shim = root.join("shims").join("scoop.cmd");
    if shim.is_file() {
        return Some(shim);
    }
    find_program("scoop", &path_dirs()).filter(|found| {
        matches!(
            found.extension().and_then(|ext| ext.to_str()),
            Some("cmd" | "bat" | "exe")
        )
    })
}

fn scoop(shim: &Path, args: &[&str]) -> Result<(), String> {
    // The shim is a .cmd, so it needs cmd /c.
    let mut child = Command::new("cmd")
        .arg("/c")
        .arg(shim)
        .args(args)
        .spawn()
        .map_err(|err| format!("could not start {}: {err}", shim.display()))?;
    let status = skoopub_core::progress::wait(&mut child, &format!("scoop {}", args.join(" ")))
        .map_err(|err| format!("could not wait for scoop: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("scoop {} failed ({status})", args.join(" ")))
    }
}

fn stop_firefox() -> Result<(), String> {
    for process in processes_named("firefox.exe") {
        terminate(process.pid);
    }
    for _ in 0..40 {
        if processes_named("firefox.exe").is_empty() {
            return Ok(());
        }
        sleep(Duration::from_millis(500));
    }
    Err("Firefox is still running; close it and re-run".to_string())
}

/// `scoop uninstall` leaves `apps\firefox\<version>` with its `distribution` and
/// `profile` junctions; extracting over that tree produced a firefox.exe that
/// died in MSVCP140.dll. Drop the junctions first, then the tree.
fn remove_app_tree(root: &Path) {
    let app = root.join("apps").join("firefox");
    if !app.is_dir() {
        return;
    }
    println!("==> removing the leftover Firefox app directory");
    for entry in fs::read_dir(&app).into_iter().flatten().flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        for name in ["distribution", "profile"] {
            let junction = entry.path().join(name);
            if junction.exists() {
                // RemoveDirectory on a reparse point drops the link, not the
                // persist folder behind it.
                let _ = fs::remove_dir(&junction);
            }
        }
    }
    let _ = fs::remove_dir_all(&app);
}

fn restore_script(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        return path
            .is_file()
            .then(|| path.to_path_buf())
            .ok_or_else(|| format!("{} is not a file", path.display()));
    }
    let installed = env::var_os("LOCALAPPDATA")
        .map(|dir| {
            PathBuf::from(dir)
                .join("skoop")
                .join("core")
                .join("restore-backup.ps1")
        })
        .filter(|path| path.is_file());
    let checkout = PathBuf::from("core").join("restore-backup.ps1");
    installed
        .or_else(|| checkout.is_file().then_some(checkout))
        .ok_or_else(|| {
            "no restore-backup.ps1 found (pass --script core/restore-backup.ps1)".to_string()
        })
}

fn restore(script: &Path, options: &Options) -> Result<(), String> {
    let shell =
        find_program("pwsh", &path_dirs()).unwrap_or_else(|| PathBuf::from("powershell.exe"));
    let mut command = Command::new(&shell);
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script)
        .args(["-Only", "firefox"]);
    if let Some(stamp) = &options.stamp {
        command.args(["-Stamp", stamp]);
    }
    if let Some(user) = &options.user {
        command.args(["-User", user]);
    }
    let status = command
        .status()
        .map_err(|err| format!("could not start {}: {err}", shell.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the Firefox restore failed ({status})"))
    }
}

fn pinned_version() -> Option<String> {
    version_from_manifest(MANIFEST)
}

/// The `Version` of the firefox entry in `manifests/scoop.json`; absent means
/// the bucket's latest.
fn version_from_manifest(text: &str) -> Option<String> {
    let manifest = crate::json::parse_json(text).ok()?;
    manifest
        .get("apps")?
        .as_array()?
        .iter()
        .find(|app| app.get("Name").and_then(crate::json::Json::as_text) == Some("firefox"))
        .and_then(|app| app.get("Version"))
        .and_then(crate::json::Json::as_text)
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_read_from_the_firefox_app_entry() {
        let text = r#"{"buckets":[],"apps":[
            {"Info":"","Source":"extras","Name":"vscode"},
            {"Info":"Held package","Source":"<auto-generated>","Name":"firefox","Version":"161.0"}
        ]}"#;
        assert_eq!(version_from_manifest(text).as_deref(), Some("161.0"));
        assert_eq!(
            version_from_manifest(r#"{"apps":[{"Name":"firefox"}]}"#),
            None
        );
        assert_eq!(version_from_manifest("{}"), None);
        assert_eq!(version_from_manifest("not json"), None);
    }

    #[test]
    fn options_parse_the_restore_switches() {
        let args = vec![
            "--script".to_string(),
            "core/restore-backup.ps1".to_string(),
            "--stamp".to_string(),
            "2026-11-30-150208".to_string(),
            "--user".to_string(),
            "keios".to_string(),
            "--no-start".to_string(),
        ];
        let options = parse(&args).unwrap();
        assert_eq!(options.stamp.as_deref(), Some("2026-11-30-150208"));
        assert_eq!(options.user.as_deref(), Some("keios"));
        assert!(options.restore);
        assert!(!options.start);

        let options = parse(&["--no-restore".to_string()]).unwrap();
        assert!(!options.restore);
        assert!(options.start);
    }

    #[test]
    fn a_flag_without_its_value_is_bad_usage() {
        assert!(parse(&["--stamp".to_string()]).is_err());
        assert!(parse(&["--wat".to_string()]).is_err());
    }
}
