//! The local half: copy each snapshot's sources into a staging folder, with the
//! crate's exclude rules and the script's required-file checks. A locked file is
//! a warning (the profile is verified afterwards); a missing required file is an
//! error, because the wipe that follows depends on the copy.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use skoopub_core::{find_program, path_dirs};
use skoopub_windows::{credential_read, processes_named, terminate};

use super::json;
use super::Log;
use crate::plans::{
    opencode_paths_from_debug, pear_roots, ExcludeRules, LocalPaths, OpenCodePaths, SnapshotPlan,
    SourceSpec, FIREFOX_PROFILE_REQUIRED, OPENCODE_CONFIG_EXCLUDES, OPENCODE_DATA_EXCLUDES,
    OPENCODE_STATE_EXCLUDES,
    LINE_EXCLUDES, PEAR_EXCLUDES, PEAR_REQUIRED_IF_PRESENT, VICINAE_EXCLUDES,
    VICINAE_MASTER_KEY_CREDENTIAL,
};

pub(crate) fn ensure_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|err| format!("could not create {}: {err}", path.display()))
}

/// `Ok(0)` means the folder is empty; `Err` means it (or a subfolder) could not
/// be read, so an unreadable snapshot is never counted as "nothing to save".
pub(crate) fn count_files(root: &Path) -> Result<usize, String> {
    let entries =
        fs::read_dir(root).map_err(|err| format!("could not read {}: {err}", root.display()))?;
    let mut count = 0;
    for entry in entries {
        let entry = entry.map_err(|err| format!("could not read {}: {err}", root.display()))?;
        let path = entry.path();
        if path.is_dir() {
            count += count_files(&path)?;
        } else if path.is_file() {
            count += 1;
        }
    }
    Ok(count)
}

pub(crate) fn dir_size(root: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(root) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total += dir_size(&path);
        } else if let Ok(meta) = entry.metadata() {
            total += meta.len();
        }
    }
    total
}

/// Recursive copy honouring `/XD` / `/XF`: an excluded folder is skipped whole,
/// a skipped file is a warning. Mirrors robocopy `/R:1 /W:1`, which kept going
/// past a file another process had open.
pub(crate) fn copy_tree(from: &Path, to: &Path, rules: ExcludeRules, log: &Log) {
    if let Err(err) = fs::create_dir_all(to) {
        log.warn(format!("could not create {}: {err}", to.display()));
        return;
    }
    let Ok(entries) = fs::read_dir(from) else {
        log.warn(format!("could not read {}", from.display()));
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        if path.is_dir() {
            if !rules.excludes_dir(&name) {
                copy_tree(&path, &to.join(&name), rules, log);
            }
        } else if rules.selects_file(&name) {
            if let Err(err) = fs::copy(&path, to.join(&name)) {
                log.warn(format!("skipped {}: {err}", path.display()));
            }
        }
    }
}

/// One file or folder copied to an exact destination path (`-BackupPath`).
pub(crate) fn copy_entry(from: &Path, to: &Path, log: &Log) {
    if from.is_dir() {
        copy_tree(from, to, ExcludeRules::default(), log);
        return;
    }
    if let Some(parent) = to.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(err) = fs::copy(from, to) {
        log.warn(format!("skipped {}: {err}", from.display()));
    }
}

/// Copy one plan source into the staging root. `credential:` pseudo-sources
/// (`vicinae-master-key`, `opencode auth export`) are staged by their own
/// function, not from a file.
fn copy_source(spec: &SourceSpec, dest_root: &Path, log: &Log) -> Option<PathBuf> {
    if spec.from.to_string_lossy().starts_with("credential:") {
        return None;
    }
    let target = if spec.to == Path::new(".") {
        dest_root.to_path_buf()
    } else {
        dest_root.join(&spec.to)
    };
    if !spec.from.exists() {
        if !spec.optional {
            log.line(format!("not found: {}", spec.from.display()));
        }
        return None;
    }
    if spec.tree {
        log.line(format!("staging: {}", spec.from.display()));
        copy_tree(&spec.from, &target, spec.excludes, log);
    } else {
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(err) = fs::copy(&spec.from, &target) {
            log.warn(format!("skipped {}: {err}", spec.from.display()));
            return None;
        }
    }
    Some(target)
}

/// Firefox profiles must carry `prefs.js` and `places.sqlite`; the login wipe
/// below runs on the profiles that were copied.
pub(crate) fn firefox(plan: &SnapshotPlan, dest: &Path, log: &Log) -> Result<(), String> {
    for spec in &plan.sources {
        copy_source(spec, dest, log);
    }
    for spec in plan.sources.iter().filter(|spec| spec.tree) {
        let target = dest.join(&spec.to);
        for required in FIREFOX_PROFILE_REQUIRED {
            if !target.join(required).is_file() {
                return Err(format!(
                    "Backup verification failed for {}: missing {required}",
                    spec.from.display()
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn vicinae(source: &Path, dest: &Path, log: &Log) -> bool {
    if !source.is_dir() {
        log.line(format!(
            "Vicinae data folder not found, skipping: {}",
            source.display()
        ));
        return false;
    }
    ensure_dir(dest).ok();
    for name in ["config", "data", "state"] {
        let sub = source.join(name);
        if !sub.is_dir() {
            continue;
        }
        log.line(format!("staging vicinae/{name}"));
        copy_tree(&sub, &dest.join(name), VICINAE_EXCLUDES, log);
    }
    // QKeychain keeps the master key in Credential Manager, not in the folders;
    // the encrypted databases are unreadable without it.
    match credential_read(VICINAE_MASTER_KEY_CREDENTIAL) {
        Some(key) => {
            let key_dir = dest.join("keychain");
            if ensure_dir(&key_dir).is_ok()
                && fs::write(key_dir.join(VICINAE_MASTER_KEY_CREDENTIAL), &key).is_ok()
            {
                log.line(format!(
                    "staging vicinae/keychain/{VICINAE_MASTER_KEY_CREDENTIAL} ({} bytes)",
                    key.len()
                ));
            } else {
                log.warn("could not stage the Vicinae master key");
            }
        }
        None => log.line("Vicinae master key not in Windows Credential Manager; nothing to stage"),
    }
    match count_files(dest) {
        Ok(0) => {
            log.line("Vicinae data had no files to back up; no snapshot will be uploaded");
            false
        }
        Ok(_) => true,
        Err(err) => {
            log.warn(err);
            false
        }
    }
}

pub(crate) fn atuin(home: &Path, dest: &Path, log: &Log) -> bool {
    if !home.is_dir() {
        log.line(format!(
            "Atuin data folder not found, skipping: {}",
            home.display()
        ));
        return false;
    }
    ensure_dir(dest).ok();
    for name in ["config.toml", "server.toml"] {
        let file = home.join(name);
        if file.is_file() {
            let _ = fs::copy(&file, dest.join(name));
            log.line(format!("staging atuin/{name}"));
        }
    }
    let data = home.join("data");
    if data.is_dir() {
        log.line("staging atuin/data (history/records/meta databases + key)");
        // The SQLite -wal/-shm sidecars are copied too: with the .db files they
        // form a consistent snapshot while no shell is writing.
        copy_tree(&data, &dest.join("data"), ExcludeRules::default(), log);
    }
    if !dest.join("data").join("history.db").is_file() {
        log.line("Atuin history.db not found in staging; no snapshot will be uploaded");
        return false;
    }
    true
}

/// Pear Desktop (Electron) keeps the signed-in userData in `Network/Cookies`
/// and `Local State` inside both scopes and both product names. Chromium locks
/// the cookie database while it runs, so the app is stopped first.
pub(crate) fn pear(paths: &LocalPaths, dest: &Path, log: &Log) -> Result<bool, String> {
    let roots: Vec<(PathBuf, PathBuf)> = pear_roots(paths)
        .into_iter()
        .filter(|(_, target)| target.is_dir())
        .collect();
    if roots.is_empty() {
        log.line("Pear Desktop user data not found, skipping");
        return Ok(false);
    }

    let running: Vec<_> = ["YouTube Music.exe", "Pear Desktop.exe"]
        .iter()
        .flat_map(|name| processes_named(name))
        .collect();
    if !running.is_empty() {
        log.line("stopping Pear Desktop so its cookie database can be backed up");
        for process in running {
            terminate(process.pid);
        }
        sleep(Duration::from_secs(2));
    }

    ensure_dir(dest)?;
    let mut copied = 0;
    for (relative, source) in roots {
        let target = dest.join(&relative);
        log.line(format!("staging pear/{}", relative.display()));
        copy_tree(&source, &target, PEAR_EXCLUDES, log);
        // A cookie database present at the source must reach the snapshot, or
        // the sign-out below would destroy a login that was not saved.
        for required in PEAR_REQUIRED_IF_PRESENT {
            if source.join(required).exists() && !target.join(required).exists() {
                return Err(format!(
                    "Pear Desktop backup is missing {required} from {} (is the app still running?)",
                    source.display()
                ));
            }
        }
        match count_files(&target)? {
            0 => {
                log.line(format!(
                    "Pear Desktop data at {} had no files to back up",
                    source.display()
                ));
                continue;
            }
            _ => copied += 1,
        }
    }
    Ok(copied > 0)
}

fn command_stdout(exe: &Path, args: &[&str]) -> String {
    match Command::new(exe).args(args).output() {
        Ok(output) => String::from_utf8_lossy(&output.stdout).to_string(),
        Err(_) => String::new(),
    }
}

/// `opencode auth list --format json` reports one entry per integration with a
/// `connections` array; any connection means stored credentials exist. `None`
/// means the output could not be read, which is not the same as "no credentials":
/// the wipe that follows would destroy them without a backup.
pub(crate) fn credentials_state(list_json: &str) -> Option<bool> {
    let value = json::parse(list_json).ok()?;
    let items = value.as_array()?;
    Some(items.iter().any(|item| {
        item.get("connections")
            .and_then(json::Json::as_array)
            .map(|connections| !connections.is_empty())
            .unwrap_or(false)
    }))
}

/// `opencode auth export` into `auth/export.json`, retrying with `--standalone`
/// because the background service may already be gone during shutdown.
fn export_auth(cli: Option<&Path>, auth_dir: &Path, log: &Log) -> Result<bool, String> {
    let Some(exe) = cli else {
        log.line("opencode CLI not found - skipping credential export");
        return Ok(false);
    };
    match credentials_state(&command_stdout(exe, &["auth", "list", "--format", "json"])) {
        Some(true) => {}
        Some(false) => {
            log.line("opencode has no stored credentials - skipping credential export");
            return Ok(false);
        }
        None => {
            return Err(
                "could not read `opencode auth list`; refusing to remove credentials without a verified backup."
                    .to_string(),
            )
        }
    }
    let file = auth_dir.join("export.json");
    for standalone in [false, true] {
        let _ = fs::remove_file(&file);
        let Ok(created) = fs::File::create(&file) else {
            continue;
        };
        let mut command = Command::new(exe);
        if standalone {
            command.arg("--standalone");
        }
        let status = command
            .args(["auth", "export"])
            .stdout(Stdio::from(created))
            .stderr(Stdio::null())
            .status();
        if matches!(status, Ok(status) if status.success()) {
            let size = fs::metadata(&file).map(|meta| meta.len()).unwrap_or(0);
            if size > 0 {
                // Never log the contents: this file holds the access token.
                log.line("staged opencode/auth/export.json");
                return Ok(true);
            }
        }
    }
    Err(
        "opencode auth export failed; refusing to remove credentials without a verified backup."
            .to_string(),
    )
}

pub(crate) fn opencode(paths: &LocalPaths, dest: &Path, log: &Log) -> Result<bool, String> {
    let defaults = paths.opencode();
    let cli = find_program("opencode", &path_dirs());
    let resolved: OpenCodePaths = match &cli {
        Some(exe) => {
            opencode_paths_from_debug(&command_stdout(exe, &["debug", "paths"]), &defaults)
        }
        None => defaults.clone(),
    };

    let mut copied = false;
    for (name, source, rules) in [
        ("config", resolved.config.clone(), OPENCODE_CONFIG_EXCLUDES),
        ("state", resolved.state.clone(), OPENCODE_STATE_EXCLUDES),
        // The session database lives here, not in config/state.
        ("data", resolved.data.clone(), OPENCODE_DATA_EXCLUDES),
    ] {
        if !source.is_dir() {
            continue;
        }
        log.line(format!("staging opencode/{name}"));
        let target = dest.join(name);
        ensure_dir(&target)?;
        copy_tree(&source, &target, rules, log);
        if count_files(&target)? > 0 {
            copied = true;
        }
    }

    let auth_dir = dest.join("auth");
    ensure_dir(&auth_dir)?;
    if export_auth(cli.as_deref(), &auth_dir, log)? {
        copied = true;
    }

    // v1 builds kept auth.json under config/data instead of the current database.
    for (name, path) in [
        ("config-auth.json", resolved.config.join("auth.json")),
        ("data-auth.json", resolved.data.join("auth.json")),
        (
            "localappdata-auth.json",
            resolved.local_appdata.join("auth.json"),
        ),
    ] {
        if path.is_file() {
            fs::copy(&path, auth_dir.join(name))
                .map_err(|err| format!("could not copy {}: {err}", path.display()))?;
            log.line(format!("staging opencode/auth/{name}"));
            copied = true;
        }
    }
    Ok(copied)
}

/// `Ok(false)` means there is nothing to save; a copy that failed is an error,
/// because the key wipe that follows must not run without a snapshot.
pub(crate) fn ssh(plan: &SnapshotPlan, dest: &Path, log: &Log) -> Result<bool, String> {
    let Some(spec) = plan.sources.first() else {
        return Ok(false);
    };
    if !spec.from.is_dir() {
        log.line("~/.ssh not found - skipping SSH key snapshot");
        return Ok(false);
    }
    let mut names: Vec<String> = fs::read_dir(&spec.from)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_type()
                        .map(|kind| kind.is_file())
                        .unwrap_or(false)
                })
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .filter(|name| spec.excludes.selects_file(name))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    if names.is_empty() {
        log.line("no SSH keys found in ~/.ssh - skipping snapshot");
        return Ok(false);
    }
    ensure_dir(dest)?;
    let mut copied = false;
    for name in names {
        log.line(format!("staging ssh/{name}"));
        fs::copy(spec.from.join(&name), dest.join(&name))
            .map_err(|err| format!("could not stage {}: {err}", spec.from.join(&name).display()))?;
        copied = true;
    }
    Ok(copied)
}

/// A file Claude Code is writing may be skipped with a warning, but the login
/// and account files must reach the snapshot when they exist.
pub(crate) fn claude(plan: &SnapshotPlan, dest: &Path, log: &Log) -> Result<bool, String> {
    ensure_dir(dest)?;
    for spec in &plan.sources {
        copy_source(spec, dest, log);
    }
    for spec in &plan.sources {
        let key = spec.from.ends_with(".credentials.json") || spec.from.ends_with(".claude.json");
        if key && spec.from.is_file() && !dest.join(&spec.to).is_file() {
            return Err(format!(
                "Claude Code backup is missing {}",
                spec.from.display()
            ));
        }
    }
    Ok(count_files(dest)? > 0)
}

/// LINE's `LINE.exe` and its call/media plugins hold the chat database open
/// exclusively, so they are stopped before the copy.
const LINE_PROCESSES: [&str; 3] = ["LINE.exe", "LineCall.exe", "LineMediaPlayer.exe"];

/// The account's chat database is the largest `.edb` in `Data\db`; the
/// `keep_`/`chatStats_`/`album_` siblings hold no message history.
pub(crate) fn main_chat_database(db: &Path) -> Option<String> {
    fs::read_dir(db)
        .ok()?
        .flatten()
        .filter(|entry| entry.path().is_file())
        .filter(|entry| {
            entry
                .path()
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("edb"))
                .unwrap_or(false)
        })
        .max_by_key(|entry| entry.metadata().map(|meta| meta.len()).unwrap_or(0))
        .map(|entry| entry.file_name().to_string_lossy().to_string())
}

pub(crate) fn line(paths: &LocalPaths, dest: &Path, log: &Log) -> Result<bool, String> {
    let running: Vec<_> = LINE_PROCESSES
        .iter()
        .flat_map(|name| processes_named(name))
        .collect();
    if !running.is_empty() {
        log.line("stopping LINE so its chat database can be backed up");
        for process in running {
            terminate(process.pid);
        }
        sleep(Duration::from_secs(2));
    }
    line_copy(&paths.line_data(), dest, log)
}

fn line_copy(source: &Path, dest: &Path, log: &Log) -> Result<bool, String> {
    let db = source.join("db");
    if !db.is_dir() {
        log.line(format!(
            "LINE data folder not found, skipping: {}",
            source.display()
        ));
        return Ok(false);
    }
    ensure_dir(dest)?;
    log.line(format!("staging: {}", source.display()));
    copy_tree(source, dest, LINE_EXCLUDES, log);
    match main_chat_database(&db) {
        Some(name) => {
            let copied = dest.join("db").join(&name);
            if !copied.is_file() || fs::metadata(&copied).map(|m| m.len()).unwrap_or(0) == 0 {
                return Err(format!(
                    "LINE backup is missing its chat database {name} (is LINE still running?)"
                ));
            }
        }
        None => log.line("LINE has no chat database yet; only settings will be backed up"),
    }
    Ok(count_files(dest)? > 0)
}

pub(crate) fn repos(plan: &SnapshotPlan, dest: &Path, log: &Log) -> bool {
    let Some(spec) = plan.sources.first() else {
        return false;
    };
    if !spec.from.is_file() {
        log.line("manifests/repos.json not found - skipping repo-list snapshot");
        return false;
    }
    if ensure_dir(dest).is_err() {
        return false;
    }
    if fs::copy(&spec.from, dest.join("repos.json")).is_err() {
        return false;
    }
    log.line("staged repos/repos.json (registered repo list)");
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("skoopub-stage-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn quiet_log(dir: &Path) -> Log {
        Log::new(dir.join("stage.log"))
    }

    #[test]
    fn copy_tree_skips_excluded_folders_and_keeps_cookie_databases() {
        let root = scratch("pear");
        let source = root.join("source");
        fs::create_dir_all(source.join("Network")).unwrap();
        fs::create_dir_all(source.join("Code Cache")).unwrap();
        fs::write(source.join("Network").join("Cookies"), b"jar").unwrap();
        fs::write(source.join("Local State"), b"{}").unwrap();
        fs::write(source.join("Code Cache").join("big"), b"cache").unwrap();
        fs::write(source.join("lockfile"), b"").unwrap();

        let target = root.join("staged");
        copy_tree(&source, &target, PEAR_EXCLUDES, &quiet_log(&root));
        assert!(target.join("Network").join("Cookies").is_file());
        assert!(target.join("Local State").is_file());
        assert!(!target.join("Code Cache").exists());
        assert!(!target.join("lockfile").exists());
        assert_eq!(count_files(&target).unwrap(), 2);
        assert!(dir_size(&target) >= 4);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn count_files_separates_an_empty_folder_from_an_unreadable_one() {
        let root = scratch("count");
        assert_eq!(count_files(&root).unwrap(), 0);
        // A folder that cannot be read is an error, not "no files to back up".
        assert!(count_files(&root.join("missing")).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn copy_tree_only_files_rule_keeps_key_material_out_of_known_hosts() {
        let root = scratch("ssh");
        let source = root.join(".ssh");
        fs::create_dir_all(&source).unwrap();
        for name in ["id_ed25519", "id_ed25519.pub", "known_hosts", "README"] {
            fs::write(source.join(name), b"x").unwrap();
        }
        let target = root.join("staged");
        copy_tree(&source, &target, crate::SSH_EXCLUDES, &quiet_log(&root));
        assert!(target.join("id_ed25519").is_file());
        assert!(target.join("id_ed25519.pub").is_file());
        assert!(!target.join("known_hosts").exists());
        assert!(!target.join("README").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn claude_staging_keeps_user_data_and_drops_caches() {
        let root = scratch("claude");
        let mut paths = LocalPaths::from_env();
        paths.home = root.join("home");
        let base = paths.home.join(".claude");
        for file in [
            ".credentials.json",
            "projects/cache/session.jsonl",
            "skills/marketplaces/SKILL.md",
            "plugins/installed_plugins.json",
            "plugins/cache/blob",
            "plugins/marketplaces/repo",
            "cache/blob",
            "sessions/1.json",
        ] {
            let path = base.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"x").unwrap();
        }
        fs::write(paths.home.join(".claude.json"), b"{}").unwrap();

        let plan = crate::App::Claude.snapshot_plan(&paths, "S", &[]);
        let dest = root.join("staged");
        assert!(claude(&plan, &dest, &quiet_log(&root)).unwrap());
        assert!(dest.join(".claude.json").is_file());
        for kept in [
            ".credentials.json",
            "projects/cache/session.jsonl",
            "skills/marketplaces/SKILL.md",
            "plugins/installed_plugins.json",
            "sessions/1.json",
        ] {
            assert!(dest.join(".claude").join(kept).is_file(), "{kept}");
        }
        for dropped in ["plugins/cache", "plugins/marketplaces", "cache"] {
            assert!(!dest.join(".claude").join(dropped).exists(), "{dropped}");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn line_staging_keeps_the_chat_database_and_drops_downloaded_plugins() {
        let root = scratch("line");
        let source = root.join("LINE").join("Data");
        fs::create_dir_all(source.join("db")).unwrap();
        fs::create_dir_all(source.join("plugin").join("ffmpeg")).unwrap();
        fs::write(source.join("db").join("qw123.edb"), b"database").unwrap();
        fs::write(source.join("db").join("keep_qw123.edb"), b"x").unwrap();
        fs::write(source.join("LINE.ini"), b"[global]").unwrap();
        fs::write(source.join("plugin").join("ffmpeg").join("ffmpeg.exe"), b"bin").unwrap();

        let dest = root.join("staged");
        assert!(line_copy(&source, &dest, &quiet_log(&root)).unwrap());
        assert!(dest.join("db").join("qw123.edb").is_file());
        assert!(dest.join("LINE.ini").is_file());
        assert!(!dest.join("plugin").exists());
        assert_eq!(
            main_chat_database(&source.join("db")).as_deref(),
            Some("qw123.edb")
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn credentials_are_detected_from_the_auth_list_json() {
        assert_eq!(
            credentials_state(r#"[{"id":"github","connections":[{"id":"work"}]}]"#),
            Some(true)
        );
        assert_eq!(
            credentials_state(r#"[{"id":"github","connections":[]}]"#),
            Some(false)
        );
        // Unreadable output must not look like "no credentials".
        assert_eq!(credentials_state("not json"), None);
        assert_eq!(credentials_state(""), None);
    }
}
