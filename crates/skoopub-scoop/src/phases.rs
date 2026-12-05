//! `skoopub scoop phases`: install the validated plan.
//!
//! One `scoop bucket add` per bucket the phase needs, then one
//! `scoop install <bucket>/<app>[@<version>]` per pending app - one child per
//! app, so a phase installs several at a time - then the phase's winget ids.
//! `git` and `7zip` install first and one at a time: `bucket add` needs git and
//! two parallel installs race over Scoop's shared 7zip dependency.
//! Every install is verified by the app's `current` directory, because a
//! `scoop install` that prints an error can still exit 0. Manifests default to
//! the repo checkout and fall back to the copies embedded in this binary, so
//! `skoopub install` needs no checkout.
//!
//! The children pass `--no-update-scoop`: Scoop runs its own self-update before
//! an install when `LAST_UPDATE` is over three hours old (or unset, which is a
//! fresh machine), so parallel installs used to clone into the one
//! `apps\scoop\new` and rename `current` out from under each other, leaving the
//! runner missing. One serial `scoop update` runs first instead, and a missing
//! runner is promoted back from the leftover `new`/`old` clone before use.

use std::env;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Instant;

use skoopub_core::{find_program, path_dirs, scoop_roots};

use crate::plan::{self, App, Phase, Plan};
use crate::{detect, installed_apps_in, scoop_exe};

const SCOOP_JSON: &str = include_str!("../../../manifests/scoop.json");
const PHASES_JSON: &str = include_str!("../../../manifests/phases.json");

const PHASES_HELP: &str = "\
skoopub scoop phases - install scoop.json in the ordered phases of phases.json

Usage:
  skoopub scoop phases [--dir <manifests>] [--phases <phases.json>]
                       [--scoop <scoop.cmd>] [--scoop-root <path>]
                       [--skip-installed] [--force-install] [--exclude <app>]...
                       [--throttle-limit <n>] [--from <phase>] [--stop-after <phase>]
                       [--root-only] [--plan-only]
  skoopub scoop --help

The phase's `git`/`7zip` install first, one at a time (Scoop needs git for
`bucket add` and its own update, 7z for archives); then its buckets are added
once (`scoop bucket add`) and every pending app is installed with
`scoop install <bucket>/<app>[@<version>] --no-update-scoop`, one child per app,
and its `current` directory is checked afterwards; the phase ends with the
`package times:` table. One serial `scoop update` runs before the installs, so
they never trigger Scoop's own self-update in parallel; a missing
`apps\\scoop\\current` is repaired from the leftover `new`/`old` clone first.
A bucket that `scoop bucket add` exits 0 on without creating is an error: Scoop
prints `Git is required for buckets` and still exits 0. A phase's Winget ids run
after its Scoop apps:
`winget list --id <id> --exact` skips an installed one, else
`winget install -e --id <id> --accept-package-agreements
--accept-source-agreements`; a missing winget fails the phase, not the run.

--dir defaults to the repo checkout ($SKOOP_REPO or ./manifests) and falls back
to the manifests embedded in this binary. --throttle-limit runs one phase's app
installs in parallel (default 4, 1 = sequential); phases always stay ordered.
--skip-installed drops the apps Scoop already has (Scoop's own install rule, not
`scoop list`); --force-install ignores that check but never an explicit
--exclude. --from <phase> skips the phases before it, and a name no phase
matches skips them all. --stop-after <phase> ends the run after that phase,
which is what `--essentials-only` uses; --plan-only validates and prints the
phases and installs nothing.

Exit 0 when every phase succeeded, 1 when a phase failed (the first phase's
failure stops the run, a later phase's failure is reported and the run
continues), 2 on bad usage.";

#[derive(Debug, Default)]
struct Options {
    dir: Option<PathBuf>,
    phases: Option<PathBuf>,
    scoop: Option<PathBuf>,
    scoop_root: Option<PathBuf>,
    skip_installed: bool,
    force_install: bool,
    exclude: Vec<String>,
    throttle_limit: usize,
    from: Option<String>,
    stop_after: Option<String>,
    root_only: bool,
    plan_only: bool,
}

impl Options {
    fn parse(args: &[String]) -> Result<Options, String> {
        let mut options = Options {
            throttle_limit: 4,
            ..Options::default()
        };
        let mut index = 0;
        while index < args.len() {
            let flag = args[index].as_str();
            let mut value = || {
                index += 1;
                args.get(index)
                    .cloned()
                    .ok_or_else(|| format!("`{flag}` needs a value (try `skoopub scoop --help`)"))
            };
            match flag {
                "--dir" => options.dir = Some(PathBuf::from(value()?)),
                "--phases" => options.phases = Some(PathBuf::from(value()?)),
                "--scoop" => options.scoop = Some(PathBuf::from(value()?)),
                "--scoop-root" => options.scoop_root = Some(PathBuf::from(value()?)),
                "--skip-installed" => options.skip_installed = true,
                "--force-install" => options.force_install = true,
                "--exclude" => options.exclude.push(value()?),
                "--throttle-limit" => options.throttle_limit = parse_throttle(&value()?)?,
                "--from" => options.from = Some(value()?),
                "--stop-after" => options.stop_after = Some(value()?),
                "--root-only" => options.root_only = true,
                "--plan-only" => options.plan_only = true,
                other => {
                    return Err(format!(
                        "unknown argument `{other}` for `skoopub scoop phases` (try `skoopub scoop --help`)"
                    ))
                }
            }
            index += 1;
        }
        Ok(options)
    }
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{PHASES_HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let options = Options::parse(args)?;
    let plan = match load_plan(options.dir.as_deref(), options.phases.as_deref()) {
        Ok(plan) => plan,
        Err(err) => {
            eprintln!("{err}");
            return Ok(ExitCode::from(1));
        }
    };
    if options.plan_only {
        print!("{}", plan::render(&plan));
        return Ok(ExitCode::SUCCESS);
    }
    execute(&plan, &options)
}

/// Read both manifests, or use the embedded copies when a default run finds no
/// checkout. An explicit `--dir`/`--phases` is always read, never replaced.
fn load_plan(dir: Option<&Path>, phases_path: Option<&Path>) -> Result<Plan, String> {
    if dir.is_some() || phases_path.is_some() {
        let dir = dir.map(Path::to_path_buf).unwrap_or_else(plan::default_dir);
        let phases = phases_path
            .map(Path::to_path_buf)
            .unwrap_or_else(|| dir.join("phases.json"));
        return read_plan(&dir.join("scoop.json"), &phases);
    }
    let dir = plan::default_dir();
    let scoop = dir.join("scoop.json");
    let phases = dir.join("phases.json");
    if scoop.is_file() && phases.is_file() {
        return read_plan(&scoop, &phases);
    }
    plan::parse_plan(SCOOP_JSON, PHASES_JSON)
}

/// Phase names from the embedded manifest, for a piped install with no checkout.
pub(crate) fn phase_names() -> Vec<String> {
    plan::parse_plan(SCOOP_JSON, PHASES_JSON)
        .map(|plan| plan.phases.into_iter().map(|phase| phase.name).collect())
        .unwrap_or_default()
}

fn read_plan(scoop: &Path, phases: &Path) -> Result<Plan, String> {
    let scoop_json = fs::read_to_string(scoop)
        .map_err(|err| format!("Scoop manifest not found: {} ({err})", scoop.display()))?;
    let phases_json = fs::read_to_string(phases)
        .map_err(|err| format!("Phase manifest not found: {} ({err})", phases.display()))?;
    plan::parse_plan(&scoop_json, &phases_json)
}

fn report_repairs(roots: &[PathBuf]) {
    for note in crate::repair_runner(roots) {
        println!("    {note}");
    }
}

/// One `scoop update`, serially, before the parallel installs: it keeps the
/// Scoop core and the buckets fresh without every `scoop install` doing its own
/// self-update. Skipped until `git` exists (the first phase installs it), and a
/// failed update is reported instead of fatal - the buckets the phase adds are
/// cloned fresh anyway.
fn refresh_scoop(options: &Options) {
    if find_program("git", &path_dirs()).is_none() {
        println!("    git is not installed yet - skipping the Scoop update");
        return;
    }
    let Ok(scoop) = scoop_program(options) else {
        return;
    };
    println!("    updating Scoop and the buckets once");
    let args = vec!["update".to_string()];
    match run_child("scoop update", &scoop, &args, None) {
        Ok(0) => {}
        Ok(code) => println!(
            "    scoop update exited {code} - continuing with the manifests already on disk"
        ),
        Err(err) => println!("    scoop update could not run ({err}) - continuing"),
    }
}

fn execute(plan: &Plan, options: &Options) -> Result<ExitCode, String> {
    let roots = roots_for(options);
    // A stopped `scoop update` leaves `apps\scoop\current` missing, and then
    // every `scoop` child fails to dot-source its own `lib`. Heal it before the
    // first child, and again after the update in case that one fails the same way.
    report_repairs(&roots);
    refresh_scoop(options);
    report_repairs(&roots);
    let installed = if options.skip_installed && !options.force_install {
        installed_in(&roots)
    } else {
        Vec::new()
    };
    let (exclude, already) = excluded(plan, &options.exclude, &installed);
    if !already.is_empty() {
        println!("    already installed, skipping: {}", already.join(", "));
    }

    let first = first_phase_index(&plan.phases, options.from.as_deref());
    let total = plan.phases.len();
    let mut failed: Vec<String> = Vec::new();

    for (position, phase) in plan.phases.iter().enumerate() {
        let index = position + 1;
        if position < first {
            println!("    {} - checkpointed, skipping", phase.name);
            continue;
        }
        let label = match &phase.description {
            Some(description) => format!("{} - {}", phase.name, description),
            None => phase.name.clone(),
        };
        println!("==> Phase {index}/{total}: {label}");

        let pending: Vec<&str> = phase
            .apps
            .iter()
            .map(String::as_str)
            .filter(|name| !exclude.iter().any(|skipped| skipped == name))
            .collect();
        let (exit, timings, elapsed) = run_phase(plan, phase, &pending, options, &roots);

        if !timings.is_empty() {
            print!("{}", timing_table(&timings));
        }
        if exit != 0 {
            if index == 1 {
                // The terminal phase is what the rest of the install needs; a
                // failure here is fatal to the caller, not report-and-continue.
                println!(
                    "scoop install failed for phase '{}' (exit {exit}).",
                    phase.name
                );
                return Ok(ExitCode::from(1));
            }
            println!(
                "    phase '{}' failed (exit {exit}) - continuing with the next phase",
                phase.name
            );
            failed.push(phase.name.clone());
        } else if let Some(seconds) = elapsed {
            println!("    done in {seconds:.1}s");
        }

        // `-EssentialsOnly` stops after the tailscale phase; a phase that
        // failed still ends the run here, exactly like the PowerShell.
        if options.stop_after.as_deref() == Some(phase.name.as_str()) {
            break;
        }
    }

    Ok(if failed.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

struct Timing {
    name: String,
    seconds: f64,
    ok: bool,
}

struct Imported {
    name: String,
    seconds: f64,
    exit: i32,
    error: String,
}

/// One phase: prerequisites, buckets, the remaining apps, then the winget ids.
/// Returns the phase exit code, its timing rows and how long the Scoop part took.
fn run_phase(
    plan: &Plan,
    phase: &Phase,
    pending: &[&str],
    options: &Options,
    roots: &[PathBuf],
) -> (i32, Vec<Timing>, Option<f64>) {
    let mut exit = 0;
    let mut timings: Vec<Timing> = Vec::new();
    let mut elapsed = None;

    if pending.is_empty() {
        // A winget-only phase has no Scoop apps, so the skip message would lie.
        if !phase.apps.is_empty() {
            println!("    all apps already installed - skipping scoop install");
        }
    } else {
        let started = Instant::now();
        // `git` and `7zip` go first and one at a time: `bucket add` needs git,
        // and two parallel installs raced over Scoop's shared 7zip dependency
        // (one uninstalled the other's copy, so its MSI extraction failed).
        let (prerequisites, remainder) = prerequisites_first(pending);
        let mut finished: Vec<Imported> = Vec::new();
        if !prerequisites.is_empty() {
            match install_apps(plan, phase, &prerequisites, options, 1) {
                Ok(mut results) => {
                    // A 7zip/git failure here is almost always `msiexec`
                    // refusing 7zip's MSI (`0x800300FD`), and every later
                    // package needs 7z. Switch Scoop's extractor and retry once.
                    let missing = retry_names(&results, roots);
                    if !missing.is_empty() {
                        println!(
                            "    msiexec could not install {} - switching Scoop to lessmsi and retrying once",
                            missing.join(", ")
                        );
                        if let Ok(scoop) = scoop_program(options) {
                            let args = vec![
                                "config".to_string(),
                                "use_lessmsi".to_string(),
                                "true".to_string(),
                            ];
                            let _ = run_child("scoop config use_lessmsi", &scoop, &args, None);
                        }
                        let refs: Vec<&str> = missing.iter().map(String::as_str).collect();
                        match install_apps(plan, phase, &refs, options, 1) {
                            Ok(mut again) => {
                                results.retain(|result| !missing.contains(&result.name));
                                results.append(&mut again);
                            }
                            Err(err) => phase_error(&mut exit, err),
                        }
                    }
                    finished.append(&mut results);
                }
                Err(err) => phase_error(&mut exit, err),
            }
        }
        match ensure_buckets(plan, phase, options, roots) {
            Ok(0) => {
                if !remainder.is_empty() {
                    match install_apps(plan, phase, &remainder, options, options.throttle_limit) {
                        Ok(mut results) => finished.append(&mut results),
                        Err(err) => phase_error(&mut exit, err),
                    }
                }
            }
            // Buckets are what every non-main app installs from; without them
            // the rest of the phase can only fail with "Couldn't find manifest".
            Ok(code) => {
                if exit == 0 {
                    exit = code;
                }
            }
            Err(err) => phase_error(&mut exit, err),
        }
        for result in finished {
            let mut ok = result.exit == 0;
            let mut error = result.error;
            // Scoop exits 0 even when the child install failed.
            if ok && !app_present(&result.name, roots) {
                ok = false;
                error = format!(
                    "scoop install reported success but '{}' is not installed",
                    result.name
                );
            }
            if !error.is_empty() {
                println!("    {error}");
            }
            if !ok && exit == 0 {
                exit = if result.exit != 0 { result.exit } else { 1 };
            }
            timings.push(Timing {
                name: result.name,
                seconds: result.seconds,
                ok,
            });
        }
        elapsed = Some(started.elapsed().as_secs_f64());
    }

    for id in &phase.winget {
        let started = Instant::now();
        let (ok, error) = match winget_install(id) {
            Ok(()) => (true, String::new()),
            Err(err) => (false, err),
        };
        let seconds = started.elapsed().as_secs_f64();
        println!(
            "      {id} - {} ({seconds:.1}s)",
            if ok { "done" } else { "failed" }
        );
        if !error.is_empty() {
            println!("    {error}");
        }
        timings.push(Timing {
            name: id.clone(),
            seconds,
            ok,
        });
        if !ok && exit == 0 {
            exit = 1;
        }
    }

    (exit, timings, elapsed)
}

/// `scoop bucket add <name> <source>` for the buckets this machine lacks. Scoop
/// refuses a second add, so the directory is the check; a missing source falls
/// back to Scoop's known-buckets list.
fn ensure_buckets(
    plan: &Plan,
    phase: &Phase,
    options: &Options,
    roots: &[PathBuf],
) -> Result<i32, String> {
    let mut missing = Vec::new();
    for name in &phase.buckets {
        if bucket_present(name, roots) {
            continue;
        }
        let source = plan
            .buckets
            .iter()
            .find(|bucket| &bucket.name == name)
            .map(|bucket| bucket.source.clone())
            .unwrap_or_default();
        missing.push((name.clone(), source));
    }
    if missing.is_empty() {
        return Ok(0);
    }
    let scoop = scoop_program(options)?;
    for (name, source) in missing {
        println!("    adding bucket {name}");
        let mut args = vec!["bucket".to_string(), "add".to_string(), name.clone()];
        if !source.is_empty() {
            args.push(source);
        }
        let exit = run_child(&name, &scoop, &args, None)?;
        if exit != 0 {
            return Ok(exit);
        }
        // `scoop bucket add` prints "Git is required for buckets" and still
        // exits 0, so the directory is the only proof the bucket exists.
        if !bucket_present(&name, roots) {
            return Err(format!(
                "bucket '{name}' was not added (Scoop needs git for buckets: install `main/git` first)"
            ));
        }
    }
    Ok(0)
}

fn bucket_present(name: &str, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| root.join("buckets").join(name).is_dir())
}

/// Print a phase-level error and fail the phase; a specific exit code set
/// earlier (`scoop bucket add`'s) is kept.
fn phase_error(exit: &mut i32, error: String) {
    println!("    {error}");
    if *exit == 0 {
        *exit = 1;
    }
}

/// `git` and `7zip` first, the rest in manifest order. Scoop needs git for
/// `bucket add` and its own update, and 7z for every archive, so they install
/// one at a time before anything that triggers a shared dependency install.
fn prerequisites_first<'a>(pending: &[&'a str]) -> (Vec<&'a str>, Vec<&'a str>) {
    const PREREQUISITES: [&str; 2] = ["git", "7zip"];
    let mut first = Vec::new();
    let mut rest = Vec::new();
    for name in pending {
        if PREREQUISITES.contains(name) {
            first.push(*name);
        } else {
            rest.push(*name);
        }
    }
    (first, rest)
}

/// The prerequisite apps that did not install: a non-zero exit or a missing
/// `current` link (Scoop exits 0 even when the child install failed).
fn retry_names(results: &[Imported], roots: &[PathBuf]) -> Vec<String> {
    results
        .iter()
        .filter(|result| result.exit != 0 || !app_present(&result.name, roots))
        .map(|result| result.name.clone())
        .collect()
}

struct Job {
    name: String,
    args: Vec<String>,
    hold: bool,
    log: PathBuf,
}

fn install_apps(
    plan: &Plan,
    phase: &Phase,
    pending: &[&str],
    options: &Options,
    limit: usize,
) -> Result<Vec<Imported>, String> {
    let scoop = scoop_program(options)?;
    let mut jobs = Vec::new();
    for name in pending {
        let app = plan
            .apps
            .iter()
            .find(|app| &app.name == name)
            .ok_or_else(|| format!("unknown app '{name}'"))?;
        jobs.push(Job {
            name: app.name.clone(),
            args: install_args(plan, app),
            hold: held(app),
            log: temp_file(&phase.name, &format!("-{}.log", app.name)),
        });
    }
    println!(
        "    installing {} package(s): {}",
        jobs.len(),
        jobs.iter()
            .map(|job| job.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(if limit > 1 {
        run_parallel(&jobs, &scoop, limit)
    } else {
        run_sequential(&jobs, &scoop)
    })
}

/// `scoop install <bucket>/<app>[@<version>] --no-update-scoop`. The qualifier
/// is dropped for a source that is not a declared bucket - `<auto-generated>`,
/// the pinned Firefox - so Scoop searches every bucket for it. The self-update
/// flag keeps parallel children out of `apps\scoop\new` (see the module docs).
fn install_args(plan: &Plan, app: &App) -> Vec<String> {
    let spec = if plan.buckets.iter().any(|bucket| bucket.name == app.source) {
        format!("{}/{}", app.source, app.name)
    } else {
        app.name.clone()
    };
    let spec = match &app.version {
        Some(version) if !version.is_empty() => format!("{spec}@{version}"),
        _ => spec,
    };
    vec![
        "install".to_string(),
        spec,
        "--no-update-scoop".to_string(),
    ]
}

fn held(app: &App) -> bool {
    app.info
        .as_deref()
        .is_some_and(|info| info.eq_ignore_ascii_case("Held package"))
}

/// One thread per free slot, each taking the next job; the Nerd Font packages
/// are serialized through a mutex because they copy the same `.ttf` files into
/// the per-user Fonts directory.
fn run_parallel(jobs: &[Job], scoop: &Path, limit: usize) -> Vec<Imported> {
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Option<Imported>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    let font_lock = Mutex::new(());
    thread::scope(|scope| {
        for _ in 0..limit.min(jobs.len()) {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::SeqCst);
                let Some(job) = jobs.get(index) else {
                    break;
                };
                let imported = install_one(job, scoop, true, &font_lock);
                if let Ok(mut slots) = done.lock() {
                    slots[index] = Some(imported);
                }
            });
        }
    });
    for job in jobs {
        let log = fs::read_to_string(&job.log).unwrap_or_default();
        let log = log.trim_end();
        if !log.is_empty() {
            println!("{log}");
        }
        let _ = fs::remove_file(&job.log);
    }
    match done.into_inner() {
        Ok(slots) => slots.into_iter().flatten().collect(),
        Err(_) => Vec::new(),
    }
}

fn run_sequential(jobs: &[Job], scoop: &Path) -> Vec<Imported> {
    let font_lock = Mutex::new(());
    jobs.iter()
        .map(|job| install_one(job, scoop, false, &font_lock))
        .collect()
}

/// No pipe: a captured install writes straight to its log file, so
/// `progress::wait` can poll the child without ever filling a buffer.
fn install_one(job: &Job, scoop: &Path, capture: bool, font_lock: &Mutex<()>) -> Imported {
    println!("      {} - installing", job.name);
    let started = Instant::now();
    let _font = (capture && is_font(&job.name))
        .then(|| font_lock.lock().unwrap_or_else(|err| err.into_inner()));
    let log = capture.then_some(job.log.as_path());
    let (exit, error) = match run_child(&job.name, scoop, &job.args, log) {
        Ok(code) => (code, String::new()),
        Err(err) => (1, err),
    };
    if exit == 0 && job.hold {
        // A pinned app must stay pinned, or the next update leaves the policy
        // and profile work on a version nobody tested.
        let args = vec!["hold".to_string(), job.name.clone()];
        if let Err(err) = run_child(&job.name, scoop, &args, None) {
            println!("      {} - installed but not held (non-fatal): {err}", job.name);
        }
    }
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "      {} - {} ({seconds:.1}s)",
        job.name,
        if exit == 0 { "done" } else { "failed" }
    );
    Imported {
        name: job.name.clone(),
        seconds,
        exit,
        error,
    }
}

/// `scoop` is a `.cmd` shim, so it needs `cmd /c`; every argument goes in as its
/// own element or cmd would receive a literal `\"...\"`.
fn run_child(
    label: &str,
    scoop: &Path,
    args: &[String],
    log: Option<&Path>,
) -> Result<i32, String> {
    let mut command = Command::new("cmd");
    command
        .arg("/c")
        .arg(scoop)
        .args(args)
        .stdin(Stdio::null());
    match log {
        Some(path) => {
            let out = File::create(path)
                .map_err(|err| format!("could not write {}: {err}", path.display()))?;
            let err = out
                .try_clone()
                .map_err(|err| format!("could not write {}: {err}", path.display()))?;
            command.stdout(Stdio::from(out)).stderr(Stdio::from(err));
        }
        None => {
            command.stdout(Stdio::inherit()).stderr(Stdio::inherit());
        }
    }
    let mut child = command
        .spawn()
        .map_err(|err| format!("could not start {}: {err}", scoop.display()))?;
    let status = skoopub_core::progress::wait(&mut child, label)
        .map_err(|err| format!("could not wait for {label}: {err}"))?;
    Ok(status.code().unwrap_or(1))
}

/// winget lives in App Installer. On a fresh profile, a restored profile or a
/// reset Store cache the package is installed but its per-user alias is gone,
/// so `find_program` misses it and the packaged exe is Access denied. Registering
/// the family again recreates the alias - Microsoft's documented fix. Only a
/// machine without App Installer at all needs the Store.
fn winget_exe() -> Result<PathBuf, String> {
    let mut dirs = path_dirs();
    if let Some(alias) =
        env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Microsoft").join("WindowsApps"))
    {
        if !dirs.contains(&alias) {
            dirs.push(alias);
        }
    }
    if let Some(found) = find_program("winget", &dirs) {
        return Ok(found);
    }

    let shell = env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .filter(|path| path.is_file())
        .ok_or("winget not found and Windows PowerShell is missing")?;
    println!("      winget alias missing - registering App Installer for this user");
    let status = Command::new(shell)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-Command",
            "Add-AppxPackage -RegisterByFamilyName -MainPackage Microsoft.DesktopAppInstaller_8wekyb3d8bbwe",
        ])
        .status()
        .map_err(|err| format!("could not register App Installer: {err}"))?;
    find_program("winget", &dirs).ok_or_else(|| {
        let hint = if status.success() {
            "the registration reported success but the alias did not appear"
        } else {
            "the registration failed"
        };
        format!(
            "winget not found ({hint}) - install App Installer from https://apps.microsoft.com/detail/9nblggh4nns1, then re-run"
        )
    })
}

fn winget_install(id: &str) -> Result<(), String> {
    let winget = winget_exe()?;
    let mut listed = Command::new(&winget)
        .args(["list", "--id", id, "--exact", "--accept-source-agreements"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("could not start winget: {err}"))?;
    let status = skoopub_core::progress::wait(&mut listed, id)
        .map_err(|err| format!("could not wait for winget: {err}"))?;
    if status.success() {
        println!("      {id} - already installed");
        return Ok(());
    }
    println!("      {id} - installing with winget");
    let mut child = Command::new(&winget)
        .args([
            "install",
            "-e",
            "--id",
            id,
            "--accept-package-agreements",
            "--accept-source-agreements",
        ])
        .spawn()
        .map_err(|err| format!("could not start winget: {err}"))?;
    let status = skoopub_core::progress::wait(&mut child, id)
        .map_err(|err| format!("could not wait for winget: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "winget install exited {}",
            status.code().unwrap_or(1)
        ))
    }
}

fn temp_file(phase: &str, suffix: &str) -> PathBuf {
    env::temp_dir().join(format!("skoop-phase-{phase}{suffix}.json"))
}

fn is_font(name: &str) -> bool {
    name.ends_with("-NF") || name.contains("-NF-")
}

/// The `      <name padded to 24> <seconds right-aligned in 7>s[  failed]` row.
fn timing_line(name: &str, seconds: f64, ok: bool) -> String {
    let status = if ok { "" } else { "  failed" };
    format!("      {name:<24} {seconds:>7.1}s{status}")
}

fn timing_table(rows: &[Timing]) -> String {
    let mut out = String::from("    package times:\n");
    for row in rows {
        out.push_str(&timing_line(&row.name, row.seconds, row.ok));
        out.push('\n');
    }
    out
}

fn parse_throttle(value: &str) -> Result<usize, String> {
    match value.parse::<usize>() {
        Ok(limit) if limit >= 1 => Ok(limit),
        _ => Err(format!(
            "`--throttle-limit` needs a positive integer, got `{value}` (try `skoopub scoop --help`)"
        )),
    }
}

/// The phases before `from` already ran. A name no phase matches is the
/// installer's `-` sentinel: skip them all.
fn first_phase_index(phases: &[Phase], from: Option<&str>) -> usize {
    match from {
        None => 0,
        Some(name) => phases
            .iter()
            .position(|phase| phase.name == name)
            .unwrap_or(phases.len()),
    }
}

/// `--exclude` first, then every installed app in manifest order. An explicit
/// exclusion is never reported as "already installed" and never dropped.
fn excluded(plan: &Plan, explicit: &[String], installed: &[String]) -> (Vec<String>, Vec<String>) {
    let mut exclude = explicit.to_vec();
    let mut already: Vec<String> = Vec::new();
    for app in &plan.apps {
        if installed.iter().any(|name| name == &app.name)
            && !exclude.iter().any(|name| name == &app.name)
        {
            exclude.push(app.name.clone());
            already.push(app.name.clone());
        }
    }
    (exclude, already)
}

/// `--root-only` must not count apps from the other disk; with no explicit
/// root it means the one Scoop this machine detected.
fn roots_for(options: &Options) -> Vec<PathBuf> {
    if options.root_only {
        if let Some(root) = &options.scoop_root {
            return vec![root.clone()];
        }
        return detect()
            .map(|provider| vec![provider.root])
            .unwrap_or_default();
    }
    scoop_roots()
}

fn installed_in(roots: &[PathBuf]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for root in roots {
        for name in installed_apps_in(root) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// `Test-SkoopAppInstalled`: the app directory exists in one of the roots.
fn app_present(name: &str, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| root.join("apps").join(name).join("current").exists())
}

fn scoop_program(options: &Options) -> Result<PathBuf, String> {
    if let Some(path) = &options.scoop {
        return Ok(path.clone());
    }
    if let Some(root) = &options.scoop_root {
        let shim = root.join("shims").join("scoop.cmd");
        if shim.is_file() {
            return Ok(shim);
        }
    }
    if let Some(provider) = detect() {
        return Ok(provider.shim);
    }
    scoop_exe()
        .ok_or_else(|| "scoop.cmd not found in the Scoop roots' shims or on PATH".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_manifest_keeps_its_phase_order() {
        let names = phase_names();
        assert_eq!(names.first().map(String::as_str), Some("core-terminal"));
        assert!(names.contains(&"tailscale".to_string()));
        assert_eq!(names.last().map(String::as_str), Some("line"));
    }

    const SCOOP: &str = r#"{
        "buckets": [{"Name":"main","Source":"https://x"},{"Name":"extras","Source":"https://y"}],
        "apps": [
            {"Info":"","Source":"main","Name":"git"},
            {"Info":"Held package","Source":"<auto-generated>","Name":"firefox","Version":"161.0"},
            {"Info":"","Source":"extras","Name":"line"}
        ]
    }"#;

    const PHASES: &str = r#"{
        "phases": [
            {"Name":"core","Description":"terminals","Buckets":["main"],"Apps":["git"]},
            {"Name":"apps","Buckets":["extras"],"Apps":["firefox"],"Winget":["LINE.LINE"]},
            {"Name":"line","Apps":["line"]}
        ]
    }"#;

    fn plan() -> Plan {
        crate::plan::parse_plan(SCOOP, PHASES).unwrap()
    }

    #[test]
    fn an_app_installs_from_its_bucket_and_version() {
        let plan = plan();
        let git = &plan.apps[0];
        assert_eq!(
            install_args(&plan, git),
            vec![
                "install".to_string(),
                "main/git".to_string(),
                "--no-update-scoop".to_string()
            ]
        );
        assert!(!held(git));

        // A source that is not a declared bucket stays unqualified, and the
        // pinned version rides on the same spec.
        let firefox = &plan.apps[1];
        assert_eq!(
            install_args(&plan, firefox),
            vec![
                "install".to_string(),
                "firefox@161.0".to_string(),
                "--no-update-scoop".to_string()
            ]
        );
        assert!(held(firefox));
    }

    #[test]
    fn from_selects_the_phase_and_an_unknown_name_skips_all() {
        let plan = plan();
        assert_eq!(first_phase_index(&plan.phases, None), 0);
        assert_eq!(first_phase_index(&plan.phases, Some("apps")), 1);
        assert_eq!(first_phase_index(&plan.phases, Some("line")), 2);
        assert_eq!(first_phase_index(&plan.phases, Some("-")), 3);
    }

    #[test]
    fn excludes_keep_an_explicit_app_and_are_reported_in_manifest_order() {
        let plan = plan();
        let explicit = vec!["line".to_string()];
        let installed = vec![
            "git".to_string(),
            "line".to_string(),
            "not-in-plan".to_string(),
        ];
        let (exclude, already) = excluded(&plan, &explicit, &installed);
        assert_eq!(exclude, vec!["line".to_string(), "git".to_string()]);
        // An explicit exclusion is never announced as "already installed".
        assert_eq!(already, vec!["git".to_string()]);
    }

    #[test]
    fn force_install_does_not_look_at_installed_apps() {
        let options = Options {
            skip_installed: true,
            force_install: true,
            ..Options::default()
        };
        assert!(!(options.skip_installed && !options.force_install));
        let (exclude, already) = excluded(&plan(), &[], &[]);
        assert!(exclude.is_empty() && already.is_empty());
    }

    #[test]
    fn timing_rows_keep_the_package_times_shape() {
        let rows = vec![
            Timing {
                name: "git".to_string(),
                seconds: 1.25,
                ok: true,
            },
            Timing {
                name: "LINE.LINE".to_string(),
                seconds: 3.0,
                ok: false,
            },
        ];
        assert_eq!(
            timing_table(&rows),
            "    package times:\n      git                          1.2s\n      LINE.LINE                    3.0s  failed\n"
        );
    }

    #[test]
    fn throttle_limit_must_be_a_positive_integer() {
        assert_eq!(parse_throttle("4").unwrap(), 4);
        assert_eq!(parse_throttle("1").unwrap(), 1);
        assert!(parse_throttle("0").is_err());
        assert!(parse_throttle("-1").is_err());
        assert!(parse_throttle("many").is_err());
        let options = Options::parse(&["--throttle-limit".into(), "2".into()]).unwrap();
        assert_eq!(options.throttle_limit, 2);
        assert!(Options::parse(&["--throttle-limit".into()]).is_err());
        assert!(Options::parse(&["--nope".into()]).is_err());
        let options = Options::parse(&[
            "--from".into(),
            "shell".into(),
            "--stop-after".into(),
            "tailscale".into(),
        ])
        .unwrap();
        assert_eq!(options.from.as_deref(), Some("shell"));
        assert_eq!(options.stop_after.as_deref(), Some("tailscale"));
    }

    #[test]
    fn git_and_7zip_install_before_the_parallel_batch() {
        let pending = ["pwsh", "rio", "git", "vicinae", "7zip"];
        let (first, rest) = prerequisites_first(&pending);
        assert_eq!(first, vec!["git", "7zip"]);
        assert_eq!(rest, vec!["pwsh", "rio", "vicinae"]);
        let (first, rest) = prerequisites_first(&[]);
        assert!(first.is_empty() && rest.is_empty());
    }

    #[test]
    fn a_failed_prerequisite_is_retried() {
        let root = std::env::temp_dir().join(format!("skoop-prereq-{}", std::process::id()));
        std::fs::create_dir_all(root.join("apps").join("git").join("current")).unwrap();
        let imported = |name: &str, exit: i32| Imported {
            name: name.to_string(),
            seconds: 0.0,
            exit,
            error: String::new(),
        };

        // Exit 0 with a `current` link means installed; anything else retries.
        let results = vec![imported("git", 0), imported("7zip", 1)];
        assert_eq!(retry_names(&results, &[root.clone()]), vec!["7zip"]);
        // Scoop's fake success: exit 0 but the app never landed.
        let results = vec![imported("7zip", 0)];
        assert_eq!(retry_names(&results, &[root.clone()]), vec!["7zip"]);
        assert!(retry_names(&[], &[root.clone()]).is_empty());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn font_packages_are_serialized() {
        assert!(is_font("JetBrainsMono-NF"));
        assert!(is_font("JetBrainsMono-NF-Propo"));
        assert!(!is_font("firefox"));
        assert!(!is_font("my-NFtool"));
    }

    #[test]
    fn the_embedded_manifests_validate() {
        let plan = crate::plan::parse_plan(SCOOP_JSON, PHASES_JSON).unwrap();
        assert!(!plan.phases.is_empty());
        assert_eq!(plan.phases.last().unwrap().name, "line");
        assert_eq!(plan.phases.last().unwrap().winget, vec!["XPFCC4CD725961"]);
        for id in plan.phases.iter().flat_map(|phase: &Phase| &phase.winget) {
            assert!(crate::plan::valid_winget_id(id));
        }
    }

    #[test]
    fn the_repo_manifests_parse_from_disk() {
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../manifests"));
        let plan = load_plan(Some(dir), None).unwrap();
        assert_eq!(plan.phases[0].name, "core-terminal");
    }

    #[test]
    fn plan_only_validates_and_installs_nothing() {
        assert_eq!(run(&["--plan-only".into()]).unwrap(), ExitCode::SUCCESS);
        assert_eq!(run(&["--help".into()]).unwrap(), ExitCode::SUCCESS);
        assert!(run(&["--nope".into()]).is_err());
    }

    #[test]
    fn an_explicit_missing_directory_is_an_error_not_the_embedded_copy() {
        let dir = env::temp_dir().join("skoopub-scoop-phases-absent");
        assert!(load_plan(Some(&dir), None).is_err());
    }
}
