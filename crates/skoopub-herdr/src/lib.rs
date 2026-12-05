//! `skoopub herdr setup-ssh`: pick a Tailnet machine and save it in Herdr over
//! Tailscale SSH. Machine names and tailnet addresses are runtime input only.

mod json;
mod logic;

use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

use skoopub_core::{find_program, path_dirs, scoop_roots};

use logic::{Peer, TailscaleStatus};

const HERDR_HELP: &str = "\
skoopub herdr - save a Tailnet machine in Herdr over Tailscale SSH

Usage:
  skoopub herdr setup-ssh [--peer <ip|name|user@name>] [--user <name>] [--force] [--forget]
  skoopub herdr --help

setup-ssh lists `tailscale status --json` peers (or accepts --peer), silently
probes which Tailscale SSH user is permitted, then runs `herdr machine add` so
the machine appears in every Herdr sidebar. The chosen machine is cached in
%LOCALAPPDATA%\\skoop\\herdr-peer and reused on the next run, so the picker only
appears once; --force picks again and --forget drops the cache. An
already-saved machine is left alone unless --force is set. Use --user to skip
auto-detection.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("setup-ssh") => setup_ssh(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{HERDR_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub herdr` command `{other}` (try `skoopub herdr --help`)"
        )),
    }
}

fn setup_ssh(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{HERDR_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut peer_arg: Option<String> = None;
    let mut user_arg: Option<String> = None;
    let mut force = false;
    let mut forget = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--peer" => {
                index += 1;
                peer_arg = Some(
                    args.get(index)
                        .ok_or("`--peer` needs a value (try `skoopub herdr --help`)")?
                        .clone(),
                );
            }
            "--user" => {
                index += 1;
                user_arg = Some(
                    args.get(index)
                        .ok_or("`--user` needs a value (try `skoopub herdr --help`)")?
                        .clone(),
                );
            }
            "--force" => force = true,
            "--forget" => forget = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub herdr setup-ssh` (try `skoopub herdr --help`)"
                ));
            }
        }
        index += 1;
    }

    if forget {
        match peer_cache_path() {
            Some(path) => match fs::remove_file(&path) {
                Ok(()) => println!("Forgot the saved Herdr machine ({})", path.display()),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    println!("No saved Herdr machine to forget")
                }
                Err(err) => return Err(format!("could not remove {}: {err}", path.display())),
            },
            None => println!("No saved Herdr machine to forget"),
        }
        return Ok(ExitCode::SUCCESS);
    }

    let herdr = find_program("herdr", &path_dirs());

    // The machine picked last time is reused without the picker; --force asks
    // again. This also covers a Herdr that cannot list its machines yet.
    let cached = if peer_arg.is_none() && !force {
        load_cached_peer()
    } else {
        None
    };
    let used_cache = cached.is_some();

    // Re-runs must not show the picker again once a machine is already saved.
    if peer_arg.is_none() && !force && !used_cache {
        if let Some(exe) = &herdr {
            if let Ok(output) = Command::new(exe).args(logic::herdr_list_args()).output() {
                if output.status.success() {
                    let saved = logic::saved_targets(&String::from_utf8_lossy(&output.stdout));
                    if !saved.is_empty() {
                        println!(
                            "Herdr machine already saved ({}) - skipping the picker. Use --force to choose another.",
                            saved.join(", ")
                        );
                        return Ok(ExitCode::SUCCESS);
                    }
                }
            }
        }
    }

    let (selected, cached_label) = match peer_arg {
        Some(target) => (Some(logic::parse_target(&target)), None),
        None => match cached {
            Some(saved) => {
                println!(
                    "Using the Herdr machine saved last time: {} (--force picks another, --forget clears it)",
                    saved.target
                );
                (Some(logic::parse_target(&saved.target)), Some(saved.label))
            }
            None => (select_from_tailnet()?, None),
        },
    };
    let Some(peer) = selected else {
        println!("Skipping the Herdr remote setup.");
        return Ok(ExitCode::SUCCESS);
    };

    let host = if peer.dns.is_empty() {
        &peer.ip
    } else {
        &peer.dns
    };
    let preferred = user_arg
        .or_else(|| (!peer.user.is_empty()).then_some(peer.user.clone()))
        .unwrap_or_default();
    let git_name = git_config("user.name");
    let git_email = git_config("user.email");
    let username = env::var("USERNAME").ok();
    let candidates = logic::ssh_user_candidates(
        &preferred,
        git_name.as_deref(),
        git_email.as_deref(),
        username.as_deref(),
    );

    let mut ssh_user = None;
    for candidate in &candidates {
        println!("trying Tailscale SSH as {candidate}@{host}");
        if let Ok(output) = Command::new("ssh")
            .args(logic::ssh_probe_args(candidate, host))
            .output()
        {
            if output.status.success() && logic::probe_ok(&output.stdout, &output.stderr) {
                ssh_user = Some(candidate.clone());
                break;
            }
        }
    }
    let Some(ssh_user) = ssh_user else {
        println!("No permitted SSH user found on {host}.");
        println!(
            "On that machine run: tailscale set --ssh=true  (and check the tailnet SSH policy)."
        );
        println!("Or re-run this command with --user <name>.");
        if used_cache {
            println!("The saved machine may be offline; re-run with --force to choose another.");
        }
        return Ok(ExitCode::SUCCESS);
    };
    println!("Tailscale SSH works as {ssh_user}@{host}");

    let target = format!("{ssh_user}@{host}");
    let label = cached_label.unwrap_or_else(|| {
        if peer.alias.is_empty() {
            host.clone()
        } else {
            peer.alias.clone()
        }
    });

    let Some(exe) = herdr else {
        println!(
            "herdr is not on PATH - add the machine manually with: herdr machine add {target} --label {label}"
        );
        save_peer(&target, &label);
        return Ok(ExitCode::SUCCESS);
    };

    // `herdr machine add` prepares the remote server and keeps the profile in
    // the sidebar; it works from inside a Herdr pane too (`herdr --remote` does not).
    println!("Adding {host} to Herdr");
    let list = Command::new(&exe)
        .args(logic::herdr_list_args())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    if logic::is_saved(&list, &target) {
        println!("already saved as {target} - leaving the Herdr profile alone");
        save_peer(&target, &label);
        return Ok(ExitCode::SUCCESS);
    }

    let output = Command::new(&exe)
        .args(logic::herdr_add_args(&target, &label))
        .output();
    match output {
        Ok(output) => {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                if !line.trim().is_empty() {
                    println!("{}", line.trim());
                }
            }
            if output.status.success() {
                println!("saved as {label} - open Herdr and pick it from the sidebar");
                save_peer(&target, &label);
            } else {
                println!(
                    "herdr machine add failed (non-fatal); retry with: herdr machine add {target} --label \"{label}\""
                );
            }
        }
        Err(err) => println!("could not start herdr: {err}"),
    }
    Ok(ExitCode::SUCCESS)
}

fn peer_cache_path() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("skoop").join("herdr-peer"))
}

fn load_cached_peer() -> Option<logic::CachedPeer> {
    let path = peer_cache_path()?;
    let text = fs::read_to_string(path).ok()?;
    logic::parse_peer_cache(&text)
}

/// Remember the machine so the next run skips the picker. A cache failure must
/// never fail the setup itself.
fn save_peer(target: &str, label: &str) {
    let Some(path) = peer_cache_path() else {
        return;
    };
    let text = logic::format_peer_cache(target, label);
    if fs::read_to_string(&path).ok().as_deref() == Some(text.as_str()) {
        return;
    }
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    match fs::write(&path, text) {
        Ok(()) => println!("cached {target} for the next run ({})", path.display()),
        Err(err) => println!("could not cache the Herdr machine (non-fatal): {err}"),
    }
}

fn select_from_tailnet() -> Result<Option<Peer>, String> {
    let mut cli_error: Option<String> = None;
    let mut status: Option<TailscaleStatus> = None;
    match resolve_tailscale_cli() {
        None => {
            cli_error = Some("tailscale.exe was not found (PATH, Program Files or Scoop)".into());
        }
        Some(exe) => match Command::new(&exe)
            .args(logic::tailscale_status_args())
            .output()
        {
            Ok(output) if output.status.success() => {
                let text = String::from_utf8_lossy(&output.stdout);
                match logic::parse_status(&text) {
                    Ok(status_value) => status = Some(status_value),
                    Err(err) => cli_error = Some(err),
                }
            }
            Ok(output) => {
                cli_error = Some(
                    first_error_line(&String::from_utf8_lossy(&output.stderr))
                        .unwrap_or_else(|| format!("tailscale status exited {}", output.status)),
                );
            }
            Err(err) => cli_error = Some(err.to_string()),
        },
    }

    if let Some(status) = &status {
        if !status.peers.is_empty() {
            return select_peer(&status.peers);
        }
    }
    if let Some(err) = cli_error {
        println!("Tailscale CLI is not usable here: {err}");
        if tailscale_running() {
            println!("Tailscale itself is running - the CLI is only used to list machines.");
            return read_manual_peer();
        }
        println!(
            "Tailscale does not look installed or running either; skipping the Herdr remote setup."
        );
        return Ok(None);
    }
    if let Some(status) = &status {
        if !status.backend_state.is_empty() && status.backend_state != "Running" {
            println!(
                "Tailscale is not connected (state: {}). Sign in from the Tailscale tray icon (or run `tailscale up`), then re-run.",
                status.backend_state
            );
            return Ok(None);
        }
    }
    println!("No tailnet machines found. Sign in to Tailscale, then re-run this command.");
    Ok(None)
}

fn select_peer(peers: &[Peer]) -> Result<Option<Peer>, String> {
    let labels = logic::peer_labels(peers);
    if !io::stdin().is_terminal() {
        println!("Non-interactive shell - skipping Herdr remote setup.");
        return Ok(None);
    }

    let gum_allowed = env::var("SKOOP_NO_GUM").as_deref() != Ok("1");
    if gum_allowed {
        if let Some(gum) = find_program("gum", &path_dirs()) {
            println!("Choose the machine that has Herdr inside:");
            let mut command = Command::new(gum);
            // gum draws on stderr; the answer is the only thing on stdout.
            command
                .args(["choose", "--header", "Herdr machine"])
                .args(&labels)
                .stderr(Stdio::inherit());
            if let Ok(output) = command.output() {
                if output.status.success() {
                    let answer = String::from_utf8_lossy(&output.stdout);
                    for line in answer.lines() {
                        let clean = logic::strip_ansi(line).trim().to_string();
                        if let Some(index) = labels.iter().position(|label| label == &clean) {
                            return Ok(Some(peers[index].clone()));
                        }
                    }
                }
            }
            println!("gum did not return a machine - using the numbered list");
        }
    }

    println!("Choose the machine that has Herdr inside:");
    for (index, label) in labels.iter().enumerate() {
        println!("  [{}] {}", index + 1, label);
    }
    println!("Machine number (Enter to cancel):");
    io::stdout().flush().ok();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|err| err.to_string())?;
    match logic::parse_pick(&answer, peers.len())? {
        Some(index) => Ok(Some(peers[index].clone())),
        None => Ok(None),
    }
}

fn read_manual_peer() -> Result<Option<Peer>, String> {
    if !io::stdin().is_terminal() {
        println!("Non-interactive shell - skipping Herdr remote setup.");
        return Ok(None);
    }
    println!("    Enter the Tailscale IP (100.x.y.z) or MagicDNS name of the machine");
    println!("    that has Herdr, or press Enter to skip.");
    println!("Tailnet machine:");
    io::stdout().flush().ok();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|err| err.to_string())?;
    let answer = answer.trim();
    Ok(if answer.is_empty() {
        None
    } else {
        Some(logic::parse_target(answer))
    })
}

fn resolve_tailscale_cli() -> Option<PathBuf> {
    if let Some(found) = find_program("tailscale", &path_dirs()) {
        return Some(found);
    }
    let mut candidates = Vec::new();
    for name in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(dir) = env::var_os(name) {
            candidates.push(PathBuf::from(dir).join("Tailscale/tailscale.exe"));
        }
    }
    for root in scoop_roots() {
        candidates.push(root.join("shims/tailscale.exe"));
        candidates.push(root.join("apps/tailscale/current/tailscale.exe"));
    }
    // A shell opened before the storage choice has no `$SCOOP`; the running
    // daemon still names the package folder, and the CLI sits next to it.
    for daemon in skoopub_windows::tailscaled_processes() {
        candidates.push(std::path::Path::new(&daemon.path).with_file_name("tailscale.exe"));
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn tailscale_running() -> bool {
    skoopub_windows::query_service("Tailscale").is_some()
        || !skoopub_windows::processes_named("tailscaled").is_empty()
        || !skoopub_windows::processes_named("tailscale-ipn").is_empty()
}

fn git_config(key: &str) -> Option<String> {
    let output = Command::new("git")
        .args(["config", "--global", key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!value.is_empty()).then_some(value)
}

fn first_error_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}
