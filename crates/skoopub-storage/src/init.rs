//! `skoopub storage init`: the native `Initialize-ScoopStorage` from
//! `core/setup/store.ps1`.
//!
//! The root choice, the reuse/migrate/partial decision, the env map and the
//! shim seed plan are pure functions (unit-tested). The few side effects are
//! the ones the PowerShell version performs: create the root directories, seed
//! the new root with the existing Scoop CLI, write `storage.json` and the user
//! environment, and let `scoop config cache_path` point at the new cache. The
//! process environment cannot be changed by a child process, so the map is
//! printed (`storage-env NAME=value`) for the installer to apply to itself.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::selection::{discover, probe_write, score_volumes, Scored, Volume, PROBE_BYTES};
use crate::{path_map, StorageConfig};

/// The shim files `Copy-ScoopCliToRoot` considers, in its order.
const SHIM_ORDER: [&str; 3] = ["scoop.cmd", "scoop.ps1", "scoop"];
const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Default, PartialEq, Eq)]
struct InitOptions {
    root: Option<PathBuf>,
    scoop_dir: Option<PathBuf>,
    scoop_global_dir: Option<PathBuf>,
    migrate: bool,
    partial_migrate: bool,
    reuse: bool,
    force: bool,
    diagnose: bool,
    min_free_gb: u64,
    allow_game_drives: bool,
}

impl InitOptions {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self {
            min_free_gb: 30,
            ..Self::default()
        };
        let mut index = 0;
        while index < args.len() {
            let flag = args[index].as_str();
            match flag {
                "--allow-game-drives" => options.allow_game_drives = true,
                "--migrate" => options.migrate = true,
                "--partial-migrate" => options.partial_migrate = true,
                "--reuse" => options.reuse = true,
                "--force" => options.force = true,
                "--diagnose" => options.diagnose = true,
                "--min-free-gb" => {
                    index += 1;
                    let value = args
                        .get(index)
                        .ok_or("`--min-free-gb` needs a value (try `skoopub storage --help`)")?;
                    options.min_free_gb = value.parse().map_err(|_| {
                        format!("bad --min-free-gb `{value}` (try `skoopub storage --help`)")
                    })?;
                }
                "--root" | "--scoop-dir" | "--scoop-global-dir" => {
                    index += 1;
                    let value = args.get(index).ok_or_else(|| {
                        format!("`{flag}` needs a value (try `skoopub storage --help`)")
                    })?;
                    let path = PathBuf::from(value);
                    match flag {
                        "--root" => options.root = Some(path),
                        "--scoop-dir" => options.scoop_dir = Some(path),
                        _ => options.scoop_global_dir = Some(path),
                    }
                }
                other => {
                    return Err(format!(
                        "unknown argument `{other}` for `skoopub storage init` (try `skoopub storage --help`)"
                    ))
                }
            }
            index += 1;
        }
        Ok(options)
    }
}

/// The installer's inputs, with every existence check already resolved so the
/// decision itself stays pure.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InitInputs {
    /// `-StorageRoot` / a previous persisted root.
    pub requested_root: Option<PathBuf>,
    pub migrate: bool,
    pub partial_migrate: bool,
    /// `--reuse`: keep the existing install even when `storage.json` asks for a
    /// migration (the flag-less handoff case).
    pub reuse: bool,
    /// `--force`: re-score instead of trusting the persisted root.
    pub force: bool,
    /// `storage.json`, when it parses.
    pub config: Option<StorageConfig>,
    /// `Test-StorageWritable -Path $config.root`.
    pub config_root_writable: bool,
    /// `$env:SCOOP`, `~/scoop` or `%ProgramData%\scoop` with a `shims\scoop.cmd`.
    pub existing_root: Option<PathBuf>,
}

/// Where a fresh/partial root comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Fixed(PathBuf),
    Discover,
}

/// What `Initialize-ScoopStorage` would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Reuse {
        existing_root: PathBuf,
    },
    Fresh {
        target: Target,
    },
    Partial {
        target: Target,
        existing_root: PathBuf,
    },
}

pub fn decide(input: &InitInputs) -> Choice {
    // A migration requested by the parent must survive a pwsh handoff even if
    // the switch was not forwarded (older cached installer).
    let migrate = input.migrate
        || (!input.reuse
            && input.requested_root.is_none()
            && input.config.as_ref().is_some_and(|config| config.migrate));

    if input.partial_migrate {
        if let Some(existing_root) = &input.existing_root {
            return Choice::Partial {
                target: target_for(input),
                existing_root: existing_root.clone(),
            };
        }
    }
    if let Some(existing_root) = &input.existing_root {
        // No explicit root and no migration: keep what is already installed.
        if input.requested_root.is_none() && !migrate {
            return Choice::Reuse {
                existing_root: existing_root.clone(),
            };
        }
    }
    Choice::Fresh {
        target: target_for(input),
    }
}

/// A persisted choice wins over re-scoring: do not change disks mid-install or
/// between the pwsh handoff and the resumed run. `--force` re-scores.
fn target_for(input: &InitInputs) -> Target {
    if let Some(root) = &input.requested_root {
        return Target::Fixed(root.clone());
    }
    if !input.force && input.config_root_writable {
        if let Some(config) = &input.config {
            return Target::Fixed(config.root.clone());
        }
    }
    Target::Discover
}

/// The reuse branch's environment: `SCOOP` only while it still has a shim, and
/// never a persisted `SCOOP` that points at a half-migrated root.
pub fn reuse_env<F>(
    config: Option<&StorageConfig>,
    existing_root: &Path,
    env_scoop: Option<&Path>,
    has_shim: F,
) -> Vec<(String, PathBuf)>
where
    F: Fn(&Path) -> bool,
{
    let mut vars: Vec<(String, PathBuf)> = Vec::new();
    if !env_scoop.is_some_and(&has_shim) {
        vars.push(("SCOOP".into(), existing_root.to_path_buf()));
    }
    if let Some(config) = config {
        for (name, path) in &config.paths {
            if name == "SCOOP" && !has_shim(path) {
                continue;
            }
            vars.push((name.clone(), path.clone()));
        }
    }
    vars
}

/// The env map `Set-SkoopStorageHere` writes, with `-ScoopDir` /
/// `-ScoopGlobalDir` overriding the two derived paths.
pub fn env_for(
    root: &Path,
    scoop_dir: Option<&Path>,
    scoop_global_dir: Option<&Path>,
) -> Vec<(String, PathBuf)> {
    let mut vars = path_map(root);
    if let Some(dir) = scoop_dir {
        set_var(&mut vars, "SCOOP", dir);
    }
    if let Some(dir) = scoop_global_dir {
        set_var(&mut vars, "SCOOP_GLOBAL", dir);
    }
    vars
}

fn set_var(vars: &mut [(String, PathBuf)], name: &str, value: &Path) {
    if let Some(entry) = vars.iter_mut().find(|(key, _)| key == name) {
        entry.1 = value.to_path_buf();
    }
}

/// What `Copy-ScoopCliToRoot` would copy, from the files that already exist.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SeedPlan {
    /// Copy `<source>\apps\scoop` to `<target>\apps\scoop`.
    pub copy_app: bool,
    /// `(shim name, rewrite the embedded CLI path)` in `SHIM_ORDER` order.
    pub shims: Vec<(String, bool)>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SeedInputs {
    pub same_root: bool,
    pub source_app_installed: bool,
    pub target_app_installed: bool,
    pub source_shims: Vec<String>,
    pub target_shims: Vec<String>,
}

pub fn seed_plan(input: &SeedInputs) -> SeedPlan {
    if input.same_root {
        return SeedPlan::default();
    }
    let shims = SHIM_ORDER
        .iter()
        .filter(|name| input.source_shims.iter().any(|have| have == *name))
        .filter(|name| !input.target_shims.iter().any(|have| have == *name))
        .map(|name| ((*name).to_string(), *name != "scoop.ps1"))
        .collect();
    SeedPlan {
        copy_app: input.source_app_installed && !input.target_app_installed,
        shims,
    }
}

/// The first candidate whose `shims\scoop.cmd` exists, in `install.ps1` order.
pub fn first_with_shim<F>(candidates: &[PathBuf], has_shim: F) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    candidates.iter().find(|path| has_shim(path)).cloned()
}

/// The cmd/posh wrappers embed the absolute CLI path; point them at the copy in
/// the new root, not back at the old disk.
pub fn rewrite_cli_path(text: &str, old_cli: &Path, new_cli: &Path) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.replace(
        old_cli.to_string_lossy().as_ref(),
        new_cli.to_string_lossy().as_ref(),
    )
}

// --- side effects -----------------------------------------------------------

pub(crate) fn run_init(args: &[String]) -> Result<ExitCode, String> {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{}", crate::STORAGE_HELP);
        return Ok(ExitCode::SUCCESS);
    }
    let options = InitOptions::parse(args)?;
    if options.diagnose {
        return crate::diagnose_table(options.min_free_gb, options.allow_game_drives);
    }

    let volumes = discover();
    // A diskless/`userdisk` volume that shrank must not keep the whole install
    // off a roomier system drive just because an earlier run persisted it.
    let existing_root = detect_existing_root().filter(|root| root_is_roomy(root, &volumes));
    // A corrupt config is swallowed, as `try { ... } catch { }` does.
    let config = StorageConfig::load().ok().flatten();
    let config_root_writable = config.as_ref().is_some_and(|config| {
        config.root.is_dir()
            && probe_write(&config.root, PROBE_BYTES).is_ok()
            && root_is_roomy(&config.root, &volumes)
    });
    let env_scoop = env::var_os("SCOOP")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);

    let inputs = InitInputs {
        requested_root: options.root.clone(),
        migrate: options.migrate,
        partial_migrate: options.partial_migrate,
        reuse: options.reuse,
        force: options.force,
        config: config.clone(),
        config_root_writable,
        existing_root: existing_root.clone(),
    };

    match decide(&inputs) {
        Choice::Reuse { existing_root } => {
            let vars = reuse_env(
                config.as_ref(),
                &existing_root,
                env_scoop.as_deref(),
                has_shim,
            );
            let final_root = vars
                .iter()
                .rev()
                .find(|(name, _)| name == "SCOOP")
                .map(|(_, path)| path.clone())
                .unwrap_or(existing_root);
            println!(
                "    reusing existing Scoop at {} (use --migrate to choose a new drive)",
                final_root.display()
            );
            emit("reuse", &vars);
            Ok(ExitCode::SUCCESS)
        }
        Choice::Fresh { target } => {
            let Some(chosen) = choose(&target, &options)? else {
                return Ok(ExitCode::from(1));
            };
            install_at(&chosen, &existing_root, &options, true)?;
            Ok(ExitCode::SUCCESS)
        }
        Choice::Partial {
            target,
            existing_root,
        } => {
            let Some(chosen) = choose(&target, &options)? else {
                return Ok(ExitCode::from(1));
            };
            install_at(&chosen, &Some(existing_root.clone()), &options, false)?;
            println!(
                "    partial migration: existing apps stay on {}; new/missing apps install to {}",
                existing_root.display(),
                chosen.root().display()
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}

enum Chosen {
    Volume(Scored),
    Manual {
        drive: String,
        root: PathBuf,
        /// Measured at the drive root; `None` when discovery is unavailable.
        free_bytes: Option<u64>,
    },
}

impl Chosen {
    fn root(&self) -> &Path {
        match self {
            Chosen::Volume(scored) => &scored.root,
            Chosen::Manual { root, .. } => root,
        }
    }

    fn headline(&self) -> String {
        match self {
            Chosen::Volume(scored) => format!(
                "{} {} ({} GB free)",
                drive_of(&scored.volume.path),
                if scored.volume.label.is_empty() {
                    "-"
                } else {
                    &scored.volume.label
                },
                free_gb(scored.volume.free_bytes)
            ),
            Chosen::Manual {
                drive,
                free_bytes,
                ..
            } => match free_bytes {
                Some(bytes) => format!("{drive} (manual override) ({} GB free)", free_gb(*bytes)),
                None => format!("{drive} (manual override) (free space unknown)"),
            },
        }
    }
}

/// A manual root needs room on its drive. Unknown free space (volume discovery
/// is Windows-only) is accepted; a measured shortage is not.
pub(crate) fn has_room(free_bytes: Option<u64>, min_free_gb: u64) -> bool {
    free_bytes.map_or(true, |free| free >= min_free_gb.saturating_mul(GIB))
}

/// `[math]::Round(bytes / 1GB, 2)` printed the way PowerShell prints a number.
fn free_gb(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let rounded = (bytes as f64 / GIB * 100.0).round() / 100.0;
    format!("{rounded}")
}

fn choose(target: &Target, options: &InitOptions) -> Result<Option<Chosen>, String> {
    match target {
        Target::Fixed(root) => {
            let root = PathBuf::from(root.to_string_lossy().trim_end_matches(['\\', '/']));
            // A manual override is checked at the drive root, as `select.ps1`
            // does with `OverrideRoot.Substring(0, 2)`.
            let drive_dir = root.ancestors().last().unwrap_or(&root).to_path_buf();
            if !drive_dir.is_dir() || probe_write(&drive_dir, PROBE_BYTES).is_err() {
                println!(
                    "    storage root drive is not writable: {}",
                    drive_of(&drive_dir)
                );
                return Ok(None);
            }
            // The override skipped the ranking, so the free-space floor has to
            // be applied here: a full drive fails later as an unexplained
            // msiexec/7zip extraction error.
            let free_bytes = discover()
                .into_iter()
                .find(|volume| volume.path == drive_dir)
                .map(|volume| volume.free_bytes);
            if !has_room(free_bytes, options.min_free_gb) {
                println!(
                    "    storage root {} has {} GB free (minimum {}) - pass `--min-free-gb <n>` to accept it",
                    drive_of(&drive_dir),
                    free_gb(free_bytes.unwrap_or_default()),
                    options.min_free_gb
                );
                return Ok(None);
            }
            Ok(Some(Chosen::Manual {
                drive: drive_of(&drive_dir),
                root,
                free_bytes,
            }))
        }
        Target::Discover => {
            let mut candidates = Vec::new();
            for volume in discover() {
                if probe_write(&volume.path, PROBE_BYTES).is_ok() {
                    candidates.push(volume);
                }
            }
            let ranked = score_volumes(&candidates, options.min_free_gb, options.allow_game_drives);
            match ranked.into_iter().next() {
                Some(best) => Ok(Some(Chosen::Volume(best))),
                None => {
                    println!(
                        "    no suitable installation drive found (minimum {} GB free on a writable fixed NTFS volume) - keeping default paths",
                        options.min_free_gb
                    );
                    Ok(None)
                }
            }
        }
    }
}

fn install_at(
    chosen: &Chosen,
    existing_root: &Option<PathBuf>,
    options: &InitOptions,
    fresh: bool,
) -> Result<(), String> {
    let root = chosen.root().to_path_buf();
    if root.as_os_str().is_empty() {
        return Err("storage root is empty".into());
    }
    let vars = env_for(
        &root,
        options.scoop_dir.as_deref(),
        options.scoop_global_dir.as_deref(),
    );

    let mut dirs = vec![root.clone()];
    for (_, path) in &vars {
        if !dirs.contains(path) {
            dirs.push(path.clone());
        }
    }
    for dir in &dirs {
        if let Err(err) = fs::create_dir_all(dir) {
            return Err(format!("could not create {}: {err}", dir.display()));
        }
    }

    if let Some(source) = existing_root {
        if let Err(err) = seed_cli(source, &root.join("scoop")) {
            println!("    could not seed the Scoop CLI (non-fatal): {err}");
        }
    }

    // `Set-SkoopStorageHere` writes storage.json and the user environment in
    // one try/catch: a failure is a warning, never an aborted install.
    let persisted = StorageConfig::new(root.clone(), fresh)
        .save()
        .map_err(|err| err.to_string())
        .and_then(|()| {
            for (name, value) in &vars {
                set_user_var(name, value)?;
            }
            Ok(())
        });
    if let Err(err) = persisted {
        println!("    could not persist storage config (non-fatal): {err}");
    }

    if let Some((_, cache)) = vars.iter().find(|(name, _)| name == "SCOOP_CACHE") {
        config_cache_path(&root.join("scoop"), cache);
    }

    println!("==> Selected storage: {}", chosen.headline());
    println!("    installation root: {}", root.display());
    emit(if fresh { "fresh" } else { "partial" }, &vars);
    Ok(())
}

/// `scoop config cache_path <dir>` against the CLI now living in the new root.
fn config_cache_path(scoop_root: &Path, cache: &Path) {
    let shim = scoop_root.join("shims").join("scoop.cmd");
    if !shim.is_file() {
        return;
    }
    // The shim is a .cmd, so it needs cmd /c and the path as its own argument.
    let status = Command::new("cmd")
        .arg("/c")
        .arg(&shim)
        .arg("config")
        .arg("cache_path")
        .arg(cache)
        .status();
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => println!("    could not set the Scoop cache path (non-fatal): {status}"),
        Err(err) => println!("    could not set the Scoop cache path (non-fatal): {err}"),
    }
}

fn set_user_var(name: &str, value: &Path) -> Result<(), String> {
    skoopub_windows::reg_set_string("HKCU\\Environment", name, &value.to_string_lossy())?;
    skoopub_windows::system::broadcast_setting_change("Environment")
}

fn seed_cli(source_root: &Path, target_root: &Path) -> Result<(), String> {
    let source_app = source_root.join("apps").join("scoop");
    let target_app = target_root.join("apps").join("scoop");
    let source_shims = source_root.join("shims");
    let target_shims = target_root.join("shims");

    let plan = seed_plan(&SeedInputs {
        same_root: same_path(source_root, target_root),
        source_app_installed: source_app
            .join("current")
            .join("lib")
            .join("core.ps1")
            .is_file(),
        target_app_installed: target_app
            .join("current")
            .join("lib")
            .join("core.ps1")
            .is_file(),
        source_shims: shim_names(&source_shims),
        target_shims: shim_names(&target_shims),
    });
    if plan.copy_app {
        if let Some(parent) = target_app.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("could not create {}: {err}", parent.display()))?;
        }
        copy_dir_all(&source_app, &target_app)
            .map_err(|err| format!("could not copy {}: {err}", source_app.display()))?;
    }
    fs::create_dir_all(&target_shims)
        .map_err(|err| format!("could not create {}: {err}", target_shims.display()))?;

    let old_cli = source_app.join("current").join("bin").join("scoop.ps1");
    let new_cli = target_app.join("current").join("bin").join("scoop.ps1");
    for (name, rewrite) in &plan.shims {
        let src = source_shims.join(name);
        let dst = target_shims.join(name);
        if !src.is_file() {
            continue;
        }
        if *rewrite {
            let text = fs::read_to_string(&src)
                .map_err(|err| format!("could not read {}: {err}", src.display()))?;
            fs::write(&dst, rewrite_cli_path(&text, &old_cli, &new_cli))
                .map_err(|err| format!("could not write {}: {err}", dst.display()))?;
        } else {
            fs::copy(&src, &dst)
                .map_err(|err| format!("could not copy {}: {err}", src.display()))?;
        }
    }
    Ok(())
}

fn shim_names(dir: &Path) -> Vec<String> {
    SHIM_ORDER
        .iter()
        .filter(|name| dir.join(name).is_file())
        .map(|name| (*name).to_string())
        .collect()
}

fn copy_dir_all(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        // `is_dir` follows links: Scoop's `apps\scoop\current` is a junction to
        // the version folder, and `Copy-Item -Recurse` copies its contents too.
        if entry.path().is_dir() {
            copy_dir_all(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']))
}

fn has_shim(root: &Path) -> bool {
    root.join("shims").join("scoop.cmd").is_file()
}

/// `$env:SCOOP`, `~\scoop`, `%ProgramData%\scoop` - first one with a shim.
fn detect_existing_root() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(value) = env::var_os("SCOOP").filter(|value| !value.is_empty()) {
        candidates.push(PathBuf::from(value));
    }
    if let Some(profile) = env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
        candidates.push(PathBuf::from(profile).join("scoop"));
    }
    if let Some(data) = env::var_os("ProgramData").filter(|value| !value.is_empty()) {
        candidates.push(PathBuf::from(data).join("scoop"));
    }
    first_with_shim(&candidates, has_shim)
}

/// A persisted/existing root is trusted only while its non-system drive has at
/// least as much free space as the system drive - the same rule as the ranking.
/// A root on a volume `discover` does not see is left to the writability probe.
fn root_is_roomy(root: &Path, volumes: &[Volume]) -> bool {
    let Some(system) = volumes.iter().find(|volume| volume.is_system) else {
        return true;
    };
    let drive = drive_of(root);
    match volumes
        .iter()
        .find(|volume| drive_of(&volume.path).eq_ignore_ascii_case(&drive))
    {
        Some(own) => own.is_system || own.free_bytes >= system.free_bytes,
        None => true,
    }
}

/// `D:` for `D:\`, and the first two characters of a manual root, as the
/// PowerShell version does.
fn drive_of(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(letter), Some(':')) => format!("{letter}:"),
        _ => text.into_owned(),
    }
}

fn emit(mode: &str, vars: &[(String, PathBuf)]) {
    println!("storage-mode={mode}");
    for (name, value) in vars {
        println!("storage-env {name}={}", value.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn existing() -> Option<PathBuf> {
        Some(PathBuf::from("C:\\Users\\me\\scoop"))
    }

    #[test]
    fn a_manual_root_needs_room_on_its_drive() {
        assert!(has_room(Some(40 * GIB), 30));
        assert!(!has_room(Some(29 * GIB), 30));
        assert!(!has_room(Some(0), 30));
        // Discovery is Windows-only; without a measurement the override stands.
        assert!(has_room(None, 30));
        // Raising the floor rejects a root the default accepted.
        assert!(!has_room(Some(40 * GIB), 50));
    }

    #[test]
    fn decide_reuses_an_existing_scoop_unless_migration_is_requested() {
        let input = InitInputs {
            existing_root: existing(),
            ..InitInputs::default()
        };
        assert_eq!(
            decide(&input),
            Choice::Reuse {
                existing_root: existing().unwrap()
            }
        );

        let migrate = InitInputs {
            migrate: true,
            ..input.clone()
        };
        assert_eq!(
            decide(&migrate),
            Choice::Fresh {
                target: Target::Discover
            }
        );

        let partial = InitInputs {
            partial_migrate: true,
            ..input.clone()
        };
        assert_eq!(
            decide(&partial),
            Choice::Partial {
                target: Target::Discover,
                existing_root: existing().unwrap()
            }
        );
    }

    #[test]
    fn decide_treats_an_explicit_root_as_a_fresh_install() {
        let input = InitInputs {
            requested_root: Some(PathBuf::from("D:\\skoopub")),
            existing_root: existing(),
            ..InitInputs::default()
        };
        assert_eq!(
            decide(&input),
            Choice::Fresh {
                target: Target::Fixed(PathBuf::from("D:\\skoopub"))
            }
        );
    }

    #[test]
    fn decide_promotes_a_stored_migration_and_reuse_cancels_it() {
        let config = StorageConfig::new(PathBuf::from("E:\\skoopub"), true);
        let input = InitInputs {
            existing_root: existing(),
            config: Some(config.clone()),
            config_root_writable: true,
            ..InitInputs::default()
        };
        assert_eq!(
            decide(&input),
            Choice::Fresh {
                target: Target::Fixed(PathBuf::from("E:\\skoopub"))
            }
        );

        let reuse = InitInputs {
            reuse: true,
            ..input
        };
        assert_eq!(
            decide(&reuse),
            Choice::Reuse {
                existing_root: existing().unwrap()
            }
        );
    }

    #[test]
    fn decide_prefers_the_persisted_root_over_rescoring_unless_forced() {
        let config = StorageConfig::new(PathBuf::from("E:\\skoopub"), false);
        let input = InitInputs {
            config: Some(config),
            config_root_writable: true,
            ..InitInputs::default()
        };
        assert_eq!(
            decide(&input),
            Choice::Fresh {
                target: Target::Fixed(PathBuf::from("E:\\skoopub"))
            }
        );
        assert_eq!(
            decide(&InitInputs {
                force: true,
                ..input.clone()
            }),
            Choice::Fresh {
                target: Target::Discover
            }
        );
        assert_eq!(
            decide(&InitInputs {
                config_root_writable: false,
                ..input
            }),
            Choice::Fresh {
                target: Target::Discover
            }
        );
    }

    #[test]
    fn a_persisted_userdisk_must_be_at_least_as_roomy_as_the_system_drive() {
        let volume = |path: &str, free_gb: u64| Volume {
            path: PathBuf::from(path),
            label: String::new(),
            free_bytes: free_gb * GIB,
            fixed: true,
            ntfs: true,
            healthy: true,
            online: true,
            is_system: false,
            is_userdisk: false,
        };
        let mut system = volume("C:\\", 116);
        system.is_system = true;
        let mut smaller = volume("B:\\", 88);
        smaller.is_userdisk = true;
        let mut bigger = volume("B:\\", 200);
        bigger.is_userdisk = true;

        assert!(!root_is_roomy(
            Path::new("B:\\skoopub"),
            &[system.clone(), smaller]
        ));
        assert!(root_is_roomy(
            Path::new("B:\\skoopub"),
            &[system.clone(), bigger]
        ));
        assert!(root_is_roomy(Path::new("C:\\skoopub"), &[system]));
        // A volume discovery cannot see is left to the writability probe.
        assert!(root_is_roomy(Path::new("Z:\\skoopub"), &[]));
    }

    #[test]
    fn reuse_env_never_applies_a_shimless_scoop() {
        let config = StorageConfig::new(PathBuf::from("E:\\skoopub"), false);
        let existing = PathBuf::from("C:\\Users\\me\\scoop");
        let scoop_entries = |vars: &Vec<(String, PathBuf)>| -> Vec<PathBuf> {
            vars.iter()
                .filter(|(name, _)| name == "SCOOP")
                .map(|(_, path)| path.clone())
                .collect()
        };

        // The persisted SCOOP has no shim: keep it out and fall back to the
        // detected install, but keep every other variable.
        let vars = reuse_env(Some(&config), &existing, None, |path| {
            !path.to_string_lossy().starts_with("E:")
        });
        assert_eq!(scoop_entries(&vars), vec![existing.clone()]);
        assert!(vars.iter().any(|(name, _)| name == "SCOOP_CACHE"));

        // A healthy persisted SCOOP wins over the fallback.
        let vars = reuse_env(Some(&config), &existing, Some(&existing), |_| true);
        assert_eq!(scoop_entries(&vars), vec![config.paths[0].1.clone()]);

        // No config: only the detected install.
        let vars = reuse_env(None, &existing, None, |_| false);
        assert_eq!(vars, vec![("SCOOP".to_string(), existing)]);
    }

    #[test]
    fn env_for_lets_scoop_dir_and_global_dir_override_the_derived_paths() {
        let root = Path::new("D:\\skoopub");
        let vars = env_for(
            root,
            Some(Path::new("D:\\elsewhere\\scoop")),
            Some(Path::new("D:\\elsewhere\\global")),
        );
        assert_eq!(vars.len(), 10);
        assert!(vars.contains(&("SCOOP".to_string(), PathBuf::from("D:\\elsewhere\\scoop"))));
        assert!(vars.contains(&(
            "SCOOP_GLOBAL".to_string(),
            PathBuf::from("D:\\elsewhere\\global")
        )));
        assert!(vars.contains(&("SCOOP_CACHE".to_string(), root.join("cache").join("scoop"))));
    }

    #[test]
    fn seed_plan_copies_the_cli_once_and_keeps_existing_shims() {
        let plan = seed_plan(&SeedInputs {
            same_root: false,
            source_app_installed: true,
            target_app_installed: false,
            source_shims: vec!["scoop.cmd".into(), "scoop.ps1".into(), "scoop".into()],
            target_shims: vec!["scoop".into()],
        });
        assert!(plan.copy_app);
        assert_eq!(
            plan.shims,
            vec![
                ("scoop.cmd".to_string(), true),
                ("scoop.ps1".to_string(), false)
            ]
        );

        assert_eq!(
            seed_plan(&SeedInputs {
                same_root: true,
                ..SeedInputs::default()
            }),
            SeedPlan::default()
        );
        assert!(
            !seed_plan(&SeedInputs {
                source_app_installed: false,
                target_app_installed: false,
                ..SeedInputs::default()
            })
            .copy_app
        );
        assert!(seed_plan(&SeedInputs {
            source_app_installed: true,
            target_app_installed: true,
            ..SeedInputs::default()
        })
        .copy_app
        .eq(&false));
    }

    #[test]
    fn rewrite_cli_path_points_the_wrappers_at_the_new_root() {
        let text = "@powershell -NoProfile \"C:\\Users\\me\\scoop\\apps\\scoop\\current\\bin\\scoop.ps1\" %*";
        let old = Path::new("C:\\Users\\me\\scoop\\apps\\scoop\\current\\bin\\scoop.ps1");
        let new = Path::new("D:\\skoopub\\scoop\\apps\\scoop\\current\\bin\\scoop.ps1");
        let out = rewrite_cli_path(text, old, new);
        assert!(out.contains("D:\\skoopub\\scoop\\apps\\scoop\\current\\bin\\scoop.ps1"));
        assert!(!out.contains("C:\\Users\\me"));
        // A BOM never survives the rewrite (`ReadAllText`/`WriteAllText`).
        assert_eq!(
            rewrite_cli_path("\u{feff}x C:\\a", Path::new("C:\\a"), Path::new("D:\\b")),
            "x D:\\b"
        );
    }

    #[test]
    fn first_with_shim_keeps_the_installer_candidate_order() {
        let candidates = vec![
            PathBuf::from("C:\\Users\\me\\scoop"),
            PathBuf::from("D:\\scoop"),
        ];
        assert_eq!(
            first_with_shim(&candidates, |path| path.to_string_lossy().starts_with("D:")),
            Some(PathBuf::from("D:\\scoop"))
        );
        assert_eq!(first_with_shim(&candidates, |_| false), None);
    }

    #[test]
    fn drive_of_matches_the_reporting_format() {
        assert_eq!(drive_of(Path::new("D:\\skoopub")), "D:");
        assert_eq!(drive_of(Path::new("D:\\")), "D:");
        assert_eq!(drive_of(Path::new("/mnt/d")), "/mnt/d");
    }

    #[test]
    fn free_gb_prints_like_powershell_round_to_two_decimals() {
        assert_eq!(free_gb(80 * 1024 * 1024 * 1024), "80");
        assert_eq!(free_gb(80 * 1024 * 1024 * 1024 + 512 * 1024 * 1024), "80.5");
        assert_eq!(
            free_gb(80 * 1024 * 1024 * 1024 + 1024 * 1024 * 462),
            "80.45"
        );
    }

    #[test]
    fn options_parse_every_documented_flag() {
        let options = InitOptions::parse(&[]).unwrap();
        assert_eq!(options.min_free_gb, 30);
        assert!(!options.allow_game_drives);
        assert!(!options.migrate && !options.partial_migrate && !options.force && !options.reuse);
        assert_eq!(options.root, None);
        assert_eq!(options.scoop_dir, None);
        assert_eq!(options.scoop_global_dir, None);
        assert!(!options.diagnose);

        let options = InitOptions::parse(&[
            "--root".into(),
            "D:\\skoopub".into(),
            "--scoop-dir".into(),
            "D:\\scoop".into(),
            "--scoop-global-dir".into(),
            "D:\\global".into(),
            "--migrate".into(),
            "--partial-migrate".into(),
            "--reuse".into(),
            "--force".into(),
            "--diagnose".into(),
            "--allow-game-drives".into(),
            "--min-free-gb".into(),
            "50".into(),
        ])
        .unwrap();
        assert_eq!(options.root, Some(PathBuf::from("D:\\skoopub")));
        assert_eq!(options.scoop_dir, Some(PathBuf::from("D:\\scoop")));
        assert_eq!(options.scoop_global_dir, Some(PathBuf::from("D:\\global")));
        assert!(options.migrate && options.partial_migrate && options.reuse);
        assert!(options.force && options.diagnose && options.allow_game_drives);
        assert_eq!(options.min_free_gb, 50);

        assert!(InitOptions::parse(&["--root".into()]).is_err());
        assert!(InitOptions::parse(&["--nope".into()]).is_err());
        assert!(InitOptions::parse(&["--min-free-gb".into(), "x".into()]).is_err());
    }
}
