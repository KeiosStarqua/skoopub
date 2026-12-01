//! The guard half of `core/cleanup-before-shutdown.ps1` +
//! `core/shutdown-cleanup-guard.ps1`: the last-cleanup stamp the scheduled task
//! checks, and the history line the cleanup appends.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use skoopub_windows::local_stamp;

pub(crate) const LAST_CLEANUP: &str = "last-cleanup.json";
pub(crate) const HISTORY: &str = "cleanup-history.log";
const GUARD_LOG: &str = "shutdown-guard.log";

pub(crate) fn last_cleanup_path(backup_dir: &Path) -> PathBuf {
    backup_dir.join(LAST_CLEANUP)
}

/// The guard's decisions stay in their own log, as they were before the port.
fn guard_log_path() -> PathBuf {
    crate::markers_dir().join("backup").join(GUARD_LOG)
}

pub(crate) fn log_line(message: &str) {
    let path = guard_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let line = format!("[{}] {}", guard_timestamp(&local_stamp()), message);
    println!("{line}");
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "{line}"));
}

/// `yyyy-MM-dd HH:mm:ss` from the compact `yyyyMMdd-HHmmss` stamp.
pub(crate) fn guard_timestamp(compact: &str) -> String {
    if compact.len() >= 15 && compact.as_bytes()[8] == b'-' {
        format!(
            "{}-{}-{} {}:{}:{}",
            &compact[0..4],
            &compact[4..6],
            &compact[6..8],
            &compact[9..11],
            &compact[11..13],
            &compact[13..15]
        )
    } else {
        compact.to_string()
    }
}

/// `yyyy-MM-ddTHH:mm:ss` for the marker's `timestamp` field, which the
/// PowerShell guard parses with `[DateTime]::Parse`. Accepts both the dashed
/// snapshot folder name and the compact `local_stamp` form.
pub(crate) fn iso_local(stamp: &str) -> String {
    if stamp.len() == 17
        && stamp.as_bytes()[4] == b'-'
        && stamp.as_bytes()[7] == b'-'
        && stamp.as_bytes()[10] == b'-'
    {
        return format!(
            "{}-{}-{}T{}:{}:{}",
            &stamp[0..4],
            &stamp[5..7],
            &stamp[8..10],
            &stamp[11..13],
            &stamp[13..15],
            &stamp[15..17]
        );
    }
    guard_timestamp(stamp).replacen(' ', "T", 1)
}

/// Age of the marker from its modification time. Every run rewrites the file,
/// so this is the same "when did the last cleanup finish" the script read out of
/// `timestamp`, without parsing an ISO date.
pub(crate) fn age_minutes(path: &Path) -> Option<f64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let elapsed = SystemTime::now().duration_since(modified).ok()?;
    Some(elapsed.as_secs_f64() / 60.0)
}

/// JSON escaping for the marker: `ConvertTo-Json` output shape, and Windows
/// paths must keep their backslashes doubled.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn marker_json(timestamp: &str, backups: &[String], log: &str, host: &str) -> String {
    let backups = backups
        .iter()
        .map(|entry| quote(entry))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{{\n  \"timestamp\": {},\n  \"backups\": [{}],\n  \"log\": {},\n  \"host\": {}\n}}\n",
        quote(timestamp),
        backups,
        quote(log),
        quote(host)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_use_the_forms_the_scripts_parse() {
        assert_eq!(guard_timestamp("20261129-120000"), "2026-11-29 12:00:00");
        assert_eq!(iso_local("2026-11-29-120000"), "2026-11-29T12:00:00");
        assert_eq!(iso_local("weird"), "weird");
    }

    #[test]
    fn marker_is_json_with_escaped_windows_paths() {
        let body = marker_json(
            "2026-11-29T12:00:00",
            &["keios@acer-ubuntu:/home/keios/skoop-backups/ssh/S/ssh".to_string()],
            "C:\\Users\\u\\AppData\\Local\\skoop\\backup\\cleanup.log",
            "PC",
        );
        assert!(body.contains("\"timestamp\": \"2026-11-29T12:00:00\""));
        assert!(body.contains("\"C:\\\\Users\\\\u\\\\AppData"));
        assert!(body.contains("\"backups\": [\"keios@acer-ubuntu:"));
        assert_eq!(body.matches("\"host\": \"PC\"").count(), 1);
        assert!(body.ends_with("}\n"));
    }

    #[test]
    fn age_minutes_reads_the_marker_file() {
        let dir = std::env::temp_dir().join(format!("skoopub-guard-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let marker = last_cleanup_path(&dir);
        assert_eq!(age_minutes(&marker), None);
        fs::write(&marker, b"{}").unwrap();
        let age = age_minutes(&marker).unwrap();
        assert!((0.0..1.0).contains(&age), "{age}");
        assert_eq!(
            last_cleanup_path(&dir).file_name().unwrap(),
            "last-cleanup.json"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
