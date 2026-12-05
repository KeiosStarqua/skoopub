//! `skoopub shell hook|policy`: the shared shell setup from `core/setup/shell.ps1`.
//!
//! Profile paths, the marker/dot-source hook, stale-hook removal, CRLF-normalised
//! comparison and the execution-policy decision are pure and tested here. The
//! MyDocuments lookup is cfg(windows) glue over `skoopub-windows`; the policy
//! read/write goes through the PowerShell cmdlet itself, as in the script.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const SHELL_HELP: &str = "\
skoopub shell - hook the repo profile and allow local PowerShell scripts

Usage:
  skoopub shell hook [--repo <dir>] [--current-profile <file>] [--dry-run]
  skoopub shell verify
  skoopub shell policy [--dry-run]
  skoopub shell --help

verify starts a fresh pwsh (falling back to powershell.exe) with the profiles
loaded and fails when the profile reports an error, so `skoopub install` files
it as an issue instead of leaving it for the next shell.
hook writes the marker + dot-source line into both PowerShell profile targets
(5.1 Documents\\WindowsPowerShell and 7 Documents\\PowerShell), replacing any
stale hook we installed before - even when the repo folder was renamed or the
old line was the cwd-relative `.\\shell\\profile.ps1` - and drops any dot-source
of a profile.ps1 that no longer exists, so a machine broken by an older version
is repaired on the next run. The dot-source is always absolute: a relative
--repo is resolved first, and the command fails when shell\\profile.ps1 is
missing instead of hooking a path that cannot load.
The file is written as UTF-8 without a BOM and only when its text actually
changes.
policy sets CurrentUser to RemoteSigned unless it is already RemoteSigned,
Unrestricted or Bypass; both steps are idempotent and non-fatal.";

const HOOK_MARKER: &str = "# Load the repo-managed shell config";
const PROFILE_FILE: &str = "Microsoft.PowerShell_profile.ps1";
/// The repo fragment the hook dot-sources, `shell/profile.ps1`.
const PROFILE_SCRIPT: &str = "profile.ps1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edition {
    /// Windows PowerShell 5.1 ($PROFILE under Documents\WindowsPowerShell).
    Desktop,
    /// PowerShell 7+ ($PROFILE under Documents\PowerShell).
    Core,
}

/// The current edition's `$PROFILE` plus the other edition's path; duplicates
/// are removed in order, like PowerShell's `Select-Object -Unique`.
pub fn profile_targets(
    current: Option<&Path>,
    documents: Option<&Path>,
    edition: Edition,
) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    if let Some(current) = current {
        targets.push(current.to_path_buf());
    }
    if let Some(documents) = documents {
        let folder = match edition {
            Edition::Desktop => "PowerShell",
            Edition::Core => "WindowsPowerShell",
        };
        targets.push(documents.join(folder).join(PROFILE_FILE));
    }
    let mut unique = Vec::new();
    for target in targets {
        if !unique.contains(&target) {
            unique.push(target);
        }
    }
    unique
}

pub fn hook_text(profile_script: &str) -> String {
    format!("{HOOK_MARKER}. Edit that file, not this one.\n. \"{profile_script}\"")
}

/// Normalise CRLF and trailing whitespace so a byte-different rewrite is not
/// reported as a change.
pub fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").trim_end().to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookPlan {
    pub desired: String,
    pub changed: bool,
}

/// Remove every hook we may have installed before, keep all other lines, and
/// append the current one. Matching is path-independent for our own marker:
/// the repo folder may have been renamed since the hook was written.
pub fn plan_hook(existing: &str, profile_script: &str, repo_root: &str) -> HookPlan {
    let existing = existing.strip_prefix('\u{feff}').unwrap_or(existing);
    let lines: Vec<&str> = existing.lines().collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if line.starts_with(HOOK_MARKER) {
            // The marker is followed by a dot-source line naming any
            // profile.ps1: skip both, regardless of the path in it.
            if lines
                .get(index + 1)
                .is_some_and(|next| is_quoted_dot_source(next) && next.contains("profile.ps1"))
            {
                index += 1;
            }
            index += 1;
            continue;
        }
        if line.contains("$skoopProfile")
            || line.contains(profile_script)
            || is_shell_profile_dot_source(line)
            || (!repo_root.is_empty()
                && repo_root != "."
                && is_quoted_dot_source(line)
                && line.contains(repo_root)
                && line.contains("profile.ps1"))
        {
            index += 1;
            continue;
        }
        kept.push(line);
        index += 1;
    }
    let body = kept.join("\r\n").trim_end().to_string();
    let hook = hook_text(profile_script);
    let desired = if body.is_empty() {
        hook
    } else {
        format!("{body}\n{hook}")
    };
    HookPlan {
        changed: normalize(existing) != normalize(&desired),
        desired,
    }
}

/// The repo fragment the hook dot-sources: `<repo>\shell\profile.ps1`.
fn profile_script_path(repo_root: &Path) -> PathBuf {
    repo_root.join("shell").join(PROFILE_SCRIPT)
}

/// A dot-source of this repo fragment whatever the spelling: the relative
/// `.\shell\profile.ps1` an old install left behind (it resolves against the
/// shell's cwd and fails to load), or an absolute one under a renamed repo.
fn is_shell_profile_dot_source(line: &str) -> bool {
    is_quoted_dot_source(line) && line.replace('/', "\\").contains(r"shell\profile.ps1")
}

/// `fs::canonicalize` returns a verbatim `\\?\` path on Windows, and PowerShell
/// refuses to dot-source one ("AuthorizationManager check failed"), so the hook
/// must carry the plain form.
fn plain_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
    }
}

/// Drop dot-sources of a `profile.ps1` that no longer exists on disk: an old
/// install or a moved repo left one behind and every new shell fails on it.
/// Anything containing `$` cannot be resolved here and is kept.
fn without_broken_profile_hooks(existing: &str) -> String {
    existing
        .lines()
        .filter(|line| !is_missing_profile_hook(line))
        .collect::<Vec<_>>()
        .join("\r\n")
}

fn is_missing_profile_hook(line: &str) -> bool {
    if !is_quoted_dot_source(line) {
        return false;
    }
    let Some(path) = quoted_path(line) else {
        return false;
    };
    if path.contains('$') {
        return false;
    }
    let path = path.replace('/', "\\");
    let exists = Path::new(&path).is_file() || Path::new(&path.replace('\\', "/")).is_file();
    path.to_lowercase().ends_with("profile.ps1") && !exists
}

fn quoted_path(line: &str) -> Option<String> {
    let start = line.find(['\'', '"'])?;
    let quote = line[start..].chars().next()?;
    let rest = &line[start + 1..];
    let end = rest.find(quote)?;
    Some(rest[..end].to_string())
}

fn is_quoted_dot_source(line: &str) -> bool {
    let trimmed = line.trim_start();
    let rest = trimmed.strip_prefix('.').unwrap_or(trimmed);
    trimmed.starts_with('.')
        && rest.chars().next().is_some_and(char::is_whitespace)
        && (rest.contains('\'') || rest.contains('"'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    AlreadyOk(String),
    SetRemoteSigned,
    Unknown,
}

/// `Get-ExecutionPolicy -Scope CurrentUser`; a failed read must not trigger a
/// write, matching the script's early return.
pub fn execution_policy_decision(current: Option<&str>) -> PolicyDecision {
    match current {
        Some(policy @ ("RemoteSigned" | "Unrestricted" | "Bypass")) => {
            PolicyDecision::AlreadyOk(policy.to_string())
        }
        Some(_) => PolicyDecision::SetRemoteSigned,
        None => PolicyDecision::Unknown,
    }
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("hook") => hook(&args[1..]),
        Some("verify") => verify(&args[1..]),
        Some("policy") => policy(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{SHELL_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub shell` command `{other}` (try `skoopub shell --help`)"
        )),
    }
}

fn hook(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{SHELL_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let mut dry_run = false;
    let mut repo: Option<&str> = None;
    let mut current: Option<&str> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--dry-run" => dry_run = true,
            "--repo" => {
                index += 1;
                repo = Some(args.get(index).ok_or("`--repo` needs a value")?);
            }
            "--current-profile" => {
                index += 1;
                current = Some(args.get(index).ok_or("`--current-profile` needs a value")?);
            }
            other => return Err(format!(
                "unknown argument `{other}` for `skoopub shell hook` (try `skoopub shell --help`)"
            )),
        }
        index += 1;
    }
    let repo_root = match repo {
        Some(repo) => PathBuf::from(repo),
        None => PathBuf::from(env::var("SKOOP_REPO").unwrap_or_default()),
    };
    // A piped install has no checkout and the engine passes an empty --repo:
    // there is nothing to hook, so skip instead of failing the step.
    let bare = repo_root.as_os_str().is_empty();
    let repo_root = if bare {
        PathBuf::from(".")
    } else {
        repo_root
    };
    let profile_script = profile_script_path(&repo_root);
    // A relative --repo or SKOOP_REPO (".") must not reach the profile: ".\\shell\\..."
    // resolves against whatever cwd the shell starts in and never loads. The
    // absolute form also drops `..` and symlinks, so both profile editions get
    // the same path.
    let resolved = profile_script
        .canonicalize()
        .or_else(|_| std::path::absolute(&profile_script))
        .unwrap_or_else(|_| profile_script.clone());
    if !resolved.is_file() {
        if bare {
            println!("no repo checkout to hook - skipped");
            return Ok(ExitCode::SUCCESS);
        }
        return Err(format!(
            "no shell\\profile.ps1 under {} - pass --repo <repo root>",
            repo_root.display()
        ));
    }
    let profile_script = plain_path(&resolved.to_string_lossy());
    let current = current.map(PathBuf::from);
    let documents = my_documents_dir();
    // Both editions are hooked: install.ps1 re-launches into pwsh, so neither
    // profile file can be skipped.
    let targets = all_targets(current.as_deref(), documents.as_deref());
    if targets.is_empty() {
        return Err(
            "no PowerShell profile path found (MyDocuments lookup failed; pass --current-profile)"
                .to_string(),
        );
    }
    for target in targets {
        // A profile that exists but cannot be read must not be replaced by the
        // hook alone: a read error is not the same as a missing file.
        let existing = match fs::read_to_string(&target) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(format!("could not read {}: {err}", target.display())),
        };
        let cleaned = without_broken_profile_hooks(&existing);
        let plan = plan_hook(&cleaned, &profile_script, &repo_root.to_string_lossy());
        if normalize(&existing) == normalize(&plan.desired) {
            println!("already present in {}", target.display());
            continue;
        }
        if dry_run {
            println!("DRYRUN: would wire into {}", target.display());
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
        }
        // UTF-8 without a BOM; CRLF matches what Set-Content produced, and the
        // comparison above ignores line endings.
        let text = plan.desired.replace('\n', "\r\n");
        fs::write(&target, text)
            .map_err(|err| format!("could not write {}: {err}", target.display()))?;
        println!("wired into {}", target.display());
    }
    Ok(ExitCode::SUCCESS)
}

fn all_targets(current: Option<&Path>, documents: Option<&Path>) -> Vec<PathBuf> {
    let mut targets = profile_targets(current, documents, Edition::Core);
    for target in profile_targets(None, documents, Edition::Desktop) {
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    if let Some(current) = current {
        if !targets.contains(&current.to_path_buf()) {
            targets.insert(0, current.to_path_buf());
        }
    }
    targets
}

/// A fresh shell loading the profiles is the only real test of the hook. A
/// profile that fails still lets PowerShell start, so `$Error` is what tells
/// the truth; exit 1 makes `skoopub install` report the error as an issue.
fn verify(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{SHELL_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(bad) = args.first() {
        return Err(format!(
            "unknown argument `{bad}` for `skoopub shell verify` (try `skoopub shell --help`)"
        ));
    }
    const CHECK: &str = "if ($Error.Count) { $Error[0] | Out-String | Write-Output; exit 1 }";
    let run = |exe: &str| {
        Command::new(exe)
            .args(["-NoLogo", "-NonInteractive", "-Command", CHECK])
            .output()
    };
    let output = match run("pwsh").or_else(|_| run("powershell.exe")) {
        Ok(output) => output,
        Err(err) => {
            println!("the PowerShell profile could not be checked: {err}");
            return Ok(ExitCode::from(1));
        }
    };
    let mut text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !stderr.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    // A profile that fails to load is a failed check (exit 1), not bad usage
    // (exit 2): the installer reports the step that way instead of "bad usage".
    match verify_result(output.status.success(), &text) {
        Ok(message) => {
            println!("{message}");
            Ok(ExitCode::SUCCESS)
        }
        Err(message) => {
            println!("{message}");
            Ok(ExitCode::from(1))
        }
    }
}

fn verify_result(ok: bool, text: &str) -> Result<String, String> {
    if ok {
        return Ok("the PowerShell profile loads cleanly".to_string());
    }
    if text.is_empty() {
        return Err("the PowerShell profile exits with an error (no message)".to_string());
    }
    Err(format!("the PowerShell profile fails to load:\n{text}"))
}

fn policy(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{SHELL_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let dry_run = args.iter().any(|arg| arg == "--dry-run");
    if let Some(bad) = args.iter().find(|arg| arg.as_str() != "--dry-run") {
        return Err(format!(
            "unknown argument `{bad}` for `skoopub shell policy` (try `skoopub shell --help`)"
        ));
    }
    let current = execution_policy();
    match execution_policy_decision(current.as_deref()) {
        PolicyDecision::AlreadyOk(policy) => {
            println!("execution policy for CurrentUser is already {policy}")
        }
        PolicyDecision::Unknown => println!("could not read the execution policy (non-fatal)"),
        PolicyDecision::SetRemoteSigned => {
            if dry_run {
                println!("DRYRUN: would set the execution policy for CurrentUser to RemoteSigned");
                return Ok(ExitCode::SUCCESS);
            }
            let status = Command::new("powershell.exe")
                .args([
                    "-NoLogo",
                    "-NoProfile",
                    "-Command",
                    "Set-ExecutionPolicy -Scope CurrentUser -ExecutionPolicy RemoteSigned -Force",
                ])
                .status();
            // A process launched with -ExecutionPolicy Bypass can raise
            // ExecutionPolicyOverride even though CurrentUser was written, so
            // trust the read-back instead of the exception.
            let after = execution_policy();
            if status.is_ok() && after.as_deref() == Some("RemoteSigned") {
                println!("execution policy for CurrentUser set to RemoteSigned");
            } else {
                println!(
                    "could not set the execution policy (non-fatal, CurrentUser is {})",
                    after.as_deref().unwrap_or("unknown")
                );
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn execution_policy() -> Option<String> {
    let output = Command::new("powershell.exe")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-Command",
            "Get-ExecutionPolicy -Scope CurrentUser",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

#[cfg(windows)]
fn my_documents_dir() -> Option<PathBuf> {
    skoopub_windows::shell::my_documents_dir()
}
#[cfg(not(windows))]
fn my_documents_dir() -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_targets_include_the_current_file_and_the_other_edition_once() {
        let docs = Path::new(r"C:\Users\Keios\Documents");
        let current = docs.join("PowerShell").join(PROFILE_FILE);
        assert_eq!(
            profile_targets(Some(&current), Some(docs), Edition::Core),
            vec![
                current.clone(),
                docs.join("WindowsPowerShell").join(PROFILE_FILE)
            ]
        );
        let current51 = docs.join("WindowsPowerShell").join(PROFILE_FILE);
        assert_eq!(
            profile_targets(Some(&current51), Some(docs), Edition::Desktop),
            vec![
                current51.clone(),
                docs.join("PowerShell").join(PROFILE_FILE)
            ]
        );
        // If the current path is also the "other" edition's, it stays unique.
        assert_eq!(
            profile_targets(Some(&current51), Some(docs), Edition::Core),
            vec![current51]
        );
        assert_eq!(
            profile_targets(None, None, Edition::Core),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn the_hook_dot_sources_shell_profile_ps1() {
        let repo = Path::new(r"C:\repos\skoopub");
        let script = repo.join("shell").join("profile.ps1");
        assert_eq!(profile_script_path(repo), script);
        assert!(hook_text(&script.to_string_lossy()).ends_with(&format!(". \"{}\"", script.display())));
    }

    #[test]
    fn hook_text_has_the_marker_and_quoted_dot_source() {
        assert_eq!(
            hook_text(r"C:\repos\skoopub\shell\profile.ps1"),
            "# Load the repo-managed shell config. Edit that file, not this one.\n. \"C:\\repos\\skoopub\\shell\\profile.ps1\""
        );
    }

    #[test]
    fn the_hook_never_carries_a_verbatim_path() {
        // fs::canonicalize returns \\?\C:\... on Windows and PowerShell cannot
        // authorization-check it, so the prefix must be gone.
        assert_eq!(
            plain_path(r"\\?\C:\repos\skoopub\shell\profile.ps1"),
            r"C:\repos\skoopub\shell\profile.ps1"
        );
        assert_eq!(plain_path(r"\\?\UNC\host\share\profile.ps1"), r"\\host\share\profile.ps1");
        assert_eq!(plain_path(r"C:\repos\skoopub\shell\profile.ps1"), r"C:\repos\skoopub\shell\profile.ps1");
    }

    #[test]
    fn plan_hook_replaces_a_stale_hook_after_a_repo_rename() {
        let existing = concat!(
            "# my own profile\r\n",
            "$env:X = 1\r\n",
            "# Load the repo-managed shell config. Edit that file, not this one.\r\n",
            ". 'C:\\old-name\\profile.ps1'\r\n",
            "function mine {}\r\n"
        );
        let plan = plan_hook(existing, r"C:\new-name\shell\profile.ps1", r"C:\new-name");
        assert!(plan.changed);
        assert_eq!(
            normalize(&plan.desired),
            concat!(
                "# my own profile\n$env:X = 1\nfunction mine {}\n",
                "# Load the repo-managed shell config. Edit that file, not this one.\n",
                ". \"C:\\new-name\\shell\\profile.ps1\""
            )
        );
        // Re-planning the result is a no-op, including with CRLF line endings.
        let again = plan_hook(
            &plan.desired.replace('\n', "\r\n"),
            r"C:\new-name\shell\profile.ps1",
            r"C:\new-name",
        );
        assert!(!again.changed);
    }

    #[test]
    fn plan_hook_drops_duplicate_dot_sources_and_strips_a_bom() {
        let existing = concat!(
            "\u{feff}. \"C:\\repos\\skoopub\\shell\\profile.ps1\"\r\n",
            "$skoopProfile = 1\r\n",
            "# Load the repo-managed shell config\r\n",
            "keep me\r\n"
        );
        let plan = plan_hook(
            existing,
            r"C:\repos\skoopub\shell\profile.ps1",
            r"C:\repos\skoopub",
        );
        assert_eq!(
            normalize(&plan.desired),
            format!(
                "keep me\n{}",
                hook_text(r"C:\repos\skoopub\shell\profile.ps1")
            )
        );
    }

    #[test]
    fn a_relative_repo_root_does_not_remove_unrelated_profiles() {
        let existing = ". \"C:\\other\\profile.ps1\"\r\n";
        let plan = plan_hook(existing, r"C:\repos\skoopub\shell\profile.ps1", ".");
        assert!(plan.desired.starts_with(". \"C:\\other\\profile.ps1\""));
    }

    #[test]
    fn a_failed_profile_check_is_reported_with_its_text() {
        assert_eq!(
            verify_result(true, "").unwrap(),
            "the PowerShell profile loads cleanly"
        );
        let failed = verify_result(false, "AuthorizationManager check failed").unwrap_err();
        assert!(failed.contains("AuthorizationManager check failed"));
        assert!(verify_result(false, "  ").is_err());
    }

    #[test]
    fn a_dot_source_of_a_missing_profile_is_dropped() {
        // An old install or a moved repo: the profile names a file that is
        // gone, so every new shell fails until it is removed.
        assert!(is_missing_profile_hook(
            r#". "C:\gone\repos\skoopub\shell\profile.ps1""#
        ));
        assert!(is_missing_profile_hook(". './shell/profile.ps1'"));
        // Not our hook, or not resolvable here: leave it alone.
        assert!(!is_missing_profile_hook(r#". "C:\gone\other.ps1""#));
        assert!(!is_missing_profile_hook(
            r#". "$env:USERPROFILE\repos\skoopub\shell\profile.ps1""#
        ));
        assert!(!is_missing_profile_hook(r#"Import-Module psreadline"#));

        let dir = std::env::temp_dir().join("skoopub-shell-missing-hook-test");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("profile.ps1");
        fs::write(&file, "").unwrap();
        assert!(!is_missing_profile_hook(&format!(". \"{}\"", file.display())));

        let kept = format!("Set-Location C:\\\r\n. \"C:\\gone\\profile.ps1\"\r\n");
        assert_eq!(
            without_broken_profile_hooks(&kept),
            "Set-Location C:\\"
        );
    }

    #[test]
    fn a_relative_shell_profile_hook_is_replaced_by_the_absolute_one() {
        // An old install wrote a cwd-relative dot-source; it must be dropped
        // even without the marker comment, or every new shell keeps failing.
        let existing = ". \".\\shell\\profile.ps1\"\r\n";
        let plan = plan_hook(
            existing,
            r"C:\repos\skoopub\shell\profile.ps1",
            r"C:\repos\skoopub",
        );
        assert_eq!(
            normalize(&plan.desired),
            hook_text(r"C:\repos\skoopub\shell\profile.ps1")
        );
        assert!(plan.changed);
    }

    #[test]
    fn policy_decision_skips_the_allowed_values_and_a_failed_read() {
        for value in ["RemoteSigned", "Unrestricted", "Bypass"] {
            assert_eq!(
                execution_policy_decision(Some(value)),
                PolicyDecision::AlreadyOk(value.to_string())
            );
        }
        assert_eq!(
            execution_policy_decision(Some("Restricted")),
            PolicyDecision::SetRemoteSigned
        );
        assert_eq!(execution_policy_decision(None), PolicyDecision::Unknown);
    }
}
