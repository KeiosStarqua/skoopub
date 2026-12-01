//! `skoopub restrictions status|clear`: the managed-PC policies behind
//! "This operation has been cancelled due to restrictions in effect on this
//! computer". Nothing intercepts Task Manager - Explorer refuses to launch an
//! executable listed under the `DisallowRun` Explorer policy, and the same key
//! can hide the Control Panel applets, the logoff button and Win+L.
//!
//! `status` reads both hives and exits 1 when anything is in effect. `clear`
//! deletes the values and the two blocklist subkeys: HKCU always, HKLM only
//! when the shell is already elevated (never require admin), so it also works
//! from a normal terminal. `install` keeps its narrower `DisableTaskMgr` step on
//! purpose: an install run must not silently unlock a machine that someone
//! locked on purpose.

use std::process::ExitCode;

use skoopub_core::field;
use skoopub_windows::registry::{
    reg_delete_tree, reg_delete_value, reg_dword_values, reg_get_string, reg_value_names,
};
use skoopub_windows::system::{broadcast_setting_change, is_elevated};

const HELP: &str = "\
skoopub restrictions - report or clear the policies that block Task Manager

Usage:
  skoopub restrictions [status|clear]
  skoopub restrictions --help

status lists every restriction in effect in HKCU and HKLM and exits 1 when
there is at least one. clear deletes those values and the two Explorer
blocklists (DisallowRun, DisallowCpl) - this user always, the machine only when
the shell is already elevated - and exits 1 when anything was left behind.
Nothing else in the registry is touched. Exit codes: 0 ok, 1 a restriction is
present, 2 bad usage.";

const EXPLORER: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\Explorer";
const SYSTEM: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System";

/// `(subkey, value)` pairs that block a shell action while the value is set.
const FLAGS: [(&str, &str); 10] = [
    (EXPLORER, "DisallowRun"),
    (EXPLORER, "DisallowCpl"),
    (EXPLORER, "NoLogoff"),
    (EXPLORER, "StartMenuLogOff"),
    (EXPLORER, "NoDrives"),
    (SYSTEM, "DisableTaskMgr"),
    (SYSTEM, "DisableRegistryTools"),
    (SYSTEM, "DisableCMD"),
    (SYSTEM, "DisableLockWorkstation"),
    (SYSTEM, "HideFastUserSwitching"),
];

/// Subkeys under `Policies\Explorer` whose value names are the blocked
/// executables (`DisallowRun`) or Control Panel applets (`DisallowCpl`).
const BLOCKLISTS: [&str; 2] = ["DisallowRun", "DisallowCpl"];

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let Some(command) = args.first() else {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    };
    match command.to_ascii_lowercase().as_str() {
        "-h" | "--help" | "help" => {
            println!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        "status" => Ok(status()),
        "clear" => clear(),
        other => Err(format!(
            "unknown subcommand `{other}` for `skoopub restrictions` (try `skoopub restrictions --help`)"
        )),
    }
}

fn status() -> ExitCode {
    let hits = scan();
    if hits.is_empty() {
        field("policies", "none in effect");
        return ExitCode::SUCCESS;
    }
    for hit in &hits {
        field("set", &hit.line());
    }
    field("found", &format!("{} - run `skoopub restrictions clear`", plural(hits.len())));
    ExitCode::from(1)
}

fn clear() -> Result<ExitCode, String> {
    let elevated = is_elevated();
    let mut cleared = 0usize;
    let mut skipped: Vec<String> = Vec::new();

    for hive in ["HKCU", "HKLM"] {
        let writable = hive == "HKCU" || elevated;
        for (sub, name) in FLAGS {
            let path = format!("{hive}\\{sub}");
            if dword_at(&path, name).is_none() {
                continue;
            }
            if !writable {
                skipped.push(format!("{path}\\{name}"));
                continue;
            }
            reg_delete_value(&path, name)?;
            field("cleared", &format!("{path}\\{name}"));
            cleared += 1;
        }
        for list in BLOCKLISTS {
            let path = format!("{hive}\\{EXPLORER}\\{list}");
            let count = reg_value_names(&path).len();
            if count == 0 {
                continue;
            }
            if !writable {
                skipped.push(format!("{path} ({count} blocked)"));
                continue;
            }
            reg_delete_tree(&path)?;
            field("cleared", &format!("{path} ({count} blocked)"));
            cleared += 1;
        }
    }

    if cleared == 0 && skipped.is_empty() {
        field("restrictions", "none in effect");
        return Ok(ExitCode::SUCCESS);
    }
    // Explorer keeps the blocklist in memory until a policy refresh.
    let _ = broadcast_setting_change("Policy");
    if skipped.is_empty() {
        field("now", &format!("cleared {cleared} - relaunch Task Manager"));
        return Ok(ExitCode::SUCCESS);
    }
    for path in &skipped {
        field("skipped", path);
    }
    Err(format!(
        "{} left in HKLM - run this command elevated to clear them",
        plural(skipped.len())
    ))
}

/// Every restriction currently in effect, HKCU first.
fn scan() -> Vec<Hit> {
    let mut hits = Vec::new();
    for hive in ["HKCU", "HKLM"] {
        for (sub, name) in FLAGS {
            let path = format!("{hive}\\{sub}");
            // A DWORD that exists but is 0 blocks nothing: only a set value counts.
            if let Some(value) = dword_at(&path, name).filter(|value| *value != 0) {
                hits.push(Hit::Flag(format!("{path}\\{name} = {value}")));
            }
        }
        for list in BLOCKLISTS {
            let path = format!("{hive}\\{EXPLORER}\\{list}");
            for entry in reg_value_names(&path) {
                // The shared reader keeps the REG_SZ terminator.
                let exe = reg_get_string(&path, &entry).unwrap_or_default();
                let exe = exe.trim_end_matches('\0').trim();
                hits.push(Hit::Entry(format!("{path}\\{entry} -> {exe}")));
            }
        }
    }
    hits
}

enum Hit {
    Flag(String),
    Entry(String),
}

impl Hit {
    fn line(&self) -> &str {
        match self {
            Hit::Flag(line) | Hit::Entry(line) => line,
        }
    }
}

fn dword_at(path: &str, name: &str) -> Option<u32> {
    reg_dword_values(path)
        .unwrap_or_default()
        .into_iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

fn plural(count: usize) -> String {
    if count == 1 {
        "1 restriction".to_string()
    } else {
        format!("{count} restrictions")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn help_and_unknown_subcommands() {
        assert!(run(&[]).is_ok());
        assert!(run(&args(&["--help"])).is_ok());
        assert!(run(&args(&["unlock"])).is_err());
    }

    #[test]
    fn every_table_entry_is_unique() {
        let mut entries: Vec<(&str, &str)> = FLAGS.to_vec();
        entries.sort();
        entries.dedup();
        assert_eq!(entries.len(), FLAGS.len());
    }

    #[test]
    fn the_task_manager_blocklist_is_covered() {
        assert!(FLAGS.contains(&(EXPLORER, "DisallowRun")));
        assert!(BLOCKLISTS.contains(&"DisallowRun"));
    }

    #[test]
    fn plural_is_singular_at_one() {
        assert_eq!(plural(0), "0 restrictions");
        assert_eq!(plural(1), "1 restriction");
        assert_eq!(plural(2), "2 restrictions");
    }
}
