//! `skoopub mouse-setup`: install the separately shipped `skoopub-mouse.exe`
//! and forward the wheel-diagnosis commands to it. This crate never builds
//! `apps/mouse` as part of the workspace; that crate has its own release stream.

mod driver;
mod json;
mod logic;
mod platform;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use skoopub_core::{find_program, path_dirs};
use skoopub_windows::{http_get, spawn_detached};

use logic::Options;

const MOUSE_SETUP_HELP: &str = "\
skoopub mouse-setup - install and drive skoopub-mouse wheel diagnostics

Usage:
  skoopub mouse-setup install [--repo <owner/name>] [--version <tag>]
                              [--force] [--build] [--exe-path <file>]
  skoopub mouse-setup diagnose|monitor|fix|restore|status|dpi [options]
  skoopub mouse-setup driver [inspect|stack|filters|integrity|events|report] [options]
  skoopub mouse-setup --help

  --seconds <n>   diagnose/monitor window (default 30)
  --expect <spec> expected wheel direction, e.g. down@0-25,up@30-55
  --out <file>    diagnose report destination
  --debug-raw     include raw events; --cues beeps for the 60 s protocol
  --adaptive      fix: adapt the correction; --dry-run report only
  --from <file>   fix: start from a saved report
  --value <n>     dpi target (default 1200)
  --interactive   run fix in the foreground instead of hidden

`driver` is the read-only PnP/INF/filter inspection; see
`skoopub mouse-setup driver --help`.
fallback.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("install") => install(&args[1..]),
        Some("driver") => driver::run(&args[1..]),
        Some(command @ ("diagnose" | "monitor" | "fix" | "restore" | "status" | "dpi")) => {
            drive(command, &args[1..])
        }
        Some("-h" | "--help") | None => {
            println!("{MOUSE_SETUP_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub mouse-setup` command `{other}` (try `skoopub mouse-setup --help`)"
        )),
    }
}

fn install(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{MOUSE_SETUP_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut repo = "KeiosStarqua/skoopub".to_string();
    let mut version: Option<String> = None;
    let mut force = false;
    let mut build = false;
    let mut exe_path: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--repo" => {
                index += 1;
                repo = args
                    .get(index)
                    .ok_or("`--repo` needs a value (try `skoopub mouse-setup --help`)")?
                    .clone();
            }
            "--version" => {
                index += 1;
                version = Some(
                    args.get(index)
                        .ok_or("`--version` needs a value (try `skoopub mouse-setup --help`)")?
                        .clone(),
                );
            }
            "--exe-path" => {
                index += 1;
                exe_path = Some(
                    args.get(index)
                        .ok_or("`--exe-path` needs a value (try `skoopub mouse-setup --help`)")?
                        .clone(),
                );
            }
            "--force" => force = true,
            "--build" => build = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub mouse-setup install` (try `skoopub mouse-setup --help`)"
                ));
            }
        }
        index += 1;
    }

    let install_dir = logic::install_dir(
        env::var("LOCALAPPDATA").ok().as_deref(),
        env::var("USERPROFILE").ok().as_deref(),
    );
    let target = exe_path
        .map(PathBuf::from)
        .unwrap_or_else(|| install_dir.join("skoopub-mouse.exe"));
    let version_file = install_dir.join("version.txt");
    if let Some(parent) = target.parent() {
        if let Err(err) = fs::create_dir_all(parent) {
            return fail(&format!("{}: {err}", parent.display()));
        }
    }

    if build {
        return build_locally(&target, &version_file);
    }

    let tag_arg = version.map(|value| logic::normalize_tag(&value));
    let url = logic::release_url(&repo, tag_arg.as_deref());
    let body = match http_get(&url) {
        Ok(body) => body,
        Err(err) => return fail(&format!("could not fetch {url}: {err}")),
    };
    let text = String::from_utf8_lossy(&body);
    let (tag, asset_url) = match tag_arg {
        Some(_) => match logic::tagged_asset(&text) {
            Ok(url) => (tag_arg.clone().unwrap_or_default(), url),
            Err(err) => return fail(&err),
        },
        None => match logic::latest_asset(&text) {
            Ok(release) => release,
            Err(err) => return fail(&err),
        },
    };

    let installed = fs::read_to_string(&version_file)
        .unwrap_or_default()
        .trim()
        .to_string();
    if logic::already_installed(&installed, &tag, force, target.is_file()) {
        println!("==> skoopub-mouse {tag} already installed");
        return Ok(ExitCode::SUCCESS);
    }

    println!("==> downloading skoopub-mouse {tag}");
    let bytes = match download(&asset_url) {
        Ok(bytes) => bytes,
        Err(err) => return fail(&err),
    };
    if let Err(err) = fs::write(&target, &bytes) {
        return fail(&format!("{}: {err}", target.display()));
    }
    if let Err(err) = platform::unblock_file(&target) {
        println!("    warning: could not unblock {}: {err}", target.display());
    }
    if let Err(err) = fs::write(&version_file, &tag) {
        return fail(&format!("{}: {err}", version_file.display()));
    }
    println!("    installed {}", target.display());
    Ok(ExitCode::SUCCESS)
}

fn build_locally(target: &Path, version_file: &Path) -> Result<ExitCode, String> {
    let cargo = find_program("cargo", &path_dirs())
        .ok_or("cargo not found on PATH; install rustup or omit --build to download a release")?;
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/mouse/Cargo.toml");
    println!("==> building {manifest} (x86_64-pc-windows-gnu)");
    let previous_toolchain = env::var("RUSTUP_TOOLCHAIN").ok();
    env::set_var("RUSTUP_TOOLCHAIN", "stable-x86_64-pc-windows-gnu");
    let spawn = Command::new(&cargo)
        .args([
            "build",
            "--release",
            "--target",
            "x86_64-pc-windows-gnu",
            "--manifest-path",
            manifest,
        ])
        .spawn();
    match previous_toolchain {
        Some(toolchain) => env::set_var("RUSTUP_TOOLCHAIN", toolchain),
        None => env::remove_var("RUSTUP_TOOLCHAIN"),
    }
    let mut child = spawn.map_err(|err| format!("could not start cargo: {err}"))?;
    let status = skoopub_core::progress::wait(&mut child, "cargo build")
        .map_err(|err| format!("could not wait for cargo: {err}"))?;
    if !status.success() {
        return fail(&format!("cargo build failed with exit {status}"));
    }
    let built = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../apps/mouse/target/x86_64-pc-windows-gnu/release/skoopub-mouse.exe"
    ));
    if !built.is_file() {
        return fail(&format!(
            "built executable not found at {}",
            built.display()
        ));
    }
    if let Err(err) = fs::copy(&built, target) {
        return fail(&format!("{}: {err}", target.display()));
    }
    let _ = platform::unblock_file(target);
    if let Err(err) = fs::write(version_file, "local-build") {
        return fail(&format!("{}: {err}", version_file.display()));
    }
    println!("    installed {}", target.display());
    Ok(ExitCode::SUCCESS)
}

fn drive(command: &str, args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{MOUSE_SETUP_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut options = Options {
        seconds: 30,
        dpi: 1200,
        ..Options::default()
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--seconds" => {
                index += 1;
                options.seconds = parse_int(args.get(index), "--seconds")?;
            }
            "--value" => {
                index += 1;
                options.dpi = parse_int(args.get(index), "--value")?;
            }
            "--expect" => options.expect = Some(value(args, &mut index, "--expect")?),
            "--out" => options.out = Some(value(args, &mut index, "--out")?),
            "--from" => options.from = Some(value(args, &mut index, "--from")?),
            "--debug-raw" => options.debug_raw = true,
            "--cues" => options.cues = true,
            "--adaptive" => options.adaptive = true,
            "--dry-run" => options.dry_run = true,
            "--force" => options.force = true,
            "--interactive" => options.interactive = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub mouse-setup {command}` (try `skoopub mouse-setup --help`)"
                ));
            }
        }
        index += 1;
    }

    let install_dir = logic::install_dir(
        env::var("LOCALAPPDATA").ok().as_deref(),
        env::var("USERPROFILE").ok().as_deref(),
    );
    let exe = install_dir.join("skoopub-mouse.exe");
    if !exe.is_file() {
        println!("==> skoopub-mouse not installed yet - fetching the latest release");
        install(&[])?;
    }
    if !exe.is_file() {
        return fail(&format!(
            "skoopub-mouse executable not found at {}",
            exe.display()
        ));
    }

    if command == "dpi" {
        // An exe that cannot run prints nothing, which must not be read as "this
        // build has no dpi command".
        let help = match Command::new(&exe).arg("help").output() {
            Ok(output) => String::from_utf8_lossy(&output.stdout).into_owned(),
            Err(err) => return fail(&format!("could not run {}: {err}", exe.display())),
        };
        if !logic::supports_dpi(&help) {
            let installed = fs::read_to_string(install_dir.join("version.txt"))
                .unwrap_or_default()
                .trim()
                .to_string();
            let installed = if installed.is_empty() {
                "unknown version"
            } else {
                &installed
            };
            return fail(&format!(
                "the installed skoopub-mouse ({installed}) has no 'dpi' command; rebuild it with `skoopub mouse-setup install --build` or install a newer mouse-v* release"
            ));
        }
    }

    let arguments = logic::mouse_args(command, &options);
    if command == "fix" && !options.interactive {
        // A global WH_MOUSE_LL hook needs a live message loop: run it hidden and
        // let `restore` terminate it.
        let mut process = Command::new(&exe);
        process.args(&arguments);
        let pid = spawn_detached(&mut process)
            .map_err(|err| format!("could not start skoopub-mouse: {err}"))?;
        println!("Mouse wheel correction started (PID {pid}).");
        println!("Run `skoopub mouse-setup restore` to stop it.");
        return Ok(ExitCode::SUCCESS);
    }

    let status = Command::new(&exe)
        .args(&arguments)
        .status()
        .map_err(|err| format!("could not start {}: {err}", exe.display()))?;
    if status.success() {
        Ok(ExitCode::SUCCESS)
    } else {
        fail(&format!(
            "skoopub-mouse {command} failed with exit code {}",
            status.code().unwrap_or(1)
        ))
    }
}

fn value(args: &[String], index: &mut usize, name: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("`{name}` needs a value (try `skoopub mouse-setup --help`)"))
}

fn parse_int(value: Option<&String>, name: &str) -> Result<i32, String> {
    let value = value
        .ok_or_else(|| format!("`{name}` needs a value (try `skoopub mouse-setup --help`)"))?;
    value
        .parse()
        .map_err(|_| format!("`{name}` needs an integer, got `{value}`"))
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
    eprintln!("skoopub mouse-setup: {message}");
    Ok(ExitCode::from(1))
}
