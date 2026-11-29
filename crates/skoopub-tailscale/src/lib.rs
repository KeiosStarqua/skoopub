//! `skoopub tailscale`: keep exactly one `tailscaled` running.

use std::path::Path;
use std::process::ExitCode;

use skoopub_core::{field, scoop_root_with};
use skoopub_windows::{query_service, tailscaled_processes, terminate};

const TAILSCALE_HELP: &str = "\
skoopub tailscale - keep exactly one tailscaled running

Usage:
  skoopub tailscale            stop the duplicate daemons, keep the real one
  skoopub tailscale --dry-run  report what would be stopped
  skoopub tailscale --help

Moving Scoop to another disk leaves a second tailscaled next to the service's
own. The two fight over the state file and DNS, so `tailscale status` reports
NoState and tailnet names stop resolving. The service's daemon wins, then the
one under the active Scoop root. tailscaled spawns `tailscaled /subproc`
children for DNS: those are helpers, not daemons, and are left alone.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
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
}
