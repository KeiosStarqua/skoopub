//! `skoopub firefox repair`: a Scoop root move (or a second install) leaves the
//! FirefoxURL/HTML/PDF shell classes on the old firefox.exe. Links then open that
//! copy, which has its own empty profile, and it looks like the profile was lost.

use std::process::{Command, ExitCode};

use skoopub_core::{find_program, path_dirs, scoop_root_with};

pub(crate) fn repair(dry_run: bool) -> Result<ExitCode, String> {
    let exe = scoop_root_with("firefox")
        .map(|root| {
            root.join("apps")
                .join("firefox")
                .join("current")
                .join("firefox.exe")
        })
        .filter(|path| path.is_file())
        .or_else(|| find_program("firefox", &path_dirs()))
        .ok_or("no firefox.exe found (Scoop install or PATH)")?;
    let exe_text = exe.display().to_string();
    let classes = firefox_classes()?;
    if classes.is_empty() {
        println!("no FirefoxURL/HTML/PDF shell classes registered - nothing to repair");
        return Ok(ExitCode::SUCCESS);
    }
    let mut changed = 0;
    for class in &classes {
        let command_key = format!("{class}\\shell\\open\\command");
        let current = reg_default_value(&command_key).unwrap_or_default();
        if current.contains(&exe_text) {
            continue;
        }
        let command = format!("\"{exe_text}\" -osint -url \"%1\"");
        println!("{class}: {current} -> {command}");
        changed += 1;
        if dry_run {
            continue;
        }
        reg_add(&command_key, &command)?;
        let icon_key = format!("{class}\\DefaultIcon");
        if reg_default_value(&icon_key).is_some() {
            reg_add(&icon_key, &format!("{exe_text},1"))?;
        }
    }
    if changed == 0 {
        println!(
            "all {} Firefox shell class(es) already point at {exe_text}",
            classes.len()
        );
    } else if dry_run {
        println!("{changed} class(es) would be repointed at {exe_text} (--dry-run)");
    } else {
        println!("repointed {changed} class(es) at {exe_text}");
    }
    Ok(ExitCode::SUCCESS)
}

/// A failed `reg query` is an error, not "no classes registered": an empty
/// result is what the repair used to report as "nothing to repair".
fn firefox_classes() -> Result<Vec<String>, String> {
    let output = Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Classes",
            "/k",
            "/f",
            "Firefox*",
            "/s",
        ])
        .output()
        .map_err(|err| format!("reg query failed: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "reg query of the Firefox shell classes failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(firefox_class_names(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

fn firefox_class_names(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with(r"HKEY_CURRENT_USER\Software\Classes\"))
        .filter(|line| {
            let name = line.rsplit('\\').next().unwrap_or_default();
            ["FirefoxURL-", "FirefoxHTML-", "FirefoxPDF-"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        })
        .map(str::to_string)
        .collect()
}

fn reg_default_value(key: &str) -> Option<String> {
    let output = Command::new("reg")
        .args(["query", key, "/ve"])
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    reg_default_value_from(&String::from_utf8_lossy(&output.stdout))
}

/// Pulls the value out of the single `(Default)  REG_SZ  <value>` line.
fn reg_default_value_from(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        for marker in ["REG_EXPAND_SZ", "REG_SZ", "REG_MULTI_SZ"] {
            if let Some(at) = line.find(marker) {
                return Some(line[at + marker.len()..].trim().to_string());
            }
        }
        None
    })
}

fn reg_add(key: &str, value: &str) -> Result<(), String> {
    let output = Command::new("reg")
        .args(["add", key, "/ve", "/t", "REG_SZ", "/d", value, "/f"])
        .output()
        .map_err(|err| format!("reg add failed: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "reg add {key} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firefox_class_names_keep_only_the_three_shell_classes() {
        let output = "\r\nHKEY_CURRENT_USER\\Software\\Classes\\Applications\\firefox.exe\r\n\
HKEY_CURRENT_USER\\Software\\Classes\\AppUserModelId\\FirefoxPortableToast-A38D6B81A9E5EFBA\r\n\
HKEY_CURRENT_USER\\Software\\Classes\\FirefoxHTML-3E1D9B2709F4C940\r\n\
HKEY_CURRENT_USER\\Software\\Classes\\FirefoxPDF-3E1D9B2709F4C940\r\n\
HKEY_CURRENT_USER\\Software\\Classes\\FirefoxURL-3E1D9B2709F4C940\r\n\
End of search: 5 match(es) found.\r\n";
        let names = firefox_class_names(output);
        assert_eq!(names.len(), 3);
        assert!(names[0].ends_with("FirefoxHTML-3E1D9B2709F4C940"));
        assert!(names[2].ends_with("FirefoxURL-3E1D9B2709F4C940"));
    }

    #[test]
    fn reg_default_value_reads_the_data_column() {
        let output = "\r\nHKEY_CURRENT_USER\\Software\\Classes\\FirefoxURL-3E1D9B2709F4C940\\shell\\open\\command\r\n    (Default)    REG_SZ    \"C:\\old\\firefox.exe\" -osint -url \"%1\"\r\n\r\n";
        assert_eq!(
            reg_default_value_from(output).as_deref(),
            Some("\"C:\\old\\firefox.exe\" -osint -url \"%1\"")
        );
    }
}
