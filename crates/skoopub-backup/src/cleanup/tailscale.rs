//! `Ensure-TailscaleForBackup`: an upload needs the tailnet up and the target
//! host resolving, otherwise the first ssh call fails with an unresolvable-host
//! error the shutdown log cannot explain.

use std::env;
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use skoopub_core::{find_program, path_dirs, scoop_root_with};
use skoopub_windows::processes_named;

use super::Log;

/// The official Windows installer does not add `tailscale.exe` to PATH.
pub(crate) fn find_cli() -> Option<PathBuf> {
    if let Some(found) = find_program("tailscale", &path_dirs()) {
        return Some(found);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(dir) = env::var_os(var) {
            candidates.push(PathBuf::from(dir).join("Tailscale").join("tailscale.exe"));
        }
    }
    if let Some(root) = scoop_root_with("tailscale") {
        candidates.push(
            root.join("apps")
                .join("tailscale")
                .join("current")
                .join("tailscale.exe"),
        );
    }
    for root in skoopub_core::scoop_roots() {
        candidates.push(root.join("shims").join("tailscale.exe"));
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// `"BackendState" : "Running"` with any whitespace, as the script matched it.
pub(crate) fn backend_running(json: &str) -> bool {
    let compact: String = json.chars().filter(|ch| !ch.is_whitespace()).collect();
    compact.contains("\"BackendState\":\"Running\"")
}

fn running(cli: &Path) -> bool {
    match Command::new(cli).args(["status", "--json"]).output() {
        Ok(output) => backend_running(&String::from_utf8_lossy(&output.stdout)),
        Err(_) => false,
    }
}

fn log_output(label: &str, output: std::process::Output, log: &Log) {
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    for line in text.lines() {
        if !line.trim().is_empty() {
            log.line(format!("{label}: {}", line.trim()));
        }
    }
}

fn tray_shortcut() -> PathBuf {
    crate::plans::LocalPaths::from_env()
        .appdata
        .join("Microsoft/Windows/Start Menu/Programs/Scoop Apps/Tailscale.lnk")
}

/// Start the tray the way the script did: the native command first (it also
/// stops a duplicate daemon), then the Scoop Apps shortcut, then the exe.
fn start_tray(log: &Log) -> bool {
    if !processes_named("tailscale-ipn.exe").is_empty() {
        return true;
    }
    if let Ok(exe) = env::current_exe() {
        match Command::new(&exe).arg("tailscale").output() {
            Ok(output) => log_output("skoopub tailscale", output, log),
            Err(err) => log.line(format!("skoopub tailscale failed: {err}")),
        }
    }
    let shortcut = tray_shortcut();
    if shortcut.is_file() {
        let started = Command::new("cmd")
            .args(["/c", "start", ""])
            .arg(&shortcut)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if started.is_ok() {
            log.line("started the Tailscale tray from its Scoop Apps shortcut");
            return true;
        }
    }
    if let Some(root) = scoop_root_with("tailscale") {
        let tray = root
            .join("apps")
            .join("tailscale")
            .join("current")
            .join("tailscale-ipn.exe");
        if tray.is_file() {
            if Command::new(&tray).spawn().is_ok() {
                log.line("started tailscale-ipn.exe (Tailscale tray fallback)");
                return true;
            }
            log.line("could not start tailscale-ipn.exe");
        }
    }
    log.line("no Tailscale Start Menu shortcut or tailscale-ipn.exe found");
    false
}

fn resolves(host: &str) -> bool {
    (host, 0)
        .to_socket_addrs()
        .map(|mut addresses| addresses.next().is_some())
        .unwrap_or(false)
}

pub(crate) fn ensure(target_host: &str, log: &Log) -> bool {
    let Some(cli) = find_cli() else {
        log.line("tailscale.exe not found - cannot auto-start the tailnet for backup");
        return false;
    };
    if running(&cli) {
        return true;
    }
    log.line("Tailscale is not running (NoState) - starting the tray");
    if !start_tray(log) {
        return false;
    }

    let started = Instant::now();
    let deadline = started + Duration::from_secs(90);
    let mut last = started;
    loop {
        if running(&cli) && resolves(target_host) {
            log.line(format!("Tailscale is running and {target_host} resolves"));
            return true;
        }
        if Instant::now() >= deadline {
            break;
        }
        if last.elapsed() >= Duration::from_secs(2) {
            last = Instant::now();
            log.line(format!(
                "waiting for Tailscale: {}s",
                started.elapsed().as_secs()
            ));
        }
        sleep(Duration::from_secs(3));
    }
    log.line(format!(
        "Tailscale did not become ready within 90s ({target_host} still unresolved)"
    ));
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_state_is_read_with_any_whitespace() {
        assert!(backend_running(r#"{"BackendState": "Running"}"#));
        assert!(backend_running(
            "{\n  \"BackendState\" :\"Running\",\n\"Self\":{}}"
        ));
        assert!(!backend_running(r#"{"BackendState":"NeedsLogin"}"#));
        assert!(!backend_running(""));
    }
}
