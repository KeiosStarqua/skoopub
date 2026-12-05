//! The decision-making parts of Herdr remote setup: peer parsing, user
//! candidates and the argument lists handed to the external CLIs.

use crate::json;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Peer {
    pub alias: String,
    pub dns: String,
    pub ip: String,
    pub user: String,
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TailscaleStatus {
    pub backend_state: String,
    pub peers: Vec<Peer>,
}

/// `New-ManualPeer`: accept `user@host`, drop a trailing dot, and use the IPv4
/// address itself (or the first DNS label) as the Herdr label.
pub(crate) fn parse_target(input: &str) -> Peer {
    let mut target = input.trim().to_string();
    let mut user = String::new();
    if let Some((prefix, rest)) = target.split_once('@') {
        user = prefix.to_string();
        target = rest.to_string();
    }
    let target = target.trim_end_matches('.').to_string();
    let mut alias = if is_ipv4(&target) {
        target.clone()
    } else {
        target.split('.').next().unwrap_or("").to_string()
    };
    if alias.is_empty() {
        alias = target.clone();
    }
    Peer {
        alias,
        dns: target.clone(),
        ip: target,
        user,
        online: true,
    }
}

fn is_ipv4(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// The peers from `tailscale status --json`, online first. The CLI exposes
/// peers as an object keyed by nodekey, not as an array.
pub(crate) fn parse_status(text: &str) -> Result<TailscaleStatus, String> {
    let body = json::top_object(text).ok_or("could not parse 'tailscale status --json' output")?;
    let backend_state = json::string_field(body, "BackendState").unwrap_or_default();
    let mut peers = Vec::new();
    if let Some(peer_map) = json::object_field(body, "Peer") {
        for item in json::object_items(peer_map) {
            let ips = json::array_field(item, "TailscaleIPs")
                .map(json::array_strings)
                .unwrap_or_default();
            let ip = ips
                .iter()
                .find(|candidate| is_ipv4(candidate))
                .or_else(|| ips.first())
                .cloned()
                .unwrap_or_default();
            let dns_field = json::string_field(item, "DNSName").unwrap_or_default();
            let dns = dns_field.trim_end_matches('.').to_string();
            let mut alias = dns.split('.').next().unwrap_or("").to_string();
            if alias.is_empty() || alias == "localhost" {
                alias = json::string_field(item, "HostName").unwrap_or_default();
            }
            peers.push(Peer {
                alias,
                dns,
                ip,
                user: String::new(),
                online: json::bool_field(item, "Online").unwrap_or(false),
            });
        }
    }
    peers.sort_by(|left, right| right.online.cmp(&left.online));
    Ok(TailscaleStatus {
        backend_state,
        peers,
    })
}

/// Picker labels in the same order as the peer list, so a selected index maps
/// straight back to a peer.
pub(crate) fn peer_labels(peers: &[Peer]) -> Vec<String> {
    peers
        .iter()
        .map(|peer| {
            let state = if peer.online { "online" } else { "offline" };
            format!("{} ({}) - {}", peer.dns, peer.ip, state)
        })
        .collect()
}

/// gum paints escape codes around the answer; strip them before matching.
pub(crate) fn strip_ansi(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            out.push(ch);
            continue;
        }
        if chars.peek() == Some(&'[') {
            chars.next();
            while let Some(&next) = chars.peek() {
                chars.next();
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        }
    }
    out
}

/// Resolve a numbered-picker answer: `None` cancels, an out-of-range number is
/// an error, anything non-numeric cancels like PowerShell's `Read-Host` check.
pub(crate) fn parse_pick(answer: &str, count: usize) -> Result<Option<usize>, String> {
    let answer = answer.trim();
    if answer.is_empty() || !answer.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(None);
    }
    let number: usize = answer
        .parse()
        .map_err(|_| format!("Invalid machine number: {answer}"))?;
    if number == 0 || number > count {
        return Err(format!("Invalid machine number: {answer}"));
    }
    Ok(Some(number - 1))
}

/// `Get-SshUserCandidates`: preferred user, a sanitized git identity, the
/// Windows user in both cases, then root. No duplicates, no prompt.
pub(crate) fn ssh_user_candidates(
    preferred: &str,
    git_name: Option<&str>,
    git_email: Option<&str>,
    username: Option<&str>,
) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    add_candidate(&mut list, preferred);
    if let Some(name) = git_name {
        let sanitized: String = name
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
            .flat_map(char::to_lowercase)
            .collect();
        add_candidate(&mut list, &sanitized);
    }
    if let Some(email) = git_email {
        if let Some((local, _)) = email.split_once('@') {
            add_candidate(&mut list, &local.to_ascii_lowercase());
        }
    }
    if let Some(name) = username {
        add_candidate(&mut list, &name.to_ascii_lowercase());
        add_candidate(&mut list, name);
    }
    add_candidate(&mut list, "root");
    list
}

fn add_candidate(list: &mut Vec<String>, value: &str) {
    if !value.is_empty()
        && !value.contains(['@', ' ', '\t', '\n'])
        && !list.iter().any(|existing| existing == value)
    {
        list.push(value.to_string());
    }
}

/// `herdr machine list` prints tab-separated fields with the `user@host`
/// target in column 3.
pub(crate) fn saved_targets(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() >= 3 && fields[2].trim().contains('@') {
                Some(fields[2].trim().to_string())
            } else {
                None
            }
        })
        .collect()
}

pub(crate) fn is_saved(output: &str, target: &str) -> bool {
    saved_targets(output).iter().any(|saved| saved == target)
}

/// The machine picked last time: `%LOCALAPPDATA%\skoop\herdr-peer` keeps the
/// `user@host` and the Herdr label, so a re-run does not ask again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CachedPeer {
    pub target: String,
    pub label: String,
}

/// Two `key=value` lines. A truncated or hand-edited file falls back to the
/// picker instead of failing; an explicit empty answer is not a machine.
pub(crate) fn parse_peer_cache(text: &str) -> Option<CachedPeer> {
    let mut target = String::new();
    let mut label = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("target=") {
            target = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("label=") {
            label = value.trim().to_string();
        }
    }
    if !target.contains('@') {
        return None;
    }
    if label.is_empty() {
        label = target
            .split_once('@')
            .map(|(_, host)| host)
            .unwrap_or("")
            .split('.')
            .next()
            .unwrap_or("")
            .to_string();
    }
    Some(CachedPeer { target, label })
}

pub(crate) fn format_peer_cache(target: &str, label: &str) -> String {
    format!("target={target}\nlabel={label}\n")
}

pub(crate) fn tailscale_status_args() -> [&'static str; 2] {
    ["status", "--json"]
}

pub(crate) fn herdr_list_args() -> [&'static str; 2] {
    ["machine", "list"]
}

pub(crate) fn herdr_add_args<'a>(target: &'a str, label: &'a str) -> [&'a str; 5] {
    ["machine", "add", target, "--label", label]
}

/// BatchMode stops ssh prompting for a password; Tailscale SSH answers itself.
pub(crate) fn ssh_probe_args(user: &str, host: &str) -> Vec<String> {
    [
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=8",
        "-o",
        "StrictHostKeyChecking=accept-new",
    ]
    .into_iter()
    .map(String::from)
    .chain([
        format!("{user}@{host}"),
        "echo __SKOOP_SSH_OK__".to_string(),
    ])
    .collect()
}

pub(crate) fn probe_ok(stdout: &[u8], stderr: &[u8]) -> bool {
    stdout
        .windows(b"__SKOOP_SSH_OK__".len())
        .any(|part| part == b"__SKOOP_SSH_OK__")
        || stderr
            .windows(b"__SKOOP_SSH_OK__".len())
            .any(|part| part == b"__SKOOP_SSH_OK__")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_target_parses_user_and_label() {
        let peer = parse_target("  keios@box.tail.example.  ");
        assert_eq!(peer.user, "keios");
        assert_eq!(peer.dns, "box.tail.example");
        assert_eq!(peer.alias, "box");
        assert!(peer.online);

        let ip = parse_target("100.2.3.4");
        assert_eq!(ip.alias, "100.2.3.4");
        assert_eq!(ip.ip, "100.2.3.4");
        assert!(ip.user.is_empty());
    }

    #[test]
    fn status_peers_prefer_ipv4_and_online_first() {
        let text = r#"{"BackendState":"Running","Peer":{
          "n1":{"DNSName":"off.tail.ts.net.","HostName":"other","TailscaleIPs":["100.9.9.9"],"Online":false},
          "n2":{"DNSName":"localhost.tail.ts.net.","HostName":"main","TailscaleIPs":["fd7a::1","100.1.1.1"],"Online":true}
        }}"#;
        let status = parse_status(text).unwrap();
        assert_eq!(status.backend_state, "Running");
        assert_eq!(status.peers.len(), 2);
        assert_eq!(status.peers[0].alias, "main"); // HostName wins over a "localhost" DNS label
        assert_eq!(status.peers[0].dns, "localhost.tail.ts.net");
        assert_eq!(status.peers[0].ip, "100.1.1.1");
        assert_eq!(status.peers[1].dns, "off.tail.ts.net");
        assert_eq!(
            peer_labels(&status.peers),
            vec![
                "localhost.tail.ts.net (100.1.1.1) - online".to_string(),
                "off.tail.ts.net (100.9.9.9) - offline".to_string()
            ]
        );
    }

    #[test]
    fn user_candidates_are_sanitized_and_unique() {
        let users = ssh_user_candidates(
            "Admin",
            Some("K^{e,i}os"),
            Some("keios@example.com"),
            Some("Administrator"),
        );
        assert_eq!(
            users,
            vec![
                "Admin".to_string(),
                "keios".to_string(),
                "administrator".to_string(),
                "Administrator".to_string(),
                "root".to_string()
            ]
        );
    }

    #[test]
    fn saved_machines_come_from_the_third_tab_column() {
        let output = "label\ttype\tkeios@box\textra\nnoise no tab\n\t\tother@host\t\n";
        assert_eq!(
            saved_targets(output),
            vec!["keios@box".to_string(), "other@host".to_string()]
        );
        assert!(is_saved(output, "keios@box"));
        assert!(!is_saved(output, "nobody@box"));
    }

    #[test]
    fn a_cached_machine_round_trips_and_falls_back_safely() {
        let text = format_peer_cache("keios@muse.tail.example", "muse");
        assert_eq!(
            parse_peer_cache(&text),
            Some(CachedPeer {
                target: "keios@muse.tail.example".to_string(),
                label: "muse".to_string(),
            })
        );
        // A missing label is derived from the host, and junk is not a machine.
        assert_eq!(
            parse_peer_cache("target=u@box.tail\n").unwrap().label,
            "box"
        );
        assert_eq!(parse_peer_cache(""), None);
        assert_eq!(parse_peer_cache("target=box\nlabel=box\n"), None);
        assert_eq!(parse_peer_cache("label=only\n"), None);
    }

    #[test]
    fn picker_answers_map_to_indices() {
        assert_eq!(parse_pick("", 3), Ok(None));
        assert_eq!(parse_pick("abc", 3), Ok(None));
        assert_eq!(parse_pick("2", 3), Ok(Some(1)));
        assert!(parse_pick("4", 3).is_err());
        assert!(parse_pick("0", 3).is_err());
    }

    #[test]
    fn gum_answers_have_their_escape_codes_stripped() {
        assert_eq!(
            strip_ansi("\u{1b}[38;5;9m box (ip) - online\u{1b}[0m"),
            " box (ip) - online"
        );
    }

    #[test]
    fn command_arguments_are_stable() {
        assert_eq!(
            herdr_add_args("u@h", "h"),
            ["machine", "add", "u@h", "--label", "h"]
        );
        assert_eq!(tailscale_status_args(), ["status", "--json"]);
        assert_eq!(
            ssh_probe_args("u", "h"),
            vec![
                "-o".to_string(),
                "BatchMode=yes".to_string(),
                "-o".to_string(),
                "ConnectTimeout=8".to_string(),
                "-o".to_string(),
                "StrictHostKeyChecking=accept-new".to_string(),
                "u@h".to_string(),
                "echo __SKOOP_SSH_OK__".to_string()
            ]
        );
        assert!(probe_ok(b"before __SKOOP_SSH_OK__ after", b""));
        assert!(!probe_ok(b"", b"permission denied"));
    }
}
