//! `skoopub.exe`: the command list, help, version and dispatch. clap owns the
//! top level; every command lives in its own crate and parses its own flags.

use std::process::ExitCode;

use clap::{Arg, Command};
use skoopub_core::{COMMANDS, VERSION};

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
    let matches =
        cli().get_matches_from(std::iter::once("skoopub").chain(args.iter().map(String::as_str)));
    let Some((name, sub)) = matches.subcommand() else {
        return Ok(ExitCode::SUCCESS);
    };
    let rest: Vec<String> = sub
        .get_many::<String>("args")
        .map(|values| values.cloned().collect())
        .unwrap_or_default();
    match name {
        "backup" => skoopub_backup::run(&rest),
        "doctor" => Ok(skoopub_doctor::run()),
        "scoop" => skoopub_scoop::run(&rest),
        "default" => skoopub_default::run(&rest),
        "desktop" => skoopub_desktop::run(&rest),
        "engine" => skoopub_engine::run(&rest),
        "install" => skoopub_engine::install(&rest),
        "sharex" => skoopub_sharex::run(&rest),
        "state" => skoopub_state::run(&rest),
        "tailscale" => skoopub_tailscale::run(&rest),
        "theme" => skoopub_theme::run(&rest),
        "tray" => skoopub_tray::run(&rest),
        "tui" => skoopub_tui::run(&rest),
        "firefox" => skoopub_firefox::run(&rest),
        "gh" => skoopub_gh::run(&rest),
        "git" => skoopub_git::run(&rest),
        "herdr" => skoopub_herdr::run(&rest),
        "librescoll" => skoopub_librescoll::run(&rest),
        "marimo" => skoopub_marimo::run(&rest),
        "mouse-setup" => skoopub_mouse_setup::run(&rest),
        "nushell" => skoopub_nushell::run(&rest),
        "report" => skoopub_report::run(&rest),
        "repos" => skoopub_repos::run(&rest),
        "restrictions" => skoopub_restrictions::run(&rest),
        "rio" => skoopub_rio::run(&rest),
        "shell" => skoopub_shell::run(&rest),
        "starship" => skoopub_starship::run(&rest),
        "storage" => skoopub_storage::run(&rest),
        "unikey" => skoopub_unikey::run(&rest),
        "vicinae" => skoopub_vicinae::run(&rest),
        "zed" => skoopub_zed::run(&rest),
        "yasb" => skoopub_yasb::run(&rest),
        "komorebi" => skoopub_komorebi::run(&rest),
        "version" => {
            println!("skoopub {VERSION}");
            Ok(ExitCode::SUCCESS)
        }
        _ => unreachable!("clap validates the command name"),
    }
}
