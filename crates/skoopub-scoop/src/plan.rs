//! `skoopub scoop plan`: validate `manifests/scoop.json` against
//! `manifests/phases.json` and print the ordered install plan, without running
//! anything. The port of `Get-SkoopPhasePlan` in `core/scoop-phases.ps1`.
//!
//! The parsing and validation are pure and tested; only the two file reads are
//! I/O. `phases.rs` runs the same validated plan (import/timing/winget).

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use crate::json::{parse_json, Json};

const PLAN_HELP: &str = "\
skoopub scoop plan - validate and print the ordered install plan

Usage:
  skoopub scoop plan [--manifest <scoop.json>] [--phases <phases.json>]
  skoopub scoop --help

Reads scoop.json (the version source of truth) and phases.json (which app goes
in which ordered phase) and checks the mapping before installing anything: an
unknown, duplicated or unassigned app, an unknown bucket or a malformed winget
id fails with exit 1. With no arguments it reads $SKOOP_REPO/manifests (or
./manifests) and prints each phase's apps, buckets and winget ids.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    pub source: String,
    pub version: Option<String>,
    pub info: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bucket {
    pub name: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phase {
    pub name: String,
    pub description: Option<String>,
    pub apps: Vec<String>,
    pub buckets: Vec<String>,
    pub winget: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub apps: Vec<App>,
    pub buckets: Vec<Bucket>,
    pub phases: Vec<Phase>,
}

fn texts(value: &Json, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(Json::as_text)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .collect()
}

fn text(value: &Json, key: &str) -> Option<String> {
    value.get(key).and_then(Json::as_text).map(str::to_string)
}

/// Parse both documents and run every check `Get-SkoopPhasePlan` runs.
pub fn parse_plan(scoop_json: &str, phases_json: &str) -> Result<Plan, String> {
    let manifest =
        parse_json(scoop_json).map_err(|err| format!("Could not read scoop.json: {err}"))?;
    let phase_doc =
        parse_json(phases_json).map_err(|err| format!("Could not read phases.json: {err}"))?;

    let apps: Vec<App> = manifest
        .get("apps")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            Some(App {
                name: text(entry, "Name")?,
                source: text(entry, "Source").unwrap_or_default(),
                version: text(entry, "Version"),
                info: text(entry, "Info"),
            })
        })
        .collect();
    let buckets: Vec<Bucket> = manifest
        .get("buckets")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            Some(Bucket {
                name: text(entry, "Name")?,
                source: text(entry, "Source").unwrap_or_default(),
            })
        })
        .collect();

    let raw_phases = phase_doc
        .get("phases")
        .and_then(Json::as_array)
        .unwrap_or_default();
    if raw_phases.is_empty() {
        return Err("No phases declared in phases.json".to_string());
    }

    let mut phases = Vec::new();
    let mut assigned: Vec<(String, String)> = Vec::new();
    for entry in raw_phases {
        let Some(name) = text(entry, "Name") else {
            return Err("A phase in phases.json has no Name.".to_string());
        };
        let phase = Phase {
            description: text(entry, "Description"),
            apps: texts(entry, "Apps"),
            buckets: texts(entry, "Buckets"),
            winget: texts(entry, "Winget"),
            name,
        };
        for app in &phase.apps {
            if !apps.iter().any(|known| &known.name == app) {
                return Err(format!(
                    "Phase '{}' lists '{}', which is not in scoop.json.",
                    phase.name, app
                ));
            }
            if let Some((_, other)) = assigned.iter().find(|(seen, _)| seen == app) {
                return Err(format!(
                    "App '{app}' is listed in both '{other}' and '{}'.",
                    phase.name
                ));
            }
            assigned.push((app.clone(), phase.name.clone()));
        }
        for bucket in &phase.buckets {
            if !buckets.iter().any(|known| &known.name == bucket) {
                return Err(format!(
                    "Phase '{}' lists bucket '{}', which is not in scoop.json.",
                    phase.name, bucket
                ));
            }
        }
        for id in &phase.winget {
            if !valid_winget_id(id) {
                return Err(format!(
                    "Phase '{}' has an invalid Winget id: '{id}'.",
                    phase.name
                ));
            }
        }
        phases.push(phase);
    }

    let unassigned: Vec<&str> = apps
        .iter()
        .filter(|app| !assigned.iter().any(|(seen, _)| seen == &app.name))
        .map(|app| app.name.as_str())
        .collect();
    if !unassigned.is_empty() {
        return Err(format!(
            "These apps are not assigned to any phase in phases.json: {}",
            unassigned.join(", ")
        ));
    }

    Ok(Plan {
        apps,
        buckets,
        phases,
    })
}

pub fn valid_winget_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The plan as the `plan` command prints it.
pub fn render(plan: &Plan) -> String {
    let mut out = String::new();
    for (index, phase) in plan.phases.iter().enumerate() {
        let label = match &phase.description {
            Some(description) => format!("{} - {}", phase.name, description),
            None => phase.name.clone(),
        };
        out.push_str(&format!(
            "Phase {}/{}: {}\n",
            index + 1,
            plan.phases.len(),
            label
        ));
        out.push_str(&format!("  apps:    {}\n", phase.apps.join(", ")));
        if !phase.buckets.is_empty() {
            out.push_str(&format!("  buckets: {}\n", phase.buckets.join(", ")));
        }
        if !phase.winget.is_empty() {
            out.push_str(&format!("  winget:  {}\n", phase.winget.join(", ")));
        }
    }
    out.push_str(&format!(
        "\n{} apps in {} phases, {} buckets.\n",
        plan.apps.len(),
        plan.phases.len(),
        plan.buckets.len()
    ));
    out
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{PLAN_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut manifest = default_dir().join("scoop.json");
    let mut phases = default_dir().join("phases.json");
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--manifest" => {
                index += 1;
                manifest = PathBuf::from(
                    args.get(index)
                        .cloned()
                        .ok_or("`--manifest` needs a value (try `skoopub scoop --help`)")?,
                );
            }
            "--phases" => {
                index += 1;
                phases = PathBuf::from(
                    args.get(index)
                        .cloned()
                        .ok_or("`--phases` needs a value (try `skoopub scoop --help`)")?,
                );
            }
            other => return Err(format!(
                "unknown argument `{other}` for `skoopub scoop plan` (try `skoopub scoop --help`)"
            )),
        }
        index += 1;
    }
    let scoop_json = fs::read_to_string(&manifest)
        .map_err(|err| format!("Scoop manifest not found: {} ({err})", manifest.display()))?;
    let phases_json = fs::read_to_string(&phases)
        .map_err(|err| format!("Phase manifest not found: {} ({err})", phases.display()))?;
    match parse_plan(&scoop_json, &phases_json) {
        Ok(plan) => {
            print!("{}", render(&plan));
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => {
            eprintln!("{err}");
            Ok(ExitCode::from(1))
        }
    }
}

pub(crate) fn default_dir() -> PathBuf {
    match env::var("SKOOP_REPO") {
        Ok(root) if !root.is_empty() => PathBuf::from(root).join("manifests"),
        _ => PathBuf::from("manifests"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCOOP: &str = r#"{
        "buckets": [{"Name":"main","Source":"https://x"},{"Name":"extras","Source":"https://y"}],
        "apps": [
            {"Name":"git","Source":"main"},
            {"Name":"firefox","Source":"<auto-generated>","Version":"161.0","Info":"Held package"},
            {"Name":"line","Source":"extras"}
        ]
    }"#;

    const PHASES: &str = r#"{
        "phases": [
            {"Name":"core","Description":"terminals","Buckets":["main"],"Apps":["git"]},
            {"Name":"apps","Buckets":["extras"],"Apps":["firefox"],"Winget":["LINE.LINE"]},
            {"Name":"line","Apps":["line"]}
        ]
    }"#;

    #[test]
    fn valid_plan_parses_and_renders() {
        let plan = parse_plan(SCOOP, PHASES).unwrap();
        assert_eq!(plan.apps.len(), 3);
        assert_eq!(plan.phases[1].winget, vec!["LINE.LINE"]);
        let out = render(&plan);
        assert!(out.contains("Phase 1/3: core - terminals"));
        assert!(out.contains("winget:  LINE.LINE"));
        assert!(out.contains("3 apps in 3 phases, 2 buckets."));
    }

    #[test]
    fn unassigned_app_fails_with_its_name() {
        let phases = r#"{"phases":[{"Name":"a","Apps":["git","firefox"]}]}"#;
        let err = parse_plan(SCOOP, phases).unwrap_err();
        assert!(err.contains("not assigned") && err.contains("line"));
    }

    #[test]
    fn unknown_and_duplicate_apps_fail() {
        let unknown = r#"{"phases":[{"Name":"a","Apps":["git","firefox","line","nope"]}]}"#;
        assert!(parse_plan(SCOOP, unknown)
            .unwrap_err()
            .contains("not in scoop.json"));
        let duplicate = r#"{"phases":[{"Name":"a","Apps":["git","firefox","line"]},{"Name":"b","Apps":["git"]}]}"#;
        assert!(parse_plan(SCOOP, duplicate)
            .unwrap_err()
            .contains("in both"));
    }

    #[test]
    fn unknown_bucket_and_bad_winget_fail() {
        let bucket =
            r#"{"phases":[{"Name":"a","Buckets":["nope"],"Apps":["git","firefox","line"]}]}"#;
        assert!(parse_plan(SCOOP, bucket)
            .unwrap_err()
            .contains("bucket 'nope'"));
        let winget =
            r#"{"phases":[{"Name":"a","Apps":["git","firefox","line"],"Winget":["bad id"]}]}"#;
        assert!(parse_plan(SCOOP, winget)
            .unwrap_err()
            .contains("invalid Winget id"));
    }

    #[test]
    fn no_phases_or_no_name_fails() {
        assert!(parse_plan(SCOOP, r#"{"phases":[]}"#)
            .unwrap_err()
            .contains("No phases"));
        assert!(parse_plan(SCOOP, r#"{"phases":[{"Apps":["git"]}]}"#)
            .unwrap_err()
            .contains("no Name"));
    }

    #[test]
    fn winget_ids_allow_dots_underscores_and_dashes() {
        assert!(valid_winget_id("LINE.LINE"));
        assert!(valid_winget_id("Microsoft.VisualStudio_2022-x64"));
        assert!(!valid_winget_id(""));
        assert!(!valid_winget_id("line line"));
    }
}
