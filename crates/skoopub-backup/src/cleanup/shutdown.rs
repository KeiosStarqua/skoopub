//! `skoopub backup shutdown-hook`: register (or remove) the per-user scheduled
//! task that runs `skoopub backup cleanup` on shutdown/logoff. Ported from
//! `core/install-shutdown-hook.ps1`, which stays as the fallback.

use std::env;
use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode};

const TASK_NAME: &str = "SkoopCleanupOnShutdown";
const DEFAULT_MAX_AGE_MINUTES: u32 = 10;

const HELP: &str = "\
skoopub backup shutdown-hook - register the shutdown cleanup task

Usage:
  skoopub backup shutdown-hook [options]

Options:
  --user <name>          SSH user on the backup machine (default: SKOOP_BACKUP_USER)
  --task-name <name>     scheduled task name (default SkoopCleanupOnShutdown)
  --max-age-minutes <n>  skip cleanup when the last success is younger (default 10)
  --force                always run the cleanup
  --remove               delete the scheduled task
  --dry-run              print the schtasks command; register nothing
  --help                 show this help

The task runs `skoopub backup cleanup` on System 1074 (shutdown) and Security
4647 (logoff), per user, without admin.";

#[derive(Debug, Eq, PartialEq)]
struct Request {
    user: Option<String>,
    task_name: String,
    max_age_minutes: u32,
    force: bool,
    remove: bool,
    dry_run: bool,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            user: None,
            task_name: TASK_NAME.to_string(),
            max_age_minutes: DEFAULT_MAX_AGE_MINUTES,
            force: false,
            remove: false,
            dry_run: false,
        }
    }
}

fn parse(list: &[String]) -> Result<Request, String> {
    let mut request = Request::default();
    let mut iter = list.iter();
    while let Some(flag) = iter.next() {
        let mut value = || {
            iter.next()
                .cloned()
                .ok_or_else(|| format!("`{flag}` needs a value"))
        };
        match flag.as_str() {
            "--user" => request.user = Some(value()?),
            "--task-name" => {
                let name = value()?;
                if name.trim().is_empty() {
                    return Err("`--task-name` needs a name".to_string());
                }
                request.task_name = name;
            }
            "--max-age-minutes" => {
                let raw = value()?;
                request.max_age_minutes = raw
                    .parse()
                    .ok()
                    .ok_or_else(|| format!("`--max-age-minutes` needs a number, got `{raw}`"))?;
            }
            "--force" => request.force = true,
            "--remove" => request.remove = true,
            "--dry-run" => request.dry_run = true,
            other => {
                return Err(format!(
                    "unknown argument `{other}` for `skoopub backup shutdown-hook` (try `--help`)"
                ))
            }
        }
    }
    Ok(request)
}

pub fn run(list: &[String]) -> Result<ExitCode, String> {
    if list.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let request = parse(list)?;

    if request.remove {
        let args = vec![
            "/Delete".to_string(),
            "/F".to_string(),
            "/TN".to_string(),
            request.task_name.clone(),
        ];
        if request.dry_run {
            println!("DRYRUN schtasks {}", args.join(" "));
            return Ok(ExitCode::SUCCESS);
        }
        let status = schtasks(&args)?;
        if status {
            println!("Removed scheduled task: {}", request.task_name);
        } else {
            println!("Scheduled task not found: {}", request.task_name);
        }
        return Ok(ExitCode::SUCCESS);
    }

    let Some(user) = resolve_user(&request) else {
        return Err(
            "SSH user is required. Pass --user <name> or set SKOOP_BACKUP_USER.".to_string(),
        );
    };
    let exe = env::current_exe().map_err(|err| format!("could not locate skoopub.exe: {err}"))?;
    let cleanup = cleanup_arguments(&user, request.max_age_minutes, request.force);
    let path = env::temp_dir().join(format!("skoopub-shutdown-hook-{}.xml", std::process::id()));
    let args = vec![
        "/Create".to_string(),
        "/F".to_string(),
        "/TN".to_string(),
        request.task_name.clone(),
        "/XML".to_string(),
        path.display().to_string(),
    ];
    if request.dry_run {
        println!("DRYRUN schtasks {}", args.join(" "));
        println!("{}", task_xml(&exe, &cleanup, true));
        return Ok(ExitCode::SUCCESS);
    }

    fs::write(&path, utf16_xml(&task_xml(&exe, &cleanup, true)))
        .map_err(|err| format!("could not write {}: {err}", path.display()))?;
    let mut created = schtasks(&args)?;
    if !created {
        // The Security log is not readable on every machine; one trigger is
        // enough to run the cleanup, so retry without it.
        println!("    Security-log trigger skipped; registering the System trigger only");
        fs::write(&path, utf16_xml(&task_xml(&exe, &cleanup, false)))
            .map_err(|err| format!("could not write {}: {err}", path.display()))?;
        created = schtasks(&args)?;
    }
    let _ = fs::remove_file(&path);
    if !created {
        return Ok(ExitCode::from(1));
    }
    println!(
        "Registered '{}': runs {} backup cleanup -User {user} on shutdown/logoff (skip when last cleanup < {} min old).",
        request.task_name,
        exe.display(),
        request.max_age_minutes
    );
    println!(
        "Note: a shutdown can terminate the task before a slow upload finishes; auth is removed only after the backup verifies."
    );
    Ok(ExitCode::SUCCESS)
}

/// `--user`, then `SKOOP_BACKUP_USER`; a blank value means "not given".
fn resolve_user(request: &Request) -> Option<String> {
    let candidates = [request.user.clone(), env::var("SKOOP_BACKUP_USER").ok()];
    candidates
        .into_iter()
        .flatten()
        .map(|user| user.trim().to_string())
        .find(|user| !user.is_empty())
}

fn cleanup_arguments(user: &str, max_age_minutes: u32, force: bool) -> String {
    let mut args = format!("backup cleanup --user \"{user}\" --max-age-minutes {max_age_minutes}");
    if force {
        args.push_str(" --force");
    }
    args
}

fn account() -> String {
    let user = env::var("USERNAME")
        .or_else(|_| env::var("USER"))
        .unwrap_or_default();
    match env::var("USERDOMAIN") {
        Ok(domain) if !domain.trim().is_empty() => format!("{domain}\\{user}"),
        _ => user,
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// One `EventTrigger` per event; 4647 is only readable with the Security log.
fn triggers(include_logoff: bool) -> String {
    let mut events = vec![("System", "1074")];
    if include_logoff {
        events.push(("Security", "4647"));
    }
    let mut xml = String::new();
    for (log, id) in events {
        xml.push_str(&format!(
            "    <EventTrigger>\n      <Enabled>true</Enabled>\n      <Subscription><![CDATA[<QueryList><Query Id=\"0\" Path=\"{log}\"><Select Path=\"{log}\">*[System[EventID={id}]]</Select></Query></QueryList>]]></Subscription>\n    </EventTrigger>\n"
        ));
    }
    xml
}

fn task_xml(exe: &Path, arguments: &str, include_logoff: bool) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
  <RegistrationInfo>\n    <Author>skoopub</Author>\n    <Description>Skoopub shutdown backup and sign-in cleanup.</Description>\n  </RegistrationInfo>\n\
  <Triggers>\n{triggers}  </Triggers>\n\
  <Principals>\n    <Principal id=\"Author\">\n      <UserId>{account}</UserId>\n      <LogonType>InteractiveToken</LogonType>\n      <RunLevel>LeastPrivilege</RunLevel>\n    </Principal>\n  </Principals>\n\
  <Settings>\n    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n    <StartWhenAvailable>true</StartWhenAvailable>\n    <ExecutionTimeLimit>PT30M</ExecutionTimeLimit>\n    <Enabled>true</Enabled>\n  </Settings>\n\
  <Actions Context=\"Author\">\n    <Exec>\n      <Command>{exe}</Command>\n      <Arguments>{arguments}</Arguments>\n    </Exec>\n  </Actions>\n\
</Task>\n",
        account = escape(&account()),
        triggers = triggers(include_logoff),
        exe = escape(&exe.display().to_string()),
        arguments = escape(arguments),
    )
}

/// `schtasks` reads the XML as UTF-16; a BOM plus the declaration is required.
fn utf16_xml(xml: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in xml.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// `true` when schtasks succeeded.
fn schtasks(args: &[String]) -> Result<bool, String> {
    let status = Command::new("schtasks")
        .args(args)
        .status()
        .map_err(|err| format!("schtasks could not start: {err}"))?;
    Ok(status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args_of(list: &[&str]) -> Vec<String> {
        list.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn flags_parse_with_the_documented_defaults() {
        let request = parse(&args_of(&[
            "--user",
            " keios ",
            "--max-age-minutes",
            "25",
            "--force",
            "--dry-run",
        ]))
        .unwrap();
        assert_eq!(request.user.as_deref(), Some(" keios "));
        assert_eq!(request.max_age_minutes, 25);
        assert!(request.force && request.dry_run && !request.remove);
        assert_eq!(request.task_name, TASK_NAME);

        let defaults = parse(&[]).unwrap();
        assert_eq!(defaults.max_age_minutes, DEFAULT_MAX_AGE_MINUTES);
        assert!(defaults.user.is_none());
    }

    #[test]
    fn bad_usage_is_an_error() {
        for bad in [
            &["--bogus"][..],
            &["--user"],
            &["--max-age-minutes", "soon"],
            &["--task-name"],
            &["--task-name", "  "],
        ] {
            assert!(parse(&args_of(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_command_runs_the_cleanup_with_the_user_and_flags() {
        assert_eq!(
            cleanup_arguments("keios", 10, false),
            "backup cleanup --user \"keios\" --max-age-minutes 10"
        );
        assert_eq!(
            cleanup_arguments("keios", 5, true),
            "backup cleanup --user \"keios\" --max-age-minutes 5 --force"
        );
    }

    #[test]
    fn the_task_runs_interactively_without_elevation_and_ignores_new_runs() {
        let xml = task_xml(
            Path::new("C:\\a b\\skoopub.exe"),
            "backup cleanup --user \"u\" --max-age-minutes 10",
            true,
        );
        assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT30M</ExecutionTimeLimit>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<Command>C:\\a b\\skoopub.exe</Command>"));
        assert!(xml.contains(
            "<Arguments>backup cleanup --user &quot;u&quot; --max-age-minutes 10</Arguments>"
        ));
        assert!(xml.contains("EventID=1074"));
        assert!(xml.contains("EventID=4647"));
    }

    #[test]
    fn the_logoff_trigger_is_optional_and_values_are_escaped() {
        let xml = task_xml(Path::new("C:\\x.exe"), "a & b <c>", false);
        assert!(xml.contains("EventID=1074"));
        assert!(!xml.contains("EventID=4647"));
        assert!(xml.contains("<Arguments>a &amp; b &lt;c&gt;</Arguments>"));
    }

    #[test]
    fn the_xml_is_written_as_utf16_with_a_bom() {
        let bytes = utf16_xml("<Task/>");
        assert_eq!(&bytes[0..2], &[0xFF, 0xFE]);
        let text: Vec<u16> = bytes[2..]
            .chunks(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(String::from_utf16(&text).unwrap(), "<Task/>");
    }
}
