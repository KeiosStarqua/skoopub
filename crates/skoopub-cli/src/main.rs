//! `skoopub.exe`: the command list, help, version and dispatch. clap owns the
//! top level; every command lives in its own crate and parses its own flags.

use std::process::ExitCode;

use clap::{Arg, Command};
use skoopub_core::VERSION;

/// Every command and its one-line help text, in the order they are listed.
/// `doctor` is separate because it takes no arguments.
const COMMANDS: &[(&str, &str)] = &[
    ("backup", "snapshot layout, plan and newest-stamp lookup for backup/restore"),
    ("default", "make a browser the Windows default through the Settings UI"),
    ("desktop", "switch between Seelen UI and Komorebi + YASB"),
    ("engine", "DAG scheduler for install steps (library; --help only)"),
    ("firefox", "back up and restore the open tabs and tab groups"),
    ("gh", "is gh logged in, from its own config (no network)"),
    ("git", "set the git author identity"),
    ("herdr", "save a Tailnet machine in Herdr over Tailscale SSH"),
    ("komorebi", "deploy the tiling config and arrange the open windows"),
    ("librescoll", "install and start LibreScroll inertial scrolling"),
    ("marimo", "set the marimo display theme permanently"),
    ("mouse-setup", "install and drive skoopub-mouse wheel diagnostics"),
    ("nushell", "give cmd.exe an `n` alias for Nushell"),
    ("repos", "scan and clone the registered ~/repos checkouts"),
    ("rio", "deploy the repo-managed Rio config (font size / zoom 16)"),
    ("scoop", "installed apps, without parsing `scoop list`"),
    ("sharex", "ShareX hotkeys for a keyboard without PrtSc"),
    ("shell", "hook PowerShell profiles and allow local scripts"),
    ("starship", "deploy the Starship prompt config and its Clink loader"),
    ("state", "persistent state: checkpoints, failures and .done markers for resume"),
    ("storage", "choose and persist the Scoop installation drive"),
    ("tailscale", "keep exactly one tailscaled running"),
    ("theme", "dark mode and desktop wallpaper"),
    ("tray", "notification-area icon for backup and cleanup"),
    ("unikey", "Unicode/VNI Vietnamese typing setup and sanitized .reg backups"),
    ("vicinae", "deploy the Ctrl+Space import and start the server at login"),
    (
        "yasb",
        "deploy the status bar theme (wallpapers clone in background)",
    ),
    ("zed", "deploy the repo-managed Zed settings, keymap and tasks"),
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
        "backup" => skoopub_backup::run(&rest),
        "doctor" => Ok(skoopub_doctor::run()),
        "scoop" => skoopub_scoop::run(&rest),
        "default" => skoopub_default::run(&rest),
        "desktop" => skoopub_desktop::run(&rest),
        "engine" => skoopub_engine::run(&rest),
        "sharex" => skoopub_sharex::run(&rest),
        "state" => skoopub_state::run(&rest),
        "tailscale" => skoopub_tailscale::run(&rest),
        "theme" => skoopub_theme::run(&rest),
        "tray" => skoopub_tray::run(&rest),
        "firefox" => skoopub_firefox::run(&rest),
        "gh" => skoopub_gh::run(&rest),
        "git" => skoopub_git::run(&rest),
        "herdr" => skoopub_herdr::run(&rest),
        "librescoll" => skoopub_librescoll::run(&rest),
        "marimo" => skoopub_marimo::run(&rest),
        "mouse-setup" => skoopub_mouse_setup::run(&rest),
        "nushell" => skoopub_nushell::run(&rest),
        "repos" => skoopub_repos::run(&rest),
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
