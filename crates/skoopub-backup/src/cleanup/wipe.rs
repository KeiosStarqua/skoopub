//! The sign-in wipe. Every function runs after the uploads have verified
//! (`BackupOnly` skips all of them, `--dry-run` only logs) and returns whether
//! its removals succeeded, so a failed delete still exits 1 like the script did.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use skoopub_core::{find_program, path_dirs};

use super::json;
use super::{remove_path, tailscale, Log};
use crate::plans::{pear_targets, wildcard_match, LocalPaths};

const GIT_CONFIG_KEYS: [&str; 3] = [
    "credential.https://github.com.helper",
    "credential.https://github.com.username",
    "credential.helper",
];

fn log_output(label: &str, output: &Output, log: &Log) {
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

fn stdout_of(exe: &Path, args: &[&str], log: &Log) -> String {
    match Command::new(exe).args(args).output() {
        Ok(output) => String::from_utf8_lossy(&output.stdout).to_string(),
        Err(err) => {
            log.warn(format!(
                "could not run `{} {}`: {err}",
                exe.display(),
                args.join(" ")
            ));
            String::new()
        }
    }
}

/// `gh` writes its token into this helper; anything else may serve other hosts.
pub(crate) fn is_gh_helper(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.contains("gh") || lower.contains("auth git-credential")
}

pub(crate) fn looks_like_git_credential(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    lower.contains("github") || lower.contains("git:") || lower.contains("gh:")
}

/// The `Target: ...` lines of `cmdkey /list` that belong to git/GitHub.
pub(crate) fn credential_targets(list: &str) -> Vec<String> {
    let mut targets = Vec::new();
    for line in list.lines() {
        if let Some(index) = line.find("Target:") {
            let target = line[index + "Target:".len()..].trim();
            if !target.is_empty() && looks_like_git_credential(target) {
                targets.push(target.to_string());
            }
        }
    }
    targets
}

pub(crate) fn github(log: &Log, dry_run: bool) -> bool {
    let mut ok = true;
    if let Some(gh) = find_program("gh", &path_dirs()) {
        if dry_run {
            log.line("DRYRUN gh auth logout --hostname github.com");
        } else {
            match Command::new(&gh)
                .args(["auth", "logout", "--hostname", "github.com"])
                .output()
            {
                Ok(output) => log_output("gh", &output, log),
                Err(err) => log.line(format!(
                    "gh logout failed (falling back to file removal): {err}"
                )),
            }
        }
    }

    let paths = LocalPaths::from_env();
    for file in [
        paths.appdata.join("GitHub CLI").join("hosts.yml"),
        paths.local_appdata.join("GitHub CLI").join("hosts.yml"),
        paths.home.join(".git-credentials"),
    ] {
        ok &= remove_path(&file, false, dry_run, log);
    }

    let Some(git) = find_program("git", &path_dirs()) else {
        return ok;
    };
    for key in GIT_CONFIG_KEYS {
        let values = stdout_of(&git, &["config", "--global", "--get-all", key], log);
        for value in values
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            if key == "credential.helper" && !is_gh_helper(value) {
                log.line(format!("keeping unrelated git helper: {value}"));
                continue;
            }
            if dry_run {
                log.line(format!("DRYRUN git config --global --unset-all {key}"));
            } else {
                match Command::new(&git)
                    .args(["config", "--global", "--unset-all", key])
                    .output()
                {
                    Ok(output) if output.status.success() => {
                        log.line(format!("unset git config: {key}"))
                    }
                    Ok(output) => {
                        ok = false;
                        log_output(&format!("git config --unset-all {key}"), &output, log);
                        log.warn(format!("could not unset git config: {key}"));
                    }
                    Err(err) => {
                        ok = false;
                        log.warn(format!("could not unset git config {key}: {err}"));
                    }
                }
            }
        }
    }

    if let Some(cmdkey) = find_program("cmdkey", &path_dirs()) {
        let list = stdout_of(&cmdkey, &["/list"], log);
        for target in credential_targets(&list) {
            if dry_run {
                log.line(format!("DRYRUN cmdkey /delete:{target}"));
            } else {
                match Command::new(&cmdkey)
                    .arg(format!("/delete:{target}"))
                    .output()
                {
                    Ok(output) if output.status.success() => {
                        log.line(format!("removed credential manager entry: {target}"))
                    }
                    Ok(output) => {
                        ok = false;
                        log_output(&format!("cmdkey /delete:{target}"), &output, log);
                        log.warn(format!(
                            "could not remove credential manager entry: {target}"
                        ));
                    }
                    Err(err) => {
                        ok = false;
                        log.warn(format!(
                            "could not remove credential manager entry {target}: {err}"
                        ));
                    }
                }
            }
        }
    }
    ok
}

/// The script's wipe pattern, minus the `-cert.pub` alternative that `.pub`
/// already covers.
pub(crate) fn is_ssh_key_material(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("id_")
        || lower.starts_with("key")
        || lower.ends_with(".ppk")
        || lower.ends_with(".pem")
        || lower.ends_with(".pub")
        || is_word_underscore(name)
}

/// `^\w+_[a-z0-9]+$`, case-insensitive.
fn is_word_underscore(name: &str) -> bool {
    let Some((left, right)) = name.rsplit_once('_') else {
        return false;
    };
    !left.is_empty()
        && !right.is_empty()
        && left
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && right.chars().all(|ch| ch.is_ascii_alphanumeric())
}

pub(crate) fn ssh(log: &Log, dry_run: bool) -> bool {
    let paths = LocalPaths::from_env();
    let mut ok = true;
    let ssh_dir = paths.ssh_dir();
    if ssh_dir.is_dir() {
        // A directory that cannot be listed must not look like "no keys":
        // the wipe would report a clean machine with the keys still there.
        let mut names: Vec<String> = match fs::read_dir(&ssh_dir) {
            Ok(entries) => entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_type()
                        .map(|kind| kind.is_file())
                        .unwrap_or(false)
                })
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .filter(|name| is_ssh_key_material(name))
                .collect(),
            Err(err) => {
                ok = false;
                log.warn(format!("could not read {}: {err}", ssh_dir.display()));
                Vec::new()
            }
        };
        names.sort();
        for name in names {
            ok &= remove_path(&ssh_dir.join(name), false, dry_run, log);
        }
        ok &= remove_path(&ssh_dir.join("known_hosts"), false, dry_run, log);
    }
    for dir in [
        env::temp_dir().join("skoop-herdr-ssh"),
        paths.local_appdata.join("skoop-herdr-ssh"),
    ] {
        ok &= remove_path(&dir, true, dry_run, log);
    }
    ok
}

/// `herdr machine list` is tab separated with a header row.
pub(crate) fn machine_ids(list: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for line in list.lines() {
        let id = line.split('\t').next().unwrap_or("").trim();
        if id.is_empty() {
            continue;
        }
        let lower = id.to_ascii_lowercase();
        if lower.starts_with("profile") || lower.starts_with("id") {
            continue;
        }
        ids.push(id.to_string());
    }
    ids
}

pub(crate) fn herdr(log: &Log, dry_run: bool) -> bool {
    let Some(herdr) = find_program("herdr", &path_dirs()) else {
        log.line("herdr not found - skipping saved-machine removal");
        return true;
    };
    if dry_run {
        log.line("DRYRUN would remove every saved herdr machine");
        return true;
    }
    let list = match Command::new(&herdr).args(["machine", "list"]).output() {
        Ok(output) => {
            log_output("herdr", &output, log);
            if !output.status.success() {
                // An empty list and a failed list must not look the same: the
                // saved machines would then survive a sign-out unnoticed.
                log.warn(format!(
                    "could not list herdr machines (exit {:?})",
                    output.status.code()
                ));
                return false;
            }
            String::from_utf8_lossy(&output.stdout).to_string()
        }
        Err(err) => {
            log.warn(format!("could not list herdr machines: {err}"));
            return false;
        }
    };
    let mut ok = true;
    for id in machine_ids(&list) {
        match Command::new(&herdr)
            .args(["machine", "remove", &id])
            .output()
        {
            Ok(output) => {
                log_output("herdr", &output, log);
                if output.status.success() {
                    log.line(format!("removed herdr machine: {id}"));
                } else {
                    log.warn(format!(
                        "could not remove herdr machine {id} (exit {:?})",
                        output.status.code()
                    ));
                    ok = false;
                }
            }
            Err(err) => {
                log.warn(format!("could not remove herdr machine {id}: {err}"));
                ok = false;
            }
        }
    }
    ok
}

/// `auth list --format json` entries: one (integration, connection) per login.
pub(crate) fn opencode_targets(list_json: &str) -> Vec<(String, String)> {
    let Ok(value) = json::parse(list_json) else {
        return Vec::new();
    };
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut targets = Vec::new();
    for item in items {
        let Some(integration) = item.get("id").and_then(json::Json::as_str) else {
            continue;
        };
        if let Some(connections) = item.get("connections").and_then(json::Json::as_array) {
            for connection in connections {
                if let Some(id) = connection.get("id").and_then(json::Json::as_str) {
                    targets.push((integration.to_string(), id.to_string()));
                }
            }
        }
    }
    targets
}

/// Columns are separated by runs of two or more spaces in the table output.
fn columns(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut spaces = 0usize;
    for ch in line.chars() {
        if ch.is_whitespace() {
            spaces += 1;
            if spaces == 2 {
                if !current.trim().is_empty() {
                    out.push(current.trim().to_string());
                }
                current.clear();
            }
        } else {
            spaces = 0;
            current.push(ch);
        }
    }
    if !current.trim().is_empty() {
        out.push(current.trim().to_string());
    }
    out
}

pub(crate) fn table_targets(table: &str) -> Vec<(String, String)> {
    table
        .lines()
        .filter_map(|line| {
            let parts = columns(line);
            (parts.len() >= 2).then(|| (parts[0].clone(), parts[1].clone()))
        })
        .collect()
}

pub(crate) fn opencode(log: &Log, dry_run: bool) -> bool {
    let mut ok = true;
    let paths = LocalPaths::from_env();
    let opencode = paths.opencode();
    if let Some(exe) = find_program("opencode", &path_dirs()) {
        if dry_run {
            log.line("DRYRUN would log out all opencode credentials");
        } else {
            let mut targets =
                opencode_targets(&stdout_of(&exe, &["auth", "list", "--format", "json"], log));
            if targets.is_empty() {
                targets = table_targets(&stdout_of(&exe, &["auth", "list"], log));
            }
            for (integration, credential) in targets {
                match Command::new(&exe)
                    .args(["auth", "logout", &integration, &credential])
                    .output()
                {
                    Ok(output) => {
                        log_output("opencode", &output, log);
                        log.line(format!("opencode logout: {integration} / {credential}"));
                    }
                    Err(err) => log.line(format!(
                        "opencode logout failed for {integration}/{credential} : {err}"
                    )),
                }
            }
        }
    }
    // Older/alternate builds keep a credential file instead of the database.
    for file in [
        opencode.config.join("auth.json"),
        opencode.data.join("auth.json"),
        opencode.local_appdata.join("auth.json"),
    ] {
        ok &= remove_path(&file, false, dry_run, log);
    }
    ok
}

/// The storage auth allow-list: only unmistakable credential/token/session
/// files, so a persisted app config or a toolchain is never touched.
pub(crate) fn is_storage_auth_name(name: &str) -> bool {
    const EXACT: [&str; 14] = [
        "auth.json",
        "auth.json.bak",
        "credentials",
        "credentials.json",
        "token",
        "token.json",
        "access_token",
        "access_token.json",
        "refresh_token",
        "refresh_token.json",
        "session.json",
        ".npmrc",
        ".netrc",
        ".git-credentials",
    ];
    let lower = name.to_ascii_lowercase();
    EXACT.iter().any(|exact| lower == *exact)
        || wildcard_match("auth.*.json", &lower)
        || lower.starts_with("access_token")
        || lower.starts_with("refresh_token")
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

pub(crate) fn storage_root(log: &Log, dry_run: bool) -> bool {
    let config = crate::markers_dir().join("storage.json");
    let root = fs::read_to_string(&config)
        .ok()
        .and_then(|text| json::parse(&text).ok())
        .and_then(|value| {
            value
                .get("root")
                .and_then(json::Json::as_str)
                .map(PathBuf::from)
        });
    let Some(root) = root.filter(|root| root.is_dir()) else {
        log.line("no persisted StorageRoot - skipping storage auth wipe");
        return true;
    };
    let persist = root.join("scoop").join("persist");
    if !persist.is_dir() {
        log.line(format!(
            "no persist folder under {} - nothing to wipe",
            root.display()
        ));
        return true;
    }
    let mut files = Vec::new();
    walk_files(&persist, &mut files);
    let mut ok = true;
    for file in files {
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().to_string());
        if matches!(&name, Some(name) if is_storage_auth_name(name)) {
            ok &= remove_path(&file, false, dry_run, log);
        }
    }
    ok
}

pub(crate) fn tailscale(log: &Log, dry_run: bool) -> bool {
    let cli = tailscale::find_cli();
    if dry_run {
        log.line(format!(
            "DRYRUN {} logout",
            cli.map(|path| path.display().to_string())
                .unwrap_or_else(|| "tailscale.exe".to_string())
        ));
        return true;
    }
    let Some(cli) = cli else {
        log.line(
            "tailscale.exe not found (PATH, Program Files or Scoop) - skipping Tailscale logout",
        );
        return true;
    };
    match Command::new(&cli).arg("logout").output() {
        Ok(output) => {
            let lines: Vec<String> = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect();
            for line in lines.iter().rev().take(10).rev() {
                log.line(format!("tailscale: {line}"));
            }
            if output.status.success() {
                log.line(
                    "Tailscale logged out - this device is no longer signed in to the tailnet",
                );
            } else {
                log.line(format!(
                    "WARNING: tailscale logout exited with code {}",
                    output.status.code().unwrap_or(-1)
                ));
            }
        }
        Err(err) => log.line(format!("WARNING: tailscale logout failed: {err}")),
    }
    true
}

pub(crate) fn pear(paths: &LocalPaths, log: &Log, dry_run: bool) -> bool {
    let mut ok = true;
    for (_, _, target) in pear_targets(paths) {
        ok &= remove_path(&target, true, dry_run, log);
    }
    ok
}

/// LINE's profile holds the chat database and the login tokens; removing it is
/// the only way to sign the account out. `bin`/`Cache` are left alone.
pub(crate) fn line(paths: &LocalPaths, log: &Log, dry_run: bool) -> bool {
    remove_path(&paths.line_data(), true, dry_run, log)
}

pub(crate) fn firefox_logins(profiles: &[PathBuf], log: &Log, dry_run: bool) -> bool {
    let mut ok = true;
    for profile in profiles {
        for name in ["logins.json", "key4.db"] {
            ok &= remove_path(&profile.join(name), false, dry_run, log);
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_allow_list_never_matches_app_configs() {
        for name in [
            "auth.json",
            "auth.json.bak",
            "auth.work.json",
            "credentials",
            "credentials.json",
            "token",
            "token.json",
            "access_token",
            "access_token.json",
            "access_token_v2",
            "refresh_token",
            "refresh_token.json",
            "session.json",
            ".npmrc",
            ".netrc",
            ".git-credentials",
            "AUTH.JSON",
        ] {
            assert!(is_storage_auth_name(name), "{name}");
        }
        for name in [
            "config.json",
            "settings.json",
            "profile.json",
            "tokens.txt",
            "tokenizer.json",
            "session.txt",
            "auth.sqlite",
            "known_hosts",
        ] {
            assert!(!is_storage_auth_name(name), "{name}");
        }
    }

    #[test]
    fn ssh_wipe_keeps_key_material_and_drops_host_metadata() {
        for name in [
            "id_ed25519",
            "id_rsa",
            "id_ed25519.pub",
            "key1",
            "KEY_2.PUB",
            "laptop_key",
        ] {
            assert!(is_ssh_key_material(name), "{name}");
        }
        for name in ["config", "README", "known_hosts.old", "authorized_keys.bak"] {
            assert!(!is_ssh_key_material(name), "{name}");
        }
    }

    #[test]
    fn only_gh_helpers_are_removed_from_git() {
        assert!(is_gh_helper("!gh auth git-credential"));
        assert!(is_gh_helper(
            "\"C:/Program Files/GitHub CLI/gh.exe\" auth git-credential"
        ));
        assert!(!is_gh_helper("manager-core"));
        assert!(!is_gh_helper("store"));
        assert!(!is_gh_helper(""));
    }

    #[test]
    fn credential_targets_keep_github_and_git_entries_only() {
        let list = concat!(
            "Currently stored credentials:\n\n",
            "    Target: LegacyGeneric:target=git:https://github.com\n",
            "    Type: Generic\n",
            "    Target: Domain:target=TERMSRV/acer-ubuntu\n",
            "    Target: LegacyGeneric:target=gh:github.com\n",
            "    Target: LegacyGeneric:target=MicrosoftAccount:user=me@example.com\n"
        );
        assert_eq!(
            credential_targets(list),
            vec![
                "LegacyGeneric:target=git:https://github.com".to_string(),
                "LegacyGeneric:target=gh:github.com".to_string(),
            ]
        );
    }

    #[test]
    fn herdr_machine_list_skips_the_header() {
        let list = "id\tlabel\thost\nweb\tweb\tkeios@web\n\tblank\t\n";
        assert_eq!(machine_ids(list), vec!["web".to_string()]);
    }

    #[test]
    fn opencode_targets_come_from_json_then_the_table() {
        let json = r#"[{"id":"github","connections":[{"id":"work"},{"id":"home"}]},
                       {"id":"openai"},{"id":"x","connections":[]}]"#;
        assert_eq!(
            opencode_targets(json),
            vec![
                ("github".to_string(), "work".to_string()),
                ("github".to_string(), "home".to_string()),
            ]
        );
        assert!(opencode_targets("not json").is_empty());
        let table = "github      work\nopenai      person@example.com\n";
        assert_eq!(
            table_targets(table),
            vec![
                ("github".to_string(), "work".to_string()),
                ("openai".to_string(), "person@example.com".to_string()),
            ]
        );
    }
}
