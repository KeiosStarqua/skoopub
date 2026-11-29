//! `skoopub.exe`: argument parsing and dispatch only. Every command lives in
//! its own crate; nothing here knows how a command works.

use std::env;
use std::process::ExitCode;

use skoopub_core::VERSION;

const HELP: &str = "\
skoopub - Windows provisioning engine

Usage:
  skoopub doctor      read-only system check
  skoopub firefox     back up and restore the open tabs and tab groups
  skoopub gh          is gh logged in, from its own config (no network)
  skoopub komorebi    deploy the tiling config and arrange the open windows
  skoopub scoop       installed apps, without parsing `scoop list`
  skoopub sharex      ShareX hotkeys for a keyboard without PrtSc
  skoopub tailscale   keep exactly one tailscaled running
  skoopub yasb        deploy the status bar theme (wallpapers clone in background)
  skoopub --version   print the version
  skoopub --help      print this text

Exit codes: 0 ok, 1 a check failed, 2 bad usage.";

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
        Some("doctor") => Ok(skoopub_doctor::run()),
        Some("scoop") => skoopub_scoop::run(&args[1..]),
        Some("sharex") => skoopub_sharex::run(&args[1..]),
        Some("tailscale") => skoopub_tailscale::run(&args[1..]),
        Some("firefox") => skoopub_firefox::run(&args[1..]),
        Some("gh") => skoopub_gh::run(&args[1..]),
        Some("komorebi") => skoopub_komorebi::run(&args[1..]),
        Some("yasb") => skoopub_yasb::run(&args[1..]),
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
