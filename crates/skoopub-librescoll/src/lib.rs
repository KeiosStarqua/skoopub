//! `skoopub librescoll`: install the latest verified GitHub release, put it in
//! Startup and start it. Re-runs with the same tag only repair the shortcut and
//! the running process.

mod json;
mod logic;
mod platform;

use std::env;
use std::fs;
use std::process::{Command, ExitCode};
use std::thread::sleep;
use std::time::Duration;

use skoopub_windows::{http_get, processes_named, terminate};

const LIBRESCROLL_HELP: &str = "\
skoopub librescoll - install and start LibreScroll inertial scrolling

Usage:
  skoopub librescoll [--repo <owner/name>] [--version <tag>] [--force]
                     [--no-launch] [--no-autostart] [--allow-unverified]
  skoopub librescoll --help

Downloads the latest release zip, checks the SHA-256 digest published by the
GitHub API, extracts it to %LOCALAPPDATA%\\skoop\\librescoll\\<tag>, creates a
per-user Startup shortcut and starts the tray app. Without --allow-unverified
an asset without a published digest is refused.

LibreScroll hooks WH_MOUSE_LL while it runs: pause it from its tray icon before
skoopub mouse-setup diagnose.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{LIBRESCROLL_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut repo = "LibreScroll/LibreScroll".to_string();
    let mut version: Option<String> = None;
    let mut force = false;
    let mut no_launch = false;
    let mut no_autostart = false;
    let mut allow_unverified = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--repo" => {
                index += 1;
                repo = args
                    .get(index)
                    .ok_or("`--repo` needs a value (try `skoopub librescoll --help`)")?
                    .clone();
            }
            "--version" => {
                index += 1;
                version = Some(
                    args.get(index)
                        .ok_or("`--version` needs a value (try `skoopub librescoll --help`)")?
                        .clone(),
                );
            }
            "--force" => force = true,
            "--no-launch" => no_launch = true,
            "--no-autostart" => no_autostart = true,
            "--allow-unverified" => allow_unverified = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub librescoll` (try `skoopub librescoll --help`)"
                ));
            }
        }
        index += 1;
    }

    let tag_arg = version.map(|value| logic::normalize_tag(&value));
    let url = logic::release_url(&repo, tag_arg.as_deref());
    let body = match http_get(&url) {
        Ok(body) => body,
        Err(err) => return fail(&format!("could not fetch {url}: {err}")),
    };
    let (tag, asset) = match logic::select_asset(&String::from_utf8_lossy(&body)) {
        Ok(release) => release,
        Err(err) => return fail(&err),
    };

    let expected = match asset.digest {
        Some(digest) => digest,
        None if allow_unverified => {
            println!(
                "WARNING: no digest published - installing unverified binary (--allow-unverified)"
            );
            String::new()
        }
        None => {
            return fail(&format!(
                "release {tag} has no SHA-256 digest; refusing to install an unverified binary (use --allow-unverified only if you trust the asset)"
            ));
        }
    };

    let root = logic::install_root(
        env::var("LOCALAPPDATA").ok().as_deref(),
        env::var("USERPROFILE").ok().as_deref(),
    );
    let install_dir = root.join(&tag);
    let exe = install_dir.join("LibreScroll.exe");
    let version_file = install_dir.join("version.txt");
    if let Err(err) = fs::create_dir_all(&install_dir) {
        return fail(&format!("{}: {err}", install_dir.display()));
    }
    let installed = fs::read_to_string(&version_file)
        .unwrap_or_default()
        .trim()
        .to_string();

    if logic::already_installed(&installed, &tag, force, exe.is_file()) {
        println!("==> LibreScroll {tag} already installed");
    } else {
        println!("==> downloading LibreScroll {tag}");
        let running = processes_named("LibreScroll");
        if !running.is_empty() {
            // A running exe holds its image open: stop it before overwriting.
            println!("    stopping the running LibreScroll before the update");
            for process in running {
                terminate(process.pid);
            }
            sleep(Duration::from_millis(700));
        }
        let zip = match download(&asset.url) {
            Ok(zip) => zip,
            Err(err) => return fail(&err),
        };
        if !expected.is_empty() {
            let actual = match platform::sha256_hex(&zip) {
                Ok(hash) => hash,
                Err(err) => return fail(&err),
            };
            if !logic::digests_match(&expected, &actual) {
                return fail(&format!(
                    "SHA-256 mismatch for {tag} (expected {expected}, got {actual})"
                ));
            }
        }
        if let Err(err) = platform::extract_zip(&zip, &install_dir) {
            return fail(&format!("could not extract {tag}: {err}"));
        }
        if let Err(err) = platform::unblock_file(&exe) {
            println!("    warning: could not unblock {}: {err}", exe.display());
        }
        if !exe.is_file() {
            return fail(&format!("LibreScroll.exe not found after extracting {tag}"));
        }
        if let Err(err) = fs::write(&version_file, &tag) {
            return fail(&format!("{}: {err}", version_file.display()));
        }
        println!("    installed {}", exe.display());
    }

    if !no_autostart {
        match platform::create_startup_shortcut(
            "LibreScroll",
            &exe,
            &install_dir,
            "LibreScroll inertial scrolling",
        ) {
            Ok(path) => println!("    startup shortcut: {}", path.display()),
            Err(err) => println!("    could not create startup shortcut: {err}"),
        }
    }

    if !no_launch {
        if processes_named("LibreScroll").is_empty() {
            if let Err(err) = Command::new(&exe).current_dir(&install_dir).spawn() {
                println!("    could not start LibreScroll: {err}");
            }
            sleep(Duration::from_secs(1));
        }
        match processes_named("LibreScroll").first() {
            Some(process) => println!("    running (PID {})", process.pid),
            // The install is only done once the tray app runs: saying "ready"
            // after a launch that did not land is the failure this command exists
            // to avoid.
            None => return fail(&format!("LibreScroll {tag} is installed but not running")),
        }
    }
    println!("==> LibreScroll {tag} ready: hold the middle mouse button and drag to scroll");
    Ok(ExitCode::SUCCESS)
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    let output = Command::new("curl")
        .args(logic::download_args(url))
        .output()
        .map_err(|err| format!("could not start curl to download {url}: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "could not download {url}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

fn fail(message: &str) -> Result<ExitCode, String> {
    eprintln!("skoopub librescoll: {message}");
    Ok(ExitCode::from(1))
}
