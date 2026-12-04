//! `skoopub backup restore`: bring the shutdown snapshots back to this machine.
//!
//! The backup uploads one zstd package per run (`~/skoop-backups/<stamp>.tar.zst`);
//! this command downloads it once, unpacks the requested app folders locally and
//! merges each one into place. Older stamps that still use the per-app
//! `~/skoop-backups/<app>/<stamp>/<app>` layout are restored the way they were
//! written. Nothing is uploaded or changed on the remote host, and every app is
//! merged before its once-per-machine marker is written.

mod apps;
mod copy;
mod source;

use std::env;
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use skoopub_windows::{local_stamp, processes_named, terminate};

use super::cleanup::{snapshot_stamp, Log};
use super::{backup_user_path, cloudflare, marker_path, markers_dir, App, Transport};

const TARGET_HOST: &str = "acer-ubuntu";

const HELP: &str = "\
skoopub backup restore - restore the shutdown snapshots from acer-ubuntu

Usage:
  skoopub backup restore [--app <name> ...] [options]

Options:
  --app <name>        snapshot to restore, repeatable; default all of
                      firefox vicinae atuin pear opencode ssh repos
  --user <name>       SSH user on acer-ubuntu (default: SKOOP_BACKUP_USER, then
                      the cached %LOCALAPPDATA%\\skoop\\backup-user, then a prompt)
  --target-host <h>   tailnet machine that holds the snapshots (acer-ubuntu)
  --transport <t>     tailscale (default) or r2 (signed-in Wrangler CLI)
  --stamp <stamp>     restore this timestamp instead of the newest
  --list              print the available snapshots and exit
  --dry-run           print the plan; download and write nothing
  --no-backup         overwrite local files without a .bak copy
  --no-restart        do not restart vicinae-server after its restore
  --force <name>      restore even when the once-per-machine marker exists
  --fail-on <name>    exit 1 when that snapshot could not be restored
  --staging-dir <p>   local download folder (%LOCALAPPDATA%\\skoop\\restore)
  --log-path <path>   log file (<staging-dir>\\restore-<stamp>-<pid>.log)
  --script <path>     ignored; the restore is native now (older callers pass it)
  --help              show this help

The upload is one zstd package at ~/skoop-backups/<stamp>.tar.zst: it is
downloaded once and unpacked here, so a restore reads the package once no matter
how many apps it touches. A machine with no local zstd decompresses on the
remote instead. Snapshots from before the package change (one folder per app)
still restore from their own path. Nothing is wiped and the remote host is never
modified.";

/// Restore order; OpenCode's credentials land before anything that may use them.
const ORDER: [App; 7] = [
    App::OpenCode,
    App::Vicinae,
    App::Pear,
    App::Firefox,
    App::Atuin,
    App::Ssh,
    App::Repos,
];

#[derive(Clone, Debug, Default)]
struct Options {
    apps: Vec<App>,
    user: Option<String>,
    target_host: String,
    transport: Transport,
    stamp: Option<String>,
    list: bool,
    dry_run: bool,
    no_backup: bool,
    no_restart: bool,
    staging_dir: Option<PathBuf>,
    log_path: Option<PathBuf>,
    force: Vec<App>,
    fail_on: Vec<App>,
}

/// What the per-app merge needs to know; shared with `apps`.
pub(crate) struct Merge {
    pub dry_run: bool,
    pub no_backup: bool,
}

enum Remote {
    /// `<stamp>.tar.zst` in `~/skoop-backups` (the whole run).
    Package { name: String, stamp: String },
    /// The legacy `~/skoop-backups/<app>/<stamp>/<app>` folder.
    Legacy { dir: String, stamp: String },
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let options = parse(args)?;
    Ok(restore(&options))
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        target_host: TARGET_HOST.to_string(),
        ..Options::default()
    };
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].clone();
        let value = |index: &mut usize| -> Result<String, String> {
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| format!("`{flag}` needs a value"))
        };
        match flag.as_str() {
            "--app" => options.apps.push(app(&value(&mut index)?)?),
            "--user" => options.user = Some(value(&mut index)?),
            "--target-host" => options.target_host = value(&mut index)?,
            "--transport" => options.transport = Transport::parse(&value(&mut index)?)?,
            "--stamp" => options.stamp = Some(value(&mut index)?),
            "--list" => options.list = true,
            "--dry-run" => options.dry_run = true,
            "--no-backup" => options.no_backup = true,
            "--no-restart" => options.no_restart = true,
            "--staging-dir" => options.staging_dir = Some(PathBuf::from(value(&mut index)?)),
            "--log-path" => options.log_path = Some(PathBuf::from(value(&mut index)?)),
            "--force" => options.force.push(app(&value(&mut index)?)?),
            "--fail-on" => options.fail_on.push(app(&value(&mut index)?)?),
            // Accepted for the installer shells and short scripts that still pass it.
            "--script" => {
                let _ = value(&mut index)?;
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub backup restore` (try `--help`)"
                ))
            }
        }
        index += 1;
    }
    if options.apps.is_empty() {
        options.apps = ORDER.to_vec();
    }
    Ok(options)
}

fn app(name: &str) -> Result<App, String> {
    App::parse(name).ok_or_else(|| {
        format!(
            "unknown app: {name} (expected firefox, vicinae, atuin, pear, opencode, ssh, repos)"
        )
    })
}

fn restore(options: &Options) -> ExitCode {
    let staging_root = options
        .staging_dir
        .clone()
        .unwrap_or_else(|| local_appdata().join("skoop/restore"));
    let log_path = options.log_path.clone().unwrap_or_else(|| {
        staging_root.join(format!(
            "restore-{}-{}.log",
            snapshot_stamp(&local_stamp()),
            std::process::id()
        ))
    });
    let log = Log::new(log_path);
    log.line(format!("log file: {}", log.path().display()));
    log.line("restore: native, one zstd package per run");

    let config = cloudflare::Config::from_env();
    let mut wrangler: Option<PathBuf> = None;
    let mut peer = String::new();
    let mut home = String::new();
    let packages: Vec<source::Package>;
    match options.transport {
        Transport::R2 => {
            match cloudflare::check(&log) {
                Ok(found) => wrangler = Some(found),
                Err(err) => {
                    log.line(err);
                    return ExitCode::from(1);
                }
            }
            let stamp = options.stamp.clone().or_else(cloudflare::last_stamp);
            let Some(stamp) = stamp else {
                log.line(
                    "R2 restore needs `--stamp <stamp>`: wrangler has no object-list command and this machine has no cached last upload.",
                );
                return ExitCode::from(1);
            };
            let name = cloudflare::package_name(&stamp);
            log.line(format!(
                "backup target: r2://{}/{}",
                config.bucket,
                cloudflare::object_key(&config.prefix, &name)
            ));
            packages = vec![source::Package { name, stamp }];
        }
        Transport::Tailscale => {
            let Some(user) = resolve_user(options, &log) else {
                return ExitCode::from(1);
            };
            peer = format!("{user}@{}", options.target_host);
            log.line(format!("backup target: {peer}"));
            if let Err(err) = source::check_tools() {
                log.line(err);
                return ExitCode::from(1);
            }
            home = match source::remote_home(&peer, &log) {
                Ok(home) => home,
                Err(err) => {
                    log.line(err);
                    return ExitCode::from(1);
                }
            };
            log.line(format!("remote home: {home}"));
            packages = match source::packages(&peer, &home, &log) {
                Ok(found) => found,
                Err(err) => {
                    log.line(err);
                    return ExitCode::from(1);
                }
            };
        }
    }
    if options.list {
        list(options.transport, &peer, &home, &options.apps, &packages, &log);
        return ExitCode::SUCCESS;
    }

    // One package covers the whole run; a pinned stamp uses its package only.
    let package = match &options.stamp {
        Some(stamp) => packages.iter().find(|item| &item.stamp == stamp).cloned(),
        None => packages.first().cloned(),
    };

    let mut plans: Vec<(App, Remote)> = Vec::new();
    for app in ORDER
        .into_iter()
        .filter(|candidate| options.apps.contains(candidate))
    {
        if let Some(package) = &package {
            plans.push((
                app,
                Remote::Package {
                    name: package.name.clone(),
                    stamp: package.stamp.clone(),
                },
            ));
            continue;
        }
        if options.transport == Transport::R2 {
            log.warn(format!(
                "no {} snapshot in the R2 package; skipping",
                app.label()
            ));
            continue;
        }
        let stamp = match &options.stamp {
            Some(stamp) => Some(stamp.clone()),
            None => match source::legacy_stamps(&peer, &home, app, &log) {
                Ok(stamps) => stamps.first().cloned(),
                Err(err) => {
                    // A failed listing is not "no snapshot": say so and keep going.
                    log.line(err);
                    continue;
                }
            },
        };
        match stamp {
            Some(stamp) => plans.push((
                app,
                Remote::Legacy {
                    dir: source::legacy_dir(&home, app, &stamp),
                    stamp,
                },
            )),
            None => log.warn(format!("no {} snapshot found; skipping {}", app.label(), app.label())),
        }
    }
    if plans.is_empty() {
        log.line("Nothing to restore. Run `skoopub backup restore --list` to see the snapshots.");
        return ExitCode::from(1);
    }

    // A snapshot already merged on this machine is skipped unless forced.
    plans.retain(|(app, _)| {
        let Some(marker) = app.restore_marker() else {
            return true;
        };
        if marker_path(marker).is_file() && !options.force.contains(app) {
            log.line(format!(
                "{} already restored - skipping (pass `--force {}` to repeat)",
                app.label(),
                app.dir_name()
            ));
            return false;
        }
        true
    });
    if plans.is_empty() {
        return ExitCode::SUCCESS;
    }

    if options.dry_run {
        for (app, remote) in &plans {
            log.line(format!(
                "DRYRUN would restore {} from {}",
                app.label(),
                describe(options.transport, remote, &peer, &config)
            ));
        }
        log.line("DRYRUN complete; nothing was changed");
        return ExitCode::SUCCESS;
    }

    let stamp = plans
        .iter()
        .map(|(_, remote)| match remote {
            Remote::Package { stamp, .. } | Remote::Legacy { stamp, .. } => stamp.clone(),
        })
        .max()
        .unwrap_or_else(|| snapshot_stamp(&local_stamp()));

    let firefox_state = if plans.iter().any(|(app, _)| *app == App::Firefox) {
        close_firefox()
    } else {
        None
    };
    let vicinae_running = !processes_named("vicinae-server.exe").is_empty();
    if vicinae_running && plans.iter().any(|(app, _)| *app == App::Vicinae) {
        log.line("stopping vicinae-server for a clean restore");
        for process in processes_named("vicinae-server.exe") {
            let _ = terminate(process.pid);
        }
        sleep(Duration::from_secs(2));
    }

    let stage = staging_root.join(format!("r{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage);
    if let Err(err) = fs::create_dir_all(&stage) {
        log.line(format!("could not create {}: {err}", stage.display()));
        relaunch_firefox(firefox_state);
        return ExitCode::from(1);
    }

    let mut failed: Vec<App> = Vec::new();
    let package_apps: Vec<App> = plans
        .iter()
        .filter(|(_, remote)| matches!(remote, Remote::Package { .. }))
        .map(|(app, _)| *app)
        .collect();
    match plans.iter().find_map(|(_, remote)| match remote {
        Remote::Package { name, .. } => Some(name.clone()),
        Remote::Legacy { .. } => None,
    }) {
        Some(name) => {
            let local = stage.join(&name);
            let label = format!("{name} download");
            let downloaded = match options.transport {
                Transport::R2 => cloudflare::download(
                    &config,
                    wrangler.as_ref().expect("R2 sets wrangler"),
                    &name,
                    &local,
                    &log,
                ),
                Transport::Tailscale => {
                    let file = source::package_file(&home, &name);
                    source::download(&peer, &file, &local, &label, &log)
                }
            };
            match downloaded
                .and_then(|()| source::extract_local(&local, &stage, &package_apps, &log))
            {
                Ok(()) => {}
                Err(err) if options.transport == Transport::R2 => {
                    log.line(format!("{err}; package restore incomplete"));
                    failed.extend(package_apps.iter().copied());
                }
                Err(err) => {
                    // No local zstd (first install): let the remote decompress
                    // each app folder instead of failing the restore.
                    log.line(format!("{err}; decompressing on the remote instead"));
                    let file = source::package_file(&home, &name);
                    let mut ok = true;
                    for app in &package_apps {
                        if let Err(err) = source::extract_remote(&peer, &file, &stage, *app, &log) {
                            log.line(err);
                            ok = false;
                            failed.push(*app);
                        }
                    }
                    if !ok {
                        log.line("package restore incomplete");
                    }
                }
            }
            let _ = fs::remove_file(&local);
        }
        None => {}
    }

    for (app, remote) in &plans {
        if let Remote::Legacy { dir, .. } = remote {
            if let Err(err) = source::download_legacy(&peer, dir, &stage, *app, &log) {
                log.line(err);
                failed.push(*app);
            }
        }
    }

    let merge = Merge {
        dry_run: false,
        no_backup: options.no_backup,
    };
    for (app, _) in &plans {
        if failed.contains(app) {
            continue;
        }
        match apps::restore(*app, &stage, &stamp, &merge, &log) {
            Ok(()) => {
                write_marker(*app, &log);
                log.line(format!("{} restore finished", app.label()));
            }
            Err(err) => {
                log.line(format!("{} restore failed: {err}", app.label()));
                failed.push(*app);
            }
        }
    }

    relaunch_firefox(firefox_state);
    if vicinae_running
        && !options.no_restart
        && plans.iter().any(|(app, _)| *app == App::Vicinae)
        && !failed.contains(&App::Vicinae)
    {
        restart_vicinae(&log);
    }

    if failed.is_empty() {
        let _ = fs::remove_dir_all(&stage);
    } else {
        log.line(format!(
            "staging kept for inspection: {}",
            stage.display()
        ));
    }
    let failed_mandatory = failed.iter().any(|app| options.fail_on.contains(app));
    log.line(format!(
        "restore finished: {} restored, {} failed",
        plans.len() - failed.len(),
        failed.len()
    ));
    if failed_mandatory {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn list(
    transport: Transport,
    peer: &str,
    home: &str,
    apps: &[App],
    packages: &[source::Package],
    log: &Log,
) {
    match packages.first() {
        Some(package) => log.line(format!(
            "Package        latest: {}  ({})",
            package.stamp, package.name
        )),
        None => log.line("Package        latest: (none)"),
    }
    if transport == Transport::R2 {
        // Wrangler has no object list; only the cached last stamp is known.
        log.line("R2             legacy folders are not used; pass `--stamp <stamp>` to pick another package.");
        return;
    }
    for app in apps {
        let stamps = source::legacy_stamps(peer, home, *app, log).unwrap_or_else(|err| {
            log.warn(err);
            Vec::new()
        });
        let latest = stamps.first().map(String::as_str).unwrap_or("(none)");
        log.line(format!("{:<14} latest: {latest}  (skoop-backups/{}", app.label(), app.dir_name()));
    }
    if packages.is_empty() {
        log.warn("No snapshot packages found; only the legacy per-app folders are listed.");
    }
}

fn describe(
    transport: Transport,
    remote: &Remote,
    peer: &str,
    config: &cloudflare::Config,
) -> String {
    match remote {
        Remote::Package { name, .. } => match transport {
            Transport::R2 => format!(
                "r2://{}/{}",
                config.bucket,
                cloudflare::object_key(&config.prefix, name)
            ),
            Transport::Tailscale => format!("{peer}:~/skoop-backups/{name}"),
        },
        Remote::Legacy { dir, .. } => format!("{peer}:{dir}"),
    }
}

fn local_appdata() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn write_marker(app: App, log: &Log) {
    let Some(name) = app.restore_marker() else {
        return;
    };
    let path = marker_path(name);
    if let Some(dir) = path.parent() {
        if let Err(err) = fs::create_dir_all(dir) {
            log.warn(format!("could not create {}: {err}", dir.display()));
        }
    }
    if let Err(err) = fs::write(&path, local_stamp()) {
        log.warn(format!(
            "could not write the restore marker {}: {err}",
            path.display()
        ));
    }
}

fn resolve_user(options: &Options, log: &Log) -> Option<String> {
    if let Some(user) = &options.user {
        let user = user.trim();
        if !user.is_empty() {
            return Some(user.to_string());
        }
    }
    if let Ok(user) = env::var("SKOOP_BACKUP_USER") {
        let user = user.trim();
        if !user.is_empty() {
            return Some(user.to_string());
        }
    }
    if let Ok(cached) = fs::read_to_string(backup_user_path(&markers_dir())) {
        if let Some(first) = cached.lines().next() {
            let first = first.trim();
            if !first.is_empty() {
                log.line(format!("SSH user from the cached backup-user file: {first}"));
                return Some(first.to_string());
            }
        }
    }
    if !std::io::stdin().is_terminal() {
        log.line("SSH user is required in a non-interactive shell. Re-run with `--user <username>`.");
        return None;
    }
    print!("SSH user for {}: ", options.target_host);
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return None;
    }
    let answer = answer.trim();
    if answer.is_empty() {
        log.line("SSH user cannot be empty.");
        return None;
    }
    let path = backup_user_path(&markers_dir());
    if let Some(dir) = path.parent() {
        if let Err(err) = fs::create_dir_all(dir) {
            log.warn(format!("could not create {}: {err}", dir.display()));
        }
    }
    if let Err(err) = fs::write(&path, answer) {
        log.warn(format!(
            "could not cache the SSH user in {}: {err}",
            path.display()
        ));
    }
    Some(answer.to_string())
}

struct FirefoxState {
    exe: Option<PathBuf>,
    was_running: bool,
}

/// Firefox locks its profile files; close it before the merge and reopen it after.
fn close_firefox() -> Option<FirefoxState> {
    let running = processes_named("firefox.exe");
    if running.is_empty() {
        return None;
    }
    let exe = running
        .iter()
        .map(|process| process.path.as_str())
        .find(|path| !path.is_empty())
        .map(PathBuf::from);
    println!("==> Closing Firefox for a clean profile restore");
    for process in &running {
        let _ = Command::new("taskkill")
            .arg("/PID")
            .arg(process.pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    if !wait_for_firefox_exit(Duration::from_secs(10)) {
        println!("    Firefox did not exit on its own - stopping the remaining processes.");
        for process in processes_named("firefox.exe") {
            let _ = terminate(process.pid);
        }
        let _ = wait_for_firefox_exit(Duration::from_secs(5));
    }
    Some(FirefoxState {
        exe,
        was_running: true,
    })
}

fn wait_for_firefox_exit(limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if processes_named("firefox.exe").is_empty() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        sleep(Duration::from_millis(500));
    }
}

fn relaunch_firefox(state: Option<FirefoxState>) {
    let Some(state) = state else { return };
    if !state.was_running {
        return;
    }
    let Some(exe) = state.exe else { return };
    match Command::new(&exe).spawn() {
        Ok(_) => println!("    Firefox relaunched after the profile restore"),
        Err(err) => println!("    could not relaunch Firefox ({}): {err}", exe.display()),
    }
}

fn restart_vicinae(log: &Log) {
    let Ok(exe) = env::current_exe() else {
        return;
    };
    match Command::new(exe)
        .args(["vicinae", "autostart"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) if status.success() => log.line("vicinae-server restarted"),
        Ok(_) => log.warn("could not restart vicinae-server; run `skoopub vicinae autostart`"),
        Err(err) => log.warn(format!("could not restart vicinae-server: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn the_restore_defaults_to_every_app_in_order() {
        let options = parse(&args(&[])).unwrap();
        assert_eq!(options.target_host, TARGET_HOST);
        assert_eq!(options.apps, ORDER.to_vec());
        assert!(!options.dry_run && !options.list && !options.no_backup);
    }

    #[test]
    fn apps_and_switches_parse_and_old_script_flag_is_ignored() {
        let options = parse(&args(&[
            "--script",
            "core/restore-backup.ps1",
            "--app",
            "firefox",
            "--app",
            "pear-desktop",
            "--stamp",
            "2026-12-02-000338",
            "--user",
            "keios",
            "--no-backup",
            "--no-restart",
            "--dry-run",
            "--force",
            "firefox",
            "--fail-on",
            "opencode",
        ]))
        .unwrap();
        assert_eq!(options.apps, vec![App::Firefox, App::Pear]);
        assert_eq!(options.stamp.as_deref(), Some("2026-12-02-000338"));
        assert_eq!(options.user.as_deref(), Some("keios"));
        assert!(options.no_backup && options.no_restart && options.dry_run);
        assert_eq!(options.force, vec![App::Firefox]);
        assert_eq!(options.fail_on, vec![App::OpenCode]);
    }

    #[test]
    fn bad_usage_is_an_error() {
        assert!(parse(&args(&["--bogus"])).is_err());
        assert!(parse(&args(&["--app", "bogus"])).is_err());
        assert!(parse(&args(&["--user"])).is_err());
    }

    #[test]
    fn the_transport_switch_parses() {
        assert_eq!(Options::default().transport, Transport::Tailscale);
        assert_eq!(
            parse(&args(&["--transport", "r2"])).unwrap().transport,
            Transport::R2
        );
        assert!(parse(&args(&["--transport", "ftp"])).is_err());
    }

    #[test]
    fn restore_order_puts_opencode_first() {
        let options = parse(&args(&["--app", "firefox", "--app", "opencode"])).unwrap();
        let ordered: Vec<App> = ORDER
            .into_iter()
            .filter(|app| options.apps.contains(app))
            .collect();
        assert_eq!(ordered, vec![App::OpenCode, App::Firefox]);
    }
}
