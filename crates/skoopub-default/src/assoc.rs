//! Read-only registry side: which browsers exist and what Windows opens now.
//! Reads go through `reg.exe` like the other crates; the Settings UI (which is
//! the only writable path on UCPD builds) lives in `ui.rs`.

use std::process::Command;
use std::time::{Duration, Instant};

pub const TARGETS: [&str; 4] = ["http", "https", ".html", ".htm"];

const INTERNET: &str = r"SOFTWARE\Clients\StartMenuInternet";

#[derive(Debug, Clone)]
pub struct Browser {
    pub key: String,
    pub name: String,
    pub url_prog_id: Option<String>,
    pub html_prog_id: Option<String>,
}

impl Browser {
    /// http/https share the URL ProgId, .html/.htm the HTML one.
    pub fn expected(&self) -> Vec<(String, String)> {
        let mut expected = Vec::new();
        for target in TARGETS {
            let prog_id = if target.starts_with('.') {
                &self.html_prog_id
            } else {
                &self.url_prog_id
            };
            if let Some(prog_id) = prog_id {
                expected.push((target.to_string(), prog_id.clone()));
            }
        }
        expected
    }
}

/// Every registered browser, HKLM first; an HKCU entry with the same key wins.
pub fn browsers() -> Vec<Browser> {
    let mut found: Vec<Browser> = Vec::new();
    for root in ["HKLM", "HKCU"] {
        let base = format!(r"{root}\{INTERNET}");
        for key in subkeys(&base) {
            let path = format!(r"{base}\{key}");
            let browser = Browser {
                name: query(&path, "")
                    .or_else(|| query(&format!(r"{path}\Capabilities"), "ApplicationName"))
                    .unwrap_or_else(|| key.clone()),
                url_prog_id: query(&format!(r"{path}\Capabilities\URLAssociations"), "http"),
                html_prog_id: query(&format!(r"{path}\Capabilities\FileAssociations"), ".html"),
                key,
            };
            found.retain(|existing| existing.key != browser.key);
            found.push(browser);
        }
    }
    found
}

pub fn find_browser(name: &str) -> Option<Browser> {
    let wanted = name.trim().to_lowercase();
    let mut matches: Vec<Browser> = browsers()
        .into_iter()
        .filter(|browser| {
            browser.key.to_lowercase().contains(&wanted)
                || browser.name.to_lowercase().contains(&wanted)
        })
        .collect();
    // "FIREFOX.EXE" is also registered but has no Capabilities: prefer a real one.
    matches.sort_by_key(|browser| {
        let complete = browser.url_prog_id.is_some() && browser.html_prog_id.is_some();
        let exact = browser.key.to_lowercase() == wanted || browser.name.to_lowercase() == wanted;
        (!complete, !exact)
    });
    matches.into_iter().next()
}

/// The ProgId Windows currently opens for a protocol (`http`) or extension (`.html`).
pub fn handler(target: &str) -> Option<String> {
    query(&user_choice_key(target), "ProgId")
}

pub fn is_default(expected: &[(String, String)]) -> bool {
    expected
        .iter()
        .all(|(target, prog_id)| handler(target).as_deref() == Some(prog_id.as_str()))
}

/// Windows writes the association after the picker closes; give it a moment.
pub fn wait_until_default(expected: &[(String, String)], budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    loop {
        if is_default(expected) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub fn build() -> u32 {
    query(
        r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion",
        "CurrentBuildNumber",
    )
    .and_then(|value| value.parse().ok())
    .unwrap_or(0)
}

/// The browser row moved into its own XAML page on Windows 11; the ids differ.
pub fn browser_row_id(build: u32) -> &'static str {
    if build >= 22000 {
        "SystemSettings_DefaultApps_DefaultBrowserWithPinToStartAndTaskbarAction_Button"
    } else {
        "SystemSettings_DefaultApps_Browser_Button"
    }
}

pub fn ucpd_summary() -> String {
    let start = query(r"HKLM\SYSTEM\CurrentControlSet\Services\UCPD", "Start");
    match start {
        Some(start) => {
            let driver = std::env::var("SystemRoot")
                .map(|root| format!(r"{root}\System32\drivers\ucpd.sys"))
                .unwrap_or_default();
            format!(
                "present (Start={start}, driver={})",
                std::path::Path::new(&driver).exists()
            )
        }
        None => "not installed".to_string(),
    }
}

pub fn user_choice_key(target: &str) -> String {
    if target.starts_with('.') {
        format!(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{target}\UserChoice"
        )
    } else {
        format!(
            r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{target}\UserChoice"
        )
    }
}

fn query(key: &str, value: &str) -> Option<String> {
    let mut command = Command::new("reg");
    command.args(["query", key]);
    if !value.is_empty() {
        command.args(["/v", value]);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    value_of(&text, value)
}

fn subkeys(key: &str) -> Vec<String> {
    let Ok(output) = Command::new("reg").args(["query", key]).output() else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    subkeys_of(&text, key)
}

/// `reg query KEY` lists `HKEY_...\child` lines at column zero; values are
/// indented. Only the direct children count (same depth as KEY plus one).
fn subkeys_of(output: &str, key: &str) -> Vec<String> {
    let depth = key.split('\\').count();
    output
        .lines()
        .filter(|line| !line.starts_with(char::is_whitespace))
        .filter(|line| line.to_uppercase().starts_with("HKEY_"))
        .filter(|line| line.split('\\').count() == depth + 1)
        .filter_map(|line| line.rsplit('\\').next())
        .map(str::to_string)
        .collect()
}

/// Pulls the value out of the `(Default)  REG_SZ  <value>` / `Name  REG_SZ  <value>` line.
fn value_of(output: &str, value: &str) -> Option<String> {
    for line in output.lines() {
        let Some((at, kind)) = ["REG_SZ", "REG_DWORD", "REG_EXPAND_SZ"]
            .iter()
            .find_map(|kind| line.find(kind).map(|at| (at, *kind)))
        else {
            continue;
        };
        let name = line[..at].trim();
        let matches = if value.is_empty() {
            name == "(Default)"
        } else {
            name.eq_ignore_ascii_case(value)
        };
        if matches {
            return Some(line[at + kind.len()..].trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn firefox() -> Browser {
        Browser {
            key: "Firefox-FEE1".to_string(),
            name: "Firefox".to_string(),
            url_prog_id: Some("FirefoxURL-FEE1".to_string()),
            html_prog_id: Some("FirefoxHTML-FEE1".to_string()),
        }
    }

    #[test]
    fn a_browser_covers_all_four_targets() {
        let expected = firefox().expected();
        assert_eq!(expected.len(), 4);
        assert_eq!(
            expected[0],
            ("http".to_string(), "FirefoxURL-FEE1".to_string())
        );
        assert_eq!(
            expected[3],
            (".htm".to_string(), "FirefoxHTML-FEE1".to_string())
        );
    }

    #[test]
    fn a_browser_without_capabilities_expects_nothing() {
        let bare = Browser {
            url_prog_id: None,
            html_prog_id: None,
            ..firefox()
        };
        assert!(bare.expected().is_empty());
    }

    #[test]
    fn the_row_id_follows_the_build() {
        assert!(browser_row_id(19045).ends_with("_DefaultApps_Browser_Button"));
        assert!(browser_row_id(22631).contains("PinToStartAndTaskbarAction"));
    }

    #[test]
    fn a_protocol_and_an_extension_read_different_keys() {
        assert!(user_choice_key("http").ends_with(r"UrlAssociations\http\UserChoice"));
        assert!(user_choice_key(".html").ends_with(r"FileExts\.html\UserChoice"));
    }

    #[test]
    fn reg_output_is_read_by_value_name() {
        let output = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\http\\UserChoice\r\n    ProgId    REG_SZ    FirefoxURL-FEE1\r\n    Hash      REG_SZ    abc=\r\n\r\n";
        assert_eq!(
            value_of(output, "ProgId").as_deref(),
            Some("FirefoxURL-FEE1")
        );
        assert_eq!(value_of(output, "Missing"), None);
    }

    #[test]
    fn subkeys_skip_values_and_nested_entries() {
        let output = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Clients\\StartMenuInternet\r\n    (Default)    REG_SZ    \r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Clients\\StartMenuInternet\\Firefox-FEE1\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Clients\\StartMenuInternet\\Firefox-FEE1\\Capabilities\r\n\r\n";
        assert_eq!(
            subkeys_of(output, r"HKLM\SOFTWARE\Clients\StartMenuInternet"),
            vec!["Firefox-FEE1"]
        );
    }
}
