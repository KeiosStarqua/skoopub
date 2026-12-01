//! Session files: status, backup and restore.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::json::parse_json;
use crate::lz4::mozlz4_decode;
use crate::session_view::{session_view, SessionView};

pub(crate) fn status(profile: &Path) -> Result<ExitCode, String> {
    println!("profile: {}", profile.display());
    let files = session_files(profile);
    if files.is_empty() {
        println!("no session files - Firefox has not saved a session yet");
        return Ok(ExitCode::from(1));
    }
    for file in &files {
        let label = file.file_name().unwrap_or_default().to_string_lossy();
        match read_session(file).and_then(|text| parsed(&text)) {
            Ok(view) => println!(
                "  {label:<22} {} window(s), {} tab(s), {} group(s)",
                view.windows.len(),
                view.tab_count(),
                view.group_count()
            ),
            Err(err) => println!("  {label:<22} unreadable: {err}"),
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn backup(profile: &Path, out: &Path) -> Result<ExitCode, String> {
    let files = session_files(profile);
    if files.is_empty() {
        return Err(format!("no session files in {}", profile.display()));
    }
    fs::create_dir_all(out).map_err(|err| format!("{}: {err}", out.display()))?;
    let mut report = format!("profile: {}\n\n", profile.display());
    for file in &files {
        let name = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        // Raw copy: restorable byte for byte, no re-encoding involved.
        fs::copy(file, out.join(&name))
            .map_err(|err| format!("copying {}: {err}", file.display()))?;
        report.push_str(&format!("== {name}\n"));
        match read_session(file).and_then(|text| parsed(&text)) {
            Ok(view) => report.push_str(&view.render()),
            Err(err) => report.push_str(&format!("unreadable: {err}\n")),
        }
        report.push('\n');
    }
    let listing = out.join("tabs.txt");
    fs::write(&listing, &report).map_err(|err| format!("{}: {err}", listing.display()))?;
    println!("backup: {}", out.display());
    println!("tabs:   {}", listing.display());
    println!("{}", report);
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn restore(profile: &Path, from: Option<&Path>) -> Result<ExitCode, String> {
    if firefox_running() {
        return Err("Firefox is running - close it first, it rewrites the session on exit".into());
    }
    let source = match from {
        Some(path) => path.to_path_buf(),
        None => newest_session(profile)
            .ok_or_else(|| format!("no session file to restore in {}", profile.display()))?,
    };
    read_session(&source)?;
    fs::copy(&source, profile.join("sessionstore.jsonlz4"))
        .map_err(|err| format!("{}: {err}", source.display()))?;
    let backups = profile.join("sessionstore-backups");
    fs::create_dir_all(&backups).map_err(|err| format!("{}: {err}", backups.display()))?;
    fs::copy(&source, backups.join("recovery.jsonlz4"))
        .map_err(|err| format!("{}: {err}", source.display()))?;
    ensure_startup_restore(profile)?;
    println!("restored {} into {}", source.display(), profile.display());
    println!("start Firefox - it reopens the windows, tabs and tab groups");
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn default_backup_dir() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let base = env::var_os("LOCALAPPDATA")
        .map(|dir| PathBuf::from(dir).join("skoop").join("firefox-tabs"))
        .unwrap_or_else(env::temp_dir);
    base.join(format!("tabs-{stamp}"))
}

/// Every session file: the live one, the crash recovery copy and the backups.
fn session_files(profile: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for name in ["sessionstore.jsonlz4", "recovery.jsonlz4"] {
        let path = profile.join(name);
        if path.is_file() {
            files.push(path);
        }
    }
    let backups = profile.join("sessionstore-backups");
    if let Ok(entries) = fs::read_dir(&backups) {
        let mut dir: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        dir.sort();
        files.extend(dir);
    }
    files
}

fn newest_session(profile: &Path) -> Option<PathBuf> {
    session_files(profile)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name != "recovery.baklz4")
        })
        .max_by_key(|path| fs::metadata(path).and_then(|meta| meta.modified()).ok())
}

/// Firefox only reopens windows when `browser.startup.page` is 3.
fn ensure_startup_restore(profile: &Path) -> Result<(), String> {
    let user_js = profile.join("user.js");
    let existing = fs::read_to_string(&user_js).unwrap_or_default();
    if existing.contains("browser.startup.page") {
        return Ok(());
    }
    let mut next = existing;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str("user_pref(\"browser.startup.page\", 3);\n");
    fs::write(&user_js, next).map_err(|err| format!("{}: {err}", user_js.display()))
}

fn firefox_running() -> bool {
    Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq firefox.exe", "/NH"])
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .to_lowercase()
                .contains("firefox.exe")
        })
        .unwrap_or(false)
}

fn read_session(path: &Path) -> Result<String, String> {
    let data = fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let plain = mozlz4_decode(&data)?;
    Ok(String::from_utf8_lossy(&plain).into_owned())
}

fn parsed(text: &str) -> Result<SessionView, String> {
    let json = parse_json(text)?;
    Ok(session_view(&json))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-test-{}-{tag}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn startup_restore_is_written_once() {
        let dir = scratch("firefox-prefs");
        ensure_startup_restore(&dir).unwrap();
        ensure_startup_restore(&dir).unwrap();
        let user_js = fs::read_to_string(dir.join("user.js")).unwrap();
        assert_eq!(user_js.matches("browser.startup.page").count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
