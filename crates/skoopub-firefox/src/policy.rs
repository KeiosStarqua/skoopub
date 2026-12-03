//! Firefox enterprise policy: deploy the repo template and ask Firefox to
//! become the default browser. Both steps are idempotent; the default-browser
//! request is best-effort.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use skoopub_core::{find_program, path_dirs, scoop_root_with};
use skoopub_windows::registry::reg_get_string;

const TEMPLATE: &str = include_str!("../../../apps/firefox/policies.template.json");

/// What Windows opens for `http`, the same key the PowerShell installers read.
const HTTP_CHOICE: &str =
    r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\http\UserChoice";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Noop,
    Write { backup: Option<String> },
}

/// Only a byte-identical file is left alone; a changed one gets a stamped
/// backup first unless backups were disabled.
pub(crate) fn decide(existing: Option<&[u8]>, no_backup: bool, stamp: &str) -> Action {
    match existing {
        Some(bytes) if bytes == TEMPLATE.as_bytes() => Action::Noop,
        Some(_) => Action::Write {
            backup: (!no_backup).then(|| format!("policies.json.bak.{stamp}")),
        },
        None => Action::Write { backup: None },
    }
}

pub(crate) fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{}", super::FIREFOX_HELP);
        return Ok(ExitCode::SUCCESS);
    }
    let no_backup = args.iter().any(|arg| arg == "--no-backup");
    if let Some(bad) = args.iter().find(|arg| arg.as_str() != "--no-backup") {
        return Err(format!(
            "unknown argument `{bad}` for `skoopub firefox policy` (try `skoopub firefox --help`)"
        ));
    }
    let root = match deploy(no_backup) {
        Ok(root) => root,
        Err(message) => return fail(&message),
    };

    set_default_browser(&root);
    Ok(ExitCode::SUCCESS)
}

/// Writes the template into the Scoop install and returns that root; `reinstall`
/// reuses it so the policy is deployed exactly once, the same way.
pub(crate) fn deploy(no_backup: bool) -> Result<PathBuf, String> {
    if crate::json::parse_json(TEMPLATE).is_err() {
        return Err("the repo policy template is not valid JSON".to_string());
    }

    let root = scoop_root_with("firefox").ok_or(
        "no Firefox install found in the Scoop roots ($SCOOP, ~\\scoop, %ProgramData%\\scoop)",
    )?;
    let dir = root.join("apps/firefox/current/distribution");
    let destination = dir.join("policies.json");
    let existing = fs::read(&destination).ok();

    match decide(existing.as_deref(), no_backup, &stamp_now()) {
        Action::Noop => println!("policies.json already up to date"),
        Action::Write { backup } => {
            if let Some(name) = backup {
                let backup_path = dir.join(name);
                if let Err(err) = fs::copy(&destination, &backup_path) {
                    println!(
                        "warning: could not back up {}: {err}",
                        destination.display()
                    );
                }
            }
            if let Err(err) = fs::create_dir_all(&dir) {
                return Err(format!("{}: {err}", dir.display()));
            }
            if let Err(err) = fs::write(&destination, TEMPLATE.as_bytes()) {
                return Err(format!("{}: {err}", destination.display()));
            }
            println!("wrote {}", destination.display());
        }
    }

    Ok(root)
}

fn set_default_browser(root: &Path) {
    if is_default() {
        println!("Firefox is already the default browser");
        return;
    }
    let scooped = root.join("apps/firefox/current/firefox.exe");
    let exe = if scooped.is_file() {
        scooped
    } else {
        match find_program("firefox", &path_dirs()) {
            Some(found) => found,
            None => {
                println!("firefox not found; skipped --setDefaultBrowser");
                return;
            }
        }
    };
    // A fresh Firefox keeps running after `--setDefaultBrowser`, so waiting on
    // it would hold the install until the browser is closed. The request is
    // best-effort: start it, report it, move on.
    match Command::new(&exe)
        .arg("--setDefaultBrowser")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => println!("Firefox set as the default browser"),
        Err(err) => {
            println!("warning: could not start firefox --setDefaultBrowser: {err} (non-fatal)")
        }
    }
}

/// The PowerShell fallbacks skip the request when `http` is already a Firefox
/// ProgId (`FirefoxURL-...`), so re-runs do not re-prompt for the default browser.
fn is_default() -> bool {
    is_firefox_prog_id(reg_get_string(HTTP_CHOICE, "ProgId").as_deref())
}

fn is_firefox_prog_id(prog_id: Option<&str>) -> bool {
    prog_id.is_some_and(|prog_id| prog_id.to_ascii_lowercase().starts_with("firefox"))
}

/// `yyyyMMdd-HHmmss` for the `.bak` name. This crate does not depend on
/// `skoopub-windows`, so the date is derived from the Unix clock (UTC here).
fn stamp_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    stamp_from_epoch(seconds)
}

pub(crate) fn stamp_from_epoch(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let secs = seconds % 86_400;
    // civil_from_days (Howard Hinnant).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

fn fail(message: &str) -> Result<ExitCode, String> {
    eprintln!("skoopub firefox policy: {message}");
    Ok(ExitCode::from(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_is_valid_and_declares_the_managed_policies() {
        let parsed = crate::json::parse_json(TEMPLATE).unwrap();
        let policies = parsed.get("policies").unwrap();
        for key in [
            "ExtensionSettings",
            "DisplayBookmarksToolbar",
            "Homepage",
            "OfferToSaveLogins",
        ] {
            assert!(policies.get(key).is_some(), "missing policy {key}");
        }
    }

    #[test]
    fn backup_stamps_use_the_installer_date_format() {
        assert_eq!(stamp_from_epoch(0), "19700101-000000");
        assert_eq!(stamp_from_epoch(1_700_000_000), "20231114-221320");
    }

    #[test]
    fn an_existing_firefox_http_association_skips_the_request() {
        assert!(is_firefox_prog_id(Some("FirefoxURL-308046B0AF4A39CB")));
        assert!(is_firefox_prog_id(Some("firefoxurl-abc")));
        assert!(!is_firefox_prog_id(Some("MSEdgeHTM")));
        assert!(!is_firefox_prog_id(Some("ChromeHTML")));
        assert!(!is_firefox_prog_id(None));
    }

    #[test]
    fn missing_or_changed_policy_is_written_with_a_stamped_backup() {
        assert_eq!(
            decide(None, false, "20260101-120000"),
            Action::Write { backup: None }
        );
        assert_eq!(
            decide(Some(b"old"), false, "20260101-120000"),
            Action::Write {
                backup: Some("policies.json.bak.20260101-120000".to_string())
            }
        );
        assert_eq!(
            decide(Some(b"old"), true, "20260101-120000"),
            Action::Write { backup: None }
        );
        assert_eq!(
            decide(Some(TEMPLATE.as_bytes()), false, "stamp"),
            Action::Noop
        );
    }
}
