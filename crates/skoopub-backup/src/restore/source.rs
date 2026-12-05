//! The remote half of the restore: discover the one zstd package (or the legacy
//! per-app snapshot folders), download it with a progress line, and unpack the
//! requested apps on this machine.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use skoopub_core::{find_program, path_dirs};

use super::{App, Log};
use crate::remote::ssh_argv;

/// `<stamp>.tar.zst` / `<stamp>.tar.gz` under `~/skoop-backups`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Package {
    pub name: String,
    pub stamp: String,
}

pub(crate) fn check_tools() -> Result<(), String> {
    if find_program("ssh", &path_dirs()).is_none() {
        return Err("ssh is not installed (enable Windows OpenSSH Client).".to_string());
    }
    Ok(())
}

pub(crate) fn program(name: &str) -> Option<std::path::PathBuf> {
    let mut dirs = path_dirs();
    dirs.extend(skoopub_core::scoop_roots().into_iter().map(|root| root.join("shims")));
    find_program(name, &dirs)
}

/// Run the remote command and return its stdout lines; stderr is logged.
pub(crate) fn ssh_capture(peer: &str, remote: &str, log: &Log) -> Result<Vec<String>, String> {
    let output = Command::new("ssh")
        .args(ssh_argv(peer))
        .arg(remote)
        .output()
        .map_err(|err| format!("ssh could not start: {err}"))?;
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        if !line.trim().is_empty() {
            log.line(format!("ssh: {}", line.trim()));
        }
    }
    if !output.status.success() {
        return Err(format!("ssh command failed: {remote}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect())
}

pub(crate) fn remote_home(peer: &str, log: &Log) -> Result<String, String> {
    log.line(format!(
        "ssh command: ssh {} printf %s \"$HOME\"",
        ssh_argv(peer).join(" ")
    ));
    let lines = ssh_capture(peer, "printf %s \"$HOME\"", log)?;
    let home = lines.last().cloned().unwrap_or_default();
    if home.is_empty() {
        return Err("Could not determine the remote home directory.".to_string());
    }
    Ok(home)
}

fn base_dir(home: &str) -> String {
    format!("{}/skoop-backups", home.trim_end_matches('/'))
}

/// The snapshot packages, newest first. `|| true` keeps a missing (or empty)
/// backup folder a normal empty list, so a failed `ssh` is the only error left.
pub(crate) fn packages(peer: &str, home: &str, log: &Log) -> Result<Vec<Package>, String> {
    let dir = base_dir(home);
    let command = format!(
        "find '{dir}' -mindepth 1 -maxdepth 1 -type f \\( -name '*.tar.zst' -o -name '*.tar.gz' \\) -printf '%f\\n' 2>/dev/null || true"
    );
    let mut found: Vec<Package> = ssh_capture(peer, &command, log)?
        .into_iter()
        .filter_map(|name| {
            let stamp = name
                .strip_suffix(".tar.zst")
                .or_else(|| name.strip_suffix(".tar.gz"))?
                .to_string();
            valid_stamp(&stamp).then(|| Package {
                name: name.clone(),
                stamp,
            })
        })
        .collect();
    found.sort_by(|a, b| b.stamp.cmp(&a.stamp));
    Ok(found)
}

/// The newest legacy `~/skoop-backups/<app>/<stamp>` folder, or a pinned stamp.
pub(crate) fn legacy_stamps(
    peer: &str,
    home: &str,
    app: App,
    log: &Log,
) -> Result<Vec<String>, String> {
    let dir = format!("{}/{}/", base_dir(home), app.dir_name());
    let dir = dir.trim_end_matches('/');
    let command = format!(
        "find '{dir}' -mindepth 1 -maxdepth 1 -type d -printf '%f\\n' 2>/dev/null || true"
    );
    let mut found: Vec<String> = ssh_capture(peer, &command, log)?
        .into_iter()
        .filter(|name| valid_stamp(name))
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    Ok(found)
}

pub(crate) fn legacy_dir(home: &str, app: App, stamp: &str) -> String {
    format!(
        "{}/{}/{stamp}/{}",
        base_dir(home),
        app.dir_name(),
        app.dir_name()
    )
}

pub(crate) fn package_file(home: &str, name: &str) -> String {
    format!("{}/{}", base_dir(home), name)
}

fn valid_stamp(stamp: &str) -> bool {
    let bytes = stamp.as_bytes();
    bytes.len() == 17
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[8..10].iter().all(u8::is_ascii_digit)
        && bytes[11..].iter().all(u8::is_ascii_digit)
}

fn remote_size(peer: &str, file: &str, log: &Log) -> u64 {
    ssh_capture(peer, &format!("stat -c %s '{file}' 2>/dev/null"), log)
        .unwrap_or_default()
        .last()
        .and_then(|line| line.parse().ok())
        .unwrap_or(0)
}

/// Download one remote file with a 2 s progress line and confirm its size.
pub(crate) fn download(
    peer: &str,
    file: &str,
    dest: &Path,
    label: &str,
    log: &Log,
) -> Result<(), String> {
    let total = remote_size(peer, file, log);
    log.line(format!("download: ssh {} cat '{file}'", ssh_argv(peer).join(" ")));
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
    }
    let mut child = Command::new("ssh")
        .args(ssh_argv(peer))
        .arg(format!("cat '{file}'"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("ssh could not start: {err}"))?;
    let Some(source) = child.stdout.take() else {
        return Err("ssh produced no output stream".to_string());
    };
    let mut sink = File::create(dest)
        .map_err(|err| format!("could not create {}: {err}", dest.display()))?;
    let started = Instant::now();
    let mut last = Instant::now();
    let pumped = crate::cleanup::upload::pump(source, &mut sink, |sent| {
        if last.elapsed() < Duration::from_secs(2) {
            return;
        }
        last = Instant::now();
        log.line(skoopub_core::progress::bytes(label, sent, total, started));
    });
    let _ = sink.flush();
    drop(sink);
    let output = child
        .wait_with_output()
        .map_err(|err| format!("ssh exited badly: {err}"))?;
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        if !line.trim().is_empty() {
            log.line(format!("ssh: {}", line.trim()));
        }
    }
    pumped.map_err(|err| format!("download failed: {err}"))?;
    if !output.status.success() {
        return Err(format!("download failed: ssh exited {:?}", output.status.code()));
    }
    let size = std::fs::metadata(dest).map(|meta| meta.len()).unwrap_or(0);
    if total > 0 && size != total {
        return Err(format!(
            "download incomplete: {size} of {total} bytes for {}",
            dest.display()
        ));
    }
    log.line(format!(
        "download: {} MB ({} bytes)",
        size / 1_048_576,
        size
    ));
    Ok(())
}

/// Unpack a package on this machine. A `.tar.zst` needs zstd here; when it is
/// missing the caller falls back to `extract_remote`.
pub(crate) fn extract_local(
    package: &Path,
    stage: &Path,
    apps: &[App],
    log: &Log,
) -> Result<(), String> {
    let mut tar = Command::new(program("tar").ok_or("tar is not installed")?);
    if package.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zst")) {
        let zstd = program("zstd")
            .ok_or_else(|| "zstd is not installed; the remote will decompress instead".to_string())?;
        let mut decoder = Command::new(zstd)
            .args(["-d", "--long=27", "-q", "-c"])
            .arg(package)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("zstd could not start: {err}"))?;
        let source = decoder
            .stdout
            .take()
            .ok_or_else(|| "zstd produced no output stream".to_string())?;
        let status = tar
            .args(["-xf", "-", "-C"])
            .arg(stage)
            .args(apps.iter().map(|app| app.dir_name()))
            .stdin(Stdio::from(source))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|err| format!("tar could not start: {err}"))?;
        let decoded = decoder
            .wait_with_output()
            .map_err(|err| format!("zstd exited badly: {err}"))?;
        log_child("zstd", &decoded, log);
        log_child("tar", &status, log);
        if !status.status.success() || !decoded.status.success() {
            return Err("package extraction failed".to_string());
        }
        return Ok(());
    }

    let output = tar
        .args(["-xzf"])
        .arg(package)
        .arg("-C")
        .arg(stage)
        .args(apps.iter().map(|app| app.dir_name()))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("tar could not start: {err}"))?;
    log_child("tar", &output, log);
    if !output.status.success() {
        return Err("package extraction failed".to_string());
    }
    Ok(())
}

/// Decompress on the remote, extract the one app folder into a temp dir, and
/// stream that folder back. `... | tar -cf - <app>` would create an archive
/// from a path in the remote home - which is empty - instead of reading the
/// package, so every app failed on a machine without a local `zstd`.
fn remote_extract_command(file: &str, app: &str) -> String {
    format!(
        "d=$(mktemp -d) && zstd -dc --long=27 '{file}' | tar -xf - -C \"$d\" '{app}' && tar -cf - -C \"$d\" '{app}'; rc=$?; rm -rf \"$d\"; exit $rc"
    )
}

/// Decompress on the remote and fetch just one app folder, for a machine with no
/// local zstd during the first install.
pub(crate) fn extract_remote(
    peer: &str,
    file: &str,
    stage: &Path,
    app: App,
    log: &Log,
) -> Result<(), String> {
    let command = remote_extract_command(file, app.dir_name());
    log.line(format!("remote extract: ssh {} {command}", ssh_argv(peer).join(" ")));
    let output = Command::new("ssh")
        .args(ssh_argv(peer))
        .arg(&command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|child| child.wait_with_output())
        .map_err(|err| format!("ssh could not start: {err}"))?;
    log_child("ssh", &output, log);
    if !output.status.success() || output.stdout.is_empty() {
        return Err(format!("remote extract failed for {}", app.dir_name()));
    }
    let tar = program("tar").ok_or("tar is not installed")?;
    let mut child = Command::new(tar)
        .args(["-xf", "-", "-C"])
        .arg(stage)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("tar could not start: {err}"))?;
    if let Some(stdin) = child.stdin.take() {
        let mut stdin = stdin;
        let _ = stdin.write_all(&output.stdout);
    }
    let status = child
        .wait_with_output()
        .map_err(|err| format!("tar exited badly: {err}"))?;
    log_child("tar", &status, log);
    if !status.status.success() {
        return Err(format!("tar extract failed for {}", app.dir_name()));
    }
    Ok(())
}

/// The legacy per-app folder: a tar stream saved to a file first (piping ssh
/// into tar deadlocked on Windows), then extracted.
pub(crate) fn download_legacy(
    peer: &str,
    remote_dir: &str,
    stage: &Path,
    app: App,
    log: &Log,
) -> Result<(), String> {
    let tar_file = stage.join(format!("{}.tar", app.dir_name()));
    let excludes = if app == App::Firefox {
        crate::FIREFOX_DOWNLOAD_EXCLUDES
            .iter()
            .map(|pattern| format!(" --exclude='{pattern}'"))
            .collect::<String>()
    } else {
        String::new()
    };
    let command = format!("cd '{remote_dir}' && tar -cf -{excludes} .");
    log.line(format!("tar download: ssh {} '{command}'", ssh_argv(peer).join(" ")));
    let output = Command::new("ssh")
        .args(ssh_argv(peer))
        .arg(&command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|child| child.wait_with_output())
        .map_err(|err| format!("ssh could not start: {err}"))?;
    log_child("ssh", &output, log);
    if !output.status.success() || output.stdout.is_empty() {
        return Err(format!("download failed for {}", app.dir_name()));
    }
    std::fs::write(&tar_file, &output.stdout)
        .map_err(|err| format!("could not write {}: {err}", tar_file.display()))?;
    log.line(format!(
        "download: {} MB",
        output.stdout.len() / 1_048_576
    ));
    let tar = program("tar").ok_or("tar is not installed")?;
    let extracted = Command::new(tar)
        .args(["-xf"])
        .arg(&tar_file)
        .arg("-C")
        .arg(stage)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("tar could not start: {err}"))?;
    log_child("tar", &extracted, log);
    let _ = std::fs::remove_file(&tar_file);
    if !extracted.status.success() {
        return Err(format!("extract failed for {}", app.dir_name()));
    }
    Ok(())
}

fn log_child(label: &str, output: &std::process::Output, log: &Log) {
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        if !line.trim().is_empty() {
            log.line(format!("{label}: {}", line.trim()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_dashed_timestamp_names_are_snapshots() {
        assert!(valid_stamp("2026-12-02-000338"));
        assert!(!valid_stamp("2026-12-02"));
        assert!(!valid_stamp("20261202-000338"));
        assert!(!valid_stamp("2026-12-02-00033x"));
        assert!(!valid_stamp(""));
    }

    #[test]
    fn remote_extraction_unpacks_the_app_before_streaming_it_back() {
        let command = remote_extract_command("/home/keios/skoop-backups/x.tar.zst", "firefox");
        assert!(
            command.contains("tar -xf - -C \"$d\" 'firefox'"),
            "{command}"
        );
        assert!(
            command.contains("tar -cf - -C \"$d\" 'firefox'"),
            "{command}"
        );
        assert!(!command.contains("| tar -cf - firefox"), "{command}");
    }

    #[test]
    fn package_names_split_into_a_stamp() {
        let name = "2026-12-02-000338.tar.zst";
        let stamp = name
            .strip_suffix(".tar.zst")
            .or_else(|| name.strip_suffix(".tar.gz"));
        assert_eq!(stamp, Some("2026-12-02-000338"));
    }
}
