//! Backup/restore logic ported from `core/cleanup-before-shutdown.ps1` and
//! `core/restore-backup.ps1`: the seven snapshot layouts, their staging and
//! restore path plans, newest-stamp selection, marker names and the ssh/tar
//! transfer command strings. `plan`/`newest` are pure; `cleanup` is the native
//! shutdown backup + sign-in wipe; `restore` runs the PowerShell snapshot copy
//! per app with the markers and the Firefox close.

mod cleanup;
mod cloudflare;
mod plans;
mod remote;
mod restore;

pub use plans::{
    backup_path, firefox_profile_dirs, opencode_paths_from_debug, pear_roots, pear_targets,
    ssh_key_name, ExcludeRules, LocalPaths, OpenCodePaths, RestorePlan, RestoreSpec, SnapshotPlan,
    SourceSpec, ATUIN_PURGE_FILES, FIREFOX_BACKUP_EXCLUDES, FIREFOX_DOWNLOAD_EXCLUDES,
    FIREFOX_PROFILE_REQUIRED, FIREFOX_RESTORE_EXCLUDES, OPENCODE_CONFIG_EXCLUDES,
    OPENCODE_STATE_EXCLUDES, PEAR_APPS, PEAR_EXCLUDES, PEAR_PURGE_FILES, PEAR_REQUIRED_IF_PRESENT,
    PEAR_SCOPES, SSH_EXCLUDES, SSH_INCLUDE_PATTERNS, VICINAE_EXCLUDES,
    VICINAE_MASTER_KEY_CREDENTIAL,
};
pub use remote::{remote_snapshot_dir, scp_fallback_command, ssh_tar_command, Direction};

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Where a backup package travels. `Tailscale` is the ssh/scp path to
/// `acer-ubuntu`; `R2` uses the signed-in Wrangler CLI against Cloudflare R2.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum Transport {
    #[default]
    Tailscale,
    R2,
}

impl Transport {
    /// `auto` keeps the ssh path; R2 must be asked for, because it needs a
    /// `wrangler login` that a shutdown cleanup cannot perform.
    pub fn parse(value: &str) -> Result<Transport, String> {
        match value.to_ascii_lowercase().as_str() {
            "tailscale" | "ssh" | "auto" => Ok(Transport::Tailscale),
            "r2" | "cloudflare" => Ok(Transport::R2),
            other => Err(format!(
                "unknown transport `{other}` (expected tailscale, r2 or auto)"
            )),
        }
    }
}

/// The eight independently timestamped snapshots, in restore order.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum App {
    Firefox,
    Vicinae,
    Atuin,
    Pear,
    OpenCode,
    Ssh,
    Repos,
    Claude,
}

impl App {
    pub const ALL: [App; 8] = [
        App::Firefox,
        App::Vicinae,
        App::Atuin,
        App::Pear,
        App::OpenCode,
        App::Ssh,
        App::Repos,
        App::Claude,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "firefox" => Some(App::Firefox),
            "vicinae" => Some(App::Vicinae),
            "atuin" => Some(App::Atuin),
            "pear" | "pear-desktop" => Some(App::Pear),
            "opencode" => Some(App::OpenCode),
            "ssh" => Some(App::Ssh),
            "repos" => Some(App::Repos),
            "claude" => Some(App::Claude),
            _ => None,
        }
    }

    /// The folder name under `skoop-backups/` and inside `<stamp>/`.
    pub fn dir_name(self) -> &'static str {
        match self {
            App::Firefox => "firefox",
            App::Vicinae => "vicinae",
            App::Atuin => "atuin",
            App::Pear => "pear",
            App::OpenCode => "opencode",
            App::Ssh => "ssh",
            App::Repos => "repos",
            App::Claude => "claude",
        }
    }

    /// The `-List` label in restore-backup.ps1.
    pub fn label(self) -> &'static str {
        match self {
            App::Firefox => "Firefox",
            App::Vicinae => "Vicinae",
            App::Atuin => "Atuin",
            App::Pear => "Pear Desktop",
            App::OpenCode => "OpenCode",
            App::Ssh => "SSH key",
            App::Repos => "Repos list",
            App::Claude => "Claude Code",
        }
    }

    /// `skoop-backups/<app>/<stamp>/<app>` relative to the home directory.
    pub fn snapshot_rel_path(self, stamp: &str) -> PathBuf {
        let app = self.dir_name();
        Path::new("skoop-backups").join(app).join(stamp).join(app)
    }

    /// The once-per-machine marker this app uses, if any (repos has none).
    pub fn restore_marker(self) -> Option<&'static str> {
        match self {
            App::Firefox => Some(FIREFOX_RESTORE_DONE),
            App::Atuin => Some(ATUIN_RESTORE_DONE),
            App::Ssh => Some(SSH_RESTORE_DONE),
            App::OpenCode => Some(OPENCODE_RESTORE_DONE),
            App::Vicinae => Some(VICINAE_RESTORE_ON_CONNECT_DONE),
            App::Pear => Some(PEAR_RESTORE_ON_CONNECT_DONE),
            App::Repos | App::Claude => None,
        }
    }
}

/// Snapshot folder name validation. The scripts create `yyyy-MM-dd-HHmmss`
/// (`Get-Date -Format`, matched by `Get-LatestStamps`) and use the compact
/// `yyyyMMdd-HHmmss` for `.bak.<stamp>`; both are accepted here.
pub mod stamp {
    fn digits(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
    }

    fn num(s: &str) -> u32 {
        s.parse().unwrap_or(0)
    }

    fn valid_time(hh: &str, mm: &str, ss: &str) -> bool {
        digits(hh) && digits(mm) && digits(ss) && num(hh) <= 23 && num(mm) <= 59 && num(ss) <= 59
    }

    fn valid_date(yyyy: &str, mm: &str, dd: &str) -> bool {
        digits(yyyy)
            && digits(mm)
            && digits(dd)
            && (1..=12).contains(&num(mm))
            && (1..=31).contains(&num(dd))
    }

    pub fn is_valid(name: &str) -> bool {
        let b = name.as_bytes();
        if name.len() == 17 && b[4] == b'-' && b[7] == b'-' && b[10] == b'-' {
            return valid_date(&name[0..4], &name[5..7], &name[8..10])
                && valid_time(&name[11..13], &name[13..15], &name[15..17]);
        }
        if name.len() == 15 && b[8] == b'-' {
            return valid_date(&name[0..4], &name[4..6], &name[6..8])
                && valid_time(&name[9..11], &name[11..13], &name[13..15]);
        }
        false
    }

    /// The `.bak.<suffix>` form the restore script writes with
    /// `Get-Date -Format 'yyyyMMdd-HHmmss'`.
    pub fn backup_suffix(stamp: &str) -> String {
        if stamp.len() == 17 && is_valid(stamp) {
            format!(
                "{}{}{}-{}",
                &stamp[0..4],
                &stamp[5..7],
                &stamp[8..10],
                &stamp[11..]
            )
        } else {
            stamp.to_string()
        }
    }
}

/// Lexicographic maximum of timestamp-named directories under
/// `<base>/<app>/`, the local equivalent of `Get-LatestStamps`.
pub fn newest_stamp(base: &Path, app: App) -> Option<String> {
    fs::read_dir(base.join(app.dir_name()))
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| stamp::is_valid(name))
        .max()
}

pub const FIREFOX_RESTORE_DONE: &str = "firefox-restore.done";
pub const ATUIN_RESTORE_DONE: &str = "atuin-restore.done";
pub const SSH_RESTORE_DONE: &str = "ssh-restore.done";
pub const OPENCODE_RESTORE_DONE: &str = "opencode-restore.done";
pub const VICINAE_RESTORE_ON_CONNECT_DONE: &str = "vicinae-restore-on-connect.done";
pub const PEAR_RESTORE_ON_CONNECT_DONE: &str = "pear-restore-on-connect.done";

/// `%LOCALAPPDATA%\skoop`, with a portable fallback so `plan` works off Windows.
pub fn markers_dir() -> PathBuf {
    let local_appdata: PathBuf = env::var_os("LOCALAPPDATA")
        .or_else(|| {
            env::var_os("HOME").map(|home| {
                let mut p = PathBuf::from(home);
                p.push(".local/share");
                p.into_os_string()
            })
        })
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir);
    local_appdata.join("skoop")
}

pub fn marker_path(name: &str) -> PathBuf {
    marker_path_in(&markers_dir(), name)
}

pub fn marker_path_in(base: &Path, name: &str) -> PathBuf {
    base.join(name)
}

/// Pure path helper for a cached SSH user (`%LOCALAPPDATA%\skoop\backup-user`).
pub fn backup_user_path(base: &Path) -> PathBuf {
    base.join("backup-user")
}

const HELP: &str = "\
skoopub backup - snapshot planning, the shutdown cleanup and the restore

Usage: skoopub backup <command> [app|all]

Commands:
  plan [app|all]   print staged sources and restore destinations
  newest <app>     print the newest snapshot stamp under ~/skoop-backups
  cleanup          back up Firefox/Vicinae/Atuin/Pear/OpenCode/SSH/repos and wipe
                   local sign-ins (see `skoopub backup cleanup --help`)
  claude           back up Claude Code data only, now or on a schedule
                   (see `skoopub backup claude --help`)
  line             back up LINE desktop chat data only (nothing is removed)
  shutdown-hook    register the shutdown cleanup task (see
                   `skoopub backup shutdown-hook --help`)
  restore          download the snapshot package and merge it back with the\r
                   restore markers (see `skoopub backup restore --help`)
  --help           show this help

Apps: firefox vicinae atuin pear opencode ssh repos claude";

fn code(n: u8) -> ExitCode {
    ExitCode::from(n)
}

fn apps_from_args(args: &[String]) -> Result<Vec<App>, String> {
    if args.is_empty() || args.iter().any(|a| a == "all") {
        return Ok(App::ALL.to_vec());
    }
    args.iter()
        .map(|name| {
            App::parse(name).ok_or_else(|| format!("unknown app: {name} (expected firefox, vicinae, atuin, pear, opencode, ssh, repos, claude)"))
        })
        .collect()
}

pub(crate) fn read_firefox_profiles(paths: &LocalPaths) -> Vec<PathBuf> {
    let base = paths.firefox_base();
    match fs::read_to_string(base.join("profiles.ini")) {
        Ok(text) => firefox_profile_dirs(&text, &base),
        Err(_) => Vec::new(),
    }
}

fn print_plan(apps: &[App]) {
    let paths = LocalPaths::from_env();
    let profiles = read_firefox_profiles(&paths);
    // No clock here: the runtime stamps the snapshot when it actually runs.
    let stamp = "<stamp>";
    for app in apps {
        let snapshot = app.snapshot_plan(&paths, stamp, &profiles);
        println!(
            "{} snapshot: skoop-backups/{}/{stamp}/{}",
            app.label(),
            app.dir_name(),
            app.dir_name()
        );
        for source in &snapshot.sources {
            let note = if source.optional { " (optional)" } else { "" };
            println!(
                "  + {} -> {}{}",
                source.from.to_string_lossy(),
                source.to.to_string_lossy(),
                note
            );
        }
        let required = snapshot
            .required
            .iter()
            .map(|p| p.to_string_lossy())
            .collect::<Vec<_>>()
            .join(", ");
        println!("  required: {required}  min files: {}", snapshot.min_files);

        let restore = app.restore_plan(&paths, stamp);
        println!("{} restore:", app.label());
        for entry in &restore.entries {
            let note = if entry.backup { " (bak)" } else { "" };
            println!(
                "  + {} -> {}{}",
                entry.from.to_string_lossy(),
                entry.to.to_string_lossy(),
                note
            );
        }
        if let Some(marker) = app.restore_marker() {
            println!("  marker: {}", marker_path(marker).to_string_lossy());
        }
    }
}

/// `0` ok, `1` a check failed (no snapshot), `2` bad usage.
pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let Some(command) = args.first().map(String::as_str) else {
        eprintln!("{HELP}");
        return Ok(code(2));
    };
    match command {
        "--help" | "-h" | "help" => {
            println!("{HELP}");
            Ok(code(0))
        }
        "plan" => {
            let apps = apps_from_args(&args[1..])?;
            print_plan(&apps);
            Ok(code(0))
        }
        "newest" => {
            let Some(name) = args.get(1) else {
                eprintln!("skoopub backup: newest needs an app name\n{HELP}");
                return Ok(code(2));
            };
            let Some(app) = App::parse(name) else {
                return Err(format!("unknown app: {name} (expected firefox, vicinae, atuin, pear, opencode, ssh, repos, claude)"));
            };
            let base = LocalPaths::from_env().home.join("skoop-backups");
            match newest_stamp(&base, app) {
                Some(found) => {
                    println!("{found}");
                    Ok(code(0))
                }
                None => {
                    println!("{} latest: (none)", app.label());
                    Ok(code(1))
                }
            }
        }
        "restore" => restore::run(&args[1..]),
        "cleanup" => cleanup::run(&args[1..]),
        "claude" => cleanup::claude::run(&args[1..]),
        "line" => cleanup::line::run(&args[1..]),
        "shutdown-hook" => cleanup::shutdown::run(&args[1..]),
        other => {
            eprintln!("skoopub backup: unknown command '{other}'\n{HELP}");
            Ok(code(2))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_parses_known_names() {
        assert_eq!(Transport::parse("tailscale").unwrap(), Transport::Tailscale);
        assert_eq!(Transport::parse("ssh").unwrap(), Transport::Tailscale);
        assert_eq!(Transport::parse("auto").unwrap(), Transport::Tailscale);
        assert_eq!(Transport::parse("r2").unwrap(), Transport::R2);
        assert_eq!(Transport::parse("Cloudflare").unwrap(), Transport::R2);
        assert!(Transport::parse("ftp").is_err());
    }
    use std::fs;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-backup-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn app_names_labels_and_markers() {
        assert_eq!(App::ALL.len(), 8);
        for app in App::ALL {
            assert_eq!(App::parse(app.dir_name()), Some(app));
        }
        assert_eq!(App::parse("Pear-Desktop"), Some(App::Pear));
        assert_eq!(App::parse("nope"), None);
        assert_eq!(App::Firefox.label(), "Firefox");
        assert_eq!(App::Ssh.label(), "SSH key");
        assert_eq!(App::Repos.restore_marker(), None);
        assert_eq!(
            App::Vicinae.restore_marker(),
            Some(VICINAE_RESTORE_ON_CONNECT_DONE)
        );
        assert_eq!(
            App::Pear.restore_marker(),
            Some(PEAR_RESTORE_ON_CONNECT_DONE)
        );
    }

    #[test]
    fn newest_stamp_ignores_files_and_malformed_or_impossible_names() {
        let base = scratch("stamps");
        let dir = base.join("firefox");
        fs::create_dir_all(&dir).unwrap();
        for name in [
            "2026-11-28-235959",
            "2026-11-29-120000",
            "2026-11-27-000000",
            "20261130-010101",
            "latest",
            "2026-11-29_120000",
            "2026-13-99-999999",
            "2026-11-30-246000",
        ] {
            fs::create_dir(dir.join(name)).unwrap();
        }
        fs::write(dir.join("2027-01-01-000000"), b"not a dir").unwrap();
        assert_eq!(
            newest_stamp(&base, App::Firefox),
            Some("20261130-010101".into())
        );
        assert_eq!(newest_stamp(&base, App::Ssh), None);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn dash_format_wins_when_only_dashed_dirs_exist() {
        let base = scratch("dashed");
        let dir = base.join("atuin");
        fs::create_dir_all(&dir).unwrap();
        for name in ["2026-01-02-030405", "2026-01-01-000000", "notes"] {
            fs::create_dir(dir.join(name)).unwrap();
        }
        assert_eq!(
            newest_stamp(&base, App::Atuin),
            Some("2026-01-02-030405".into())
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn stamp_validation_and_backup_suffix() {
        assert!(stamp::is_valid("2026-11-29-120000"));
        assert!(stamp::is_valid("20261129-120000"));
        assert!(!stamp::is_valid("2026-1-29-120000"));
        assert!(!stamp::is_valid("2026-11-29T120000"));
        assert!(!stamp::is_valid("2026-00-29-120000"));
        assert!(!stamp::is_valid("2026-11-29-240000"));
        assert_eq!(stamp::backup_suffix("2026-11-29-120000"), "20261129-120000");
        assert_eq!(stamp::backup_suffix("20261129-120000"), "20261129-120000");
    }

    #[test]
    fn marker_paths_use_the_given_base() {
        let base = Path::new("/localappdata/skoop");
        assert_eq!(
            marker_path_in(base, FIREFOX_RESTORE_DONE),
            PathBuf::from("/localappdata/skoop/firefox-restore.done")
        );
        assert_eq!(
            marker_path_in(base, VICINAE_RESTORE_ON_CONNECT_DONE)
                .file_name()
                .unwrap(),
            "vicinae-restore-on-connect.done"
        );
        assert_eq!(
            backup_user_path(base),
            PathBuf::from("/localappdata/skoop/backup-user")
        );
        assert_eq!(markers_dir().file_name().unwrap(), "skoop");
    }

    #[test]
    fn run_help_and_bad_usage_exit_codes() {
        assert_eq!(run(&["--help".into()]).unwrap(), code(0));
        assert_eq!(run(&["help".into()]).unwrap(), code(0));
        assert_eq!(run(&[]).unwrap(), code(2));
        assert_eq!(run(&["bogus".into()]).unwrap(), code(2));
        assert_eq!(run(&["newest".into()]).unwrap(), code(2));
        assert!(run(&["newest".into(), "bogus".into()]).is_err());
        assert!(run(&["plan".into(), "bogus".into()]).is_err());
        assert_eq!(run(&["plan".into(), "ssh".into()]).unwrap(), code(0));
        assert_eq!(run(&["plan".into()]).unwrap(), code(0));
    }
}
