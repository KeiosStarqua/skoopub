//! `skoopub scoop`: Scoop state without parsing `scoop list`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use skoopub_core::{field, find_program, path_dirs, scoop_roots};

mod json;
mod phases;
mod plan;

/// The phase names from the manifests embedded at build time; a piped install
/// has no checkout to read `manifests/phases.json` from.
pub fn embedded_phase_names() -> Vec<String> {
    phases::phase_names()
}

const SCOOP_HELP: &str = "\
skoopub scoop - Scoop state without parsing `scoop list` (locale-independent)

Usage:
  skoopub scoop installed            one installed app name per line
  skoopub scoop broken               apps Scoop calls \"isn't installed correctly\"
  skoopub scoop repair [--dry-run]   install those apps again
  skoopub scoop detect               the active Scoop root and shim
  skoopub scoop plan [--manifest <f>] [--phases <f>]   validate + print the phase plan
  skoopub scoop phases [--skip-installed] [--force-install] [--plan-only]   import the phases
  skoopub scoop install <app> [--dry-run]   install one app (name or name@version)
  skoopub scoop invoke <app> [args...]      run an installed app from its Scoop root
  skoopub scoop --help

An app counts as installed when Scoop's `current` link exists, or when a shim
sits next to a version folder with content. broken means the version folder is
there and `current` is not: the state a stopped run leaves behind, which Scoop
purges before a fresh install. repair runs `scoop install` for each one, so a
killed install costs one install, not a reinstall on every later run. plan
checks scoop.json + phases.json (unknown/duplicated/unassigned app, unknown
bucket, malformed winget id) and prints the ordered phases. phases installs
them: one bucket import per phase, one `scoop import` per app from a temporary
manifest with the `bucket/app` Source rewrite, the `package times:` table, a
post-import `current` check and the phase's winget ids. It exits 1 when a phase
failed; a first-phase failure stops the run, a later one is reported and the
run continues.";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    match args.first().map(String::as_str) {
        Some("installed") if args.len() == 1 => {
            for name in installed_apps() {
                println!("{name}");
            }
            Ok(ExitCode::SUCCESS)
        }
        Some("broken") if args.len() == 1 => {
            let broken = broken_apps();
            for name in &broken {
                println!("{name}");
            }
            if broken.is_empty() {
                println!("no broken apps");
                return Ok(ExitCode::SUCCESS);
            }
            Ok(ExitCode::from(1))
        }
        Some("repair") => repair(&args[1..]),
        Some("plan") => plan::run(&args[1..]),
        Some("phases") => phases::run(&args[1..]),
        Some("detect") if args.len() == 1 => match detect() {
            Some(provider) => {
                field("root", &provider.root.display().to_string());
                field("shim", &provider.shim.display().to_string());
                Ok(ExitCode::SUCCESS)
            }
            None => {
                println!("Scoop not found in the Scoop roots or on PATH");
                Ok(ExitCode::from(1))
            }
        },
        Some("install") if args.len() >= 2 => install(&args[1..]),
        Some("invoke") if args.len() >= 2 => invoke(&args[1..]),
        Some("-h" | "--help") | None => {
            println!("{SCOOP_HELP}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => Err(format!(
            "unknown `skoopub scoop` command `{other}` (try `skoopub scoop --help`)"
        )),
    }
}

fn repair(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{SCOOP_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let dry_run = args.iter().any(|arg| arg == "--dry-run");
    if let Some(bad) = args.iter().find(|arg| arg.as_str() != "--dry-run") {
        return Err(format!(
            "unknown argument `{bad}` for `skoopub scoop repair` (try `skoopub scoop --help`)"
        ));
    }

    let broken = broken_apps();
    if broken.is_empty() {
        println!("no broken apps");
        return Ok(ExitCode::SUCCESS);
    }
    for note in repair_runner(&scoop_roots()) {
        println!("{note}");
    }
    let scoop = scoop_exe().ok_or("scoop.cmd not found in the Scoop roots' shims or on PATH")?;

    let mut failed = 0;
    for name in &broken {
        if dry_run {
            println!("would install {name}");
            continue;
        }
        println!("installing {name}");
        // The shim is a .cmd, so it needs cmd /c. Pass the path as its own
        // argument: a pre-quoted string reaches cmd as literal `\"...\"`.
        let mut child = Command::new("cmd")
            .arg("/c")
            .arg(&scoop)
            .arg("install")
            .arg(name)
            // A repair must not trigger Scoop's own self-update.
            .arg("--no-update-scoop")
            .spawn()
            .map_err(|err| format!("could not start {}: {err}", scoop.display()))?;
        let status = skoopub_core::progress::wait(&mut child, name)
            .map_err(|err| format!("could not wait for {name}: {err}"))?;
        if !status.success() {
            println!("{name}: scoop install failed");
            failed += 1;
        } else if !app_present(name, &scoop_roots()) {
            // Scoop exits 0 even when the child install failed.
            println!("{name}: scoop install reported success but the app is still broken");
            failed += 1;
        }
    }
    if failed > 0 {
        println!("result: {failed} app(s) failed");
        return Ok(ExitCode::from(1));
    }
    if dry_run {
        println!("result: {} app(s) would be installed", broken.len());
    } else {
        println!("result: {} app(s) reinstalled", broken.len());
    }
    Ok(ExitCode::SUCCESS)
}

/// Any Scoop root with the app's `current` link: the same proof the phase
/// installer uses, because `scoop install` exits 0 even when the child failed.
fn app_present(name: &str, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| root.join("apps").join(name).join("current").exists())
}

/// `apps\scoop` is the runner itself, and `scoop disable` renames a package to
/// `<name>.disabled`; neither is a package in the installed/broken sense.
fn is_app_dir_name(name: &str) -> bool {
    name != "scoop" && !name.ends_with(".disabled")
}

fn installed_apps() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for root in scoop_roots() {
        for name in installed_apps_in(&root) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

/// One root's installed apps, so a `--root-only` phase run does not count the
/// apps left on another disk.
pub(crate) fn installed_apps_in(root: &Path) -> Vec<String> {
    let apps = root.join("apps");
    let shims = root.join("shims");
    let Ok(entries) = fs::read_dir(&apps) else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !is_app_dir_name(&name) {
            continue;
        }
        if app_installed(&entry.path(), &shims, &name) {
            names.push(name);
        }
    }
    names.sort();
    names
}

fn app_installed(app_dir: &Path, shims: &Path, name: &str) -> bool {
    if app_dir.join("current").exists() {
        return true;
    }
    let has_shim = ["exe", "cmd", "ps1", "bat", "shim"]
        .iter()
        .any(|ext| shims.join(format!("{name}.{ext}")).is_file());
    has_shim && version_dir_has_content(app_dir)
}

/// Version folder present, `current` link missing: what a stopped install leaves.
fn broken_apps() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for root in scoop_roots() {
        for name in broken_apps_in(&root) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.sort();
    names
}

fn broken_apps_in(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root.join("apps")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            let dir = entry.path();
            if !is_app_dir_name(&name) || dir.join("current").exists() {
                return None;
            }
            version_dir_has_content(&dir).then_some(name)
        })
        .collect()
}

pub(crate) fn scoop_exe() -> Option<PathBuf> {
    for root in scoop_roots() {
        let shim = root.join("shims").join("scoop.cmd");
        if shim.is_file() {
            return Some(shim);
        }
    }
    find_program("scoop", &path_dirs()).filter(|found| {
        matches!(
            found.extension().and_then(|ext| ext.to_str()),
            Some("cmd" | "bat" | "exe")
        )
    })
}

fn version_dir_has_content(app_dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(app_dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.file_name().to_string_lossy() != "current"
            && entry.path().is_dir()
            && fs::read_dir(entry.path())
                .map(|mut inner| inner.next().is_some())
                .unwrap_or(false)
    })
}

/// `apps\scoop\current` is the runner every `scoop` shim points at. A
/// `scoop update` that dies after renaming `current` to `old` but before `new`
/// becomes `current` - what a phase leaves when several parallel installs
/// self-update at once - makes every later call fail with
/// `...\lib\core.ps1 is not recognized`. Promote the complete `new` clone (or
/// the previous `old`) back to `current` instead of failing the whole run.
pub(crate) fn repair_runner(roots: &[PathBuf]) -> Vec<String> {
    roots
        .iter()
        .filter_map(|root| repair_runner_in(root))
        .collect()
}

fn repair_runner_in(root: &Path) -> Option<String> {
    let apps = root.join("apps").join("scoop");
    let current = apps.join("current");
    if runner_healthy(&current) {
        return None;
    }
    for candidate in ["new", "old"] {
        let dir = apps.join(candidate);
        if !runner_healthy(&dir) {
            continue;
        }
        // A broken `current` (a reparse point to a half-deleted version) has to
        // go before the rename; a healthy one never reaches here.
        if current.exists() && fs::remove_dir_all(&current).is_err() {
            continue;
        }
        if fs::rename(&dir, &current).is_ok() {
            return Some(format!(
                "repaired the Scoop runner from `{candidate}`: {}",
                current.display()
            ));
        }
    }
    None
}

fn runner_healthy(dir: &Path) -> bool {
    dir.join("bin").join("scoop.ps1").is_file() && dir.join("lib").join("core.ps1").is_file()
}

/// The Scoop installation the rest of the engine talks to: a root and the
/// `.cmd` shim that must be started through `cmd /c`.
pub struct Provider {
    pub root: PathBuf,
    pub shim: PathBuf,
}

pub fn detect() -> Option<Provider> {
    for root in scoop_roots() {
        let shim = root.join("shims").join("scoop.cmd");
        if shim.is_file() {
            return Some(Provider { root, shim });
        }
    }
    scoop_exe().map(|shim| Provider {
        root: shim
            .parent()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_default(),
        shim,
    })
}

/// `name` or `name@version`, the same form `scoop import` uses.
fn parse_app_spec(spec: &str) -> (&str, Option<&str>) {
    match spec.split_once('@') {
        Some((name, version)) if !name.is_empty() && !version.is_empty() => (name, Some(version)),
        _ => (spec, None),
    }
}

fn install(args: &[String]) -> Result<ExitCode, String> {
    let dry_run = args.iter().any(|arg| arg == "--dry-run");
    if let Some(bad) = args.iter().skip(1).find(|arg| arg.as_str() != "--dry-run") {
        return Err(format!(
            "unknown argument `{bad}` for `skoopub scoop install` (try `skoopub scoop --help`)"
        ));
    }
    let (name, version) = parse_app_spec(&args[0]);
    let spec = match version {
        Some(version) => format!("{name}@{version}"),
        None => name.to_string(),
    };
    if dry_run {
        println!("would install {spec}");
        return Ok(ExitCode::SUCCESS);
    }
    for note in repair_runner(&scoop_roots()) {
        println!("{note}");
    }
    let provider = detect().ok_or("scoop.cmd not found in the Scoop roots or on PATH")?;
    println!("installing {spec}");
    // The shim is a .cmd, so it needs cmd /c. Pass the path as its own
    // argument: a pre-quoted string reaches cmd as literal `\"...\"`.
    let mut child = Command::new("cmd")
        .arg("/c")
        .arg(&provider.shim)
        .arg("install")
        .arg(&spec)
        // Scoop's own self-update is skipped so one install cannot rename
        // `apps\scoop\current` out from under another.
        .arg("--no-update-scoop")
        .spawn()
        .map_err(|err| format!("could not start {}: {err}", provider.shim.display()))?;
    let status = skoopub_core::progress::wait(&mut child, &spec)
        .map_err(|err| format!("could not wait for {spec}: {err}"))?;
    if !status.success() {
        println!("{spec}: scoop install failed");
        return Ok(ExitCode::from(1));
    }
    // Scoop exits 0 even when the child install failed, so `current` is the
    // proof the app landed (`main/nodejs` installs into `apps\nodejs`).
    let app = app_dir_name(name);
    if !provider.root.join("apps").join(app).join("current").exists() {
        println!("{spec}: scoop install reported success but '{app}' is not installed");
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

/// `main/nodejs` installs into `apps\nodejs`; the bucket prefix is not part of
/// the app directory.
fn app_dir_name(spec: &str) -> &str {
    spec.rsplit('/').next().unwrap_or(spec)
}

fn invoke(args: &[String]) -> Result<ExitCode, String> {
    let provider = detect().ok_or("Scoop not found in the Scoop roots or on PATH")?;
    let app_dir = provider.root.join("apps").join(&args[0]);
    let dirs = vec![
        app_dir.join("current").join("bin"),
        app_dir.join("current"),
        provider.root.join("shims"),
    ];
    let program = find_program(&args[0], &dirs).ok_or_else(|| {
        format!(
            "{} is not installed in {}",
            args[0],
            provider.root.display()
        )
    })?;
    let mut child = Command::new(&program)
        .args(&args[1..])
        .spawn()
        .map_err(|err| format!("could not start {}: {err}", program.display()))?;
    let status = skoopub_core::progress::wait(&mut child, &args[0])
        .map_err(|err| format!("could not wait for {}: {err}", args[0]))?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        // A Windows exit code is a u32; truncating it with `as u8` turned 256
        // into a successful 0.
        ExitCode::from(u8::try_from(status.code().unwrap_or(1)).unwrap_or(1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    fn scratch(tag: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("skoopub-test-{}-{tag}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn app_spec_splits_an_optional_version() {
        assert_eq!(parse_app_spec("firefox"), ("firefox", None));
        assert_eq!(parse_app_spec("firefox@161.0"), ("firefox", Some("161.0")));
        assert_eq!(parse_app_spec("@1.0"), ("@1.0", None));
        assert_eq!(parse_app_spec("firefox@"), ("firefox@", None));
    }

    #[test]
    fn a_bucket_prefix_is_not_part_of_the_app_directory() {
        assert_eq!(app_dir_name("nodejs"), "nodejs");
        assert_eq!(app_dir_name("main/nodejs"), "nodejs");
    }

    #[test]
    fn an_app_counts_as_present_only_with_a_current_link() {
        let root = scratch("present");
        fs::create_dir_all(root.join("apps").join("kbots").join("1.0.0")).unwrap();
        assert!(!app_present("kbots", &[root.clone()]));
        fs::create_dir_all(root.join("apps").join("kbots").join("current")).unwrap();
        assert!(app_present("kbots", &[root.clone()]));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn broken_apps_are_version_folders_without_a_current_link() {
        let root = scratch("broken");
        let apps = root.join("apps");
        fs::create_dir_all(&apps).unwrap();

        // Installed: `current` link.
        fs::create_dir_all(apps.join("sharex").join("current")).unwrap();
        // Broken: content, no `current` - what the killed phase 5 left behind.
        fs::create_dir_all(apps.join("kbots").join("2026.11.26.5")).unwrap();
        fs::write(
            apps.join("kbots").join("2026.11.26.5").join("kbots.exe"),
            b"x",
        )
        .unwrap();
        // Never installed: an empty app folder proves nothing.
        fs::create_dir_all(apps.join("cava")).unwrap();
        // The runner itself is not a package, and neither is a disabled one.
        fs::create_dir_all(apps.join("scoop").join("current")).unwrap();
        fs::create_dir_all(apps.join("tailscale.disabled").join("1.0.0")).unwrap();
        fs::write(
            apps.join("tailscale.disabled").join("1.0.0").join("t.exe"),
            b"x",
        )
        .unwrap();

        assert_eq!(broken_apps_in(&root), vec!["kbots".to_string()]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_missing_scoop_runner_is_promoted_from_the_leftover_clone() {
        let root = scratch("runner");
        let apps = root.join("apps").join("scoop");
        let write_runner = |dir: &Path| {
            fs::create_dir_all(dir.join("bin")).unwrap();
            fs::create_dir_all(dir.join("lib")).unwrap();
            fs::write(dir.join("bin").join("scoop.ps1"), b"x").unwrap();
            fs::write(dir.join("lib").join("core.ps1"), b"x").unwrap();
        };

        // A healthy runner is left alone.
        write_runner(&apps.join("current"));
        assert!(repair_runner_in(&root).is_none());
        fs::remove_dir_all(apps.join("current")).unwrap();

        // The failed update: `current` renamed to `old`, `new` cloned but never
        // promoted. The complete `new` wins and becomes `current`.
        write_runner(&apps.join("old"));
        write_runner(&apps.join("new"));
        let note = repair_runner_in(&root).expect("the runner should be repaired");
        assert!(note.contains("`new`"), "{note}");
        assert!(runner_healthy(&apps.join("current")));
        assert!(!apps.join("new").exists());

        // Only the previous `old` is left: it is promoted instead.
        fs::remove_dir_all(apps.join("current")).unwrap();
        let note = repair_runner_in(&root).expect("the previous runner should be repaired");
        assert!(note.contains("`old`"), "{note}");
        assert!(runner_healthy(&apps.join("current")));

        // An incomplete clone is not promoted and nothing else is touched.
        fs::rename(apps.join("current"), apps.join("new")).unwrap();
        fs::remove_file(apps.join("new").join("lib").join("core.ps1")).unwrap();
        assert!(repair_runner_in(&root).is_none());
        assert!(!apps.join("current").exists());

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn installed_apps_need_current_or_a_shim_beside_real_content() {
        let root = scratch("apps");
        let shims = root.join("shims");
        fs::create_dir_all(&shims).unwrap();

        // A real Scoop app: the `current` link exists.
        let sharex = root.join("apps").join("sharex").join("current");
        fs::create_dir_all(&sharex).unwrap();
        let sharex_app = root.join("apps").join("sharex");
        assert!(app_installed(&sharex_app, &shims, "sharex"));

        // A run stopped mid-install: version folder, no shim.
        let kbots = root.join("apps").join("kbots");
        fs::create_dir_all(kbots.join("2026.11.26.5")).unwrap();
        fs::write(kbots.join("2026.11.26.5").join("kbots.exe"), b"x").unwrap();
        assert!(!app_installed(&kbots, &shims, "kbots"));
        assert!(version_dir_has_content(&kbots));

        // The same folder once its shim is there: installed, which is the
        // forced-reinstall this check exists to stop.
        fs::write(shims.join("kbots.cmd"), b"x").unwrap();
        assert!(app_installed(&kbots, &shims, "kbots"));

        // A shim beside an empty version folder proves nothing.
        let cava = root.join("apps").join("cava");
        fs::create_dir_all(cava.join("1.0.0")).unwrap();
        fs::write(shims.join("cava.cmd"), b"x").unwrap();
        assert!(!app_installed(&cava, &shims, "cava"));
        assert!(!version_dir_has_content(&cava));

        fs::remove_dir_all(&root).unwrap();
    }
}
