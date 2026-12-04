//! `skoopub tailscale`: start the service, sign in, advertise an ACL tag, keep
//! exactly one `tailscaled` running and the tray registered at login.

mod json;

use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use skoopub_core::{field, find_program, path_dirs, scoop_root_with, scoop_roots};
use skoopub_windows::{
    processes_named, query_service, reg_get_string, spawn_detached, tailscaled_processes, terminate,
};

const TAILSCALE_HELP: &str = "\
skoopub tailscale - sign in, tag this device, keep one tailscaled and the tray up

Usage:
  skoopub tailscale                           start the service, stop duplicate daemons,
                                              register autostart and start the tray
  skoopub tailscale --dry-run                 report what would be stopped/started
  skoopub tailscale sign-in [--timeout <s>]   run `tailscale up --qr` and wait
  skoopub tailscale tag [--tag <tag>]         advertise an ACL tag (idempotent)
  skoopub tailscale --help

sign-in leaves an already-connected node alone and exits 1 when the sign-in did
not complete. The QR is drawn in the current console, which the installer
already runs in pwsh 7 inside Rio/Herdr. tag exits 1 when the node is offline or
Tailscale does not come back online; the caller decides whether to stop.

The bare command is the installer's whole 'start Tailscale' step: it starts the
Tailscale service (and sets it to Automatic), imports the package's
add-startup.reg into HKCU Run when the tray is not registered yet, stops the
extra tailscaled a storage move leaves behind and starts the tray.

Once the node is connected, tag also offers the Herdr remote
(`skoopub herdr setup-ssh`): the installer's Tailscale phase therefore saves the
machine right after Tailscale is up instead of at the end of the whole run.
SKOOP_SKIP_HERDR=1 skips the offer, and an already-saved machine is left alone.

Moving Scoop to another disk leaves a second tailscaled next to the service's
own. The two fight over the state file and DNS, so `tailscale status` reports
NoState and tailnet names stop resolving. The service's daemon wins, then the
one under the active Scoop root. tailscaled spawns `tailscaled /subproc`
children for DNS: those are helpers, not daemons, and are left alone.

The tray (tailscale-ipn.exe) is the client that stays on the IPC socket, so it
is started from its Scoop Apps Start Menu shortcut when it is not running: the
shortcut keeps the notification-area icon and its sign-in notification, and a
pending login is not cancelled the moment a one-shot `tailscale` call exits.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("sign-in") => sign_in(&args[1..]),
        Some("tag") => tag(&args[1..]),
        _ => run_daemons(args),
    }
}

fn run_daemons(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{TAILSCALE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(bad) = args.iter().find(|arg| arg.as_str() != "--dry-run") {
        return Err(format!(
            "unknown argument `{bad}` for `skoopub tailscale` (try `skoopub tailscale --help`)"
        ));
    }
    let dry_run = args.iter().any(|arg| arg == "--dry-run");

    // Start the service and register the tray before counting daemons: a
    // stopped service must not be mistaken for a duplicate, and this is the
    // whole "start Tailscale" step the installer used to do in PowerShell.
    let mut started = None;
    let mut automatic = None;
    let mut startup = None;
    if !dry_run {
        if let Some(found) = query_service("Tailscale") {
            if !found.running {
                started = Some(start_service());
            }
            automatic = Some(ensure_service_automatic());
            startup = Some(ensure_tray_startup());
        }
    }

    let processes = tailscaled_processes();
    // A child named /subproc (DNS) has another tailscaled as its parent.
    let daemons: Vec<Daemon> = processes
        .iter()
        .filter(|found| {
            !processes
                .iter()
                .any(|parent| parent.pid == found.parent_pid)
        })
        .map(|found| Daemon {
            pid: found.pid,
            path: found.path.clone(),
        })
        .collect();
    let service = query_service("Tailscale");
    let service_pid = service
        .as_ref()
        .filter(|service| service.running)
        .map(|service| service.pid);
    let active = scoop_root_with("tailscale");

    println!("tailscale");
    let service_text = match &service {
        Some(service) if service.running => format!("running (pid {})", service.pid),
        Some(_) => "installed but stopped".to_string(),
        None => "not installed (Scoop tailscaled stands in)".to_string(),
    };
    field("service", &service_text);
    if let Some(text) = &started {
        field("started", text);
    }
    if let Some(text) = &automatic {
        field("automatic", text);
    }
    if let Some(text) = &startup {
        field("startup", text);
    }
    field("daemons", &daemons.len().to_string());
    if let Some(index) = keeper_index(&daemons, service_pid, active.as_deref()) {
        let keeper = &daemons[index];
        field("keep", &format!("pid {} {}", keeper.pid, keeper.path));
    }

    let keep = keeper_index(&daemons, service_pid, active.as_deref());
    let mut stopped = 0;
    let mut failed = 0;
    for (index, daemon) in daemons.iter().enumerate() {
        if Some(index) == keep {
            continue;
        }
        let line = format!("pid {} {}", daemon.pid, daemon.path);
        if dry_run {
            field("stop", &format!("would stop {line}"));
        } else if terminate(daemon.pid) {
            stopped += 1;
            field("stopped", &line);
        } else {
            failed += 1;
            field("failed", &line);
        }
    }
    if !dry_run {
        field("stopped", &stopped.to_string());
    }
    field("tray", &start_tray(dry_run));

    let mut attention = false;
    println!();
    if let Some(service) = &service {
        if !service.binary.is_empty() && !Path::new(&service.binary).is_file() {
            println!("warn: the service binary is gone: {}", service.binary);
            println!("      re-register it from the active root: tailscaled install-system-daemon");
            attention = true;
        }
    }
    if daemons.is_empty() {
        println!("result: no tailscaled running");
        return Ok(ExitCode::from(1));
    }
    if failed > 0 {
        println!("result: {failed} duplicate(s) could not be stopped");
        return Ok(ExitCode::from(1));
    }
    if attention {
        println!("result: one tailscaled running, the service needs a repair");
        return Ok(ExitCode::from(1));
    }
    println!("result: one tailscaled running");
    Ok(ExitCode::SUCCESS)
}

/// `0` would mean "no deadline at all" and the loop could never end while the
/// `tailscale up --qr` child stays alive, so it is rejected.
fn parse_timeout(raw: &str) -> Result<u64, String> {
    let seconds: u64 = raw
        .parse()
        .map_err(|_| format!("`--timeout` needs seconds, got `{raw}`"))?;
    if seconds == 0 {
        return Err(format!(
            "`--timeout` needs a positive number of seconds (got `{raw}`)"
        ));
    }
    Ok(seconds)
}

/// `tailscale up --qr` in this console, then poll `status --json` until the
/// node is online. Polling (instead of waiting on a QR process started in
/// another terminal) removes the startup race that made the PowerShell version
/// report failure while the QR window was still opening.
fn sign_in(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{TAILSCALE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut timeout = 600u64;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--timeout" => {
                index += 1;
                let raw = args.get(index).ok_or("`--timeout` needs a value")?;
                timeout = parse_timeout(raw)?;
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub tailscale sign-in` (try `skoopub tailscale --help`)"
                ))
            }
        }
        index += 1;
    }

    let Some(cli) = resolve_cli() else {
        println!(
            "    tailscale.exe was not found - install Tailscale, then run `tailscale up --qr`."
        );
        return Ok(ExitCode::from(1));
    };
    if connected(&cli) {
        println!("    Tailscale is already signed in");
        return Ok(ExitCode::SUCCESS);
    }
    if !io::stdin().is_terminal() {
        println!("    Tailscale sign-in needs a terminal - run `tailscale up --qr` yourself.");
        return Ok(ExitCode::from(1));
    }

    println!("==> Signing in to Tailscale (scan the QR code below)");
    println!("    tray {}", start_tray(false));
    let _ = io::stdout().flush();
    // shortcut: the QR renders in the console the installer already runs in
    // (pwsh 7 inside Rio/Herdr); a legacy conhost CP437 window would mangle it.
    let mut child = Command::new(&cli)
        .args(["up", "--qr"])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|err| format!("could not run `{}` up --qr: {err}", cli.display()))?;

    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut next_report = Instant::now() + Duration::from_secs(20);
    loop {
        if connected(&cli) {
            println!("    Tailscale sign-in complete");
            stop(&mut child);
            return Ok(ExitCode::SUCCESS);
        }
        if let Some(status) = child.try_wait().map_err(|err| err.to_string())? {
            // The sign-in exited (cancelled or failed): give the backend a
            // moment, then stop instead of waiting out the whole timeout.
            for _ in 0..10 {
                sleep(Duration::from_secs(1));
                if connected(&cli) {
                    println!("    Tailscale sign-in complete");
                    return Ok(ExitCode::SUCCESS);
                }
            }
            println!(
                "    Tailscale sign-in did not complete (exit {}) - run `tailscale up --qr` later.",
                status.code().unwrap_or(-1)
            );
            return Ok(ExitCode::from(1));
        }
        if Instant::now() >= deadline {
            stop(&mut child);
            println!("    Tailscale sign-in timed out - run `tailscale up --qr` later.");
            return Ok(ExitCode::from(1));
        }
        if Instant::now() >= next_report {
            let left = deadline.saturating_duration_since(Instant::now()).as_secs();
            println!("    waiting for the Tailscale sign-in ({left}s left)");
            next_report = Instant::now() + Duration::from_secs(20);
        }
        sleep(Duration::from_secs(2));
    }
}

/// The tailnet is up, so save the Herdr machine now instead of at the end of the
/// install. `skoopub herdr setup-ssh` already skips an already-saved machine and
/// a non-interactive shell, and a failure here must never fail the tag.
fn offer_herdr() {
    if env::var("SKOOP_SKIP_HERDR").as_deref() == Ok("1") {
        return;
    }
    println!("==> Tailnet is up - choosing the Herdr machine now");
    if let Err(err) = skoopub_herdr::run(&["setup-ssh".to_string()]) {
        println!("    Herdr remote setup failed (non-fatal): {err}");
    }
}

/// Advertise an ACL tag only when it is not already there and the node is
/// online. `tailscale up` re-registers the node, so wait for `Online` before
/// the caller SSHes out for a restore.
fn tag(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{TAILSCALE_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut value = "tag:public-client".to_string();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--tag" => {
                index += 1;
                value = args.get(index).ok_or("`--tag` needs a value")?.clone();
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub tailscale tag` (try `skoopub tailscale --help`)"
                ))
            }
        }
        index += 1;
    }
    let wanted = with_tag_prefix(&value);
    let Some(cli) = resolve_cli() else {
        println!("    Cannot advertise {wanted}: tailscale.exe was not found.");
        return Ok(ExitCode::from(1));
    };
    if !connected(&cli) {
        println!("    Cannot advertise {wanted}: Tailscale is not connected - sign in first.");
        return Ok(ExitCode::from(1));
    }
    // The tailnet is up: this is the moment the Herdr remote becomes usable, so
    // it is offered here (the installer's tailscale phase) instead of at the end
    // of the whole run. Both tag calls in the phase land here; setup-ssh skips
    // once a machine is saved, so only the first one asks.
    offer_herdr();
    if advertised_tags(&cli).iter().any(|tag| tag == &wanted) {
        println!("    {wanted} is already advertised on this device");
        return Ok(ExitCode::SUCCESS);
    }

    println!("==> Tagging this device with {wanted} in the tailnet");
    let output = Command::new(&cli)
        .args(["up"])
        .arg(format!("--advertise-tags={wanted}"))
        .output()
        .map_err(|err| {
            format!(
                "could not run `{}` up --advertise-tags: {err}",
                cli.display()
            )
        })?;
    if !output.status.success() {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        let first: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(2)
            .collect();
        println!(
            "    tailscale up --advertise-tags exited {}: {}",
            output.status.code().unwrap_or(-1),
            first.join(" ")
        );
        return Ok(ExitCode::from(1));
    }
    if wait_connected(&cli, 30) {
        println!("    advertised {wanted} on this device");
        Ok(ExitCode::SUCCESS)
    } else {
        println!("    Tailscale did not come back online after tagging {wanted}");
        Ok(ExitCode::from(1))
    }
}

/// `sc.exe start` / `config`: the service start and its start type live outside
/// the binary, and both need elevation. A failure is reported, never fatal:
/// the Scoop daemon keeps working without the service.
fn sc(args: &[&str]) -> Result<String, String> {
    let output = Command::new("sc.exe")
        .args(args)
        .output()
        .map_err(|err| format!("sc {}: {err}", args.join(" ")))?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        let line = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("failed");
        return Err(line.to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn start_service() -> String {
    match sc(&["start", "Tailscale"]) {
        Ok(_) => "started".to_string(),
        Err(err) => format!("could not start (non-fatal): {err}"),
    }
}

fn ensure_service_automatic() -> String {
    match sc(&["qc", "Tailscale"]) {
        Ok(text) if is_automatic(&text) => "Automatic".to_string(),
        Ok(_) => match sc(&["config", "Tailscale", "start=", "auto"]) {
            Ok(_) => "set to Automatic".to_string(),
            Err(err) => format!("could not set Automatic (non-fatal): {err}"),
        },
        Err(err) => format!("could not read the start type: {err}"),
    }
}

/// `sc qc` prints `START_TYPE : 2   AUTO_START` (`AUTO_START (DELAYED)`).
fn is_automatic(qc_output: &str) -> bool {
    qc_output.to_ascii_uppercase().contains("AUTO_START")
}

/// The tray is the client that keeps the IPC socket busy, so it must come back
/// after a reboot: import the package's add-startup.reg once.
fn ensure_tray_startup() -> String {
    const RUN_KEY: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    if let Some(value) = reg_get_string(RUN_KEY, "Tailscale") {
        if value.to_ascii_lowercase().contains("tailscale-ipn.exe") {
            return "already registered".to_string();
        }
    }
    let Some(file) = scoop_roots()
        .into_iter()
        .map(|root| root.join("apps/tailscale/current/add-startup.reg"))
        .find(|path| path.is_file())
    else {
        return "no add-startup.reg".to_string();
    };
    match Command::new("reg.exe").args(["import"]).arg(&file).output() {
        Ok(output) if output.status.success() => "registered".to_string(),
        Ok(_) => "reg import failed (non-fatal)".to_string(),
        Err(err) => format!("could not run reg import: {err}"),
    }
}

fn resolve_cli() -> Option<PathBuf> {
    if let Some(found) = find_program("tailscale", &path_dirs()) {
        return Some(found);
    }
    let mut candidates = Vec::new();
    for name in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(dir) = env::var_os(name) {
            candidates.push(PathBuf::from(dir).join("Tailscale/tailscale.exe"));
        }
    }
    for root in scoop_roots() {
        candidates.push(root.join("shims/tailscale.exe"));
        candidates.push(root.join("apps/tailscale/current/tailscale.exe"));
    }
    // A stale shell has neither `$SCOOP` nor the shims on PATH, but the tray
    // shortcut and a running daemon already point at the installed package, and
    // the CLI sits next to them.
    if let Some(target) = tray_shortcut().and_then(|path| skoopub_windows::shortcut_target(&path)) {
        candidates.push(Path::new(&target).with_file_name("tailscale.exe"));
    }
    for daemon in tailscaled_processes() {
        candidates.push(Path::new(&daemon.path).with_file_name("tailscale.exe"));
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// `tailscale status --json` exits non-zero when logged out but still prints the
/// JSON, so the exit code is ignored and the state is what counts.
fn connected(cli: &Path) -> bool {
    match Command::new(cli).args(["status", "--json"]).output() {
        Ok(output) => is_connected_json(&String::from_utf8_lossy(&output.stdout)),
        Err(_) => false,
    }
}

fn is_connected_json(text: &str) -> bool {
    let Some(body) = json::top_object(text) else {
        return false;
    };
    json::string_field(body, "BackendState").as_deref() == Some("Running")
        && json::object_field(body, "Self").and_then(|me| json::bool_field(me, "Online"))
            == Some(true)
}

fn advertised_tags(cli: &Path) -> Vec<String> {
    match Command::new(cli).args(["debug", "prefs"]).output() {
        Ok(output) => parse_advertised_tags(&String::from_utf8_lossy(&output.stdout)),
        Err(_) => Vec::new(),
    }
}

fn parse_advertised_tags(text: &str) -> Vec<String> {
    let Some(body) = json::top_object(text) else {
        return Vec::new();
    };
    json::array_field(body, "AdvertiseTags")
        .map(json::array_strings)
        .unwrap_or_default()
}

fn with_tag_prefix(value: &str) -> String {
    if value.starts_with("tag:") {
        value.to_string()
    } else {
        format!("tag:{value}")
    }
}

fn wait_connected(cli: &Path, seconds: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if connected(cli) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(Duration::from_secs(2));
    }
}

/// `tailscale up` writes its prefs just before exiting; give it a few seconds
/// after the node is online, then stop it rather than leave an orphan.
fn stop(child: &mut Child) {
    for _ in 0..10 {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => sleep(Duration::from_millis(500)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The tray is the client that stays on the IPC socket: without it every
/// one-shot `tailscale` call is the only client, and the login it starts is
/// cancelled as soon as that call exits ("Tailscale is starting", NoState).
fn start_tray(dry_run: bool) -> String {
    if let Some(running) = processes_named("tailscale-ipn.exe").first() {
        return format!("already running (pid {})", running.pid);
    }
    // Prefer the Scoop Apps shortcut over the exe: it keeps the identity
    // Windows uses for the notification-area icon and its sign-in notification.
    let Some(target) = tray_shortcut()
        .filter(|path| path.is_file())
        .or_else(tray_exe)
    else {
        return "not installed".to_string();
    };
    if dry_run {
        return format!("would start {}", target.display());
    }
    if let Err(err) = spawn_detached(&mut launch_command(&target)) {
        return format!("could not start {}: {err}", target.display());
    }
    // The shortcut launch is asynchronous and can take seconds; report the pid
    // when it shows up, but do not call a slow tray a failure.
    match wait_tray(10) {
        Some(pid) => format!("started (pid {pid}) from {}", target.display()),
        None => format!(
            "started from {} (tailscale-ipn is slow to appear)",
            target.display()
        ),
    }
}

/// A `.lnk` cannot be spawned directly; `start` runs it through ShellExecute.
fn launch_command(target: &Path) -> Command {
    let shortcut = target
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));
    let mut command = if shortcut {
        let mut command = Command::new("cmd");
        command.args(["/c", "start", ""]).arg(target);
        command
    } else {
        Command::new(target)
    };
    // The tray outlives this command; inheriting the caller's stdio would keep
    // `skoopub install`'s output pipe open and stall the install.
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn wait_tray(seconds: u64) -> Option<u32> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(found) = processes_named("tailscale-ipn.exe").first() {
            return Some(found.pid);
        }
        if Instant::now() >= deadline {
            return None;
        }
        sleep(Duration::from_millis(250));
    }
}

fn tray_shortcut() -> Option<PathBuf> {
    let appdata = env::var_os("APPDATA")?;
    Some(tray_shortcut_in(Path::new(&appdata)))
}

fn tray_shortcut_in(appdata: &Path) -> PathBuf {
    appdata.join("Microsoft/Windows/Start Menu/Programs/Scoop Apps/Tailscale.lnk")
}

fn tray_exe() -> Option<PathBuf> {
    scoop_roots()
        .into_iter()
        .map(|root| root.join("apps/tailscale/current/tailscale-ipn.exe"))
        .find(|path| path.is_file())
}

struct Daemon {
    pid: u32,
    path: String,
}

/// The service's daemon wins, then one under the active Scoop root, then the
/// first. Never returns None for a non-empty list, so nothing is wiped out.
fn keeper_index(
    daemons: &[Daemon],
    service_pid: Option<u32>,
    active_root: Option<&Path>,
) -> Option<usize> {
    if let Some(pid) = service_pid {
        if let Some(index) = daemons.iter().position(|daemon| daemon.pid == pid) {
            return Some(index);
        }
    }
    if let Some(root) = active_root {
        let prefix = root
            .join("apps")
            .join("tailscale")
            .to_string_lossy()
            .to_lowercase();
        if let Some(index) = daemons
            .iter()
            .position(|daemon| daemon.path.to_lowercase().starts_with(&prefix))
        {
            return Some(index);
        }
    }
    if daemons.is_empty() {
        None
    } else {
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn daemon(pid: u32, path: &str) -> Daemon {
        Daemon {
            pid,
            path: path.to_string(),
        }
    }

    #[test]
    fn keeper_prefers_the_service_daemon_over_the_active_root_one() {
        let daemons = vec![
            daemon(
                10,
                r"B:\skoopub\scoop\apps\tailscale\current\tailscaled.exe",
            ),
            daemon(
                20,
                r"C:\Users\me\scoop\apps\tailscale\current\tailscaled.exe",
            ),
        ];
        let active = Path::new(r"B:\skoopub\scoop");
        // The service daemon wins, even when it comes from the stale root.
        assert_eq!(keeper_index(&daemons, Some(20), Some(active)), Some(1));
    }

    // Windows path semantics: `B:\...` is not a path separator on other hosts.
    #[test]
    #[cfg(windows)]
    fn keeper_falls_back_to_the_active_root_then_to_the_first_daemon() {
        let daemons = vec![
            daemon(
                10,
                r"C:\Users\me\scoop\apps\tailscale\current\tailscaled.exe",
            ),
            daemon(
                20,
                r"B:\skoopub\scoop\apps\tailscale\current\tailscaled.exe",
            ),
        ];
        let active = Path::new(r"B:\skoopub\scoop");
        assert_eq!(keeper_index(&daemons, None, Some(active)), Some(1));
        // A service pid that is not a daemon must not wipe the list out.
        assert_eq!(keeper_index(&daemons, Some(999), None), Some(0));
    }

    #[test]
    fn keeper_never_leaves_the_machine_without_a_daemon() {
        let daemons = vec![daemon(7, r"D:\other\tailscaled.exe")];
        let active = Path::new(r"B:\skoopub\scoop");
        assert_eq!(keeper_index(&daemons, None, Some(active)), Some(0));
        assert_eq!(keeper_index(&[], None, None), None);
    }

    #[test]
    fn a_timeout_must_be_a_positive_number_of_seconds() {
        assert_eq!(parse_timeout("600"), Ok(600));
        assert!(parse_timeout("0")
            .unwrap_err()
            .contains("positive number of seconds"));
        assert!(parse_timeout("soon").unwrap_err().contains("needs seconds"));
    }

    #[test]
    fn connected_needs_running_and_self_online() {
        assert!(is_connected_json(
            r#"{"BackendState":"Running","Self":{"Online":true}}"#
        ));
        assert!(!is_connected_json(
            r#"{"BackendState":"Starting","Self":{"Online":true}}"#
        ));
        assert!(!is_connected_json(
            r#"{"BackendState":"Running","Self":{"Online":false}}"#
        ));
        assert!(!is_connected_json("not json"));
    }

    #[test]
    fn advertised_tags_are_read_from_prefs() {
        assert_eq!(
            parse_advertised_tags(r#"{"AdvertiseTags":["tag:a","tag:b"],"ExitNodeID":""}"#),
            vec!["tag:a".to_string(), "tag:b".to_string()]
        );
        assert!(parse_advertised_tags(r#"{"AdvertiseTags":null}"#).is_empty());
        assert!(parse_advertised_tags("garbage").is_empty());
    }

    #[test]
    fn tag_prefix_is_added_once() {
        assert_eq!(with_tag_prefix("public-client"), "tag:public-client");
        assert_eq!(with_tag_prefix("tag:public-client"), "tag:public-client");
    }

    #[test]
    fn the_tray_shortcut_is_the_scoop_apps_one() {
        let path = tray_shortcut_in(Path::new("AppData/Roaming"));
        assert!(path.ends_with("Start Menu/Programs/Scoop Apps/Tailscale.lnk"));
    }

    #[test]
    fn a_shortcut_goes_through_start_and_an_exe_directly() {
        use std::ffi::OsStr;
        assert_eq!(
            launch_command(Path::new("Tailscale.lnk")).get_program(),
            OsStr::new("cmd")
        );
        assert_eq!(
            launch_command(Path::new("tailscale-ipn.exe")).get_program(),
            OsStr::new("tailscale-ipn.exe")
        );
    }

    #[test]
    fn sc_qc_output_tells_an_automatic_service_from_a_demand_one() {
        assert!(is_automatic("START_TYPE         : 2   AUTO_START\r\n"));
        assert!(is_automatic(
            "START_TYPE         : 2   AUTO_START (DELAYED)\r\n"
        ));
        assert!(!is_automatic("START_TYPE         : 3   DEMAND_START\r\n"));
        assert!(!is_automatic(""));
    }
}
