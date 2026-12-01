//! Where Firefox keeps its profiles, and which one it actually opens.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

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

/// A snapshot restore copies `profiles.ini` and `installs.ini` from another
/// install. Their `[Install<hash>]` entries name profiles that are not in the
/// snapshot, so Firefox finds nothing for its own hash and creates an empty
/// `-default-release-2`: no logins, no extensions, and the restore looks like it
/// did nothing. Point every entry Firefox could follow at one restored profile.
pub(crate) fn repair_selection(root: &Path, dry_run: bool) -> Result<ExitCode, String> {
    let ini = root.join("profiles.ini");
    let text = fs::read_to_string(&ini)
        .map_err(|err| format!("no profiles.ini in {}: {err}", root.display()))?;
    let selection = selection(root, &text)?;

    let installs = root.join("installs.ini");
    let installs_text = fs::read_to_string(&installs).unwrap_or_default();
    let installs_new = retarget(&installs_text, &selection.target, true);

    let mut changed = selection.text != text;
    if installs_new != installs_text {
        changed = true;
    }
    if !changed {
        println!("profile selection already consistent - nothing to change");
        return Ok(ExitCode::SUCCESS);
    }

    for dropped in &selection.dropped {
        println!("drop profile: {dropped} (folder missing)");
    }
    println!("default profile: {}", selection.target);
    if selection.retargeted > 0 {
        println!(
            "retarget {} install entr{} at Profiles/{}",
            selection.retargeted,
            if selection.retargeted == 1 {
                "y"
            } else {
                "ies"
            },
            selection.target
        );
    }
    if dry_run {
        println!("dry run: nothing written - close Firefox and re-run without --dry-run");
        return Ok(ExitCode::SUCCESS);
    }
    if running(root) {
        println!("Firefox is running: profiles.ini is rewritten on exit, so stop it and re-run");
        return Ok(ExitCode::from(1));
    }
    backup(&ini);
    fs::write(&ini, &selection.text)
        .map_err(|err| format!("could not write {}: {err}", ini.display()))?;
    if installs_new != installs_text {
        backup(&installs);
        fs::write(&installs, &installs_new)
            .map_err(|err| format!("could not write {}: {err}", installs.display()))?;
    }
    println!("result: ok");
    Ok(ExitCode::SUCCESS)
}

struct Selection {
    text: String,
    dropped: Vec<String>,
    target: String,
    retargeted: usize,
}

/// Pure part of the repair: drop the profiles whose folder is missing and make
/// every `Default=` entry name `target`.
fn selection(root: &Path, text: &str) -> Result<Selection, String> {
    let mut blocks = parse_blocks(text);
    let mut dropped = Vec::new();
    blocks.retain(|block| {
        if !block.name.starts_with("Profile") {
            return true;
        }
        let Some(dir) = section_path(root, block) else {
            return true;
        };
        if dir.is_dir() {
            return true;
        }
        dropped.push(
            dir.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default(),
        );
        false
    });

    let profiles: Vec<&Block> = blocks
        .iter()
        .filter(|block| block.name.starts_with("Profile"))
        .collect();
    let target = profiles
        .iter()
        .copied()
        .find(|block| has_default(&block.lines))
        .or_else(|| {
            profiles
                .iter()
                .copied()
                .max_by_key(|block| section_path(root, block).map(|dir| weight(&dir)))
        })
        .or_else(|| profiles.first().copied())
        .ok_or("profiles.ini names no profile whose folder is on this machine")?;
    let target_dir = section_path(root, target).ok_or("the default profile has no Path=")?;
    let leaf = target_dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .ok_or("the default profile has no folder name")?;

    // Exactly one profile carries Default=1, so the choice cannot flip.
    for block in blocks.iter_mut().filter(|b| b.name.starts_with("Profile")) {
        remove_key(&mut block.lines, "Default");
    }
    if let Some(block) = blocks
        .iter_mut()
        .find(|b| section_path(root, b).as_deref() == Some(target_dir.as_path()))
    {
        // Before the blank line that separates sections, not after it.
        let at = block
            .lines
            .iter()
            .rposition(|line| !line.trim().is_empty())
            .map(|last| last + 1)
            .unwrap_or(block.lines.len());
        block.lines.insert(at, "Default=1".to_string());
    }

    let joined = join(&blocks, eol(text));
    let retargeted = count_retargeted(&blocks);
    Ok(Selection {
        text: retarget(&joined, &leaf, false),
        dropped,
        target: leaf,
        retargeted,
    })
}

fn weight(dir: &Path) -> (usize, Option<SystemTime>) {
    let entries = fs::read_dir(dir)
        .map(|dir| dir.flatten().count())
        .unwrap_or(0);
    (entries, last_activity(dir))
}

fn running(root: &Path) -> bool {
    fs::read_dir(root.join("Profiles"))
        .map(|dirs| dirs.flatten().any(|entry| profile_is_locked(&entry.path())))
        .unwrap_or(false)
}

fn backup(path: &Path) {
    if !path.exists() {
        return;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".bak.{stamp}"));
    let _ = fs::copy(path, PathBuf::from(name));
}

struct Block {
    name: String,
    lines: Vec<String>,
}

/// Section name plus its raw lines, header first; lines before the first header
/// keep an empty name and are written back untouched.
fn parse_blocks(text: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for line in text.lines() {
        let header = line
            .trim()
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'));
        match (header, blocks.last_mut()) {
            (Some(name), _) => blocks.push(Block {
                name: name.trim().to_string(),
                lines: vec![line.to_string()],
            }),
            (None, Some(block)) => block.lines.push(line.to_string()),
            (None, None) => blocks.push(Block {
                name: String::new(),
                lines: vec![line.to_string()],
            }),
        }
    }
    blocks
}

fn join(blocks: &[Block], eol: &str) -> String {
    let lines: Vec<&str> = blocks
        .iter()
        .flat_map(|block| block.lines.iter().map(String::as_str))
        .collect();
    let mut text = lines.join(eol);
    if !text.is_empty() {
        text.push_str(eol);
    }
    text
}

fn eol(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// `Path=` with `/` as the separator, which is what both files use.
fn section_path(root: &Path, block: &Block) -> Option<PathBuf> {
    let raw = value_of(&block.lines, "Path")?;
    let relative = value_of(&block.lines, "IsRelative")
        .map(|v| v != "0")
        .unwrap_or(true);
    let path = raw.replace('/', std::path::MAIN_SEPARATOR_STR);
    Some(if relative {
        root.join(path)
    } else {
        PathBuf::from(path)
    })
}

fn value_of(lines: &[String], key: &str) -> Option<String> {
    lines.iter().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then(|| value.trim().to_string())
    })
}

fn has_default(lines: &[String]) -> bool {
    value_of(lines, "Default").as_deref() == Some("1")
}

fn remove_key(lines: &mut Vec<String>, key: &str) {
    lines.retain(|line| {
        line.split_once('=')
            .map(|(name, _)| name.trim() != key)
            .unwrap_or(true)
    });
}

fn count_retargeted(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .filter(|block| block.name.starts_with("Install"))
        .filter(|block| {
            value_of(&block.lines, "Default")
                .map(|value| value.starts_with("Profiles/"))
                .unwrap_or(false)
        })
        .count()
}

/// Rewrite `Default=Profiles/<x>` at the target profile. `all_sections` covers
/// installs.ini, where every section is an install hash; profiles.ini only has
/// them under `[Install...]`, and `Default=1` there means something else.
fn retarget(text: &str, leaf: &str, all_sections: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut blocks = parse_blocks(text);
    for block in blocks.iter_mut() {
        if !all_sections && !block.name.starts_with("Install") {
            continue;
        }
        for line in block.lines.iter_mut() {
            if let Some((name, value)) = line.split_once('=') {
                if name.trim() == "Default" && value.trim().starts_with("Profiles/") {
                    *line = format!("Default=Profiles/{leaf}");
                }
            }
        }
    }
    join(&blocks, eol(text))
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

    #[test]
    fn selection_drops_missing_profiles_and_retargets_installs() {
        let root = scratch("profiles-selection");
        let profiles = root.join("Profiles");
        fs::create_dir_all(profiles.join("eche.default-release")).unwrap();
        fs::create_dir_all(profiles.join("84uv.default-release")).unwrap();
        fs::write(
            profiles.join("eche.default-release/prefs.js"),
            b"// restored",
        )
        .unwrap();
        fs::write(
            profiles.join("84uv.default-release/prefs.js"),
            b"// restored",
        )
        .unwrap();
        let text = "[General]\r\nStartWithLastProfile=1\r\n\r\n\
[Profile0]\r\nName=default\r\nIsRelative=1\r\nPath=Profiles/eche.default-release\r\nDefault=1\r\n\r\n\
[Install23BED4AB61DF5D3C]\r\nDefault=Profiles/missing.default-release\r\nLocked=1\r\n\r\n\
[Profile1]\r\nName=default-release-1\r\nIsRelative=1\r\nPath=Profiles/missing.default-release\r\n";

        let picked = selection(&root, text).unwrap();
        assert_eq!(picked.target, "eche.default-release");
        assert_eq!(picked.dropped, vec!["missing.default-release"]);
        assert!(!picked.text.contains("missing.default-release"));
        assert!(picked
            .text
            .contains("Default=Profiles/eche.default-release"));
        assert_eq!(picked.text.matches("Default=1").count(), 1);
        assert!(picked.text.contains("\r\n"), "line endings are kept");

        // A second pass over its own output is a no-op.
        let again = selection(&root, &picked.text).unwrap();
        assert_eq!(again.text, picked.text);
        assert!(again.dropped.is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn selection_without_a_restored_profile_is_an_error() {
        let root = scratch("profiles-empty");
        fs::create_dir_all(root.join("Profiles")).unwrap();
        let text = "[Profile0]\nPath=Profiles/gone.default\nDefault=1\n";
        assert!(selection(&root, text).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn installs_ini_defaults_are_retargeted() {
        let text = "[FDF06E790694FC33]\nDefault=Profiles/u07hili3.default-release-2\nLocked=1\n";
        let out = retarget(text, "eche.default-release", true);
        assert_eq!(
            out,
            "[FDF06E790694FC33]\nDefault=Profiles/eche.default-release\nLocked=1\n"
        );
        assert_eq!(retarget("", "eche.default-release", true), "");
    }
}
