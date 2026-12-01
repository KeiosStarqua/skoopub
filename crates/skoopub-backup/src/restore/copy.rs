//! Local file merging for the restore: trees through robocopy (long paths, locked
//! files, retries), single files with a timestamped `.bak`, and the profiles.ini
//! reader Firefox needs.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use super::Log;

/// Merge `source` into `dest`, keeping existing files. robocopy handles long
/// paths and a file that is still unlocked by a closing app; exit codes below 8
/// are success. Three attempts, 2 s apart, like the script did.
pub(crate) fn restore_tree(source: &Path, dest: &Path, log: &Log) -> Result<(), String> {
    if let Some(robocopy) = super::source::program("robocopy") {
        for attempt in 1..=3 {
            let output = Command::new("cmd")
                .args(["/d", "/c"])
                .arg(format!(
                    "\"{}\" \"{}\" \"{}\" /E /COPY:DAT /R:1 /W:1 /NFL /NDL /NJH /NP",
                    robocopy.display(),
                    source.display(),
                    dest.display()
                ))
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()
                .map_err(|err| format!("robocopy could not start: {err}"))?;
            let code = output.status.code().unwrap_or(-1);
            log.line(format!(
                "robocopy attempt {attempt} for {}: exit {code}",
                source.display()
            ));
            if code >= 0 && code < 8 {
                return Ok(());
            }
            for line in String::from_utf8_lossy(&output.stderr).lines() {
                if !line.trim().is_empty() {
                    log.line(format!("robocopy: {}", line.trim()));
                }
            }
            if attempt < 3 {
                sleep(Duration::from_secs(2));
            }
        }
        return Err(format!(
            "robocopy failed for {} (locked files?)",
            source.display()
        ));
    }

    for attempt in 1..=3 {
        match copy_tree(source, dest) {
            Ok(()) => return Ok(()),
            Err(err) if attempt == 3 => return Err(err),
            Err(_) => sleep(Duration::from_secs(2)),
        }
    }
    Ok(())
}

fn copy_tree(source: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|err| format!("could not create {}: {err}", dest.display()))?;
    let entries = fs::read_dir(source).map_err(|err| format!("could not read {}: {err}", source.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let target: PathBuf = dest.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &target)?;
        } else {
            fs::copy(&path, &target)
                .map_err(|err| format!("could not copy {}: {err}", path.display()))?;
        }
    }
    Ok(())
}

/// Copy one file, keeping the previous local copy as `.bak.<stamp>`.
pub(crate) fn restore_file(
    source: &Path,
    dest: &Path,
    stamp: &str,
    no_backup: bool,
    log: &Log,
) -> Result<(), String> {
    if dest.is_file() && !no_backup {
        let backup = PathBuf::from(format!("{}.bak.{stamp}", dest.display()));
        fs::copy(dest, &backup)
            .map_err(|err| format!("could not back up {}: {err}", dest.display()))?;
        log.line(format!("backed up {} -> {}", dest.display(), backup.display()));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
    }
    fs::copy(source, dest).map_err(|err| format!("could not copy to {}: {err}", dest.display()))?;
    Ok(())
}

/// Back up a whole folder before it is merged over.
pub(crate) fn backup_tree(path: &Path, stamp: &str, log: &Log) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let backup = PathBuf::from(format!("{}.bak.{stamp}", path.display()));
    log.line(format!("backed up {} -> {}", path.display(), backup.display()));
    restore_tree(path, &backup, log)
}

/// `[Section]` / `key=value` pairs from a profiles.ini. Sections without a
/// `Path` are ignored by the caller.
pub(crate) fn ini_sections(path: &Path) -> Vec<Vec<(String, String)>> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut sections: Vec<Vec<(String, String)>> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            sections.push(Vec::new());
        } else if let Some((key, value)) = line.split_once('=') {
            if let Some(section) = sections.last_mut() {
                section.push((key.trim().to_string(), value.trim().to_string()));
            }
        }
    }
    sections
}

pub(crate) fn section_value<'a>(section: &'a [(String, String)], key: &str) -> Option<&'a str> {
    section
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_sections_keep_keys_and_skip_headers_values() {
        let dir = std::env::temp_dir().join(format!("skoopub-ini-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.ini");
        fs::write(
            &path,
            "[Profile0]\nName = default\nIsRelative = 1\nPath = Profiles/abc.default\n\n[Install1]\nDefault = Profiles/abc.default\n",
        )
        .unwrap();
        let sections = ini_sections(&path);
        assert_eq!(sections.len(), 2);
        assert_eq!(section_value(&sections[0], "Path"), Some("Profiles/abc.default"));
        assert_eq!(section_value(&sections[0], "IsRelative"), Some("1"));
        assert_eq!(section_value(&sections[1], "Default"), Some("Profiles/abc.default"));
        assert_eq!(ini_sections(&dir.join("missing.ini")).len(), 0);
        let _ = fs::remove_dir_all(dir);
    }
}
