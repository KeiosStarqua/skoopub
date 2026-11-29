//! skoopub v0.1.0: the executable distribution pipeline plus a read-only `doctor`.
//!
//! Deliberately dependency-free — the point of this release is that the binary can
//! be built in CI, downloaded, checksum-verified and run on a public Windows PC
//! with no Rust installed. Diagnostics that need the Windows API (build number,
//! free space, privileges) arrive in v0.2.0; see docs/ROADMAP.md.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const TOOLS: [&str; 3] = ["scoop", "git", "tailscale"];
const PATHEXT: [&str; 5] = ["", ".exe", ".cmd", ".bat", ".ps1"];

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
skoopub - Windows provisioning engine (v0.1.0: distribution pipeline)

Usage:
  skoopub doctor      read-only system check
  skoopub --version   print the version
  skoopub --help      print this text

Exit codes: 0 ok, 1 a check failed, 2 bad usage.";

fn doctor() -> ExitCode {
    println!("skoopub {VERSION}");
    println!();

    println!("system");
    field("os", &format!("{} ({})", env::consts::OS, env::consts::ARCH));
    field("exe", &env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "?".into()));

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
}
