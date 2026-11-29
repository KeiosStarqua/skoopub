//! Where Firefox keeps its profiles, and which one it actually opens.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(crate) fn firefox_root() -> Option<PathBuf> {
    let dir = PathBuf::from(env::var_os("APPDATA")?)
        .join("Mozilla")
        .join("Firefox");
    dir.is_dir().then_some(dir)
}

/// The profile holding `parent.lock` is the one Firefox opens; a stale lock from
/// a crash is not held, so the open succeeds and the profile is skipped. With
/// Firefox closed, the profile it wrote last wins: the Profile Groups database
/// can override the profiles.ini default.
pub(crate) fn active_profile(root: &Path) -> Option<PathBuf> {
    let profiles = root.join("Profiles");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&profiles)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    if let Some(running) = dirs.iter().find(|dir| profile_is_locked(dir)) {
        return Some(running.clone());
    }
    dirs.iter()
        .filter_map(|dir| last_activity(dir).map(|written| (written, dir.clone())))
        .max_by_key(|(written, _)| *written)
        .map(|(_, dir)| dir)
        .or_else(|| profiles_ini_default(root))
        .or_else(|| dirs.into_iter().next())
}

fn last_session_write(profile: &Path) -> Option<SystemTime> {
    let candidates = [
        profile.join("sessionstore.jsonlz4"),
        profile
            .join("sessionstore-backups")
            .join("recovery.jsonlz4"),
    ];
    candidates
        .iter()
        .filter_map(|path| fs::metadata(path).and_then(|meta| meta.modified()).ok())
        .max()
}

/// `prefs.js` is written by Firefox itself, while restoring a session only
/// touches the session files, so the prefs timestamp identifies the live profile
/// even right after a restore into the wrong one.
fn last_activity(profile: &Path) -> Option<SystemTime> {
    fs::metadata(profile.join("prefs.js"))
        .and_then(|meta| meta.modified())
        .ok()
        .or_else(|| last_session_write(profile))
}

fn profile_is_locked(profile: &Path) -> bool {
    let lock = profile.join("parent.lock");
    lock.is_file() && fs::OpenOptions::new().write(true).open(&lock).is_err()
}

/// `[Install<hash>] Default=Profiles/<name>` or the `Default=1` profile entry.
fn profiles_ini_default(root: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(root.join("profiles.ini")).ok()?;
    let mut section = String::new();
    let mut install_default = None;
    let mut first_profile = None;
    let mut default_profile = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            section = name.to_string();
            continue;
        }
        if let Some(value) = line.strip_prefix("Path=") {
            let path = if value.contains(':') {
                PathBuf::from(value)
            } else {
                root.join(value)
            };
            if section.starts_with("Install") {
                install_default = Some(path.clone());
            }
            if first_profile.is_none() {
                first_profile = Some(path);
            }
        }
        if section.starts_with("Profile") && line == "Default=1" {
            default_profile = first_profile.clone();
        }
    }
    install_default.or(default_profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-test-{}-{tag}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn active_profile_prefers_the_one_firefox_wrote_last() {
        // A profile Firefox stopped using keeps a session file, and restoring a
        // session there refreshes it; only prefs.js proves which one is live.
        let root = scratch("firefox-root");
        let profiles = root.join("Profiles");
        let stale = profiles.join("aaa.stale");
        let live = profiles.join("bbb.live");
        fs::create_dir_all(stale.join("sessionstore-backups")).unwrap();
        fs::create_dir_all(&live).unwrap();
        let stale_session = stale.join("sessionstore-backups").join("recovery.jsonlz4");
        fs::write(&stale_session, b"{}").unwrap();
        fs::write(stale.join("prefs.js"), b"// stale").unwrap();
        fs::write(live.join("prefs.js"), b"// live").unwrap();
        let now = SystemTime::now();
        let hour = Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(&stale_session)
            .unwrap()
            .set_modified(now - hour / 2)
            .unwrap();
        fs::File::options()
            .write(true)
            .open(stale.join("prefs.js"))
            .unwrap()
            .set_modified(now - hour * 3)
            .unwrap();
        fs::File::options()
            .write(true)
            .open(live.join("prefs.js"))
            .unwrap()
            .set_modified(now - hour)
            .unwrap();
        fs::write(
            root.join("profiles.ini"),
            "[Profile0]\nPath=Profiles/aaa.stale\nDefault=1\n",
        )
        .unwrap();
        let picked = active_profile(&root).expect("a profile");
        assert_eq!(picked, live);
        fs::remove_dir_all(&root).unwrap();
    }
}
