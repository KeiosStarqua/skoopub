//! Pure string builders for the ssh/tar stream and its scp fallback. Nothing
//! here spawns a process; the runtime layer owns exit codes and progress.

use crate::{App, FIREFOX_DOWNLOAD_EXCLUDES};

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Direction {
    Upload,
    Download,
}

/// The restore script's ssh argv: `-n` keeps four parallel children from
/// fighting over console stdin, BatchMode avoids a prompt, the keepalives reap
/// a dead tailnet session. The two extra flags (`StrictHostKeyChecking`,
/// `ConnectTimeout`) are in the same argv in both scripts.
const SSH_FLAGS: [&str; 13] = [
    "-n",
    "-o",
    "StrictHostKeyChecking=accept-new",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "LogLevel=ERROR",
    "-o",
    "BatchMode=yes",
    "-o",
    "ServerAliveInterval=15",
    "-o",
    "ServerAliveCountMax=3",
];

const SCP_FLAGS: [&str; 8] = [
    "-o",
    "StrictHostKeyChecking=accept-new",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "LogLevel=ERROR",
    "-o",
    "BatchMode=yes",
];

/// `~/skoop-backups/<app>/<stamp>/<app>` under the remote home, with POSIX
/// separators even when built on Windows.
pub fn remote_snapshot_dir(app: App, stamp: &str, remote_base: &str) -> String {
    format!(
        "{}/skoop-backups/{}/{stamp}/{}",
        remote_base.trim_end_matches('/'),
        app.dir_name(),
        app.dir_name()
    )
}

/// `<remote home>/<remote path>/<stamp>/<folder>` with POSIX separators. The
/// runtime layer passes this as one `ssh` argument, so no local quoting.
pub fn upload_dir(remote_home: &str, remote_path: &str, stamp: &str, folder: &str) -> String {
    format!(
        "{}/{}/{stamp}/{folder}",
        remote_home.trim_end_matches('/'),
        remote_path.trim_matches('/')
    )
}

/// The argv the runtime layer spawns: flags, then the peer. Rendering it as a
/// string is only for the log lines above.
pub fn ssh_argv(peer: &str) -> Vec<String> {
    let mut args: Vec<String> = SSH_FLAGS.iter().map(|s| s.to_string()).collect();
    args.push(peer.to_string());
    args
}

/// The upload consumer: `-n` points ssh's stdin at /dev/null, so the remote
/// `tar -xzf -` would read EOF and extract nothing. The stream passes an
/// explicit pipe instead, so this argv drops the flag.
pub fn ssh_stream_argv(peer: &str) -> Vec<String> {
    ssh_argv(peer)
        .into_iter()
        .filter(|arg| arg != "-n")
        .collect()
}

pub fn scp_argv() -> Vec<String> {
    SCP_FLAGS.iter().map(|s| s.to_string()).collect()
}

fn quote_args<I, S>(args: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .map(|a| format!("\"{}\"", a.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn ssh_prefix(peer: &str) -> String {
    format!("ssh {}", quote_args(ssh_argv(peer)))
}

fn scp_prefix() -> String {
    format!("scp {}", quote_args(scp_argv()))
}

/// The documented tar stream. `Download` is the restore side
/// (`cd '<folder>' && tar -cf - ... .`); `Upload` is the cleanup side
/// (`tar -czf - ... | ssh ... tar -xzf - -C '<folder>'`). `<staging>` is a
/// placeholder the runtime replaces with its staging directory.
pub fn ssh_tar_command(
    app: App,
    stamp: &str,
    remote_user_host: &str,
    remote_base: &str,
    direction: Direction,
) -> String {
    let dir = remote_snapshot_dir(app, stamp, remote_base);
    let ssh = ssh_prefix(remote_user_host);
    match direction {
        Direction::Download => {
            let excludes = if app == App::Firefox {
                let mut s = String::new();
                for pattern in FIREFOX_DOWNLOAD_EXCLUDES {
                    s.push_str(&format!(" --exclude='{pattern}'"));
                }
                s
            } else {
                String::new()
            };
            format!("{ssh} \"cd '{dir}' && tar -cf -{excludes} .\"")
        }
        Direction::Upload => {
            let local = format!("<staging>/{}", app.dir_name());
            let ssh = format!("ssh {}", quote_args(ssh_stream_argv(remote_user_host)));
            format!(
                "tar -czf - -C \"{local}\" {} | {ssh} \"tar -xzf - -C '{dir}'\"",
                app.dir_name()
            )
        }
    }
}

/// The scp fallback used when either side has no tar (upload) or the tar
/// download failed (restore).
pub fn scp_fallback_command(
    app: App,
    stamp: &str,
    remote_user_host: &str,
    remote_base: &str,
    direction: Direction,
) -> String {
    let dir = remote_snapshot_dir(app, stamp, remote_base);
    let scp = scp_prefix();
    match direction {
        Direction::Download => {
            format!("{scp} \"-r\" \"{remote_user_host}:{dir}\" \"<staging>\"")
        }
        Direction::Upload => {
            format!(
                "{scp} \"-r\" \"<staging>/{}\" \"{remote_user_host}:{dir}/\"",
                app.dir_name()
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: &str = "keios@acer-ubuntu";
    const HOME: &str = "/home/keios";
    const STAMP: &str = "2026-11-29-120000";

    #[test]
    fn remote_dir_matches_the_documented_layout() {
        assert_eq!(
            remote_snapshot_dir(App::Ssh, STAMP, HOME),
            "/home/keios/skoop-backups/ssh/2026-11-29-120000/ssh"
        );
        assert_eq!(
            remote_snapshot_dir(App::Vicinae, STAMP, "/home/keios/"),
            "/home/keios/skoop-backups/vicinae/2026-11-29-120000/vicinae"
        );
    }

    #[test]
    fn download_command_has_all_ssh_flags_and_a_quoted_remote_command() {
        let got = ssh_tar_command(App::Vicinae, STAMP, PEER, HOME, Direction::Download);
        assert_eq!(
            got,
            concat!(
                "ssh \"-n\" \"-o\" \"StrictHostKeyChecking=accept-new\" \"-o\" \"ConnectTimeout=10\" ",
                "\"-o\" \"LogLevel=ERROR\" \"-o\" \"BatchMode=yes\" \"-o\" \"ServerAliveInterval=15\" ",
                "\"-o\" \"ServerAliveCountMax=3\" \"keios@acer-ubuntu\" ",
                "\"cd '/home/keios/skoop-backups/vicinae/2026-11-29-120000/vicinae' && tar -cf - .\""
            )
        );
        for flag in [
            "\"-n\"",
            "\"-o\" \"BatchMode=yes\"",
            "\"-o\" \"LogLevel=ERROR\"",
            "\"-o\" \"ServerAliveInterval=15\"",
            "\"-o\" \"ServerAliveCountMax=3\"",
        ] {
            assert!(got.contains(flag), "missing {flag}");
        }
    }

    #[test]
    fn firefox_download_excludes_the_deep_cache_folders() {
        let got = ssh_tar_command(App::Firefox, STAMP, PEER, HOME, Direction::Download);
        for pattern in FIREFOX_DOWNLOAD_EXCLUDES {
            assert!(
                got.contains(&format!("--exclude='{pattern}'")),
                "missing {pattern}"
            );
        }
        assert!(got.contains("&& tar -cf - --exclude='cache'"));
        let ssh = ssh_tar_command(App::Ssh, STAMP, PEER, HOME, Direction::Download);
        assert!(!ssh.contains("--exclude"));
    }

    #[test]
    fn upload_command_pipes_tar_into_the_remote_extract() {
        let got = ssh_tar_command(App::Atuin, STAMP, PEER, HOME, Direction::Upload);
        assert!(got.starts_with("tar -czf - -C \"<staging>/atuin\" atuin | ssh "));
        assert!(got.ends_with(
            "\"tar -xzf - -C '/home/keios/skoop-backups/atuin/2026-11-29-120000/atuin'\""
        ));
        // `-n` would detach the stream from the pipe and the remote tar would
        // read EOF; only the capture-style calls keep it.
        assert!(!got.contains("\"-n\""));
        assert!(got.contains("\"-o\" \"BatchMode=yes\""));
        assert!(got.contains("\"keios@acer-ubuntu\""));
    }

    #[test]
    fn stream_argv_keeps_every_flag_but_no_stdin_rewrite() {
        let stream = ssh_stream_argv(PEER);
        assert!(!stream.contains(&"-n".to_string()));
        assert_eq!(stream.len(), ssh_argv(PEER).len() - 1);
        assert_eq!(stream.last(), Some(&PEER.to_string()));
        assert!(stream.contains(&"ServerAliveInterval=15".to_string()));
    }

    #[test]
    fn scp_fallback_has_both_endpoints_and_the_standard_options() {
        let down = scp_fallback_command(App::Repos, STAMP, PEER, HOME, Direction::Download);
        assert_eq!(
            down,
            concat!(
                "scp \"-o\" \"StrictHostKeyChecking=accept-new\" \"-o\" \"ConnectTimeout=10\" ",
                "\"-o\" \"LogLevel=ERROR\" \"-o\" \"BatchMode=yes\" \"-r\" ",
                "\"keios@acer-ubuntu:/home/keios/skoop-backups/repos/2026-11-29-120000/repos\" \"<staging>\""
            )
        );
        let up = scp_fallback_command(App::Repos, STAMP, PEER, HOME, Direction::Upload);
        assert!(up.contains("\"<staging>/repos\""));
        assert!(up.ends_with("/repos/\""));
    }

    #[test]
    fn quoting_keeps_the_peer_a_single_argument() {
        let got = ssh_tar_command(App::Ssh, STAMP, PEER, HOME, Direction::Download);
        assert_eq!(got.matches("\"keios@acer-ubuntu\"").count(), 1);
        assert_eq!(got.matches("\"cd '").count(), 1);
    }

    #[test]
    fn upload_dir_joins_the_snapshot_path_with_posix_separators() {
        assert_eq!(
            upload_dir("/home/keios/", "skoop-backups/firefox", STAMP, "firefox"),
            "/home/keios/skoop-backups/firefox/2026-11-29-120000/firefox"
        );
        assert_eq!(
            upload_dir("/home/keios", "/skoop-backups/custom/", STAMP, "custom-foo"),
            "/home/keios/skoop-backups/custom/2026-11-29-120000/custom-foo"
        );
        assert_eq!(
            ssh_argv(PEER),
            vec![
                "-n",
                "-o",
                "StrictHostKeyChecking=accept-new",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "LogLevel=ERROR",
                "-o",
                "BatchMode=yes",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                PEER,
            ]
        );
        assert_eq!(scp_argv().len(), 8);
    }
}
