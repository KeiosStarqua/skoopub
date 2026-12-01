//! `skoopub default`: make a browser the Windows default by driving the Settings
//! UI (UI Automation), because `UserChoice` is write-protected by UCPD and any
//! hash "fix" is reverted by Windows.

mod assoc;
mod ui;

use std::process::ExitCode;

const HELP: &str = "\
skoopub default - the Windows default browser, set through the Settings UI

Usage:
  skoopub default browser <name> [--dry-run]   set http, https, .html and .htm
  skoopub default list                         installed browsers (ProgIds)
  skoopub default status                       what Windows currently opens
  skoopub default --help

Windows protects the UserChoice keys with the UCPD driver: writing them from
code is denied even with a correct hash, and invalidating them makes Windows
fall back to its own choice. This command therefore drives the real Settings UI
with UI Automation - it opens Default apps, clicks the Web browser row, clicks
the browser in the picker and then verifies the stored ProgIds. The association
is written by Windows itself, UCPD stays enabled and no admin is needed.

`name` is a browser key or display name, case-insensitive: `firefox`,
`Firefox`, `Google Chrome`, `Microsoft Edge`. Success is reported only when
http, https, .html and .htm all point at that browser.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help") => {
            println!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some("list") => list(),
        Some("status") => status(),
        Some("browser") => browser(&args[1..]),
        Some(other) => Err(format!(
            "unknown `skoopub default` command `{other}` (try `skoopub default --help`)"
        )),
    }
}

fn list() -> Result<ExitCode, String> {
    let browsers = assoc::browsers();
    if browsers.is_empty() {
        return Err("no registered browsers found under Clients\\StartMenuInternet".into());
    }
    println!("browsers");
    for browser in &browsers {
        println!(
            "  {:<28} url={:<32} html={}",
            browser.name,
            browser.url_prog_id.as_deref().unwrap_or("-"),
            browser.html_prog_id.as_deref().unwrap_or("-")
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn status() -> Result<ExitCode, String> {
    println!("associations");
    for target in assoc::TARGETS {
        let prog_id = assoc::handler(target).unwrap_or_else(|| "(none)".to_string());
        println!("  {target:<6} {prog_id}");
    }
    println!("build: {}", assoc::build());
    println!("ucpd:  {}", assoc::ucpd_summary());
    Ok(ExitCode::SUCCESS)
}

fn browser(args: &[String]) -> Result<ExitCode, String> {
    let mut name = None;
    let mut dry_run = false;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(ExitCode::SUCCESS);
            }
            "--dry-run" => dry_run = true,
            other if other.starts_with('-') => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub default browser` (try `skoopub default --help`)"
                ))
            }
            other => name = Some(other.to_string()),
        }
    }
    let name =
        name.ok_or("`skoopub default browser` needs a browser name (try `skoopub default list`)")?;
    let browser = assoc::find_browser(&name)
        .ok_or_else(|| format!("no browser matching `{name}` (try `skoopub default list`)"))?;
    let expected = browser.expected();
    if expected.is_empty() {
        return Err(format!(
            "`{}` registers no http/.html ProgIds, so it cannot be a default browser",
            browser.name
        ));
    }
    println!("browser: {} ({})", browser.name, browser.key);
    for (target, prog_id) in &expected {
        println!("  {target:<6} -> {prog_id}");
    }

    if assoc::is_default(&expected) {
        println!("result: already the default");
        return Ok(ExitCode::SUCCESS);
    }
    if dry_run {
        println!("result: would drive the Settings UI (dry run)");
        return Ok(ExitCode::SUCCESS);
    }

    ui::set_default(
        &[browser.name.as_str(), name.as_str()],
        assoc::browser_row_id(assoc::build()),
    )
    .map_err(|err| format!("could not set the default browser: {err}"))?;

    if assoc::wait_until_default(&expected, std::time::Duration::from_secs(15)) {
        println!("result: ok");
        Ok(ExitCode::SUCCESS)
    } else {
        for target in assoc::TARGETS {
            println!(
                "  {target:<6} {}",
                assoc::handler(target).unwrap_or_else(|| "(none)".to_string())
            );
        }
        Err("the association did not change; set it in Settings > Apps > Default apps".into())
    }
}
