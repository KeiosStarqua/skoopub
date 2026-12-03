//! `skoopub repos scan|clone`: register the git checkouts in `~/repos` and
//! clone the registered ones on a fresh machine.
//!
//! The JSON merge, skip rules and clone arguments are pure and tested here;
//! file I/O and `git` run through the standard library.

mod json;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use skoopub_core::{find_program, path_dirs};
use skoopub_windows::{local_stamp, process_alive, spawn_detached};

use json::{parse_json, quote, Json};

const REPOS_HELP: &str = "\
skoopub repos - register and clone the checkouts in ~/repos

Usage:
  skoopub repos scan [--scan-root <dir>] [--manifest <file>] [--dry-run] [--no-backup]
  skoopub repos clone [--manifest <file>] [--repos-dir <dir>] [--dry-run] [--background]
  skoopub repos clone --report
  skoopub repos --help

scan reads each checkout's origin and branch with git and merges them into
manifests/repos.json, preserving entries that are not on this machine. A repo
without an origin is registered with an empty url and skipped by the installer.
A changed manifest gets a timestamped .bak unless --no-backup is passed. clone
runs `git clone -b <branch> <url> ~/repos/<name>` for every cloneable entry,
skipping existing checkouts and occupied non-git directories. --background starts
each clone detached, logs to %LOCALAPPDATA%\\skoop\\repo-clone-<name>.log and
returns at once; --report waits for those jobs and prints the outcome. The
default manifest is $SKOOP_REPO/manifests/repos.json or ./manifests/repos.json.";

const DEFAULT_COMMENT: &str = "Repos registered by skoopub repos scan. install.ps1 clones any missing checkout into ~/repos; entries without a url are skipped by the installer.";
const LOCAL_ONLY_NOTE: &str = "Local-only checkout (no origin); skipped by the installer.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    pub name: String,
    pub url: String,
    pub branch: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub comment: String,
    pub repos: Vec<Repo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedRepo {
    pub name: String,
    pub url: String,
    /// Empty for a detached HEAD, so a recorded branch is kept.
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeResult {
    pub manifest: Manifest,
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub missing: Vec<String>,
}

/// Read the `{ _comment, repos: [{ name, url, branch, note }] }` shape. Unknown
/// fields and entries without a name are ignored, as in ConvertFrom-Json.
pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let value = parse_json(text).map_err(|err| format!("Could not read manifest: {err}"))?;
    let comment = value
        .get("_comment")
        .and_then(Json::as_text)
        .unwrap_or(DEFAULT_COMMENT)
        .to_string();
    let repos = value
        .get("repos")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            let name = entry.get("name")?.as_text()?;
            let text = |key: &str| -> String {
                entry
                    .get(key)
                    .and_then(Json::as_text)
                    .unwrap_or("")
                    .to_string()
            };
            let note = entry
                .get("note")
                .and_then(Json::as_text)
                .filter(|note| !note.is_empty())
                .map(str::to_string);
            Some(Repo {
                name: name.to_string(),
                url: text("url"),
                branch: text("branch"),
                note,
            })
        })
        .collect();
    Ok(Manifest { comment, repos })
}

pub fn render_manifest(manifest: &Manifest) -> String {
    let mut out = format!("{{\n    \"_comment\": {},\n", quote(&manifest.comment));
    if manifest.repos.is_empty() {
        out.push_str("    \"repos\": []\n}\n");
        return out;
    }
    out.push_str("    \"repos\": [\n");
    for (index, repo) in manifest.repos.iter().enumerate() {
        out.push_str("        {\n");
        out.push_str(&format!("            \"name\": {},\n", quote(&repo.name)));
        out.push_str(&format!("            \"url\": {},\n", quote(&repo.url)));
        out.push_str(&format!("            \"branch\": {}", quote(&repo.branch)));
        if let Some(note) = &repo.note {
            out.push_str(&format!(",\n            \"note\": {}", quote(note)));
        }
        out.push_str("\n        }");
        if index + 1 < manifest.repos.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("    ]\n}\n");
    out
}

/// A scan only overwrites url/branch when the new value is non-empty, keeps
/// entries that were not found, and notes local-only checkouts once.
pub fn merge_scan(existing: Manifest, scanned: &[ScannedRepo]) -> MergeResult {
    let mut items = existing.repos;
    let mut added = Vec::new();
    let mut updated = Vec::new();
    let mut seen = Vec::new();
    for repo in scanned {
        seen.push(repo.name.clone());
        // A detached HEAD must not overwrite a recorded branch.
        let branch = if repo.branch == "HEAD" {
            ""
        } else {
            &repo.branch
        };
        if let Some(found) = items.iter_mut().find(|item| item.name == repo.name) {
            let mut changed = false;
            if !repo.url.is_empty() && found.url != repo.url {
                found.url = repo.url.clone();
                changed = true;
            }
            if !branch.is_empty() && found.branch != branch {
                found.branch = branch.to_string();
                changed = true;
            }
            if repo.url.is_empty() && found.note.is_none() {
                found.note = Some(LOCAL_ONLY_NOTE.to_string());
                changed = true;
            }
            if changed {
                updated.push(repo.name.clone());
            }
        } else {
            let note = if repo.url.is_empty() {
                Some(LOCAL_ONLY_NOTE.to_string())
            } else {
                None
            };
            items.push(Repo {
                name: repo.name.clone(),
                url: repo.url.clone(),
                branch: branch.to_string(),
                note,
            });
            added.push(repo.name.clone());
        }
    }
    let missing = items
        .iter()
        .filter(|item| !seen.contains(&item.name))
        .map(|item| item.name.clone())
        .collect();
    MergeResult {
        manifest: Manifest {
            comment: existing.comment,
            repos: items,
        },
        added,
        updated,
        missing,
    }
}

pub fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").trim_end().to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetState {
    Absent,
    GitCheckout,
    Occupied,
}

pub fn target_state(repos_dir: &Path, name: &str) -> TargetState {
    let target = repos_dir.join(name);
    if target.join(".git").exists() {
        TargetState::GitCheckout
    } else if target.exists() {
        TargetState::Occupied
    } else {
        TargetState::Absent
    }
}

pub fn skip_reason(repo: &Repo, state: TargetState) -> Option<&'static str> {
    if repo.url.is_empty() {
        Some("no origin - nothing to clone")
    } else {
        match state {
            TargetState::Absent => None,
            TargetState::GitCheckout => Some("already cloned"),
            TargetState::Occupied => Some("exists but is not a git checkout - skipping"),
        }
    }
}

pub fn clone_args(repo: &Repo, repos_dir: &Path) -> Option<Vec<String>> {
    if repo.url.is_empty() {
        return None;
    }
    let mut args = vec!["clone".to_string()];
    if !repo.branch.is_empty() {
        args.extend(["-b".to_string(), repo.branch.clone()]);
    }
    args.push(repo.url.clone());
    args.push(repos_dir.join(&repo.name).to_string_lossy().into_owned());
    Some(args)
}

/// A clone started with `--background`, remembered so a later `--report`
/// (called near the end of the install) can print whether it finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneJob {
    pub name: String,
    pub target: PathBuf,
    pub log: PathBuf,
    pub pid: u32,
}

/// `%LOCALAPPDATA%\skoop\repo-clone-<name>.log`, the path the PowerShell
/// installer also used.
pub fn job_log_path(local_app_data: &Path, name: &str) -> PathBuf {
    local_app_data
        .join("skoop")
        .join(format!("repo-clone-{name}.log"))
}

pub fn jobs_record_path(local_app_data: &Path) -> PathBuf {
    local_app_data.join("skoop").join("repo-clone-jobs.json")
}

pub fn render_jobs(jobs: &[CloneJob]) -> String {
    let mut out = String::from("{\"jobs\":[");
    for (index, job) in jobs.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"name\":{},\"target\":{},\"log\":{},\"pid\":\"{}\"}}",
            quote(&job.name),
            quote(&job.target.to_string_lossy()),
            quote(&job.log.to_string_lossy()),
            job.pid
        ));
    }
    out.push_str("]}\n");
    out
}

/// An unreadable record is an error: an empty result would otherwise read as
/// "no jobs were recorded" and the file would be dropped.
pub fn parse_jobs(text: &str) -> Result<Vec<CloneJob>, String> {
    let value = parse_json(text).map_err(|err| format!("could not read the clone jobs: {err}"))?;
    Ok(value
        .get("jobs")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            let text = |key: &str| entry.get(key).and_then(Json::as_text).map(str::to_string);
            Some(CloneJob {
                name: text("name")?,
                target: PathBuf::from(text("target")?),
                log: PathBuf::from(text("log")?),
                pid: text("pid").and_then(|pid| pid.parse().ok()).unwrap_or(0),
            })
        })
        .collect())
}

/// The last two non-empty lines of a clone's stdout + stderr, for the report.
pub fn tail_detail(stdout: &str, stderr: &str) -> String {
    let mut lines: Vec<&str> = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() > 2 {
        lines = lines.split_off(lines.len() - 2);
    }
    lines.join(" ")
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("scan") => scan(&args[1..]),
        Some("clone") => clone(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{REPOS_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub repos` command `{other}` (try `skoopub repos --help`)"
        )),
    }
}

fn scan(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{REPOS_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut dry_run = false;
    let mut no_backup = false;
    let mut scan_root: Option<&str> = None;
    let mut manifest_path: Option<&str> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dry-run" => dry_run = true,
            "--no-backup" => no_backup = true,
            "--scan-root" => {
                index += 1;
                scan_root = Some(args.get(index).ok_or("`--scan-root` needs a value")?);
            }
            "--manifest" => {
                index += 1;
                manifest_path = Some(args.get(index).ok_or("`--manifest` needs a value")?);
            }
            other => return Err(format!(
                "unknown argument `{other}` for `skoopub repos scan` (try `skoopub repos --help`)"
            )),
        }
        index += 1;
    }
    let scan_root = scan_root
        .map(PathBuf::from)
        .unwrap_or_else(default_repos_dir);
    let manifest_path = manifest_path
        .map(PathBuf::from)
        .unwrap_or_else(default_manifest);
    let existing = if manifest_path.is_file() {
        parse_manifest(&fs::read_to_string(&manifest_path).map_err(|err| err.to_string())?)?
    } else {
        Manifest {
            comment: DEFAULT_COMMENT.to_string(),
            repos: Vec::new(),
        }
    };
    let found = scan_git_dirs(&scan_root)?;
    let result = merge_scan(existing, &found);

    println!(
        "Scanned {} git checkouts in {}",
        found.len(),
        scan_root.display()
    );
    if !result.added.is_empty() {
        println!("  added: {}", result.added.join(", "));
    }
    if !result.updated.is_empty() {
        println!("  updated: {}", result.updated.join(", "));
    }
    if !result.missing.is_empty() {
        println!(
            "  kept from manifest (not on this machine): {}",
            result.missing.join(", ")
        );
    }
    let old = fs::read_to_string(&manifest_path).unwrap_or_default();
    let new = render_manifest(&result.manifest);
    if normalize(&old) == normalize(&new) {
        println!("Manifest already up to date; nothing written.");
        return Ok(ExitCode::SUCCESS);
    }
    if dry_run {
        println!("DRYRUN: manifest would be updated (nothing written).");
        return Ok(ExitCode::SUCCESS);
    }
    if !no_backup && manifest_path.is_file() {
        let backup = PathBuf::from(format!("{}.bak.{}", manifest_path.display(), local_stamp()));
        fs::copy(&manifest_path, &backup)
            .map_err(|err| format!("could not back up {}: {err}", manifest_path.display()))?;
        println!("Backup: {}", backup.display());
    }
    fs::write(&manifest_path, new)
        .map_err(|err| format!("could not write {}: {err}", manifest_path.display()))?;
    println!("Wrote {}", manifest_path.display());
    Ok(ExitCode::SUCCESS)
}

fn clone(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{REPOS_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut dry_run = false;
    let mut background = false;
    let mut report = false;
    let mut repos_dir: Option<&str> = None;
    let mut manifest_path: Option<&str> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dry-run" => dry_run = true,
            "--background" => background = true,
            "--report" => report = true,
            "--repos-dir" => {
                index += 1;
                repos_dir = Some(args.get(index).ok_or("`--repos-dir` needs a value")?);
            }
            "--manifest" => {
                index += 1;
                manifest_path = Some(args.get(index).ok_or("`--manifest` needs a value")?);
            }
            other => return Err(format!(
                "unknown argument `{other}` for `skoopub repos clone` (try `skoopub repos --help`)"
            )),
        }
        index += 1;
    }
    let local = local_app_data();
    if report {
        return report_jobs(&local);
    }
    let manifest_path = manifest_path
        .map(PathBuf::from)
        .unwrap_or_else(default_manifest);
    if !manifest_path.is_file() {
        println!(
            "{} not found - skipping registered repo clones",
            manifest_path.display()
        );
        return Ok(ExitCode::SUCCESS);
    }
    let manifest =
        parse_manifest(&fs::read_to_string(&manifest_path).map_err(|err| err.to_string())?)?;
    let repos_dir = repos_dir
        .map(PathBuf::from)
        .unwrap_or_else(default_repos_dir);
    let Some(git) = find_program("git", &path_dirs()) else {
        println!("git not on PATH - skipping registered repo clones");
        return Ok(ExitCode::SUCCESS);
    };
    if !dry_run {
        fs::create_dir_all(&repos_dir)
            .map_err(|err| format!("could not create {}: {err}", repos_dir.display()))?;
    }
    let mut jobs: Vec<CloneJob> = Vec::new();
    for repo in &manifest.repos {
        let state = target_state(&repos_dir, &repo.name);
        if let Some(reason) = skip_reason(repo, state) {
            println!("{}: {reason}", repo.name);
            continue;
        }
        let args = clone_args(repo, &repos_dir).expect("skip_reason already handled an empty url");
        println!(
            "Cloning {} into {}",
            repo.name,
            repos_dir.join(&repo.name).display()
        );
        if dry_run {
            println!("  DRYRUN: git {}", args.join(" "));
            continue;
        }
        if background {
            let log = job_log_path(&local, &repo.name);
            if let Some(parent) = log.parent() {
                fs::create_dir_all(parent).ok();
            }
            let pid = start_background_clone(&git, &args, &log)?;
            jobs.push(CloneJob {
                name: repo.name.clone(),
                target: repos_dir.join(&repo.name),
                log: log.clone(),
                pid,
            });
            println!(
                "  {} cloning in the background - install continues (log: {})",
                repo.name,
                log.display()
            );
            continue;
        }
        let mut child = Command::new(&git)
            .args(&args)
            .spawn()
            .map_err(|err| format!("could not start git: {err}"))?;
        let status = skoopub_core::progress::wait(&mut child, &repo.name)
            .map_err(|err| format!("could not wait for git: {err}"))?;
        if !status.success() || target_state(&repos_dir, &repo.name) != TargetState::GitCheckout {
            println!("  clone failed for {} (non-fatal)", repo.name);
        } else {
            println!("  cloned {}", repo.name);
        }
    }
    if background && !jobs.is_empty() {
        let record = jobs_record_path(&local);
        if let Some(parent) = record.parent() {
            fs::create_dir_all(parent).ok();
        }
        fs::write(&record, render_jobs(&jobs))
            .map_err(|err| format!("could not record clone jobs: {err}"))?;
        println!(
            "Recorded {} background clone(s); run `skoopub repos clone --report` to check.",
            jobs.len()
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// Start one `git clone` detached with its stdout/stderr in the job log, so a
/// slow network clone never holds the installer window open.
fn start_background_clone(git: &Path, args: &[String], log: &Path) -> Result<u32, String> {
    let stdout = fs::File::create(log)
        .map_err(|err| format!("could not create {}: {err}", log.display()))?;
    let stderr = fs::File::create(format!("{}.err", log.display()))
        .map_err(|err| format!("could not create {}.err: {err}", log.display()))?;
    let mut command = Command::new(git);
    command.args(args).stdout(stdout).stderr(stderr);
    spawn_detached(&mut command)
}

/// `repos clone --report`: wait for each recorded background clone (bounded)
/// and print whether it produced a checkout, with the log tail when it did not.
fn report_jobs(local: &Path) -> Result<ExitCode, String> {
    let record = jobs_record_path(local);
    if !record.is_file() {
        println!("No background clone jobs recorded.");
        return Ok(ExitCode::SUCCESS);
    }
    let jobs = parse_jobs(&fs::read_to_string(&record).map_err(|err| err.to_string())?)
        .map_err(|err| format!("{err} ({})", record.display()))?;
    if jobs.is_empty() {
        println!("No background clone jobs recorded.");
        fs::remove_file(&record).ok();
        return Ok(ExitCode::SUCCESS);
    }
    println!("Checking {} background repo clone(s)", jobs.len());
    for job in &jobs {
        wait_for_job(job, Duration::from_secs(1800));
        if job.target.join(".git").exists() {
            println!("  cloned {}", job.name);
            continue;
        }
        let stdout = fs::read_to_string(&job.log).unwrap_or_default();
        let stderr = fs::read_to_string(format!("{}.err", job.log.display())).unwrap_or_default();
        let detail = tail_detail(&stdout, &stderr);
        if detail.is_empty() {
            println!("  clone failed for {} (non-fatal)", job.name);
        } else {
            println!("  clone failed for {} (non-fatal): {detail}", job.name);
        }
    }
    fs::remove_file(&record).ok();
    Ok(ExitCode::SUCCESS)
}

/// Poll a job's target and pid until the checkout appears or the process exits.
fn wait_for_job(job: &CloneJob, timeout: Duration) {
    let started = std::time::Instant::now();
    while started.elapsed() < timeout {
        if job.target.join(".git").exists() || !process_alive(job.pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn local_app_data() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

fn default_manifest() -> PathBuf {
    let root = env::var("SKOOP_REPO").unwrap_or_default();
    if root.is_empty() {
        PathBuf::from("manifests").join("repos.json")
    } else {
        PathBuf::from(root).join("manifests").join("repos.json")
    }
}

fn default_repos_dir() -> PathBuf {
    let home = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .unwrap_or_default();
    PathBuf::from(home).join("repos")
}

fn git_output(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn scan_git_dirs(root: &Path) -> Result<Vec<ScannedRepo>, String> {
    if !root.is_dir() {
        return Err(format!("ScanRoot not found: {}", root.display()));
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(root)
        .map_err(|err| format!("could not read {}: {err}", root.display()))?
        .flatten()
    {
        let path = entry.path();
        if !path.is_dir() || !path.join(".git").exists() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let url = git_output(&path, &["remote", "get-url", "origin"]).unwrap_or_default();
        let branch = git_output(&path, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
        found.push(ScannedRepo { name, url, branch });
    }
    found.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str, url: &str, branch: &str) -> Repo {
        Repo {
            name: name.into(),
            url: url.into(),
            branch: branch.into(),
            note: None,
        }
    }

    fn scanned(name: &str, url: &str, branch: &str) -> ScannedRepo {
        ScannedRepo {
            name: name.into(),
            url: url.into(),
            branch: branch.into(),
        }
    }

    #[test]
    fn manifest_round_trips_through_render_and_parse() {
        let manifest = Manifest {
            comment: "a \\ path and a \"quote\"".into(),
            repos: vec![
                repo("skoopub", "https://github.com/A/B.git", "main"),
                Repo {
                    note: Some("local only".into()),
                    ..repo("local", "", "")
                },
            ],
        };
        let text = render_manifest(&manifest);
        assert_eq!(parse_manifest(&text).unwrap(), manifest);
        assert_eq!(render_manifest(&parse_manifest(&text).unwrap()), text);
    }

    #[test]
    fn parse_manifest_ignores_nameless_entries_and_missing_fields() {
        let manifest = parse_manifest(
            r#"{"_comment":"c","repos":[{"url":"x"},{"name":"ok","note":"n"},{"name":"empty","url":"","branch":""}]}"#,
        )
        .unwrap();
        assert_eq!(manifest.comment, "c");
        assert_eq!(manifest.repos.len(), 2);
        assert_eq!(manifest.repos[0].name, "ok");
        assert_eq!(manifest.repos[0].note.as_deref(), Some("n"));
        assert!(manifest.repos[1].url.is_empty());
    }

    #[test]
    fn merge_keeps_unseen_entries_and_does_not_overwrite_with_empty_values() {
        let existing = Manifest {
            comment: "keep".into(),
            repos: vec![
                repo("a", "https://old", "main"),
                repo("gone", "https://gone", "dev"),
            ],
        };
        let result = merge_scan(
            existing,
            &[
                scanned("a", "", ""),
                scanned("new", "https://new", "master"),
            ],
        );
        assert_eq!(result.manifest.comment, "keep");
        assert_eq!(result.added, ["new"]);
        assert_eq!(result.updated, ["a"]);
        assert_eq!(result.missing, ["gone"]);
        assert_eq!(result.manifest.repos[0].url, "https://old");
        assert_eq!(result.manifest.repos[0].branch, "main");
        assert_eq!(
            result.manifest.repos[0].note.as_deref(),
            Some(LOCAL_ONLY_NOTE)
        );
        assert_eq!(
            result.manifest.repos[1],
            repo("gone", "https://gone", "dev")
        );
        assert_eq!(
            result.manifest.repos[2],
            repo("new", "https://new", "master")
        );
    }

    #[test]
    fn merge_does_not_note_an_existing_local_only_repo_twice() {
        let local = Repo {
            note: Some("custom".into()),
            ..repo("local", "", "")
        };
        let result = merge_scan(
            Manifest {
                comment: "c".into(),
                repos: vec![local.clone()],
            },
            &[scanned("local", "", "HEAD")],
        );
        assert!(result.updated.is_empty());
        assert_eq!(result.manifest.repos[0], local);
    }

    #[test]
    fn clone_args_include_branch_only_when_recorded() {
        let dir = Path::new("/home/k/repos");
        let target = |name: &str| dir.join(name).to_string_lossy().into_owned();
        assert_eq!(
            clone_args(&repo("a", "https://x", "main"), dir),
            Some(vec![
                "clone".into(),
                "-b".into(),
                "main".into(),
                "https://x".into(),
                target("a")
            ])
        );
        assert_eq!(
            clone_args(&repo("b", "https://y", ""), dir),
            Some(vec!["clone".into(), "https://y".into(), target("b")])
        );
        assert_eq!(clone_args(&repo("local", "", ""), dir), None);
    }

    #[test]
    fn skip_rules_cover_no_origin_checkout_and_occupied_directory() {
        let linked = repo("a", "https://x", "main");
        assert_eq!(skip_reason(&linked, TargetState::Absent), None);
        assert_eq!(
            skip_reason(&linked, TargetState::GitCheckout),
            Some("already cloned")
        );
        assert_eq!(
            skip_reason(&linked, TargetState::Occupied),
            Some("exists but is not a git checkout - skipping")
        );
        assert_eq!(
            skip_reason(&repo("local", "", ""), TargetState::Absent),
            Some("no origin - nothing to clone")
        );
    }

    #[test]
    fn normalize_ignores_crlf_and_trailing_newlines() {
        assert_eq!(normalize("a\r\nb\r\n"), normalize("a\nb"));
    }

    #[test]
    fn clone_jobs_round_trip_through_render_and_parse() {
        let jobs = vec![
            CloneJob {
                name: "a".into(),
                target: PathBuf::from(r"C:\Users\x\repos\a"),
                log: PathBuf::from(r"C:\Users\x\AppData\Local\skoop\repo-clone-a.log"),
                pid: 4242,
            },
            CloneJob {
                name: "b".into(),
                target: PathBuf::from(r"C:\Users\x\repos\b"),
                log: PathBuf::from(r"C:\Users\x\AppData\Local\skoop\repo-clone-b.log"),
                pid: 0,
            },
        ];
        assert_eq!(parse_jobs(&render_jobs(&jobs)).unwrap(), jobs);
    }

    #[test]
    fn parse_jobs_tolerates_missing_fields_and_rejects_a_broken_record() {
        assert!(parse_jobs("not json").is_err());
        assert!(parse_jobs(r#"{"jobs":[{"name":"x"},{"target":"y"}]}"#)
            .unwrap()
            .is_empty());
        assert_eq!(
            parse_jobs(r#"{"jobs":[{"name":"x","target":"t","log":"l","pid":"7"}]}"#).unwrap()[0]
                .pid,
            7
        );
    }

    #[test]
    fn tail_detail_keeps_the_last_two_non_empty_lines() {
        assert_eq!(
            tail_detail("one\n\n two \nthree\n", "err1\nerr2\n"),
            "err1 err2"
        );
        assert_eq!(tail_detail("", ""), "");
        assert_eq!(tail_detail("only\n", ""), "only");
    }

    #[test]
    fn job_log_path_matches_the_powershell_layout() {
        let root = Path::new("L");
        assert_eq!(
            job_log_path(root, "skoopub"),
            root.join("skoop").join("repo-clone-skoopub.log")
        );
    }
}
