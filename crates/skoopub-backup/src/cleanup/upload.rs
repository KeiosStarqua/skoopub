//! The remote half: one compressed tar stream into `ssh`, the `scp -r` fallback
//! for a host without tar, the remote file-count verification and the upload
//! progress line the shutdown log needs.

use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use skoopub_core::{find_program, path_dirs};

use super::stage::dir_size;
use super::Log;
use crate::remote::{scp_argv, ssh_argv, upload_dir};

/// `ssh` and `scp` are the only transport; Windows ships both as an optional
/// feature, so this is checked once before the first upload.
pub(crate) fn check_tools() -> Result<(), String> {
    for tool in ["ssh", "scp"] {
        if find_program(tool, &path_dirs()).is_none() {
            return Err(format!("{tool} is not installed (enable Windows OpenSSH Client)."));
        }
    }
    Ok(())
}

/// Run the remote command and return its stdout; stderr is logged line by line.
fn ssh_capture(peer: &str, remote: &str, log: &Log) -> (bool, String) {
    match Command::new("ssh").args(ssh_argv(peer)).arg(remote).output() {
        Ok(output) => {
            let text = String::from_utf8_lossy(&output.stdout).to_string();
            for line in String::from_utf8_lossy(&output.stderr).lines() {
                if !line.trim().is_empty() {
                    log.line(format!("ssh: {}", line.trim()));
                }
            }
            (output.status.success(), text)
        }
        Err(err) => (false, err.to_string()),
    }
}

/// Upload `local` (one staging folder) to `<remote path>/<stamp>/<folder>`,
/// verify it and return the `peer:path` the log calls a backup.
#[allow(clippy::too_many_arguments)]
pub(crate) fn send(
    local: &Path,
    stamp: &str,
    peer: &str,
    folder: &str,
    remote_path: &str,
    required: &[String],
    min_files: usize,
    log: &Log,
) -> Result<String, String> {
    log.line(format!("ssh command: ssh {} printf %s \"$HOME\"", ssh_argv(peer).join(" ")));
    let (ok, output) = ssh_capture(peer, "printf %s \"$HOME\"", log);
    if !ok {
        return Err(format!("ssh to {peer} failed: {output}"));
    }
    let remote_home = output.lines().last().unwrap_or("").trim().to_string();
    if remote_home.is_empty() {
        return Err("Could not determine the remote home directory.".to_string());
    }
    let dir = upload_dir(&remote_home, remote_path, stamp, folder);
    log.line(format!("remote home: {remote_home}"));
    log.line(format!("remote destination: {peer}:{dir}"));

    log.line(format!(
        "ssh command: ssh {} mkdir -p '{dir}'",
        ssh_argv(peer).join(" ")
    ));
    if !ssh_capture(peer, &format!("mkdir -p '{dir}'"), log).0 {
        return Err("Could not create the remote backup folder.".to_string());
    }

    let remote_tar = match ssh_capture(peer, "command -v tar >/dev/null 2>&1; echo $?", log) {
        (true, text) => text.lines().last().unwrap_or("").trim() == "0",
        (false, _) => false,
    };
    let local_tar = find_program("tar", &path_dirs());
    match (local_tar, remote_tar) {
        (Some(tar), true) => stream(&tar, local, peer, &dir, log)?,
        _ => scp_copy(local, peer, &dir, log)?,
    }

    let count = verify(peer, &dir, folder, required, min_files, log)?;
    log.line(format!("upload verified: {folder} {count} files at {peer}:{dir}"));
    Ok(format!("{peer}:{dir}/{folder}"))
}

/// The remote verification script: every required path must exist under the
/// copied folder and at least `min_files` files must be there.
pub(crate) fn verify_script(dir: &str, required: &[String], min_files: usize) -> String {
    let mut checks = String::new();
    for path in required {
        checks.push_str(&format!("if [ ! -e \"$d/{path}\" ]; then exit 2; fi; "));
    }
    format!(
        "d='{dir}'; {checks}n=$(find \"$d\" -type f | wc -l); if [ \"$n\" -lt {min_files} ]; then exit 3; fi; echo \"$n\""
    )
}

fn verify(
    peer: &str,
    dir: &str,
    folder: &str,
    required: &[String],
    min_files: usize,
    log: &Log,
) -> Result<usize, String> {
    let script = verify_script(&format!("{dir}/{folder}"), required, min_files);
    log.line(format!("verify command: ssh {} {script}", ssh_argv(peer).join(" ")));
    let (ok, text) = ssh_capture(peer, &script, log);
    if !ok {
        return Err(format!("Remote backup verification failed for {folder}."));
    }
    let count: usize = text
        .lines()
        .last()
        .unwrap_or("")
        .trim()
        .parse()
        .unwrap_or(0);
    if count < min_files {
        return Err(format!(
            "Remote backup for {folder} is empty or unreadable; refusing to remove any auth state."
        ));
    }
    Ok(count)
}

/// `tar -czf - | ssh tar -xzf -` needs both sides: per-file scp over the tailnet
/// took ~10 minutes for one Firefox profile.
fn stream(tar: &Path, local: &Path, peer: &str, dir: &str, log: &Log) -> Result<(), String> {
    let parent = local
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", local.display()))?;
    let leaf = local
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .ok_or_else(|| format!("{} has no folder name", local.display()))?;
    let total = dir_size(local);

    let mut producer = Command::new(tar)
        .arg("-czf")
        .arg("-")
        .arg("-C")
        .arg(parent)
        .arg(&leaf)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("tar could not start: {err}"))?;
    let mut consumer = Command::new("ssh")
        .args(ssh_argv(peer))
        .arg(format!("tar -xzf - -C '{dir}'"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("ssh could not start: {err}"))?;

    let Some(source) = producer.stdout.take() else {
        return Err("tar produced no output stream".to_string());
    };
    let Some(sink) = consumer.stdin.take() else {
        return Err("ssh accepted no input stream".to_string());
    };

    let started = Instant::now();
    let mut last = Instant::now();
    let mut last_percent = u64::MAX;
    let pumped = pump(source, sink, |sent| {
        if last.elapsed() < Duration::from_secs(2) {
            return;
        }
        last = Instant::now();
        let elapsed = started.elapsed().as_secs_f64().max(1.0);
        let megabytes = sent as f64 / 1_048_576.0;
        if total > 0 {
            let percent = ((sent * 100) / total.max(1)).min(99);
            if percent != last_percent {
                last_percent = percent;
                log.line(format!(
                    "{leaf} upload: {percent}% ({megabytes:.1} / {:.1} MB, {:.1} MB/s)",
                    total as f64 / 1_048_576.0,
                    megabytes / elapsed
                ));
            }
        } else {
            log.line(format!(
                "{leaf} upload: {megabytes:.1} MB ({:.1} MB/s)",
                megabytes / elapsed
            ));
        }
    });

    let produced = producer.wait_with_output();
    let consumed = consumer.wait_with_output();
    log_stream_output("tar/ssh", &produced, log);
    let ssh_ok = matches!(&consumed, Ok(output) if output.status.success());
    if let Ok(output) = &consumed {
        for line in String::from_utf8_lossy(&output.stderr).lines() {
            if !line.trim().is_empty() {
                log.line(format!("tar/ssh: {}", line.trim()));
            }
        }
    }
    if !ssh_ok {
        return Err("tar-over-ssh upload failed.".to_string());
    }
    if let Err(err) = pumped {
        return Err(format!("tar-over-ssh upload failed: {err}"));
    }
    if !matches!(&produced, Ok(output) if output.status.success()) {
        return Err("tar-over-ssh upload failed (tar exited non-zero).".to_string());
    }
    Ok(())
}

fn log_stream_output(label: &str, produced: &io::Result<std::process::Output>, log: &Log) {
    if let Ok(output) = produced {
        let lines: Vec<String> = String::from_utf8_lossy(&output.stderr)
            .lines()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect();
        for line in lines.iter().rev().take(20).rev() {
            log.line(format!("{label}: {line}"));
        }
    }
}

fn scp_copy(local: &Path, peer: &str, dir: &str, log: &Log) -> Result<(), String> {
    log.line(format!(
        "scp command: scp {} -r \"{}\" \"{peer}:{dir}/\"",
        scp_argv().join(" "),
        local.display()
    ));
    let output = Command::new("scp")
        .args(scp_argv())
        .arg("-r")
        .arg(local)
        .arg(format!("{peer}:{dir}/"))
        .output()
        .map_err(|err| format!("scp could not start: {err}"))?;
    for line in String::from_utf8_lossy(&output.stdout)
        .lines()
        .chain(String::from_utf8_lossy(&output.stderr).lines())
    {
        if !line.trim().is_empty() {
            log.line(format!("scp: {}", line.trim()));
        }
    }
    if !output.status.success() {
        return Err("scp upload failed.".to_string());
    }
    Ok(())
}

/// Copy the child's own stdout into the ssh stdin while reporting progress. The
/// two halves are separate processes here (not `cmd /c tar | ssh`) so the bytes
/// can be counted and a dead ssh side is visible instead of silently truncated.
pub(crate) fn pump<R: Read, W: Write>(
    mut source: R,
    mut sink: W,
    mut report: impl FnMut(u64),
) -> io::Result<u64> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut sent = 0u64;
    loop {
        let read = source.read(&mut buffer)?;
        if read == 0 {
            return Ok(sent);
        }
        sink.write_all(&buffer[..read])?;
        sent += read as u64;
        report(sent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn verify_script_checks_required_paths_then_the_minimum_count() {
        let script = verify_script(
            "/home/u/skoop-backups/atuin/2026-11-29-120000/atuin",
            &["data/history.db".to_string()],
            2,
        );
        assert!(script.starts_with("d='/home/u/skoop-backups/atuin/2026-11-29-120000/atuin'; "));
        assert!(script.contains("if [ ! -e \"$d/data/history.db\" ]; then exit 2; fi; "));
        assert!(script.contains("if [ \"$n\" -lt 2 ]; then exit 3; fi; echo \"$n\""));
        let empty = verify_script("/x/y", &[], 1);
        assert!(!empty.contains("exit 2"));
        assert!(empty.contains("lt 1"));
    }

    #[test]
    fn pump_copies_every_byte_and_reports_the_running_total() {
        let data = vec![7u8; 200_000];
        let mut sink: Vec<u8> = Vec::new();
        let mut reports = Vec::new();
        let sent = pump(Cursor::new(data.clone()), &mut sink, |bytes| reports.push(bytes)).unwrap();
        assert_eq!(sent, data.len() as u64);
        assert_eq!(sink, data);
        assert_eq!(reports.last(), Some(&(data.len() as u64)));
        assert!(reports.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn pump_propagates_a_write_failure_instead_of_truncating() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "gone"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let err = pump(Cursor::new(vec![1u8; 16]), Full, |_| {}).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }
}
