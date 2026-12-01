//! The remote half: one compressed tar stream into `ssh`, the `scp -r` fallback
//! for a host without tar, the remote file-count verification and the upload
//! progress line the shutdown log needs. Every staged snapshot travels in the
//! same stream, so a run opens one connection instead of one per app.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use skoopub_core::{find_program, path_dirs, scoop_roots};

use super::stage::dir_size;
use super::Log;
use crate::remote::{scp_argv, ssh_argv, ssh_stream_argv, upload_dir};

/// One staged folder and where it lands under the remote home.
pub(crate) struct Bundle {
    pub folder: String,
    pub remote_path: String,
    pub required: Vec<String>,
    pub min_files: usize,
}

/// `ssh` and `scp` are the only transport; Windows ships both as an optional
/// feature, so this is checked once before the first upload.
pub(crate) fn check_tools() -> Result<(), String> {
    for tool in ["ssh", "scp"] {
        if find_program(tool, &path_dirs()).is_none() {
            return Err(format!(
                "{tool} is not installed (enable Windows OpenSSH Client)."
            ));
        }
    }
    Ok(())
}

/// `tar` and `zstd` come from Scoop, which is not always on the task's PATH.
fn tool(name: &str) -> Option<PathBuf> {
    let mut dirs = path_dirs();
    dirs.extend(scoop_roots().into_iter().map(|root| root.join("shims")));
    find_program(name, &dirs)
}

/// Run the remote command and return its stdout; stderr is logged line by line.
fn ssh_capture(peer: &str, remote: &str, log: &Log) -> (bool, String) {
    match Command::new("ssh")
        .args(ssh_argv(peer))
        .arg(remote)
        .output()
    {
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

fn has_tool(peer: &str, name: &str, log: &Log) -> bool {
    match ssh_capture(peer, &format!("command -v {name} >/dev/null 2>&1; echo $?"), log) {
        (true, text) => text.lines().last().unwrap_or("").trim() == "0",
        (false, _) => false,
    }
}

/// Upload every staged folder as ONE package (`<stamp>.tar.zst`) under
/// `~/skoop-backups`, then verify its integrity and contents on the remote.
pub(crate) fn send_all(
    staging: &Path,
    stamp: &str,
    peer: &str,
    bundles: &[Bundle],
    log: &Log,
) -> Result<Vec<String>, String> {
    if bundles.is_empty() {
        return Ok(Vec::new());
    }
    log.line(format!(
        "ssh command: ssh {} printf %s \"$HOME\"",
        ssh_argv(peer).join(" ")
    ));
    let (ok, output) = ssh_capture(peer, "printf %s \"$HOME\"", log);
    if !ok {
        return Err(format!("ssh to {peer} failed: {output}"));
    }
    let remote_home = output.lines().last().unwrap_or("").trim().to_string();
    if remote_home.is_empty() {
        return Err("Could not determine the remote home directory.".to_string());
    }
    log.line(format!("remote home: {remote_home}"));
    let base = format!("{}/skoop-backups", remote_home.trim_end_matches('/'));

    let local_tar = tool("tar");
    let remote_tar = has_tool(peer, "tar", log);
    if local_tar.is_none() || !remote_tar {
        // No tar on one side: fall back to the legacy per-app folders over scp.
        let dirs: Vec<String> = bundles
            .iter()
            .map(|bundle| upload_dir(&remote_home, &bundle.remote_path, stamp, &bundle.folder))
            .collect();
        for (bundle, dir) in bundles.iter().zip(&dirs) {
            log.line(format!(
                "ssh command: ssh {} mkdir -p '{dir}'",
                ssh_argv(peer).join(" ")
            ));
            if !ssh_capture(peer, &format!("mkdir -p '{dir}'"), log).0 {
                return Err("Could not create the remote backup folder.".to_string());
            }
            scp_copy(&staging.join(&bundle.folder), peer, dir, log)?;
        }
        let mut labels = Vec::new();
        for (bundle, dir) in bundles.iter().zip(&dirs) {
            let count = verify(
                peer,
                dir,
                &bundle.folder,
                &bundle.required,
                bundle.min_files,
                log,
            )?;
            log.line(format!(
                "upload verified: {} {count} files at {peer}:{dir}",
                bundle.folder
            ));
            labels.push(format!("{peer}:{dir}/{}", bundle.folder));
        }
        return Ok(labels);
    }

    let zstd = tool("zstd").filter(|_| has_tool(peer, "zstd", log));
    let name = if zstd.is_some() {
        format!("{stamp}.tar.zst")
    } else {
        format!("{stamp}.tar.gz")
    };
    let package = format!("{base}/{name}");
    let partial = format!("{package}.partial");
    // The package replaces any earlier same-stamp one; the `.partial` rename
    // means a broken upload never looks like a finished backup.
    let remote = format!(
        "set -e; mkdir -p '{base}'; cat > '{partial}'; mv '{partial}' '{package}'"
    );
    stream(
        &local_tar.unwrap_or_default(),
        staging,
        peer,
        bundles,
        zstd.as_deref(),
        &remote,
        log,
    )?;

    let script = package_verify_script(&package, stamp, bundles, zstd.is_some());
    log.line(format!(
        "verify command: ssh {} {script}",
        ssh_argv(peer).join(" ")
    ));
    let (ok, text) = ssh_capture(peer, &script, log);
    if !ok {
        return Err("Remote package verification failed; refusing to remove any auth state.".to_string());
    }
    let count: usize = text
        .lines()
        .last()
        .unwrap_or("")
        .trim()
        .parse()
        .unwrap_or(0);
    if count == 0 {
        return Err(
            "Remote package is unreadable; refusing to remove any auth state.".to_string(),
        );
    }
    log.line(format!("upload verified: package {count} files at {peer}:{package}"));
    Ok(vec![format!("{peer}:{package}")])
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
    log.line(format!(
        "verify command: ssh {} {script}",
        ssh_argv(peer).join(" ")
    ));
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

/// The remote integrity check: `zstd -t` proves the stream arrived whole, the tar
/// listing proves every app folder (and its required files) is inside.
pub(crate) fn package_verify_script(
    package: &str,
    stamp: &str,
    bundles: &[Bundle],
    zstd: bool,
) -> String {
    let mut checks = String::new();
    for bundle in bundles {
        checks.push_str(&format!(
            " n=$(grep -c '^{}/' \"$list\"); if [ \"$n\" -lt {} ]; then exit 3; fi;",
            bundle.folder, bundle.min_files
        ));
        for path in &bundle.required {
            // tar lists a directory with a trailing slash, so accept both forms.
            checks.push_str(&format!(
                " {{ grep -Fqx '{folder}/{path}' \"$list\" || grep -Fqx '{folder}/{path}/' \"$list\"; }} || exit 2;",
                folder = bundle.folder
            ));
        }
    }
    format!(
        "set -e; {test}; list=\"$HOME/.skoop-verify-{stamp}\"; {decode} \"{package}\" | tar -tf - > \"$list\";{checks} wc -l < \"$list\"; rm -f \"$list\"",
        test = if zstd {
            format!("zstd -t '{package}' >/dev/null 2>&1")
        } else {
            format!("gzip -t '{package}'")
        },
        decode = if zstd { "zstd -dc" } else { "gzip -dc" },
    )
}

/// `tar | zstd | ssh` (or `tar -czf | ssh` without zstd): both sides are separate
/// processes so the bytes can be counted and a dead ssh side is visible instead
/// of silently truncated.
/// Write the staged folders into one local package (`tar` + `zstd`, or `tar -z`
/// when zstd is absent) for a transport that uploads a file, such as R2.
pub(crate) fn build_package(
    staging: &Path,
    bundles: &[Bundle],
    destination: &Path,
    log: &Log,
) -> Result<(), String> {
    let folders: Vec<&str> = bundles.iter().map(|bundle| bundle.folder.as_str()).collect();
    if folders.is_empty() {
        return Err("nothing staged to package".to_string());
    }
    let tar = tool("tar").ok_or("tar is not installed")?;
    let zstd = tool("zstd");
    log.line(format!(
        "package: {} ({} staged folders, {})",
        destination.display(),
        folders.len(),
        if zstd.is_some() { "zstd -19" } else { "gzip" }
    ));
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
    }
    match &zstd {
        Some(zstd) => {
            let mut tar_child = Command::new(&tar)
                .arg("-cf")
                .arg("-")
                .arg("-C")
                .arg(staging)
                .args(&folders)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|err| format!("tar could not start: {err}"))?;
            let tar_output = tar_child
                .stdout
                .take()
                .ok_or_else(|| "tar produced no output stream".to_string())?;
            let zstd_output = Command::new(zstd)
                .args(["-19", "--long=27", "-T4", "-q", "-o"])
                .arg(destination)
                .stdin(Stdio::from(tar_output))
                .output()
                .map_err(|err| format!("zstd could not start: {err}"))?;
            let tar_status = tar_child
                .wait_with_output()
                .map_err(|err| format!("tar could not be waited on: {err}"))?;
            if !tar_status.status.success() {
                return Err(format!(
                    "tar failed: {}",
                    String::from_utf8_lossy(&tar_status.stderr).trim()
                ));
            }
            if !zstd_output.status.success() {
                return Err(format!(
                    "zstd failed: {}",
                    String::from_utf8_lossy(&zstd_output.stderr).trim()
                ));
            }
        }
        None => {
            let output = Command::new(&tar)
                .arg("-czf")
                .arg(destination)
                .arg("-C")
                .arg(staging)
                .args(&folders)
                .output()
                .map_err(|err| format!("tar could not start: {err}"))?;
            if !output.status.success() {
                return Err(format!(
                    "tar -czf failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
        }
    }
    let size = fs::metadata(destination)
        .map_err(|err| format!("package {} was not written: {err}", destination.display()))?
        .len();
    log.line(format!(
        "package ready: {} ({:.1} MB)",
        destination.display(),
        size as f64 / 1_048_576.0
    ));
    Ok(())
}

fn stream(
    tar: &Path,
    staging: &Path,
    peer: &str,
    bundles: &[Bundle],
    zstd: Option<&Path>,
    remote: &str,
    log: &Log,
) -> Result<(), String> {
    // The stream is compressed, so its final size is unknown: report the bytes
    // sent and the rate, and keep the raw staging size in the log line instead
    // of feeding it to a percentage that would stop at the ratio.
    let raw = dir_size(staging);
    log.line(format!(
        "staging size: {:.1} MB before compression",
        raw as f64 / 1_048_576.0
    ));
    let folders: Vec<&str> = bundles.iter().map(|bundle| bundle.folder.as_str()).collect();
    let compress = match zstd {
        Some(path) => format!("{} -19 --long=27 -T4 -q -c", path.display()),
        None => "(tar -z)".to_string(),
    };
    log.line(format!(
        "stream command: tar -cf - -C \"{}\" {} | {compress} | ssh {} {remote}",
        staging.display(),
        folders.join(" "),
        ssh_stream_argv(peer).join(" ")
    ));
    log.line(format!(
        "compression: {}",
        if zstd.is_some() {
            "zstd -19 --long=27, one package"
        } else {
            "gzip (zstd not found locally or on the remote)"
        }
    ));

    // Without zstd the gzip filter stays inside tar: Windows ships no gzip.exe.
    let mut command = Command::new(tar);
    command
        .arg(if zstd.is_some() { "-cf" } else { "-czf" })
        .arg("-")
        .arg("-C")
        .arg(staging);
    for folder in &folders {
        command.arg(folder);
    }
    let mut producer = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("tar could not start: {err}"))?;
    let tar_output = producer
        .stdout
        .take()
        .ok_or_else(|| "tar produced no output stream".to_string())?;

    let (source, compressor): (Box<dyn Read>, Option<Child>) = match zstd {
        Some(path) => {
            let mut child = Command::new(path)
                .args(["-19", "--long=27", "-T4", "-q", "-c"])
                .stdin(Stdio::from(tar_output))
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|err| format!("zstd could not start: {err}"))?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| "zstd produced no output stream".to_string())?;
            (Box::new(stdout), Some(child))
        }
        None => (Box::new(tar_output), None),
    };

    let mut consumer = Command::new("ssh")
        .args(ssh_stream_argv(peer))
        .arg(&remote)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("ssh could not start: {err}"))?;
    let Some(sink) = consumer.stdin.take() else {
        return Err("ssh accepted no input stream".to_string());
    };

    let started = Instant::now();
    let mut last = Instant::now();
    let label = "backup upload".to_string();
    let pumped = pump(source, sink, |sent| {
        if last.elapsed() < Duration::from_secs(2) {
            return;
        }
        last = Instant::now();
        log.line(skoopub_core::progress::bytes(&label, sent, 0, started));
    });
    if let Ok(sent) = &pumped {
        log.line(format!(
            "package size: {:.1} MB compressed from {:.1} MB raw ({}%)",
            *sent as f64 / 1_048_576.0,
            raw as f64 / 1_048_576.0,
            if raw > 0 {
                (*sent as f64 * 100.0 / raw as f64).round() as u64
            } else {
                0
            }
        ));
    }

    let produced = producer.wait_with_output();
    let compressed = compressor.map(|child| child.wait_with_output());
    let consumed = consumer.wait_with_output();
    log_stream_output("tar/ssh", &produced, log);
    if let Some(Ok(output)) = &compressed {
        log_stream_output("zstd", &Ok(output.clone()), log);
    }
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
    if let Some(Ok(output)) = compressed {
        if !output.status.success() {
            return Err("tar-over-ssh upload failed (zstd exited non-zero).".to_string());
        }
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

    fn bundle(folder: &str, remote_path: &str) -> Bundle {
        Bundle {
            folder: folder.to_string(),
            remote_path: remote_path.to_string(),
            required: Vec::new(),
            min_files: 1,
        }
    }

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
    fn package_verify_script_tests_the_archive_then_each_folder() {
        let bundles = [
            Bundle {
                folder: "firefox".to_string(),
                remote_path: "skoop-backups/firefox".to_string(),
                required: vec!["profiles.ini".to_string()],
                min_files: 3,
            },
            Bundle {
                folder: "atuin".to_string(),
                remote_path: "skoop-backups/atuin".to_string(),
                required: vec!["data/history.db".to_string()],
                min_files: 2,
            },
        ];
        let script = package_verify_script(
            "/home/u/skoop-backups/2026-12-02-000338.tar.zst",
            "2026-12-02-000338",
            &bundles,
            true,
        );
        assert!(script.starts_with("set -e; zstd -t '/home/u/skoop-backups/2026-12-02-000338.tar.zst' >/dev/null 2>&1; "));
        assert!(script.contains("zstd -dc \"/home/u/skoop-backups/2026-12-02-000338.tar.zst\" | tar -tf - > \"$list\";"));
        assert!(script.contains("n=$(grep -c '^firefox/' \"$list\"); if [ \"$n\" -lt 3 ]; then exit 3; fi;"));
        assert!(script.contains("{ grep -Fqx 'firefox/profiles.ini' \"$list\" || grep -Fqx 'firefox/profiles.ini/' \"$list\"; } || exit 2;"));
        assert!(script.contains("{ grep -Fqx 'atuin/data/history.db' \"$list\" || grep -Fqx 'atuin/data/history.db/' \"$list\"; } || exit 2;"));
        assert!(script.ends_with(" wc -l < \"$list\"; rm -f \"$list\""));
        let gzip = package_verify_script("/x/y.tar.gz", "s", &bundles[..1], false);
        assert!(gzip.contains("gzip -t '/x/y.tar.gz'"));
        assert!(gzip.contains("gzip -dc \"/x/y.tar.gz\""));
    }

    #[test]
    fn pump_copies_every_byte_and_reports_the_running_total() {
        let data = vec![7u8; 200_000];
        let mut sink: Vec<u8> = Vec::new();
        let mut reports = Vec::new();
        let sent = pump(Cursor::new(data.clone()), &mut sink, |bytes| {
            reports.push(bytes)
        })
        .unwrap();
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
