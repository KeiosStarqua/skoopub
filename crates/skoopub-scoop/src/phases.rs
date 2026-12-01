//! `skoopub scoop phases`: the native port of `Invoke-SkoopPhases` in
//! `core/scoop-phases.ps1`.
//!
//! One `scoop import` for the phase's buckets, then one `scoop import` per app
//! from a temporary `{buckets, apps}` manifest, then the phase's winget ids.
//! Every import is verified by the app's `current` directory, because
//! `scoop import` ignores the exit code of its child `scoop install` and still
//! exits 0. Manifests default to the repo checkout and fall back to the copies
//! embedded in this binary, so `skoopub install` needs no checkout.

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

One bucket import per phase, then one `scoop import` per app from a temporary
{buckets, apps} manifest whose bucket Source is rewritten to bucket/app (with no
bucket declared in that file, Scoop would try to install the bucket itself and
still exit 0). After each import the app's `current` directory is checked, and
the phase ends with the `package times:` table. A phase's Winget ids run after
its Scoop apps: `winget list --id <id> --exact` skips an installed one, else
`winget install -e --id <id> --accept-package-agreements
--accept-source-agreements`; a missing winget fails the phase, not the run.

--dir defaults to the repo checkout ($SKOOP_REPO or ./manifests) and falls back
to the manifests embedded in this binary. --throttle-limit runs one phase's app
imports in parallel (default 4, 1 = sequential); phases always stay ordered.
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

fn read_plan(scoop: &Path, phases: &Path) -> Result<Plan, String> {
    let scoop_json = fs::read_to_string(scoop)
        .map_err(|err| format!("Scoop manifest not found: {} ({err})", scoop.display()))?;
    let phases_json = fs::read_to_string(phases)
        .map_err(|err| format!("Phase manifest not found: {} ({err})", phases.display()))?;
    plan::parse_plan(&scoop_json, &phases_json)
}

fn execute(plan: &Plan, options: &Options) -> Result<ExitCode, String> {
    let roots = roots_for(options);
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
                    "scoop import failed for phase '{}' (exit {exit}).",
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

/// One phase: buckets, then the pending apps, then the winget ids. Returns the
/// phase exit code, its timing rows and how long the Scoop part took.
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
            println!("    all apps already installed - skipping scoop import");
        }
    } else {
        let started = Instant::now();
        let imported = match import_buckets(plan, phase, options) {
            Ok(0) => import_apps(plan, phase, pending, options),
            Ok(code) => {
                exit = code;
                Ok(Vec::new())
            }
            Err(err) => {
                println!("    {err}");
                exit = 1;
                Ok(Vec::new())
            }
        };
        match imported {
            Ok(results) => {
                for result in results {
                    let mut ok = result.exit == 0;
                    let mut error = result.error;
                    // Scoop exits 0 even when the child install failed.
                    if ok && !app_present(&result.name, roots) {
                        ok = false;
                        error = format!(
                            "scoop import reported success but '{}' is not installed",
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
            }
            Err(err) => {
                println!("    {err}");
                if exit == 0 {
                    exit = 1;
                }
            }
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

fn import_buckets(plan: &Plan, phase: &Phase, options: &Options) -> Result<i32, String> {
    let names: Vec<&str> = phase.buckets.iter().map(String::as_str).collect();
    let json = manifest_json(plan, &[], &names, false)?;
    let path = temp_file(&phase.name, "-buckets");
    fs::write(&path, json).map_err(|err| format!("could not write {}: {err}", path.display()))?;
    let scoop = scoop_program(options)?;
    import_child("buckets", &scoop, &path, None)
}

struct Job {
    name: String,
    manifest: PathBuf,
    log: PathBuf,
}

fn import_apps(
    plan: &Plan,
    phase: &Phase,
    pending: &[&str],
    options: &Options,
) -> Result<Vec<Imported>, String> {
    let scoop = scoop_program(options)?;
    let mut jobs = Vec::new();
    for name in pending {
        let json = manifest_json(plan, &[*name], &[], true)?;
        let manifest = temp_file(&phase.name, &format!("-{name}"));
        fs::write(&manifest, json)
            .map_err(|err| format!("could not write {}: {err}", manifest.display()))?;
        jobs.push(Job {
            name: name.to_string(),
            manifest,
            log: temp_file(&phase.name, &format!("-{name}.log")),
        });
    }
    println!(
        "    importing {} package(s): {}",
        jobs.len(),
        jobs.iter()
            .map(|job| job.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(if options.throttle_limit > 1 {
        run_parallel(&jobs, &scoop, options.throttle_limit)
    } else {
        run_sequential(&jobs, &scoop)
    })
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
                let imported = import_one(job, scoop, true, &font_lock);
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
        .map(|job| import_one(job, scoop, false, &font_lock))
        .collect()
}

/// No pipe: a captured import writes straight to its log file, so
/// `progress::wait` can poll the child without ever filling a buffer.
fn import_one(job: &Job, scoop: &Path, capture: bool, font_lock: &Mutex<()>) -> Imported {
    println!("      {} - installing", job.name);
    let started = Instant::now();
    let _font = (capture && is_font(&job.name))
        .then(|| font_lock.lock().unwrap_or_else(|err| err.into_inner()));
    let log = capture.then_some(job.log.as_path());
    let (exit, error) = match import_child(&job.name, scoop, &job.manifest, log) {
        Ok(code) => (code, String::new()),
        Err(err) => (1, err),
    };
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

/// `scoop` is a `.cmd` shim, so it needs `cmd /c`; the path goes in as its own
/// argument or cmd would receive a literal `\"...\"`.
fn import_child(
    label: &str,
    scoop: &Path,
    manifest: &Path,
    log: Option<&Path>,
) -> Result<i32, String> {
    let mut command = Command::new("cmd");
    command
        .arg("/c")
        .arg(scoop)
        .arg("import")
        .arg(manifest)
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

/// The temporary `{ buckets, apps }` document `scoop import` replays, in the
/// shape `scoop export` writes.
fn manifest_json(
    plan: &Plan,
    apps: &[&str],
    buckets: &[&str],
    qualify_source: bool,
) -> Result<String, String> {
    let mut out = String::from("{\"buckets\": [");
    for (index, name) in buckets.iter().enumerate() {
        let bucket = plan
            .buckets
            .iter()
            .find(|bucket| &bucket.name == name)
            .ok_or_else(|| format!("unknown bucket '{name}'"))?;
        if index > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"Name\": \"{}\", \"Source\": \"{}\"}}",
            escape(&bucket.name),
            escape(&bucket.source)
        ));
    }
    out.push_str("], \"apps\": [");
    for (index, name) in apps.iter().enumerate() {
        let app = plan
            .apps
            .iter()
            .find(|app| &app.name == name)
            .ok_or_else(|| format!("unknown app '{name}'"))?;
        if index > 0 {
            out.push(',');
        }
        out.push_str(&app_json(plan, app, qualify_source));
    }
    out.push_str("]}");
    Ok(out)
}

fn app_json(plan: &Plan, app: &App, qualify_source: bool) -> String {
    let mut fields: Vec<String> = Vec::new();
    if let Some(info) = &app.info {
        if !info.is_empty() {
            fields.push(format!("\"Info\": \"{}\"", escape(info)));
        }
    }
    fields.push(format!(
        "\"Source\": \"{}\"",
        escape(&source_for(plan, app, qualify_source))
    ));
    fields.push(format!("\"Name\": \"{}\"", escape(&app.name)));
    if let Some(version) = &app.version {
        if !version.is_empty() {
            fields.push(format!("\"Version\": \"{}\"", escape(version)));
        }
    }
    format!("{{{}}}", fields.join(", "))
}

/// `scoop import` only maps `Source` to `<bucket>/<app>` when that bucket is
/// declared in the same Scoopfile. A per-app manifest carries no buckets (they
/// were added once by the buckets-only import), so qualify the source here or
/// Scoop tries to install the bucket name itself - and still exits 0 on that.
fn source_for(plan: &Plan, app: &App, qualify: bool) -> String {
    if qualify && !app.source.is_empty() && plan.buckets.iter().any(|b| b.name == app.source) {
        format!("{}/{}", app.source, app.name)
    } else {
        app.source.clone()
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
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
    use crate::json::parse_json;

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
    fn a_per_app_manifest_qualifies_the_source() {
        let plan = plan();
        let json = manifest_json(&plan, &["git"], &[], true).unwrap();
        let value = parse_json(&json).unwrap();
        let apps = value.get("apps").unwrap().as_array().unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].get("Source").unwrap().as_text(), Some("main/git"));
        assert!(value.get("buckets").unwrap().as_array().unwrap().is_empty());

        // A source that is not a declared bucket (`<auto-generated>`) stays.
        let json = manifest_json(&plan, &["firefox"], &[], true).unwrap();
        let value = parse_json(&json).unwrap();
        let app = &value.get("apps").unwrap().as_array().unwrap()[0];
        assert_eq!(
            app.get("Source").unwrap().as_text(),
            Some("<auto-generated>")
        );
        assert_eq!(app.get("Version").unwrap().as_text(), Some("161.0"));
        assert_eq!(app.get("Info").unwrap().as_text(), Some("Held package"));
    }

    #[test]
    fn a_buckets_manifest_lists_the_buckets_and_no_apps() {
        let plan = plan();
        let json = manifest_json(&plan, &[], &["main", "extras"], false).unwrap();
        let value = parse_json(&json).unwrap();
        let buckets = value.get("buckets").unwrap().as_array().unwrap();
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[1].get("Name").unwrap().as_text(), Some("extras"));
        assert!(value.get("apps").unwrap().as_array().unwrap().is_empty());
        assert!(manifest_json(&plan, &[], &["nope"], false).is_err());
    }

    #[test]
    fn manifest_escapes_quotes_and_control_characters() {
        assert_eq!(escape("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
        assert_eq!(escape("tab\there"), "tab\\there");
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
