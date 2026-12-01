//! Flag parsing for `skoopub backup cleanup`. The PowerShell parameter block of
//! `core/cleanup-before-shutdown.ps1` is the spec, so every switch keeps its
//! meaning under a kebab-case name; the scheduled task passes `--user` and
//! `--max-age-minutes`, which is what the guard used to forward.

use std::path::PathBuf;

use crate::plans::LocalPaths;
use crate::Transport;

pub(crate) const HELP: &str = "\
skoopub backup cleanup - back up this machine's sign-ins, then wipe them

Usage:
  skoopub backup cleanup [options]

Options:
  --user <name>              SSH user on the backup machine (default: SKOOP_BACKUP_USER,
                             then %LOCALAPPDATA%\\skoop\\backup-user, then a prompt)
  --target-host <host>       tailnet machine that receives the snapshots (acer-ubuntu)
  --transport <tailscale|r2> where the package goes (default tailscale; r2 uses the
                             signed-in Wrangler CLI)
  --remote-path <path>       Firefox folder under the remote home (skoop-backups/firefox)
  --vicinae-remote-path <p>  Vicinae folder (skoop-backups/vicinae)
  --vicinae-data-dir <path>  local Vicinae data folder (%LOCALAPPDATA%\\vicinae)
  --atuin-remote-path <p>    Atuin folder (skoop-backups/atuin)
  --atuin-home <path>        local Atuin folder (%USERPROFILE%\\.atuin)
  --pear-remote-path <p>     Pear Desktop folder (skoop-backups/pear)
  --opencode-remote-path <p> OpenCode folder (skoop-backups/opencode)
  --ssh-remote-path <p>      SSH key folder (skoop-backups/ssh)
  --repos-remote-path <p>    repo-list folder (skoop-backups/repos)
  --backup-path <path>       extra file or folder, repeatable (staged as custom-<name>)
  --backup-remote-path <p>   remote folder for --backup-path (skoop-backups/custom)
  --staging-dir <path>       local staging root (%LOCALAPPDATA%\\skoop\\backup)
  --log-path <path>          log file (<staging-dir>\\cleanup-<stamp>.log)
  --no-vicinae               leave Vicinae alone (snapshot and wipe)
  --no-atuin                 skip the Atuin snapshot
  --no-pear                  leave Pear Desktop alone (snapshot and sign-out)
  --no-opencode              leave OpenCode alone (snapshot and credential wipe)
  --no-claude                skip the Claude Code snapshot (it is never signed out)
  --no-line                  leave LINE alone (snapshot and sign-out)
  --no-ssh                   leave ~/.ssh alone (snapshot and key wipe)
  --no-repos                 skip the registered repo list
  --wipe-storage-auth        also remove auth-like files under <root>\\scoop\\persist
  --skip-backup              do not upload (requires --force)
  --keep-firefox-logins      keep logins.json / key4.db after the backup
  --backup-only              upload and verify, then stop without wiping
  --dry-run                  print what would happen; copy, upload and delete nothing
  --force                    allow --skip-backup and ignore --max-age-minutes
  --max-age-minutes <n>      skip when the last cleanup is younger (0 = always run)
  --help                     show this help

Nothing is deleted until every remote copy has been verified; a failed upload
aborts before any wipe. Exit 0 on success, 1 when the backup or a wipe failed,
2 on bad usage.";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Options {
    pub(crate) user: Option<String>,
    pub(crate) target_host: String,
    pub(crate) transport: Transport,
    pub(crate) remote_path: String,
    pub(crate) vicinae_remote_path: String,
    pub(crate) vicinae_data_dir: PathBuf,
    pub(crate) atuin_remote_path: String,
    pub(crate) atuin_home: PathBuf,
    pub(crate) pear_remote_path: String,
    pub(crate) opencode_remote_path: String,
    pub(crate) ssh_remote_path: String,
    pub(crate) repos_remote_path: String,
    pub(crate) backup_paths: Vec<PathBuf>,
    pub(crate) backup_remote_path: String,
    pub(crate) staging_dir: Option<PathBuf>,
    pub(crate) log_path: Option<PathBuf>,
    pub(crate) no_vicinae: bool,
    pub(crate) no_atuin: bool,
    pub(crate) no_pear: bool,
    pub(crate) no_opencode: bool,
    pub(crate) no_claude: bool,
    pub(crate) no_line: bool,
    pub(crate) no_ssh: bool,
    pub(crate) no_repos: bool,
    pub(crate) wipe_storage_auth: bool,
    pub(crate) skip_backup: bool,
    pub(crate) keep_firefox_logins: bool,
    pub(crate) backup_only: bool,
    pub(crate) dry_run: bool,
    pub(crate) force: bool,
    pub(crate) max_age_minutes: u64,
}

impl Options {
    pub(crate) fn new() -> Self {
        let paths = LocalPaths::from_env();
        Self {
            user: None,
            target_host: "acer-ubuntu".into(),
            transport: Transport::Tailscale,
            remote_path: "skoop-backups/firefox".into(),
            vicinae_remote_path: "skoop-backups/vicinae".into(),
            vicinae_data_dir: paths.vicinae_dir(),
            atuin_remote_path: "skoop-backups/atuin".into(),
            atuin_home: paths.atuin_dir(),
            pear_remote_path: "skoop-backups/pear".into(),
            opencode_remote_path: "skoop-backups/opencode".into(),
            ssh_remote_path: "skoop-backups/ssh".into(),
            repos_remote_path: "skoop-backups/repos".into(),
            backup_paths: Vec::new(),
            backup_remote_path: "skoop-backups/custom".into(),
            staging_dir: None,
            log_path: None,
            no_vicinae: false,
            no_atuin: false,
            no_pear: false,
            no_opencode: false,
            no_claude: false,
            no_line: false,
            no_ssh: false,
            no_repos: false,
            wipe_storage_auth: false,
            skip_backup: false,
            keep_firefox_logins: false,
            backup_only: false,
            dry_run: false,
            force: false,
            max_age_minutes: 0,
        }
    }
}

pub(crate) fn parse(args: &[String]) -> Result<Options, String> {
    let mut options = Options::new();
    let mut index = 0usize;
    while index < args.len() {
        let flag = args[index].clone();
        match flag.as_str() {
            "--user" => options.user = Some(value(args, &mut index, &flag)?),
            "--target-host" => options.target_host = value(args, &mut index, &flag)?,
            "--transport" => {
                options.transport = Transport::parse(&value(args, &mut index, &flag)?)?
            }
            "--remote-path" => options.remote_path = value(args, &mut index, &flag)?,
            "--vicinae-remote-path" => {
                options.vicinae_remote_path = value(args, &mut index, &flag)?
            }
            "--vicinae-data-dir" => {
                options.vicinae_data_dir = PathBuf::from(value(args, &mut index, &flag)?)
            }
            "--atuin-remote-path" => options.atuin_remote_path = value(args, &mut index, &flag)?,
            "--atuin-home" => options.atuin_home = PathBuf::from(value(args, &mut index, &flag)?),
            "--pear-remote-path" => options.pear_remote_path = value(args, &mut index, &flag)?,
            "--opencode-remote-path" => {
                options.opencode_remote_path = value(args, &mut index, &flag)?
            }
            "--ssh-remote-path" => options.ssh_remote_path = value(args, &mut index, &flag)?,
            "--repos-remote-path" => options.repos_remote_path = value(args, &mut index, &flag)?,
            "--backup-path" => options
                .backup_paths
                .push(PathBuf::from(value(args, &mut index, &flag)?)),
            "--backup-remote-path" => options.backup_remote_path = value(args, &mut index, &flag)?,
            "--staging-dir" => {
                options.staging_dir = Some(PathBuf::from(value(args, &mut index, &flag)?))
            }
            "--log-path" => options.log_path = Some(PathBuf::from(value(args, &mut index, &flag)?)),
            "--no-vicinae" => options.no_vicinae = true,
            "--no-atuin" => options.no_atuin = true,
            "--no-pear" => options.no_pear = true,
            "--no-opencode" => options.no_opencode = true,
            "--no-claude" => options.no_claude = true,
            "--no-line" => options.no_line = true,
            "--no-ssh" => options.no_ssh = true,
            "--no-repos" => options.no_repos = true,
            "--wipe-storage-auth" => options.wipe_storage_auth = true,
            "--skip-backup" => options.skip_backup = true,
            "--keep-firefox-logins" => options.keep_firefox_logins = true,
            "--backup-only" => options.backup_only = true,
            "--dry-run" => options.dry_run = true,
            "--force" => options.force = true,
            "--max-age-minutes" => {
                let raw = value(args, &mut index, &flag)?;
                options.max_age_minutes = raw
                    .parse()
                    .map_err(|_| format!("`--max-age-minutes` needs a number, got `{raw}`"))?;
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub backup cleanup` (try `--help`)"
                ))
            }
        }
        index += 1;
    }
    Ok(options)
}

fn value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("`{flag}` needs a value"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn defaults_match_the_powershell_parameter_block() {
        let options = Options::new();
        assert_eq!(options.target_host, "acer-ubuntu");
        assert_eq!(options.remote_path, "skoop-backups/firefox");
        assert_eq!(options.vicinae_remote_path, "skoop-backups/vicinae");
        assert_eq!(options.atuin_remote_path, "skoop-backups/atuin");
        assert_eq!(options.pear_remote_path, "skoop-backups/pear");
        assert_eq!(options.opencode_remote_path, "skoop-backups/opencode");
        assert_eq!(options.ssh_remote_path, "skoop-backups/ssh");
        assert_eq!(options.repos_remote_path, "skoop-backups/repos");
        assert_eq!(options.backup_remote_path, "skoop-backups/custom");
        assert!(options.vicinae_data_dir.ends_with("vicinae"));
        assert!(options.atuin_home.ends_with(".atuin"));
        assert!(options.backup_paths.is_empty());
        assert!(!options.no_vicinae && !options.no_atuin && !options.no_pear);
        assert!(!options.no_opencode && !options.no_ssh && !options.no_repos);
        assert!(!options.no_claude && !options.no_line);
        assert!(!options.wipe_storage_auth && !options.backup_only);
        assert!(!options.dry_run && !options.force && !options.skip_backup);
        assert_eq!(options.max_age_minutes, 0);
    }

    #[test]
    fn the_task_flags_parse_like_the_guard() {
        let options = parse(&args(&[
            "--user",
            "keios",
            "--max-age-minutes",
            "10",
            "--force",
        ]))
        .unwrap();
        assert_eq!(options.user.as_deref(), Some("keios"));
        assert_eq!(options.max_age_minutes, 10);
        assert!(options.force);
    }

    #[test]
    fn switches_and_repeatable_paths_are_independent() {
        let options = parse(&args(&[
            "--no-ssh",
            "--no-repos",
            "--wipe-storage-auth",
            "--backup-only",
            "--dry-run",
            "--keep-firefox-logins",
            "--backup-path",
            "C:\\one",
            "--backup-path",
            "C:\\two",
            "--staging-dir",
            "D:\\stage",
            "--log-path",
            "D:\\stage\\run.log",
            "--target-host",
            "peer",
        ]))
        .unwrap();
        assert!(options.no_ssh && options.no_repos && options.wipe_storage_auth);
        assert!(options.backup_only && options.dry_run && options.keep_firefox_logins);
        assert_eq!(
            options.backup_paths,
            vec![PathBuf::from("C:\\one"), PathBuf::from("C:\\two")]
        );
        assert_eq!(options.staging_dir, Some(PathBuf::from("D:\\stage")));
        assert_eq!(options.log_path, Some(PathBuf::from("D:\\stage\\run.log")));
        assert_eq!(options.target_host, "peer");
        assert!(!options.no_vicinae && !options.no_atuin && !options.no_pear);
        assert!(!options.no_opencode && !options.skip_backup);
    }

    #[test]
    fn bad_usage_is_an_error() {
        assert!(parse(&args(&["--bogus"])).is_err());
        assert!(parse(&args(&["--user"])).is_err());
        assert!(parse(&args(&["--max-age-minutes", "soon"])).is_err());
        assert!(parse(&args(&["--backup-path"])).is_err());
    }

    #[test]
    fn the_transport_switch_parses() {
        assert_eq!(Options::new().transport, Transport::Tailscale);
        assert_eq!(
            parse(&args(&["--transport", "r2"])).unwrap().transport,
            Transport::R2
        );
        assert!(parse(&args(&["--transport", "ftp"])).is_err());
    }
}
