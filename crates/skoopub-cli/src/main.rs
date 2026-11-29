//! `skoopub.exe`: the command list, help, version and dispatch. clap owns the
//! top level; every command lives in its own crate and parses its own flags.

use std::process::ExitCode;

use clap::{Arg, Command};
use skoopub_core::VERSION;

/// Every command and its one-line help text, in the order they are listed.
/// `doctor` is separate because it takes no arguments.
const COMMANDS: [(&str, &str); 7] = [
    ("firefox", "back up and restore the open tabs and tab groups"),
    ("gh", "is gh logged in, from its own config (no network)"),
    ("komorebi", "deploy the tiling config and arrange the open windows"),
    ("scoop", "installed apps, without parsing `scoop list`"),
    ("sharex", "ShareX hotkeys for a keyboard without PrtSc"),
    ("tailscale", "keep exactly one tailscaled running"),
    (
        "yasb",
        "deploy the status bar theme (wallpapers clone in background)",
    ),
];

fn cli() -> Command {
    let mut top = Command::new("skoopub")
        .version(VERSION)
        .about("Windows provisioning engine")
        .subcommand(Command::new("doctor").about("read-only system check"))
        .subcommand(
            Command::new("version")
                .about("print the version")
                .hide(true),
        );
    for (name, about) in COMMANDS {
        top = top.subcommand(
            Command::new(name)
                .about(about)
                // Each crate owns its flags and its `--help` text, so the
                // leftover arguments are forwarded untouched.
                .disable_help_flag(true)
                .arg(
                    Arg::new("args")
                        .num_args(0..)
                        .allow_hyphen_values(true)
                        .hide(true),
                ),
        );
    }
    top
}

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
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        println!("{}", cli().render_help());
        return Ok(ExitCode::SUCCESS);
    }
    let matches = cli().get_matches_from(
        std::iter::once("skoopub").chain(args.iter().map(String::as_str)),
    );
    let Some((name, sub)) = matches.subcommand() else {
        return Ok(ExitCode::SUCCESS);
    };
    let rest: Vec<String> = sub
        .get_many::<String>("args")
        .map(|values| values.cloned().collect())
        .unwrap_or_default();
    match name {
        "doctor" => Ok(skoopub_doctor::run()),
        "scoop" => skoopub_scoop::run(&rest),
        "sharex" => skoopub_sharex::run(&rest),
        "tailscale" => skoopub_tailscale::run(&rest),
        "firefox" => skoopub_firefox::run(&rest),
        "gh" => skoopub_gh::run(&rest),
        "yasb" => skoopub_yasb::run(&rest),
        "komorebi" => skoopub_komorebi::run(&rest),
        "version" => {
            println!("skoopub {VERSION}");
            Ok(ExitCode::SUCCESS)
        }
        _ => unreachable!("clap validates the command name"),
    }
}
