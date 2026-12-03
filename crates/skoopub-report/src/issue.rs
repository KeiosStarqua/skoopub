//! Pure payload pieces: the log excerpt, its redaction and the JSON request.
//! Nothing here touches the network, the filesystem or the environment.

use skoopub_windows::VolumeInfo;

const TAIL_LINES: usize = 120;
const ERROR_LINES: usize = 15;
/// GitHub caps an issue body at 64 KB; leave room for the facts and the fence.
const EXCERPT_LIMIT: usize = 40_000;

/// Token prefixes GitHub, Anthropic, OpenAI, Slack and AWS use. A line that
/// carries one is cut at the prefix, so the token never reaches the issue.
const SECRET_PREFIXES: [&str; 10] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "sk-",
    "xoxb-",
    "xoxp-",
    "AKIA",
];

/// `key=value` pairs whose value is a credential.
const SECRET_KEYS: [&str; 6] = ["password=", "passwd=", "token=", "secret=", "api_key=", "apikey="];

/// The last `TAIL_LINES` log lines plus the error lines that may sit earlier,
/// both redacted. The tail alone hides a failure that a later step pushed out.
pub fn excerpt(log: &str, home: Option<&str>) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let start = lines.len().saturating_sub(TAIL_LINES);
    let tail = lines[start..]
        .iter()
        .map(|line| redact(line, home))
        .collect::<Vec<_>>()
        .join("\n");

    let mut errors: Vec<String> = Vec::new();
    for line in &lines {
        if is_error_line(line) {
            let line = redact(line, home);
            if !errors.contains(&line) {
                errors.push(line);
            }
        }
    }
    let errors = errors
        .split_off(errors.len().saturating_sub(ERROR_LINES))
        .join("\n");

    let excerpt = if errors.is_empty() {
        tail
    } else {
        format!("### Errors\n\n~~~text\n{errors}\n~~~\n\n### Log tail\n\n~~~text\n{tail}\n~~~")
    };
    truncate(excerpt)
}

/// A single scoop line can be megabytes; keep the end, which holds the error.
fn truncate(mut excerpt: String) -> String {
    if excerpt.len() <= EXCERPT_LIMIT {
        return excerpt;
    }
    let mut start = excerpt.len() - EXCERPT_LIMIT;
    while !excerpt.is_char_boundary(start) {
        start += 1;
    }
    excerpt.replace_range(..start, "...(truncated)...\n");
    excerpt
}

fn is_error_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains("failed")
        || lower.contains("error")
        || lower.contains("not found")
        || lower.contains("denied")
}

/// Strip ANSI colours, the user's home directory and anything shaped like a
/// credential. Skoopub runs on shared PCs, so the issue is public.
pub fn redact(line: &str, home: Option<&str>) -> String {
    let mut text = strip_ansi(line);
    if let Some(home) = home.filter(|home| !home.is_empty()) {
        text = text.replace(home, "%USERPROFILE%");
        text = text.replace(&home.replace('\\', "/"), "%USERPROFILE%");
        text = text.replace(&home.replace('/', "\\"), "%USERPROFILE%");
    }
    redact_secrets(&text)
}

fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for ch in chars.by_ref() {
                    if ch.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn redact_secrets(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut index = 0;
    while index < bytes.len() {
        let rest = &line[index..];
        if let Some(prefix) = SECRET_PREFIXES.iter().find(|p| rest.starts_with(**p)) {
            out.push_str("<redacted>");
            index += prefix.len();
            while index < bytes.len() && is_secret_char(bytes[index]) {
                index += 1;
            }
            continue;
        }
        if let Some(key) = SECRET_KEYS.iter().find(|k| lower[index..].starts_with(**k)) {
            out.push_str(&line[index..index + key.len()]);
            index += key.len();
            while index < bytes.len() {
                let byte = bytes[index];
                if byte.is_ascii_whitespace()
                    || byte == b'"'
                    || byte == b'\''
                    || byte == b','
                    || byte == b';'
                    || byte == b'&'
                {
                    break;
                }
                index += 1;
            }
            out.push_str("<redacted>");
            continue;
        }
        let ch = rest.chars().next().expect("index is on a char boundary");
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn is_secret_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' || byte == b'.'
}

/// `install failed: apps, line (v0.8.53)` - the step ids the engine reported,
/// plus the exe version so an upgraded build files its own issue instead of
/// being deduplicated against an older one.
pub fn title(version: &str, steps: &[String]) -> String {
    let joined = steps.join(", ");
    let mut short: String = joined.chars().take(80).collect();
    if joined.chars().count() > 80 {
        short.push_str("...");
    }
    if short.is_empty() {
        return format!("install failed (v{version})");
    }
    format!("install failed: {short} (v{version})")
}

/// `C:\ (system, 120.5 GB free); B:\ (0.4 GB free)` plus the persisted storage
/// root. Volume discovery is Windows-only, so a report from elsewhere carries
/// no disks rather than a fabricated zero.
pub fn disks(volumes: &[VolumeInfo], storage_root: Option<&str>) -> String {
    let mut parts: Vec<String> = volumes
        .iter()
        .map(|volume| {
            let mut notes = Vec::new();
            if volume.is_system {
                notes.push("system".to_string());
            }
            if !volume.label.is_empty() {
                notes.push(volume.label.clone());
            }
            notes.push(format!("{} GB free", free_gb(volume.free_bytes)));
            format!("{} ({})", volume.path.display(), notes.join(", "))
        })
        .collect();
    if parts.is_empty() {
        parts.push("none reported".to_string());
    }
    if let Some(root) = storage_root {
        parts.push(format!("storage root {root}"));
    }
    parts.join("; ")
}

fn free_gb(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    format!("{}", ((bytes as f64 / GIB) * 100.0).round() / 100.0)
}

/// The issue body. GitHub renders the fence even when the log contains
/// backticks, so `~~~` keeps a broken fence out of the report.
pub fn body(facts: &Facts, excerpt: &str) -> String {
    format!(
        "<!-- skoopub-auto-report -->\n\
         `skoopub install` failed on a public machine.\n\
         \n\
         - version: {version}\n\
         - system: {system}\n\
         - mode: {mode}\n\
         - failed steps: {steps}\n\
         - disks: {disks}\n\
         - log: {log}\n\
         \n\
         {excerpt}\n\
         \n\
         _The `Fix a reported install failure` workflow picks this up automatically._\n",
        version = facts.version,
        system = facts.system,
        mode = facts.mode,
        steps = facts
            .steps
            .iter()
            .map(|step| format!("`{step}`"))
            .collect::<Vec<_>>()
            .join(", "),
        disks = facts.disks,
        log = facts.log.unwrap_or("(no log file)"),
    )
}

pub struct Facts<'a> {
    pub version: &'a str,
    pub system: &'a str,
    pub mode: &'a str,
    pub steps: &'a [String],
    pub log: Option<&'a str>,
    /// Rendered by [`disks`]: the drives plus the persisted storage root.
    pub disks: &'a str,
}

/// `POST /repos/{repo}/issues` body. `labels` is `auto-report`, which the
/// workflow watches for.
pub fn request(title: &str, body: &str) -> String {
    format!(
        "{{\"title\":\"{}\",\"body\":\"{}\",\"labels\":[\"auto-report\"]}}",
        json_escape(title),
        json_escape(body)
    )
}

/// `html_url` from the created issue, for the line the installer prints.
pub fn issue_url(response: &str) -> Option<String> {
    let key = "\"html_url\"";
    let start = response.find(key)?;
    let rest = &response[start + key.len()..];
    let start = rest.find(':')? + 1;
    let rest = &rest[start..];
    let start = rest.find('"')? + 1;
    let end = rest[start..].find('"')?;
    Some(rest[start..start + end].to_string())
}

/// The `html_url` of the first issue in a `GET /issues` list whose title is
/// exactly `title`. Matched on the escaped form, so the list needs no parser:
/// a title inside a JSON string is always escaped, so the raw key is unique.
pub fn listed_url(list: &str, title: &str) -> Option<String> {
    let needle = format!("\"title\":\"{}\"", json_escape(title));
    let at = list.find(&needle)?;
    let key = "\"html_url\":\"";
    let start = list[..at].rfind(key)? + key.len();
    let end = list[start..].find('"')?;
    Some(list[start..start + end].to_string())
}

pub fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts<'static> {
        let steps: &'static [String] =
            Box::leak(vec!["apps".to_string(), "line".to_string()].into_boxed_slice());
        Facts {
            version: "0.8.49",
            system: "windows x86_64 build 26100",
            mode: "full",
            steps,
            log: Some(r"C:\Users\someone\AppData\Local\skoop\install-1.log"),
            disks: r"B:\ (0.4 GB free); storage root B:\skoopub",
        }
    }

    #[test]
    fn a_github_token_never_reaches_the_issue() {
        let line = "remote: https://x-access-token:ghs_abcdef123456@github.com/o/r";
        let redacted = redact(line, None);
        assert!(!redacted.contains("abcdef123456"), "{redacted}");
        assert!(redacted.contains("<redacted>"));
    }

    #[test]
    fn key_value_credentials_are_cut_at_the_value() {
        assert_eq!(redact("password=hunter2 done", None), "password=<redacted> done");
        assert_eq!(
            redact("token=abc,secret=def", None),
            "token=<redacted>,secret=<redacted>"
        );
    }

    #[test]
    fn the_home_directory_is_replaced() {
        let redacted = redact(r"copy to C:\Users\someone\repos failed", Some(r"C:\Users\someone"));
        assert_eq!(redacted, r"copy to %USERPROFILE%\repos failed");
    }

    #[test]
    fn ansi_colour_codes_are_dropped() {
        assert_eq!(redact("\u{1b}[31mred\u{1b}[0m", None), "red");
    }

    #[test]
    fn the_excerpt_carries_both_the_errors_and_the_tail() {
        let mut log = String::from("==> step one\nall good\n");
        log.push_str("error: app not found\n");
        for index in 0..200 {
            log.push_str(&format!("line {index}\n"));
        }
        let excerpt = excerpt(&log, None);
        let errors = excerpt.split("### Log tail").next().unwrap();
        assert!(errors.contains("error: app not found"), "{excerpt}");
        let tail = excerpt.split("### Log tail").nth(1).unwrap();
        assert!(tail.contains("line 199"));
        assert!(!tail.contains("all good"), "only the last 120 lines");
    }

    #[test]
    fn a_huge_log_line_is_capped() {
        let log = "x".repeat(EXCERPT_LIMIT * 2) + "\nthe error\n";
        let excerpt = excerpt(&log, None);
        assert!(excerpt.len() <= EXCERPT_LIMIT + 40, "{}", excerpt.len());
        assert!(excerpt.starts_with("...(truncated)..."));
        assert!(excerpt.contains("the error"));
    }

    #[test]
    fn a_clean_excerpt_is_only_the_tail() {
        let excerpt = excerpt("a\nb\n", None);
        assert_eq!(excerpt, "a\nb");
    }

    #[test]
    fn the_request_escapes_the_body_and_keeps_the_label() {
        let request = request("install failed: apps", "a \"quote\"\nnewline");
        assert!(request.contains("\\\"quote\\\""));
        assert!(request.contains("\\n"));
        assert!(request.contains("\"labels\":[\"auto-report\"]"));
    }

    #[test]
    fn an_open_issue_with_the_same_title_is_found() {
        let list = r#"[{"html_url":"https://github.com/o/r/issues/3","number":3,"title":"other"},{"html_url":"https://github.com/o/r/issues/7","number":7,"title":"install failed: apps, \"x\""}]"#;
        assert_eq!(
            listed_url(list, "install failed: apps, \"x\"").as_deref(),
            Some("https://github.com/o/r/issues/7")
        );
        assert_eq!(listed_url(list, "install failed: apps"), None);
    }

    #[test]
    fn the_issue_url_comes_out_of_the_response() {
        let response = r#"{"url":"https://api.github.com/repos/o/r/issues/7","html_url":"https://github.com/o/r/issues/7","number":7}"#;
        assert_eq!(
            issue_url(response).as_deref(),
            Some("https://github.com/o/r/issues/7")
        );
        assert_eq!(issue_url("{}"), None);
    }

    #[test]
    fn the_title_names_the_failed_steps_and_the_version() {
        assert_eq!(
            title("0.8.53", &["apps".into(), "line".into()]),
            "install failed: apps, line (v0.8.53)"
        );
        assert_eq!(title("0.8.53", &[]), "install failed (v0.8.53)");
        // A newer exe is a different title, so dedupe cannot match the old issue.
        assert_ne!(title("0.8.53", &["apps".into()]), title("0.8.54", &["apps".into()]));
        let long: Vec<String> = vec!["x".repeat(100)];
        let short = title("1.0.0", &long);
        assert!(short.ends_with("... (v1.0.0)"));
    }

    #[test]
    fn the_body_names_the_steps_the_disks_and_the_home_free_log_path() {
        let text = body(&facts(), "~~~text\nx\n~~~");
        assert!(text.contains("`apps`, `line`"));
        assert!(text.contains("0.8.49"));
        assert!(text.contains("B:\\ (0.4 GB free); storage root B:\\skoopub"));
        assert!(text.contains("install-1.log"));
    }

    #[test]
    fn disks_report_each_volume_and_the_storage_root() {
        let volumes = vec![
            VolumeInfo {
                path: "C:\\".into(),
                label: "Windows".into(),
                free_bytes: 120 * 1024 * 1024 * 1024,
                fixed: true,
                ntfs: true,
                healthy: true,
                online: true,
                is_system: true,
                is_userdisk: false,
            },
            VolumeInfo {
                path: "B:\\".into(),
                label: String::new(),
                free_bytes: 400 * 1024 * 1024,
                fixed: true,
                ntfs: true,
                healthy: true,
                online: true,
                is_system: false,
                is_userdisk: false,
            },
        ];
        assert_eq!(
            disks(&volumes, Some(r"B:\skoopub")),
            r"C:\ (system, Windows, 120 GB free); B:\ (0.39 GB free); storage root B:\skoopub"
        );
        // A host without volume discovery says so instead of printing 0 GB.
        assert_eq!(disks(&[], None), "none reported");
    }
}
