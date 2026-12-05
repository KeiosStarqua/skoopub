//! `skoopub install`: the native port of `core/setup/flow.ps1`.
//!
//! The flow is one strict sequence, not a DAG. Every step runs the existing
//! native command as a child of this exe (`current_exe()` + argv), so there is a
//! single failure/reporting path, the log mirrors the child's output, and the
//! engine never links the feature crates. The few pieces that still have no
//! native command live in `inline.rs`.
//!
//! Phase 1 (`core-terminal`) is fatal and later phases report and continue, as
//! in `flow.ps1`; `--essentials-only` stops after the tailscale phase callback.

use std::collections::HashMap;
use std::env;
use std::fs::{self, File};
use std::io::{BufReader, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use skoopub_state::{phase_names, State, StateStore};

use crate::inline::{self, Inline};

const CORE_TERMINAL: &str = "core-terminal";
const TAILSCALE_PHASE: &str = "tailscale";

const INSTALL_HELP: &str = "\
skoopub install - run the whole ordered Windows install (the native flow.ps1)

Usage:
  skoopub install [options]
  skoopub install --help

Options:
  --essentials-only        stop after the tailscale phase and its snapshot restore
  --force-install          re-install apps that are already installed
  --skip-installed         skip installed apps (default; kept for the shim)
  --exclude <app>          leave an app out of the phase imports (repeatable)
  --throttle-limit <n>     concurrent app imports inside a phase (default 4)
  --resume-from <phase>    start at this phase instead of the first uncheckpointed one
  --storage-root <path>    install Scoop under this root (`storage init --root`)
  --allow-game-drives      let the storage picker use a game-labelled volume
  --min-free-gb <n>        free space a candidate volume needs (default 30)
  --migrate                fresh install at the new root (`storage init --migrate`)
  --partial-migrate        keep the old root usable, send new apps to the new one
  --select-storage         choose the Scoop drive interactively, then use it
  --diagnose-storage       print the ranked storage table and stop; nothing else runs
  --no-gum                 numbered prompts only, never gum
  --skip-repo-clones       do not clone the registered ~/repos checkouts
  --skip-firefox-restore   do not restore the Firefox snapshot
  --skip-atuin-restore     do not restore the Atuin snapshot
  --skip-ssh-restore       do not restore the SSH key
  --force-firefox-restore  repeat the once-per-machine Firefox restore
  --force-atuin-restore    repeat the once-per-machine Atuin restore
  --force-unikey           reconfigure UniKey even when it is already installed
  --skip-gh-login          do not run `gh setup`
  --skip-shutdown-hook     do not register the shutdown cleanup task
  --skip-wallpapers        skip the one-time wallpaper collection clone
  --no-wallpaper           do not clear the wallpaper policy or set a wallpaper
  --wallpaper <file>       use this image instead of a random one from the collection
  --no-mouse-dpi           do not set the Logitech mouse DPI
  --mouse-dpi <dpi>        target DPI (default 1200)
  --no-taskbar-autohide    do not hide the stock taskbar (--no-autohide is the same)
  --peer <machine>         the tailnet machine for Herdr (skips the picker)
  --herdr-peer             open the Herdr machine picker even when one is saved
  --herdr-user <user>      SSH user on that machine
  --skip-herdr-connect     skip the Herdr remote step; the Rio/Herdr launch still runs
  --no-herdr               skip the Herdr remote step and the Rio/Herdr auto-launch
  --backup-user <user>     SSH user of the backup host (cached for skoop-cleanup)
  --no-pwsh                accepted no-op: the native flow never re-launches into PowerShell
  --no-herdr-tab           accepted no-op: the native flow never opens a Herdr tab
  --menu                   show the Full / Essentials / Configure / Herdr / Quit menu
  --no-menu                never show the menu (default)
  --repo <dir>             the checkout to read manifests/ and core/ from
  --log-path <file>        log here instead of %LOCALAPPDATA%\\skoop\\install-<stamp>.log
  --no-log                 write no log file at all
  --report                 file a GitHub issue even without a report token
  --no-report              never file an issue for a failed step
  --help                   this text

Every step runs one `skoopub <command>` child and is recorded in the log as
`==> title` followed by its output. Each finished phase is checkpointed in
%LOCALAPPDATA%\\skoop\\state.json (`skoopub state status`), so a re-run continues
at the first phase without one. A state.json written by another skoopub version
is ignored (its `.done` markers are kept), so an upgrade runs the steps again.
Exit codes: 0 all steps ran, 1 a step failed, 2 bad usage.";

/// The menu choice and its effect on the options, as in `install.ps1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Full,
    Essentials,
    Configure,
    Herdr,
    Quit,
}

/// Whether a failed run files a GitHub issue. `Auto` when a report token is
/// available, `Always` for `--report`, `Never` for `--no-report`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReportMode {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Debug)]
pub(crate) struct Options {
    pub essentials_only: bool,
    pub force_install: bool,
    pub skip_installed: bool,
    pub exclude: Vec<String>,
    pub throttle_limit: Option<u32>,
    pub resume_from: Option<String>,
    pub storage_root: Option<String>,
    pub allow_game_drives: bool,
    pub min_free_gb: Option<u32>,
    pub migrate: bool,
    pub partial_migrate: bool,
    pub select_storage: bool,
    pub diagnose_storage: bool,
    pub no_gum: bool,
    pub skip_repo_clones: bool,
    pub skip_firefox_restore: bool,
    pub skip_atuin_restore: bool,
    pub skip_ssh_restore: bool,
    pub force_firefox_restore: bool,
    pub force_atuin_restore: bool,
    pub force_unikey: bool,
    pub skip_gh_login: bool,
    pub skip_shutdown_hook: bool,
    pub skip_wallpapers: bool,
    pub no_wallpaper: bool,
    pub wallpaper: Option<String>,
    pub no_mouse_dpi: bool,
    pub mouse_dpi: u32,
    pub no_autohide: bool,
    pub no_herdr: bool,
    pub peer: Option<String>,
    pub herdr_peer: bool,
    pub herdr_user: Option<String>,
    pub skip_herdr_connect: bool,
    pub backup_user: Option<String>,
    pub no_pwsh: bool,
    pub no_herdr_tab: bool,
    pub menu: bool,
    pub no_menu: bool,
    pub repo: Option<PathBuf>,
    pub log_path: Option<PathBuf>,
    pub no_log: bool,
    pub report: ReportMode,
    /// Set from `storage init`'s `storage-mode=fresh|partial` line: a fresh root
    /// must not count apps from the old disk (`-RootOnly` in the installer).
    pub root_only: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            essentials_only: false,
            force_install: false,
            skip_installed: true,
            exclude: Vec::new(),
            throttle_limit: None,
            resume_from: None,
            storage_root: None,
            allow_game_drives: false,
            min_free_gb: None,
            migrate: false,
            partial_migrate: false,
            select_storage: false,
            diagnose_storage: false,
            no_gum: false,
            skip_repo_clones: false,
            skip_firefox_restore: false,
            skip_atuin_restore: false,
            skip_ssh_restore: false,
            force_firefox_restore: false,
            force_atuin_restore: false,
            force_unikey: false,
            skip_gh_login: false,
            skip_shutdown_hook: false,
            skip_wallpapers: false,
            no_wallpaper: false,
            wallpaper: None,
            no_mouse_dpi: false,
            mouse_dpi: 1200,
            no_autohide: false,
            no_herdr: false,
            peer: None,
            herdr_peer: false,
            herdr_user: None,
            skip_herdr_connect: false,
            backup_user: None,
            no_pwsh: false,
            no_herdr_tab: false,
            menu: false,
            no_menu: false,
            repo: None,
            log_path: None,
            no_log: false,
            report: ReportMode::Auto,
            root_only: false,
        }
    }
}

impl Options {
    /// `Ok(None)` means `--help` was printed and nothing should run.
    fn parse(args: &[String]) -> Result<Option<Self>, String> {
        let mut opts = Options::default();
        let mut index = 0;
        while index < args.len() {
            let arg = args[index].as_str();
            match arg {
                "-h" | "--help" => {
                    println!("{INSTALL_HELP}");
                    return Ok(None);
                }
                "--essentials-only" => opts.essentials_only = true,
                "--force-install" => opts.force_install = true,
                "--skip-installed" => opts.skip_installed = true,
                "--exclude" => {
                    opts.exclude.push(take(args, &mut index)?);
                    continue;
                }
                "--throttle-limit" => {
                    let text = take(args, &mut index)?;
                    opts.throttle_limit = Some(
                        text.parse()
                            .map_err(|_| format!("`--throttle-limit` needs a number, not `{text}`"))?,
                    );
                    continue;
                }
                "--resume-from" => {
                    opts.resume_from = Some(take(args, &mut index)?);
                    continue;
                }
                "--storage-root" => {
                    opts.storage_root = Some(take(args, &mut index)?);
                    continue;
                }
                "--allow-game-drives" => opts.allow_game_drives = true,
                "--min-free-gb" => {
                    let text = take(args, &mut index)?;
                    opts.min_free_gb = Some(
                        text.parse()
                            .map_err(|_| format!("`--min-free-gb` needs a number, not `{text}`"))?,
                    );
                    continue;
                }
                "--migrate" => opts.migrate = true,
                "--partial-migrate" => opts.partial_migrate = true,
                "--select-storage" => opts.select_storage = true,
                "--diagnose-storage" => opts.diagnose_storage = true,
                "--no-gum" => opts.no_gum = true,
                "--skip-repo-clones" => opts.skip_repo_clones = true,
                "--skip-firefox-restore" => opts.skip_firefox_restore = true,
                "--skip-atuin-restore" => opts.skip_atuin_restore = true,
                "--skip-ssh-restore" => opts.skip_ssh_restore = true,
                "--force-firefox-restore" => opts.force_firefox_restore = true,
                "--force-atuin-restore" => opts.force_atuin_restore = true,
                "--force-unikey" => opts.force_unikey = true,
                "--skip-gh-login" => opts.skip_gh_login = true,
                "--skip-shutdown-hook" => opts.skip_shutdown_hook = true,
                "--skip-wallpapers" => opts.skip_wallpapers = true,
                "--no-wallpaper" => opts.no_wallpaper = true,
                "--wallpaper" => {
                    opts.wallpaper = Some(take(args, &mut index)?);
                    continue;
                }
                "--no-mouse-dpi" => opts.no_mouse_dpi = true,
                "--mouse-dpi" => {
                    let text = take(args, &mut index)?;
                    opts.mouse_dpi = text
                        .parse()
                        .map_err(|_| format!("`--mouse-dpi` needs a number, not `{text}`"))?;
                    continue;
                }
                "--no-taskbar-autohide" | "--no-autohide" => opts.no_autohide = true,
                "--no-herdr" => opts.no_herdr = true,
                "--peer" => {
                    opts.peer = Some(take(args, &mut index)?);
                    continue;
                }
                "--herdr-peer" => opts.herdr_peer = true,
                "--herdr-user" => {
                    opts.herdr_user = Some(take(args, &mut index)?);
                    continue;
                }
                "--skip-herdr-connect" => opts.skip_herdr_connect = true,
                "--backup-user" => {
                    opts.backup_user = Some(take(args, &mut index)?);
                    continue;
                }
                "--no-pwsh" => opts.no_pwsh = true,
                "--no-herdr-tab" => opts.no_herdr_tab = true,
                "--menu" => opts.menu = true,
                "--no-menu" => opts.no_menu = true,
                "--repo" => {
                    opts.repo = Some(PathBuf::from(take(args, &mut index)?));
                    continue;
                }
                "--log-path" => {
                    opts.log_path = Some(PathBuf::from(take(args, &mut index)?));
                    continue;
                }
                "--no-log" => opts.no_log = true,
                "--report" => opts.report = ReportMode::Always,
                "--no-report" => opts.report = ReportMode::Never,
                other => {
                    return Err(format!(
                        "unknown argument `{other}` for `skoopub install` (try `skoopub install --help`)"
                    ))
                }
            }
            index += 1;
        }
        Ok(Some(opts))
    }

    fn phases_root_only(&self) -> bool {
        self.root_only && !self.force_install
    }
}

/// The `--flag <value>` value; the index moves past both.
fn take(args: &[String], index: &mut usize) -> Result<String, String> {
    let flag = args[*index].clone();
    let value = args
        .get(*index + 1)
        .cloned()
        .ok_or_else(|| format!("`{flag}` needs a value (try `skoopub install --help`)"))?;
    *index += 2;
    Ok(value)
}

/// One unit of the ordered flow.
pub(crate) struct InstallStep {
    pub id: String,
    pub title: String,
    /// A failure here aborts the run (`core-terminal`, the Tailscale tag and the
    /// snapshot restore - the three places `flow.ps1` throws).
    pub fatal: bool,
    /// Ask the operator a question: inherit the console instead of piping the
    /// output into the log, otherwise a picker cannot draw or be read.
    pub interactive: bool,
    /// Start detached and let the run continue: for a step that can sit in a
    /// UI for a long time without the rest of the flow depending on it.
    pub background: bool,
    /// Phases recorded in the state file once this step succeeded.
    pub checkpoints: Vec<String>,
    pub action: Action,
}

pub(crate) enum Action {
    /// `skoopub <argv>`: the existing native command for the step.
    Command {
        argv: Vec<String>,
    },
    /// `skoopub scoop phases ...`, whose argv depends on the storage mode this
    /// run picked, so it is built at execution time.
    Phases {
        from: String,
        stop_after: Option<String>,
    },
    Inline(Inline),
}

fn cmd(id: &str, title: &str, argv: &[&str]) -> InstallStep {
    InstallStep {
        id: id.to_string(),
        title: title.to_string(),
        fatal: false,
        interactive: false,
        background: false,
        checkpoints: Vec::new(),
        action: Action::Command {
            argv: argv.iter().map(|s| (*s).to_string()).collect(),
        },
    }
}

fn cmd_v(id: &str, title: &str, argv: Vec<String>) -> InstallStep {
    InstallStep {
        id: id.to_string(),
        title: title.to_string(),
        fatal: false,
        interactive: false,
        background: false,
        checkpoints: Vec::new(),
        action: Action::Command { argv },
    }
}

fn inline(id: &str, title: &str, kind: Inline) -> InstallStep {
    InstallStep {
        id: id.to_string(),
        title: title.to_string(),
        fatal: false,
        interactive: false,
        background: false,
        checkpoints: Vec::new(),
        action: Action::Inline(kind),
    }
}

fn fatal(mut step: InstallStep) -> InstallStep {
    step.fatal = true;
    step
}

fn live(mut step: InstallStep) -> InstallStep {
    step.interactive = true;
    step
}

fn detached(mut step: InstallStep) -> InstallStep {
    step.background = true;
    step
}

fn checkpoint(mut step: InstallStep, names: &[String]) -> InstallStep {
    step.checkpoints = names.to_vec();
    step
}

/// Steps that run on every invocation even when the state file says they
/// finished before: per-session actions, plus the ones that derive the
/// environment (`$SCOOP`, the shims on PATH) a stale shell does not have.
const ALWAYS_RUN: [&str; 7] = [
    "storage",
    "scoop",
    "shims",
    "wallpaper",
    "tailscale-tray",
    "sharex-tray",
    "repos-report",
];

/// Every step records its own id, so a re-run continues where the last one
/// stopped instead of redoing the whole setup. `skoopub state clear` resets it.
fn record_steps(steps: &mut [InstallStep]) {
    for step in steps.iter_mut() {
        if step.checkpoints.is_empty() && !ALWAYS_RUN.contains(&step.id.as_str()) {
            step.checkpoints = vec![step.id.clone()];
        }
    }
}

fn already_done(step: &InstallStep, state: &State) -> bool {
    !step.checkpoints.is_empty() && step.checkpoints.iter().all(|name| state.is_completed(name))
}

/// Index of the first phase without a checkpoint, like `skoopub state resume`.
pub(crate) fn first_unmarked(state: &State, phases: &[String]) -> Option<usize> {
    phases.iter().position(|name| !state.is_completed(name))
}

/// `--resume-from` wins over the state file; an unknown phase name, or a state
/// where every phase is checkpointed, yields `None` (the phase imports are
/// skipped, as `resumeFrom = '-'` does in `flow.ps1`).
fn phase_start(opts: &Options, state: &State, phases: &[String]) -> Option<usize> {
    if let Some(name) = &opts.resume_from {
        return phases.iter().position(|phase| phase == name);
    }
    first_unmarked(state, phases)
}

fn phases_argv(
    manifests: &Path,
    opts: &Options,
    from: &str,
    stop_after: Option<&str>,
) -> Vec<String> {
    let mut argv = vec!["scoop".to_string(), "phases".to_string()];
    // No checkout: let `scoop phases` use the manifests embedded in the exe.
    if !manifests.as_os_str().is_empty() {
        argv.push("--dir".to_string());
        argv.push(manifests.display().to_string());
    }
    argv.push("--from".to_string());
    argv.push(from.to_string());
    if opts.force_install {
        argv.push("--force-install".to_string());
    } else if opts.skip_installed {
        argv.push("--skip-installed".to_string());
    }
    for app in &opts.exclude {
        argv.push("--exclude".to_string());
        argv.push(app.clone());
    }
    if let Some(limit) = opts.throttle_limit {
        argv.push("--throttle-limit".to_string());
        argv.push(limit.to_string());
    }
    if opts.phases_root_only() {
        argv.push("--root-only".to_string());
    }
    if let Some(phase) = stop_after {
        argv.push("--stop-after".to_string());
        argv.push(phase.to_string());
    }
    argv
}

fn restore_argv(opts: &Options, full: bool) -> Vec<String> {
    let mut argv: Vec<String> = vec!["backup".to_string(), "restore".to_string()];
    if full {
        for item in [
            "--app",
            "opencode",
            "--app",
            "vicinae",
            "--app",
            "pear",
            "--fail-on",
            "opencode",
        ] {
            argv.push(item.to_string());
        }
        if !opts.skip_firefox_restore {
            for item in ["--app", "firefox", "--fail-on", "firefox"] {
                argv.push(item.to_string());
            }
            if opts.force_firefox_restore {
                argv.push("--force".to_string());
                argv.push("firefox".to_string());
            }
        }
        if !opts.skip_atuin_restore {
            argv.push("--app".to_string());
            argv.push("atuin".to_string());
            if opts.force_atuin_restore {
                argv.push("--force".to_string());
                argv.push("atuin".to_string());
            }
        }
    } else {
        for item in ["--app", "vicinae", "--app", "pear"] {
            argv.push(item.to_string());
        }
    }
    if let Some(user) = &opts.backup_user {
        argv.push("--user".to_string());
        argv.push(user.clone());
    }
    argv
}

fn herdr_args(opts: &Options) -> Vec<String> {
    let mut argv = vec!["herdr".to_string(), "setup-ssh".to_string()];
    if let Some(peer) = &opts.peer {
        argv.push("--peer".to_string());
        argv.push(peer.clone());
    }
    if let Some(user) = &opts.herdr_user {
        argv.push("--user".to_string());
        argv.push(user.clone());
    }
    // `-HerdrPeer` asks for the picker, so bypass the "already saved" skip.
    if opts.herdr_peer {
        argv.push("--force".to_string());
    }
    argv
}

/// The `storage init` argv: the storage flags of `install.ps1 -StorageRoot`,
/// `-AllowGameDrives`, `-MinFreeGB`, `-MigrateScoop`, `-PartialMigrate` and
/// `-DiagnoseStorage`, plus the root the interactive picker chose.
pub(crate) fn storage_argv(opts: &Options) -> Vec<String> {
    let mut argv = vec!["storage".to_string(), "init".to_string()];
    if let Some(root) = &opts.storage_root {
        argv.push("--root".to_string());
        argv.push(root.clone());
    }
    if opts.allow_game_drives {
        argv.push("--allow-game-drives".to_string());
    }
    if let Some(gb) = opts.min_free_gb {
        argv.push("--min-free-gb".to_string());
        argv.push(gb.to_string());
    }
    if opts.migrate {
        argv.push("--migrate".to_string());
    } else if opts.partial_migrate {
        argv.push("--partial-migrate".to_string());
    }
    if opts.diagnose_storage {
        argv.push("--diagnose".to_string());
    }
    argv
}

/// The short plan behind `install.ps1 -HerdrPeer` / the menu's "Connect Herdr only".
fn herdr_steps(opts: &Options) -> Vec<InstallStep> {
    vec![
        cmd("tailscale", "Starting Tailscale", &["tailscale"]),
        live(cmd(
            "tailscale-tag",
            "Tagging this device in the tailnet",
            &["tailscale", "tag"],
        )),
        cmd_v(
            "herdr-restore",
            "Restoring the Vicinae and Pear Desktop snapshots",
            restore_argv(opts, false),
        ),
        live(cmd_v(
            "herdr-remote",
            "Picking a tailnet machine for Herdr",
            herdr_args(opts),
        )),
    ]
}

/// The full ordered flow, in `flow.ps1` order.
pub(crate) fn build_steps(opts: &Options, state: &State, phases: &[String]) -> Vec<InstallStep> {
    let repo = opts.repo.clone().unwrap_or_default();
    let mut steps = Vec::new();

    // --- 1a. Dark Mode first: no Scoop or network dependency -----------------
    steps.push(cmd(
        "theme-dark",
        "Turning on Dark Mode",
        &["theme", "dark"],
    ));

    // --- 2. Local scripts allowed, repo profile hooked ----------------------
    steps.push(cmd(
        "shell-policy",
        "Allowing local PowerShell scripts",
        &["shell", "policy"],
    ));
    steps.push(cmd_v(
        "shell-hook",
        "Hooking the repo profile into both editions",
        vec![
            "shell".into(),
            "hook".into(),
            "--repo".into(),
            repo.display().to_string(),
        ],
    ));
    steps.push(cmd(
        "shell-verify",
        "Checking the PowerShell profile loads",
        &["shell", "verify"],
    ));

    // --- 2b. Mouse DPI before the slow phase installs -----------------------
    steps.push(cmd(
        "mouse-install",
        "Installing skoopub-mouse wheel diagnostics",
        &["mouse-setup", "install"],
    ));
    if !opts.no_mouse_dpi {
        let dpi = opts.mouse_dpi.to_string();
        steps.push(cmd_v(
            "mouse-dpi",
            &format!("Setting Logitech mouse DPI to {}", opts.mouse_dpi),
            vec!["mouse-setup".into(), "dpi".into(), "--value".into(), dpi],
        ));
    }

    // --- 3 / 3b. Task Manager policy and the read-only activation check -----
    steps.push(inline(
        "task-manager",
        "Enabling Task Manager (clearing DisableTaskMgr)",
        Inline::TaskManagerPolicy,
    ));
    steps.push(inline(
        "activation",
        "Checking Windows activation status",
        Inline::ActivationStatus,
    ));

    // --- Storage root (install.ps1 runs this before the flow) ---------------
    if opts.select_storage {
        steps.push(inline(
            "storage-select",
            "Choosing the Scoop drive",
            Inline::SelectStorage,
        ));
    }
    steps.push(inline(
        "storage",
        "Choosing the Scoop storage root",
        Inline::StorageInit,
    ));

    // --- 4 / 5 / 6. Scoop, its shims on PATH, the SSH user cache, git ------
    steps.push(inline(
        "scoop",
        "Ensuring Scoop is installed",
        Inline::ScoopEnsure,
    ));
    steps.push(inline(
        "shims",
        "Putting the Scoop shims on PATH",
        Inline::ShimPath,
    ));
    steps.push(inline(
        "backup-user",
        "Caching the acer-ubuntu SSH user",
        Inline::BackupUser,
    ));
    steps.push(inline(
        "git-install",
        "Installing git (required for Scoop buckets)",
        Inline::GitIfMissing,
    ));

    // --- 6a/7. Phase 1 first (fatal), then its callback ---------------------
    let start = phase_start(opts, state, phases);
    let core_index = phases.iter().position(|phase| phase == CORE_TERMINAL);
    let tailscale_index = phases.iter().position(|phase| phase == TAILSCALE_PHASE);

    if let (Some(start), Some(core_index)) = (start, core_index) {
        if start <= core_index {
            let core = vec![CORE_TERMINAL.to_string()];
            steps.push(checkpoint(
                fatal(InstallStep {
                    id: "phases-core".to_string(),
                    title: "Installing phase 1: the terminal, Vicinae and the Herdr TUI"
                        .to_string(),
                    fatal: true,
                    interactive: false,
                    background: false,
                    checkpoints: Vec::new(),
                    action: Action::Phases {
                        from: phases[start].clone(),
                        stop_after: Some(CORE_TERMINAL.to_string()),
                    },
                }),
                &core,
            ));
            // `Invoke-CoreTerminalSetup`
            steps.push(cmd(
                "rio",
                "Finishing the Rio and Herdr TUI setup",
                &["rio"],
            ));
            steps.push(inline(
                "herdr-present",
                "Checking the Herdr TUI install",
                Inline::HerdrPresent,
            ));
            steps.push(cmd(
                "vicinae-configure",
                "Deploying the Vicinae keybinds",
                &["vicinae", "configure"],
            ));
            steps.push(cmd(
                "vicinae-autostart",
                "Starting Vicinae at login",
                &["vicinae", "autostart"],
            ));
            if !opts.no_herdr {
                steps.push(inline(
                    "herdr-in-rio",
                    "Opening Rio in ~/repos with Herdr",
                    Inline::HerdrInRio,
                ));
            }
        }
    }

    // --- 7. The tailscale phase, then its callback -------------------------
    if let (Some(start), Some(tailscale_index)) = (start, tailscale_index) {
        if start <= tailscale_index {
            let from = phases[start.max(tailscale_index)].clone();
            steps.push(InstallStep {
                id: "phases-tailscale".to_string(),
                title: "Installing the Tailscale phase".to_string(),
                fatal: false,
                interactive: false,
                background: false,
                checkpoints: Vec::new(),
                action: Action::Phases {
                    from,
                    stop_after: Some(TAILSCALE_PHASE.to_string()),
                },
            });

            // `Invoke-TailscaleSetup`
            if !opts.essentials_only {
                for app in ["opencode", "firefox", "pear-desktop"] {
                    steps.push(cmd_v(
                        &format!("early-{app}"),
                        &format!("Installing {app} before its snapshot restore"),
                        vec!["scoop".into(), "install".into(), app.into()],
                    ));
                }
                steps.push(cmd(
                    "firefox-policy-early",
                    "Writing the Firefox policy before the restore",
                    &["firefox", "policy"],
                ));
            }
            steps.push(cmd("tailscale", "Starting Tailscale", &["tailscale"]));
            // The QR is drawn in the console, so this step needs the real
            // terminal instead of the captured pipes the other steps use.
            steps.push(live(cmd(
                "tailscale-signin",
                "Signing in to Tailscale",
                &["tailscale", "sign-in"],
            )));
            steps.push(fatal(live(cmd(
                "tailscale-tag",
                "Tagging this device in the tailnet",
                &["tailscale", "tag"],
            ))));
            steps.push(fatal(cmd_v(
                "backup-restore",
                "Restoring the acer-ubuntu backups",
                restore_argv(opts, true),
            )));
            steps.push(inline(
                "ssh-restore",
                "Restoring the SSH key from the backup",
                Inline::SshRestore,
            ));
            steps.push(inline(
                "repos-restore",
                "Restoring the registered repo list",
                Inline::ReposListRestore,
            ));
            steps.push(cmd(
                "vicinae-configure",
                "Deploying the Vicinae keybinds",
                &["vicinae", "configure"],
            ));
            steps.push(cmd(
                "vicinae-autostart",
                "Starting Vicinae at login",
                &["vicinae", "autostart"],
            ));
            if !opts.skip_gh_login {
                // `gh auth login` draws a device code and reads the answer, so it
                // needs the console: a captured child gets EOF and the user stays
                // logged out. Without a console the step only wires up git and
                // names the manual command.
                let gh = cmd(
                    "gh",
                    "Setting up GitHub authentication before cloning repos",
                    &["gh", "setup"],
                );
                steps.push(if std::io::stdin().is_terminal() {
                    live(gh)
                } else {
                    cmd(
                        "gh",
                        "Setting up GitHub authentication before cloning repos",
                        &["gh", "setup", "--skip-login"],
                    )
                });
            }
            steps.push(inline(
                "skoop-clone",
                "Cloning skoopub into ~/repos",
                Inline::SkoopClone,
            ));
            let mut clone = cmd(
                "repos-clone",
                "Cloning the registered repositories",
                &["repos", "clone", "--background"],
            );
            if let Some(path) = repos_manifest(&repo) {
                clone = cmd_v(
                    "repos-clone",
                    "Cloning the registered repositories",
                    vec![
                        "repos".into(),
                        "clone".into(),
                        "--background".into(),
                        "--manifest".into(),
                        path,
                    ],
                );
            }
            let tailscale = vec![TAILSCALE_PHASE.to_string()];
            if !opts.skip_repo_clones {
                steps.push(clone);
            }
            // The checkpoint belongs on the last callback step: a failed sign-in
            // or restore must be retried on the next run.
            if let Some(last) = steps.last_mut() {
                last.checkpoints = tailscale;
            }
        }
    }

    // --- Essentials stops after the tailscale callback ----------------------
    if opts.essentials_only {
        return steps;
    }

    // --- The remaining phases ----------------------------------------------
    if let Some(start) = start {
        let rest_from = tailscale_index.map_or(start, |index| start.max(index + 1));
        if rest_from < phases.len() {
            let from = phases[rest_from].clone();
            let covered = phases[rest_from..].to_vec();
            steps.push(checkpoint(
                InstallStep {
                    id: "phases-rest".to_string(),
                    title: "Installing the remaining phases".to_string(),
                    fatal: false,
                    interactive: false,
                    background: false,
                    checkpoints: Vec::new(),
                    action: Action::Phases {
                        from,
                        stop_after: None,
                    },
                },
                &covered,
            ));
        }
    }

    // --- 7a. Node.js and Claude Code are not in the phase manifests: Scoop
    // installs them straight from the main bucket, so no scoop.json entry or
    // import is needed.
    steps.push(cmd(
        "nodejs",
        "Installing Node.js with Scoop",
        &["scoop", "install", "main/nodejs"],
    ));
    steps.push(cmd_v(
        "claude-code",
        "Installing Claude Code with Scoop",
        vec!["scoop".into(), "install".into(), "main/claude-code".into()],
    ));
    steps.push(inline(
        "wrangler",
        "Installing the Cloudflare Wrangler CLI (npm)",
        Inline::Wrangler,
    ));

    // --- 7b. UniKey, Firefox, Tailscale again ------------------------------
    let unikey = if opts.force_unikey {
        cmd(
            "unikey",
            "Configuring UniKey (Unicode, VNI, Vietnamese on)",
            &["unikey", "--force"],
        )
    } else {
        cmd(
            "unikey",
            "Configuring UniKey (Unicode, VNI, Vietnamese on)",
            &["unikey"],
        )
    };
    steps.push(unikey);
    steps.push(cmd(
        "firefox-policy",
        "Writing the Firefox policy and making it the default browser",
        &["firefox", "policy"],
    ));
    steps.push(detached(cmd(
        "default-browser",
        "Making Firefox the default browser",
        &["default", "browser", "firefox"],
    )));
    steps.push(cmd(
        "tailscale-again",
        "Starting Tailscale and tagging this device again",
        &["tailscale"],
    ));
    steps.push(live(cmd(
        "tailscale-tag-again",
        "Checking the tailnet tag",
        &["tailscale", "tag"],
    )));
    if !opts.no_herdr && !opts.skip_herdr_connect {
        steps.push(live(cmd_v(
            "herdr-remote",
            "Picking a tailnet machine for Herdr",
            herdr_args(opts),
        )));
    }

    // --- 11. GNU Rust toolchain -------------------------------------------
    steps.push(inline(
        "rust-toolchain",
        "Setting GNU as the default Rust toolchain",
        Inline::RustToolchain,
    ));

    // --- 12..19b. App config, in flow order -------------------------------
    steps.push(cmd(
        "sharex",
        "Checking ShareX PrtSc fix",
        &["sharex", "fix-printscreen"],
    ));
    steps.push(cmd(
        "git",
        "Setting the git author identity (Keios)",
        &["git"],
    ));
    steps.push(cmd(
        "zed",
        "Applying Zed settings, keymap and tasks",
        &["zed"],
    ));
    steps.push(cmd(
        "komorebi-apply",
        "Deploying the Komorebi whkdrc and starting the hotkey daemon",
        &["komorebi", "apply"],
    ));
    steps.push(cmd(
        "komorebi-pin",
        "Starting the Komorebi pin watcher",
        &["komorebi", "pin"],
    ));
    if !opts.no_autohide {
        steps.push(cmd(
            "taskbar-autohide",
            "Hiding the stock taskbar",
            &["komorebi", "taskbar-autohide"],
        ));
    }
    let yasb = if opts.skip_wallpapers {
        cmd(
            "yasb",
            "Deploying the YASB status bar and starting it",
            &["yasb", "deploy", "--no-wallpapers"],
        )
    } else {
        cmd(
            "yasb",
            "Deploying the YASB status bar and starting it",
            &["yasb", "deploy"],
        )
    };
    steps.push(yasb);
    steps.push(cmd(
        "desktop",
        "Applying the default desktop shell",
        &["desktop", "default"],
    ));
    if !opts.no_wallpaper {
        let wallpaper = match &opts.wallpaper {
            Some(path) => cmd_v(
                "wallpaper",
                "Clearing wallpaper restrictions and setting a desktop wallpaper",
                vec![
                    "theme".into(),
                    "wallpaper".into(),
                    "--path".into(),
                    path.clone(),
                ],
            ),
            None => cmd(
                "wallpaper",
                "Clearing wallpaper restrictions and setting a desktop wallpaper",
                &["theme", "wallpaper"],
            ),
        };
        steps.push(wallpaper);
    }
    steps.push(cmd(
        "nushell",
        "Adding the Nushell `n` shortcut for PowerShell and cmd",
        &["nushell"],
    ));
    steps.push(inline(
        "nushell-autorun",
        "Adding the `n` launcher to the cmd AutoRun value",
        Inline::NushellAutorun,
    ));
    steps.push(cmd(
        "starship",
        "Deploying the Starship prompt for PowerShell and cmd",
        &["starship"],
    ));
    steps.push(cmd("marimo", "Enabling marimo dark mode", &["marimo"]));
    steps.push(inline(
        "opencode-plugin",
        "Adding the ponytail OpenCode plugin",
        Inline::OpenCodePlugin,
    ));
    steps.push(inline(
        "moshi",
        "Installing moshi and configuring its host hook",
        Inline::Moshi,
    ));

    // --- 21 / 21b / 22. Shutdown hook, tray, LibreScroll ------------------
    if !opts.skip_shutdown_hook {
        let mut argv = vec!["backup".to_string(), "shutdown-hook".to_string()];
        if let Some(user) = &opts.backup_user {
            argv.push("--user".to_string());
            argv.push(user.clone());
        }
        steps.push(cmd_v(
            "shutdown-hook",
            "Registering the shutdown cleanup hook",
            argv,
        ));
    }
    steps.push(cmd(
        "tray",
        "Installing the backup and cleanup tray icon",
        &["tray", "install"],
    ));
    steps.push(cmd(
        "librescoll",
        "Installing and starting LibreScroll inertial scrolling",
        &["librescoll"],
    ));
    if !opts.skip_repo_clones {
        steps.push(cmd(
            "repos-report",
            "Reporting the registered repo clones",
            &["repos", "clone", "--report"],
        ));
    }

    // --- 23. Leave the Scoop tray apps running ----------------------------
    steps.push(cmd(
        "tailscale-tray",
        "Starting Tailscale from its Scoop Apps shortcut",
        &["tailscale"],
    ));
    steps.push(inline(
        "sharex-tray",
        "Starting ShareX from its Scoop Apps shortcut",
        Inline::ScoopAppsSharex,
    ));

    steps
}

/// A repo list restored from the backup wins over the copy in the checkout.
fn repos_manifest(repo: &Path) -> Option<String> {
    let restored = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("skoop").join("repos.json"));
    let shipped = repo.join("manifests").join("repos.json");
    restored
        .filter(|path| path.is_file())
        .or_else(|| shipped.is_file().then_some(shipped))
        .map(|path| path.display().to_string())
}

/// `==> title`, the installer's step line.
pub(crate) fn step_line(title: &str) -> String {
    format!("==> {title}")
}

/// `    detail`, the installer's indented detail line.
pub(crate) fn detail_line(text: &str) -> String {
    format!("    {text}")
}

/// One console + log sink shared with the reader threads of a child.
pub(crate) struct Sink {
    file: Option<File>,
    /// Only a `capture()` step keeps its child's lines; everything else streams.
    capturing: bool,
    captured: Vec<String>,
}

impl Sink {
    fn open(path: Option<PathBuf>) -> Self {
        let file = path.and_then(|path| {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            match File::create(&path) {
                Ok(file) => Some(file),
                Err(err) => {
                    println!("    logging disabled: {err}");
                    None
                }
            }
        });
        Self {
            file,
            capturing: false,
            captured: Vec::new(),
        }
    }

    fn write(&mut self, line: &str) {
        if let Some(file) = &mut self.file {
            let _ = writeln!(file, "{line}");
        }
    }

    pub(crate) fn step(&mut self, title: &str) {
        let line = step_line(title);
        println!("{line}");
        self.write(&line);
        let _ = std::io::stdout().flush();
    }

    pub(crate) fn detail(&mut self, text: &str) {
        let line = detail_line(text);
        println!("{line}");
        self.write(&line);
    }

    fn child(&mut self, line: &str) {
        println!("{line}");
        self.write(line);
        if self.capturing {
            self.captured.push(line.to_string());
        }
    }
}

/// `SKOOP_STEP_TIMEOUT` (whole seconds): how long one captured step child may
/// run before `run` kills it. Absent, empty, `0` or unparsable means no limit.
fn step_timeout() -> Option<Duration> {
    env::var("SKOOP_STEP_TIMEOUT")
        .ok()
        .and_then(|text| parse_step_timeout(&text))
}

fn parse_step_timeout(text: &str) -> Option<Duration> {
    let seconds: u64 = text.trim().parse().ok()?;
    (seconds > 0).then(|| Duration::from_secs(seconds))
}

/// Everything a step needs: the options, the checkout and the log sink.
pub(crate) struct Ctx {
    pub(crate) opts: Options,
    pub(crate) repo: PathBuf,
    pub(crate) sink: Arc<Mutex<Sink>>,
}

impl Ctx {
    pub(crate) fn local_app_data(&self) -> Option<PathBuf> {
        env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }

    pub(crate) fn user_profile(&self) -> Option<PathBuf> {
        env::var_os("USERPROFILE").map(PathBuf::from)
    }

    /// `skoopub <argv>`: the native command for a step, as a child of this exe.
    pub(crate) fn command(&self, argv: &[String]) -> Result<(), String> {
        self.command_with(argv, false)
    }

    /// A step that asks the operator something (the Herdr peer picker): it owns
    /// the console, because a picker cannot draw through the log pipes.
    pub(crate) fn command_live(&self, argv: &[String]) -> Result<(), String> {
        self.command_with(argv, true)
    }

    fn command_with(&self, argv: &[String], live: bool) -> Result<(), String> {
        let exe = env::current_exe().map_err(|err| format!("cannot locate skoopub.exe: {err}"))?;
        let code = if live {
            self.run_live(&exe.display().to_string(), argv)?
        } else {
            self.run(&exe.display().to_string(), argv)?
        };
        if code == 0 {
            Ok(())
        } else if code == 2 {
            Err(format!(
                "skoopub {} reported bad usage (exit 2)",
                argv.iter().take(2).cloned().collect::<Vec<_>>().join(" ")
            ))
        } else {
            Err(format!(
                "skoopub {} exited {code}",
                argv.iter().take(2).cloned().collect::<Vec<_>>().join(" ")
            ))
        }
    }

    /// Run a step whose output this run needs (`storage init`): the lines it
    /// printed plus its exit code. Only a start failure is `Err`.
    pub(crate) fn capture(&self, argv: &[String]) -> Result<(Vec<String>, i32), String> {
        {
            let mut sink = self.sink.lock().unwrap();
            sink.captured.clear();
            sink.capturing = true;
        }
        let result = env::current_exe()
            .map_err(|err| format!("cannot locate skoopub.exe: {err}"))
            .and_then(|exe| self.run(&exe.display().to_string(), argv));
        let mut sink = self.sink.lock().unwrap();
        sink.capturing = false;
        let lines = sink.captured.clone();
        result.map(|code| (lines, code))
    }

    /// A step that must not hold the run. The Settings UI can sit in its own
    /// process for a minute, so the child starts detached (own log, no pipes)
    /// and the flow moves on; a step that writes into this run's log would keep
    /// the reader threads alive until it exits.
    pub(crate) fn background(&self, argv: &[String], id: &str) -> Result<String, String> {
        let exe = env::current_exe().map_err(|err| format!("cannot locate skoopub.exe: {err}"))?;
        let base = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(env::temp_dir);
        let log = base.join("skoop").join(format!("background-{id}.log"));
        if let Some(parent) = log.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let out = File::create(&log)
            .map_err(|err| format!("could not write {}: {err}", log.display()))?;
        let err = out
            .try_clone()
            .map_err(|err| format!("could not write {}: {err}", log.display()))?;
        let mut command = Command::new(&exe);
        command
            .args(argv)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        let pid = skoopub_windows::spawn_detached(&mut command)?;
        Ok(format!(
            "started in the background (pid {pid}); its output is in {}",
            log.display()
        ))
    }

    /// A child process this step drives directly (pwsh, cmd, git).
    pub(crate) fn run(&self, program: &str, args: &[String]) -> Result<i32, String> {
        let label = args.iter().take(2).cloned().collect::<Vec<_>>().join(" ");
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("cannot run {program} {label}: {err}"))?;
        let out = child
            .stdout
            .take()
            .map(|s| forward(s, Arc::clone(&self.sink)));
        let err = child
            .stderr
            .take()
            .map(|s| forward(s, Arc::clone(&self.sink)));
        let limit = step_timeout();
        let status = match skoopub_core::progress::wait_or_timeout(&mut child, &label, limit)
            .map_err(|e| e.to_string())?
        {
            Some(status) => status,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{label} timed out after {}s (SKOOP_STEP_TIMEOUT)",
                    limit.unwrap_or_default().as_secs()
                ));
            }
        };
        if let Some(handle) = out {
            let _ = handle.join();
        }
        if let Some(handle) = err {
            let _ = handle.join();
        }
        Ok(status.code().unwrap_or(1))
    }

    /// An interactive step: the child owns the console, because a picker draws
    /// on stderr and reads stdin, and neither survives the log pipes.
    fn run_live(&self, program: &str, args: &[String]) -> Result<i32, String> {
        let label = args.iter().take(2).cloned().collect::<Vec<_>>().join(" ");
        match Command::new(program).args(args).status() {
            Ok(status) => Ok(status.code().unwrap_or(1)),
            Err(err) => Err(format!("cannot run {program} {label}: {err}")),
        }
    }
}

/// Mirror a child's stream into the console and the log, line by line. Both
/// newlines end a line: Scoop draws its download progress with carriage returns,
/// so splitting on `\n` alone would hold a whole progress bar back.
fn forward(stream: impl Read + Send + 'static, sink: Arc<Mutex<Sink>>) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut chunk = [0u8; 4096];
        let mut line: Vec<u8> = Vec::new();
        loop {
            let read = match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(count) => count,
            };
            for &byte in &chunk[..read] {
                if byte == b'\n' || byte == b'\r' {
                    if !line.is_empty() {
                        let text = String::from_utf8_lossy(&line).into_owned();
                        sink.lock().unwrap().child(&text);
                        line.clear();
                    }
                } else {
                    line.push(byte);
                }
            }
        }
        if !line.is_empty() {
            let text = String::from_utf8_lossy(&line).into_owned();
            sink.lock().unwrap().child(&text);
        }
    })
}

fn log_path(opts: &Options) -> Option<PathBuf> {
    if opts.no_log {
        return None;
    }
    if let Some(path) = &opts.log_path {
        return Some(path.clone());
    }
    let stamp = skoopub_windows::local_stamp();
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir);
    Some(base.join("skoop").join(format!("install-{stamp}.log")))
}

fn resolve_repo(opts: &Options) -> Option<PathBuf> {
    if let Some(dir) = &opts.repo {
        return Some(dir.clone());
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(current) = env::current_dir() {
        candidates.push(current);
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.to_path_buf());
        }
    }
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join("skoop"));
    }
    candidates
        .into_iter()
        .find(|dir| dir.join("manifests").join("phases.json").is_file())
}

pub fn install(args: &[String]) -> Result<ExitCode, String> {
    let Some(mut opts) = Options::parse(args)? else {
        return Ok(ExitCode::SUCCESS);
    };
    // `-DiagnoseStorage` prints the ranked table and returns before any install
    // work (and before the log is opened).
    if opts.diagnose_storage {
        let sink = Arc::new(Mutex::new(Sink::open(None)));
        let mut ctx = Ctx {
            opts,
            repo: PathBuf::new(),
            sink: Arc::clone(&sink),
        };
        sink.lock().unwrap().step("Reporting the storage selection");
        return match inline::run(Inline::StorageInit, &mut ctx) {
            Ok(detail) => {
                if !detail.is_empty() {
                    sink.lock().unwrap().detail(&detail);
                }
                Ok(ExitCode::SUCCESS)
            }
            Err(message) => {
                sink.lock().unwrap().detail(&format!("failed: {message}"));
                Ok(ExitCode::from(1))
            }
        };
    }

    let sink = Arc::new(Mutex::new(Sink::open(log_path(&opts))));
    let mode = if opts.menu && !opts.no_menu {
        inline::pick_mode(opts.no_gum, &sink)
    } else {
        Mode::Full
    };
    match mode {
        Mode::Quit => {
            sink.lock().unwrap().detail("Cancelled - nothing changed.");
            return Ok(ExitCode::SUCCESS);
        }
        Mode::Essentials => {
            opts.essentials_only = true;
            opts.skip_herdr_connect = true;
        }
        Mode::Configure => opts.skip_herdr_connect = true,
        Mode::Full | Mode::Herdr => {}
    }

    let repo = resolve_repo(&opts);
    if let Some(repo) = &repo {
        opts.repo = Some(repo.clone());
    }

    // A public PC often ships its own UniKey; installing the Scoop copy too
    // would leave two IMEs fighting over the same hotkeys.
    if !opts.force_unikey
        && !opts.exclude.iter().any(|app| app == "unikey")
        && skoopub_unikey::existing_install().is_some()
    {
        sink.lock()
            .unwrap()
            .detail("An existing UniKey install was found - not installing the Scoop copy");
        opts.exclude.push("unikey".to_string());
    }

    let phases = match &repo {
        Some(repo) => {
            let path = repo.join("manifests").join("phases.json");
            phase_names(&fs::read_to_string(&path).unwrap_or_default())
        }
        // A piped install has no checkout; `scoop phases` runs on the same
        // manifests embedded in the exe, so read the phase names from there.
        None => skoopub_scoop::embedded_phase_names(),
    };
    if phases.is_empty() && mode != Mode::Herdr {
        sink.lock()
            .unwrap()
            .detail("no phases found in manifests/phases.json");
        return Ok(ExitCode::from(1));
    }

    let store = StateStore::default();
    let mut state = store.load();
    let steps = if mode == Mode::Herdr {
        // Herdr mode is an explicit one-shot request: it always runs.
        herdr_steps(&opts)
    } else {
        let mut steps = build_steps(&opts, &state, &phases);
        record_steps(&mut steps);
        steps
    };

    sink.lock().unwrap().detail(&format!(
        "skoopub {} - {} steps, log {}",
        skoopub_core::VERSION,
        steps.len(),
        log_target_text(&opts)
    ));

    let mut ctx = Ctx {
        opts,
        repo: repo.unwrap_or_default(),
        sink: Arc::clone(&sink),
    };
    // An empty repo means a piped install with no checkout: `scoop phases` then
    // reads the manifests embedded in the exe.
    let manifests = if ctx.repo.as_os_str().is_empty() {
        PathBuf::new()
    } else {
        ctx.repo.join("manifests")
    };
    let mut failures: Vec<String> = Vec::new();
    let mut aborted: Option<String> = None;

    let mut skipped = 0;
    for step in &steps {
        if already_done(step, &state) {
            skipped += 1;
            continue;
        }
        sink.lock().unwrap().step(&step.title);
        let result = match &step.action {
            Action::Command { argv } if step.background => {
                ctx.background(argv, &step.id)
            }
            Action::Command { argv } if step.interactive => ctx.command_live(argv).map(|_| String::new()),
            Action::Command { argv } => ctx.command(argv).map(|_| String::new()),
            Action::Phases { from, stop_after } => {
                let argv = phases_argv(&manifests, &ctx.opts, from, stop_after.as_deref());
                ctx.command(&argv).map(|_| String::new())
            }
            Action::Inline(kind) => inline::run(*kind, &mut ctx),
        };
        match result {
            Ok(detail) => {
                if !detail.is_empty() {
                    sink.lock().unwrap().detail(&detail);
                }
                if !step.checkpoints.is_empty() {
                    for name in &step.checkpoints {
                        state.mark_completed(name.clone());
                    }
                    if let Err(err) = store.save(&state) {
                        sink.lock()
                            .unwrap()
                            .detail(&format!("could not save the checkpoint: {err}"));
                    }
                }
            }
            Err(message) => {
                sink.lock().unwrap().detail(&format!("failed: {message}"));
                if step.fatal {
                    aborted = Some(step.title.clone());
                    break;
                }
                failures.push(step.id.clone());
            }
        }
    }

    if skipped > 0 {
        sink.lock().unwrap().detail(&format!(
            "{skipped} step(s) already done - skipped; `skoopub state clear` runs them again"
        ));
    }

    summary(&sink, &ctx.opts, aborted.as_deref(), &failures);
    if aborted.is_some() || !failures.is_empty() {
        report_failure(&sink, &ctx.opts, aborted.as_deref(), &failures);
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

fn log_target_text(opts: &Options) -> String {
    match log_path(opts) {
        Some(path) => path.display().to_string(),
        None => "(no log file)".to_string(),
    }
}

/// Every failed step reaches the issue, not just the one that aborted the run:
/// a machine that dies in phase 1 also lost the failures of the steps before
/// it (mouse DPI, config deploys), and those are often the real cause.
fn reported_steps(aborted: Option<&str>, failures: &[String]) -> Vec<String> {
    let mut steps = failures.to_vec();
    if let Some(title) = aborted {
        if !steps.iter().any(|step| step == title) {
            steps.push(title.to_string());
        }
    }
    steps
}

/// File the failed steps as a GitHub issue, so a machine with no checkout can
/// be diagnosed from the issue instead of a screenshot. Never fatal: the install
/// still exits 1 with its own summary.
fn report_failure(
    sink: &Arc<Mutex<Sink>>,
    opts: &Options,
    aborted: Option<&str>,
    failures: &[String],
) {
    let wanted = match opts.report {
        ReportMode::Never => false,
        ReportMode::Always => true,
        ReportMode::Auto => skoopub_report::token_available(),
    };
    if !wanted {
        return;
    }
    let steps = reported_steps(aborted, failures);
    if steps.is_empty() {
        return;
    }
    let mode = if opts.essentials_only {
        "essentials"
    } else {
        "full"
    };
    let message = match skoopub_report::failure(&steps, log_path(opts).as_deref(), mode) {
        Ok(url) => format!("Filed a GitHub issue: {url}"),
        Err(err) => format!("Could not file a GitHub issue: {err}"),
    };
    sink.lock().unwrap().detail(&message);
}

fn summary(sink: &Arc<Mutex<Sink>>, opts: &Options, aborted: Option<&str>, failures: &[String]) {
    let mut sink = sink.lock().unwrap();
    println!();
    if let Some(title) = aborted {
        sink.detail(&format!(
            "Stopped: \"{title}\" failed and this step is fatal."
        ));
        sink.detail("Fix it, then re-run `skoopub install`; finished phases are checkpointed.");
        return;
    }
    if opts.essentials_only {
        sink.detail(
            "Essentials ready: PowerShell 7, Rio, Vicinae (Ctrl+Space), the Herdr TUI and Tailscale (signed in, backups restored).",
        );
        sink.detail("Run `skoopub install` later to install the remaining phases.");
        return;
    }
    for line in [
        "Done. Open a new PowerShell window, then try: z ..",
        "git push will use your gh login (no username prompt).",
        "Commits will be authored as Keios <git@taquangkhoi.com>.",
        "Vicinae starts at login; press Ctrl+Space to open the launcher.",
        "Rio font size / zoom is 16.",
        "UniKey: Unicode + VNI, Vietnamese on, no startup dialog, starts at login.",
        "Start Zed once to install its extensions (PowerShell, HTML, Dockerfile, Compose, TOML, Nix, SQL).",
        "Komorebi hotkeys are ready (see apps/komorebi/whkdrc).",
        "YASB status bar is configured; fill ~/.config/yasb/.env for weather/wallpapers.",
        "Type `n` in PowerShell or cmd to open Nushell.",
        "Starship is the prompt in new PowerShell and cmd windows.",
        "marimo uses dark mode (theme set in ~/.marimo.toml).",
        "Dark Mode is on for apps and the system.",
        "Skoop tray icon: right-click for \"Backup now\" or \"Backup + sign out\" (starts at login).",
    ] {
        println!("{line}");
        sink.write(line);
    }
    if !failures.is_empty() {
        println!();
        let line = format!(
            "These steps failed: {}. Re-run `skoopub install` to retry them.",
            failures.join(", ")
        );
        println!("{line}");
        sink.write(&line);
    }
}

/// The `NAME=value` lines `skoopub storage init` prints for the caller to apply
/// to its own environment (a child cannot change its parent).
pub(crate) fn storage_env(lines: &[String]) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for line in lines {
        if let Some(rest) = line.trim().strip_prefix("storage-env ") {
            if let Some((name, value)) = rest.split_once('=') {
                if !name.is_empty() {
                    values.insert(name.to_string(), value.to_string());
                }
            }
        }
    }
    values
}

/// `storage-mode=fresh|partial|reuse`, from the same output.
pub(crate) fn storage_mode(lines: &[String]) -> Option<String> {
    lines.iter().find_map(|line| {
        line.trim()
            .strip_prefix("storage-mode=")
            .map(|mode| mode.trim().to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phases() -> Vec<String> {
        [
            "core-terminal",
            "tailscale",
            "shell",
            "editors",
            "apps",
            "line",
        ]
        .iter()
        .map(|name| name.to_string())
        .collect()
    }

    fn opts() -> Options {
        Options {
            repo: Some(PathBuf::from("C:\\repo")),
            ..Options::default()
        }
    }

    fn ids(steps: &[InstallStep]) -> Vec<String> {
        steps.iter().map(|step| step.id.clone()).collect()
    }

    fn position(steps: &[InstallStep], id: &str) -> usize {
        ids(steps)
            .iter()
            .position(|name| name == id)
            .unwrap_or_else(|| panic!("no step `{id}` in {:?}", ids(steps)))
    }

    fn phases_step<'a>(steps: &'a [InstallStep], id: &str) -> &'a InstallStep {
        steps
            .iter()
            .find(|step| step.id == id)
            .unwrap_or_else(|| panic!("no step `{id}` in {:?}", ids(steps)))
    }

    fn stop_after(step: &InstallStep) -> Option<&str> {
        match &step.action {
            Action::Phases { stop_after, .. } => stop_after.as_deref(),
            other => panic!(
                "`{}` is not a phases step: {:?}",
                step.id,
                matches!(other, Action::Command { .. })
            ),
        }
    }

    fn from(step: &InstallStep) -> &str {
        match &step.action {
            Action::Phases { from, .. } => from.as_str(),
            _ => panic!("`{}` is not a phases step", step.id),
        }
    }

    #[test]
    fn help_lists_every_documented_option() {
        for flag in [
            "--essentials-only",
            "--force-install",
            "--skip-installed",
            "--exclude",
            "--throttle-limit",
            "--resume-from",
            "--storage-root",
            "--allow-game-drives",
            "--min-free-gb",
            "--migrate",
            "--partial-migrate",
            "--select-storage",
            "--diagnose-storage",
            "--no-gum",
            "--skip-repo-clones",
            "--skip-firefox-restore",
            "--skip-atuin-restore",
            "--skip-ssh-restore",
            "--force-firefox-restore",
            "--force-atuin-restore",
            "--force-unikey",
            "--skip-gh-login",
            "--skip-shutdown-hook",
            "--skip-wallpapers",
            "--no-wallpaper",
            "--wallpaper",
            "--no-mouse-dpi",
            "--mouse-dpi",
            "--no-taskbar-autohide",
            "--no-herdr",
            "--peer",
            "--herdr-peer",
            "--herdr-user",
            "--skip-herdr-connect",
            "--backup-user",
            "--no-pwsh",
            "--no-herdr-tab",
            "--menu",
            "--no-menu",
            "--log-path",
            "--no-log",
            "--help",
        ] {
            assert!(INSTALL_HELP.contains(flag), "{flag} missing from --help");
        }
    }

    #[test]
    fn option_parsing_maps_every_flag() {
        let args: Vec<String> = [
            "--essentials-only",
            "--force-install",
            "--exclude",
            "unikey",
            "--exclude",
            "line",
            "--throttle-limit",
            "1",
            "--resume-from",
            "shell",
            "--storage-root",
            "G:\\skoopub",
            "--allow-game-drives",
            "--min-free-gb",
            "50",
            "--partial-migrate",
            "--select-storage",
            "--no-gum",
            "--skip-repo-clones",
            "--skip-firefox-restore",
            "--skip-atuin-restore",
            "--skip-ssh-restore",
            "--force-firefox-restore",
            "--force-atuin-restore",
            "--force-unikey",
            "--skip-gh-login",
            "--skip-shutdown-hook",
            "--skip-wallpapers",
            "--no-wallpaper",
            "--wallpaper",
            "C:\\img\\a.png",
            "--no-mouse-dpi",
            "--mouse-dpi",
            "1600",
            "--no-taskbar-autohide",
            "--no-herdr",
            "--peer",
            "acer",
            "--herdr-peer",
            "--herdr-user",
            "keios",
            "--skip-herdr-connect",
            "--backup-user",
            "keios",
            "--no-pwsh",
            "--no-herdr-tab",
            "--menu",
            "--no-menu",
            "--repo",
            "C:\\repo",
            "--log-path",
            "C:\\log.txt",
            "--no-log",
        ]
        .iter()
        .map(|arg| arg.to_string())
        .collect();
        let opts = Options::parse(&args).unwrap().unwrap();
        assert!(opts.essentials_only && opts.force_install);
        assert_eq!(opts.exclude, vec!["unikey", "line"]);
        assert_eq!(opts.throttle_limit, Some(1));
        assert_eq!(opts.resume_from.as_deref(), Some("shell"));
        assert_eq!(opts.storage_root.as_deref(), Some("G:\\skoopub"));
        assert!(opts.allow_game_drives && opts.partial_migrate && opts.select_storage);
        assert_eq!(opts.min_free_gb, Some(50));
        assert!(opts.no_gum && opts.skip_repo_clones && opts.skip_firefox_restore);
        assert!(opts.skip_atuin_restore && opts.skip_ssh_restore && opts.force_firefox_restore);
        assert!(opts.force_atuin_restore && opts.force_unikey && opts.skip_gh_login);
        assert!(opts.skip_shutdown_hook && opts.skip_wallpapers && opts.no_wallpaper);
        assert!(opts.no_mouse_dpi && opts.no_autohide && opts.no_herdr && opts.herdr_peer);
        assert_eq!(opts.wallpaper.as_deref(), Some("C:\\img\\a.png"));
        assert_eq!(opts.mouse_dpi, 1600);
        assert_eq!(opts.peer.as_deref(), Some("acer"));
        assert_eq!(opts.herdr_user.as_deref(), Some("keios"));
        assert!(opts.skip_herdr_connect);
        assert_eq!(opts.backup_user.as_deref(), Some("keios"));
        assert!(opts.no_pwsh && opts.no_herdr_tab && opts.menu && opts.no_menu && opts.no_log);
        assert_eq!(opts.repo, Some(PathBuf::from("C:\\repo")));
        assert_eq!(opts.log_path, Some(PathBuf::from("C:\\log.txt")));

        // `--migrate` and `--diagnose-storage` are their own switches.
        let migrate = Options::parse(&["--migrate".into(), "--diagnose-storage".into()])
            .unwrap()
            .unwrap();
        assert!(migrate.migrate && migrate.diagnose_storage);
        assert!(!migrate.partial_migrate);
        // `--no-autohide` is the short spelling of `--no-taskbar-autohide`.
        assert!(
            Options::parse(&["--no-autohide".into()])
                .unwrap()
                .unwrap()
                .no_autohide
        );

        // Defaults: skip installed, 1200 DPI, no root-only, no forced storage mode.
        let defaults = Options::parse(&[]).unwrap().unwrap();
        assert!(defaults.skip_installed && !defaults.root_only);
        assert_eq!(defaults.mouse_dpi, 1200);
        assert!(!defaults.migrate && !defaults.partial_migrate && !defaults.diagnose_storage);
        // A failed run reports itself once a report token exists; both flags win.
        assert_eq!(defaults.report, ReportMode::Auto);
        assert_eq!(
            Options::parse(&["--report".into()]).unwrap().unwrap().report,
            ReportMode::Always
        );
        assert_eq!(
            Options::parse(&["--no-report".into()]).unwrap().unwrap().report,
            ReportMode::Never
        );
    }

    #[test]
    fn help_and_bad_usage() {
        assert!(Options::parse(&["--help".into()]).unwrap().is_none());
        assert!(Options::parse(&["nope".into()]).is_err());
        assert!(Options::parse(&["--exclude".into()]).is_err());
        assert!(Options::parse(&["--mouse-dpi".into(), "big".into()]).is_err());
        assert!(Options::parse(&["--throttle-limit".into()]).is_err());
        assert!(Options::parse(&["--min-free-gb".into(), "lots".into()]).is_err());
        // `--herdr-peer` is a switch: the machine comes from `--peer`.
        assert!(Options::parse(&["--peer".into()]).is_err());
    }

    #[test]
    fn steps_follow_the_flow_order() {
        let steps = build_steps(&opts(), &State::default(), &phases());
        let order = [
            "theme-dark",
            "shell-policy",
            "shell-hook",
            "mouse-install",
            "mouse-dpi",
            "task-manager",
            "activation",
            "storage",
            "scoop",
            "shims",
            "backup-user",
            "git-install",
            "phases-core",
            "rio",
            "herdr-in-rio",
            "phases-tailscale",
            "tailscale",
            "tailscale-signin",
            "tailscale-tag",
            "backup-restore",
            "ssh-restore",
            "repos-restore",
            "gh",
            "skoop-clone",
            "repos-clone",
            "phases-rest",
            "nodejs",
            "claude-code",
            "wrangler",
            "unikey",
            "default-browser",
            "herdr-remote",
            "rust-toolchain",
            "sharex",
            "git",
            "zed",
            "komorebi-apply",
            "komorebi-pin",
            "taskbar-autohide",
            "yasb",
            "desktop",
            "wallpaper",
            "nushell",
            "nushell-autorun",
            "starship",
            "marimo",
            "opencode-plugin",
            "moshi",
            "shutdown-hook",
            "tray",
            "librescoll",
            "repos-report",
            "tailscale-tray",
            "sharex-tray",
        ];
        let mut previous = 0;
        for id in order {
            let at = position(&steps, id);
            assert!(at >= previous, "`{id}` is out of order");
            previous = at;
        }
    }

    #[test]
    fn the_default_browser_step_never_holds_the_run() {
        let steps = build_steps(&opts(), &State::default(), &phases());
        let detached: Vec<&str> = steps
            .iter()
            .filter(|step| step.background)
            .map(|step| step.id.as_str())
            .collect();
        // The Settings UI can sit there for a minute; the flow must not wait.
        assert_eq!(detached, vec!["default-browser"]);
    }

    #[test]
    fn only_the_three_throwing_steps_are_fatal() {
        let steps = build_steps(&opts(), &State::default(), &phases());
        let fatal: Vec<&str> = steps
            .iter()
            .filter(|step| step.fatal)
            .map(|step| step.id.as_str())
            .collect();
        assert_eq!(
            fatal,
            vec!["phases-core", "tailscale-tag", "backup-restore"]
        );
    }

    #[test]
    fn phase_steps_stop_at_core_terminal_and_tailscale() {
        let steps = build_steps(&opts(), &State::default(), &phases());
        let core = phases_step(&steps, "phases-core");
        assert_eq!(from(core), "core-terminal");
        assert_eq!(stop_after(core), Some("core-terminal"));
        assert_eq!(core.checkpoints, vec!["core-terminal"]);
        let tail = phases_step(&steps, "phases-tailscale");
        assert_eq!(from(tail), "tailscale");
        assert_eq!(stop_after(tail), Some("tailscale"));
        assert!(tail.checkpoints.is_empty(), "marked after the callback");
        let rest = phases_step(&steps, "phases-rest");
        assert_eq!(from(rest), "shell");
        assert_eq!(stop_after(rest), None);
        assert_eq!(rest.checkpoints, vec!["shell", "editors", "apps", "line"]);
        // The callback's last step carries the tailscale checkpoint.
        let clone = phases_step(&steps, "repos-clone");
        assert_eq!(clone.checkpoints, vec!["tailscale"]);
    }

    #[test]
    fn essentials_stops_after_the_tailscale_callback() {
        let mut options = opts();
        options.essentials_only = true;
        let steps = build_steps(&options, &State::default(), &phases());
        let all = ids(&steps);
        assert!(all.contains(&"phases-tailscale".to_string()));
        assert!(all.contains(&"backup-restore".to_string()));
        for absent in [
            "phases-rest",
            "nodejs",
            "claude-code",
            "unikey",
            "wallpaper",
            "tray",
            "librescoll",
            "repos-report",
            "sharex-tray",
        ] {
            assert!(
                !all.contains(&absent.to_string()),
                "`{absent}` ran in essentials mode"
            );
        }
        // The phase list stops at the tailscale callback: the repo clone step is
        // the last thing before the summary.
        assert_eq!(all.last().map(String::as_str), Some("repos-clone"));
    }

    #[test]
    fn every_step_records_itself_so_a_rerun_skips_it() {
        let mut steps = build_steps(&opts(), &State::default(), &phases());
        record_steps(&mut steps);
        for step in &steps {
            if ALWAYS_RUN.contains(&step.id.as_str()) {
                assert!(step.checkpoints.is_empty(), "`{}` must run every time", step.id);
                continue;
            }
            assert!(
                !step.checkpoints.is_empty(),
                "`{}` records nothing, so a re-run repeats it",
                step.id
            );
        }
        // A plain step records its own id; a phase step keeps its phase names.
        assert_eq!(
            phases_step(&steps, "theme-dark").checkpoints,
            vec!["theme-dark"]
        );
        assert_eq!(
            phases_step(&steps, "phases-core").checkpoints,
            vec!["core-terminal"]
        );
    }

    #[test]
    fn every_failed_step_reaches_the_report() {
        // A non-fatal failure before the abort must not be dropped.
        let failures = vec!["Setting Logitech mouse DPI to 1200".to_string()];
        assert_eq!(
            reported_steps(Some("Installing phase 1"), &failures),
            vec![
                "Setting Logitech mouse DPI to 1200".to_string(),
                "Installing phase 1".to_string()
            ]
        );
        // The aborting step is not listed twice when it was also collected.
        let failures = vec!["Installing phase 1".to_string()];
        assert_eq!(
            reported_steps(Some("Installing phase 1"), &failures),
            vec!["Installing phase 1".to_string()]
        );
        assert!(reported_steps(None, &[]).is_empty());
        assert_eq!(
            reported_steps(None, &["apps".to_string(), "line".to_string()]),
            vec!["apps".to_string(), "line".to_string()]
        );
    }

    fn a_step_is_skipped_once_its_checkpoint_is_completed() {
        let mut steps = build_steps(&opts(), &State::default(), &phases());
        record_steps(&mut steps);
        let mut state = State::default();
        assert!(!already_done(phases_step(&steps, "theme-dark"), &state));
        state.mark_completed("theme-dark");
        assert!(already_done(phases_step(&steps, "theme-dark"), &state));
        // A per-session action is never skipped, even when recorded.
        state.mark_completed("wallpaper");
        assert!(!already_done(phases_step(&steps, "wallpaper"), &state));
    }

    #[test]
    fn checkpointed_phases_are_skipped() {
        let mut state = State::default();
        state.mark_completed("core-terminal");
        let steps = build_steps(&opts(), &state, &phases());
        let all = ids(&steps);
        assert!(!all.contains(&"phases-core".to_string()));
        assert!(
            !all.contains(&"rio".to_string()),
            "the phase-1 callback is skipped too"
        );
        assert_eq!(from(phases_step(&steps, "phases-tailscale")), "tailscale");

        state.mark_completed("tailscale");
        let steps = build_steps(&opts(), &state, &phases());
        assert_eq!(from(phases_step(&steps, "phases-rest")), "shell");
        assert!(!ids(&steps).contains(&"backup-restore".to_string()));

        for phase in &phases() {
            state.mark_completed(phase.clone());
        }
        let steps = build_steps(&opts(), &state, &phases());
        assert!(steps
            .iter()
            .all(|step| !matches!(step.action, Action::Phases { .. })));
        assert!(
            ids(&steps).contains(&"unikey".to_string()),
            "the config steps still run"
        );
    }

    #[test]
    fn resume_from_overrides_the_checkpoints() {
        let mut state = State::default();
        state.mark_completed("core-terminal");
        let mut options = opts();
        options.resume_from = Some("tailscale".into());
        let steps = build_steps(&options, &state, &phases());
        assert!(!ids(&steps).contains(&"phases-core".to_string()));
        assert_eq!(from(phases_step(&steps, "phases-tailscale")), "tailscale");

        // Resuming after the tailscale phase skips it and its callback.
        options.resume_from = Some("editors".into());
        let steps = build_steps(&options, &state, &phases());
        assert!(!ids(&steps).contains(&"phases-tailscale".to_string()));
        assert!(!ids(&steps).contains(&"backup-restore".to_string()));
        assert_eq!(from(phases_step(&steps, "phases-rest")), "editors");
    }

    #[test]
    fn phases_argv_carries_the_options() {
        let mut options = opts();
        options.exclude = vec!["unikey".into()];
        options.throttle_limit = Some(2);
        let argv = phases_argv(
            Path::new("C:\\repo\\manifests"),
            &options,
            "shell",
            Some("tailscale"),
        );
        assert_eq!(argv[0], "scoop");
        assert_eq!(argv[1], "phases");
        assert!(argv.contains(&"--skip-installed".to_string()));
        assert!(!argv.contains(&"--force-install".to_string()));
        assert_eq!(argv.iter().filter(|arg| *arg == "--exclude").count(), 1);
        assert!(argv.contains(&"unikey".to_string()));
        assert_eq!(argv.last().map(String::as_str), Some("tailscale"));
        assert!(argv.contains(&"--stop-after".to_string()));

        options.force_install = true;
        options.root_only = true;
        let argv = phases_argv(Path::new("m"), &options, "shell", None);
        assert!(argv.contains(&"--force-install".to_string()));
        assert!(!argv.contains(&"--skip-installed".to_string()));
        // A forced install ignores the fresh-root restriction.
        assert!(!argv.contains(&"--root-only".to_string()));

        options.force_install = false;
        let argv = phases_argv(Path::new("m"), &options, "shell", None);
        assert!(argv.contains(&"--root-only".to_string()));
        assert!(!argv.contains(&"--stop-after".to_string()));

        // A piped install has no checkout: no `--dir`, so `scoop phases` uses
        // the manifests embedded in the exe.
        let argv = phases_argv(Path::new(""), &options, "shell", None);
        assert!(!argv.contains(&"--dir".to_string()));
        assert_eq!(argv[0], "scoop");
        assert_eq!(argv[1], "phases");
    }

    #[test]
    fn restore_argv_follows_the_restore_options() {
        let mut options = opts();
        options.backup_user = Some("keios".into());
        let argv = restore_argv(&options, true);
        let joined = argv.join(" ");
        assert!(joined.starts_with("backup restore --app"));
        assert!(joined.contains("--app opencode --app vicinae --app pear --fail-on opencode"));
        assert!(joined.contains("--app firefox --fail-on firefox"));
        assert!(joined.contains("--app atuin"));
        assert!(joined.ends_with("--user keios"));

        options.skip_firefox_restore = true;
        options.skip_atuin_restore = true;
        options.force_firefox_restore = true;
        let argv = restore_argv(&options, true);
        let joined = argv.join(" ");
        assert!(!joined.contains("firefox"));
        assert!(!joined.contains("atuin"));
        assert!(!joined.contains("--force"));
    }

    #[test]
    fn herdr_args_ask_for_the_picker_only_when_asked() {
        let mut options = opts();
        assert_eq!(herdr_args(&options), vec!["herdr", "setup-ssh"]);
        options.peer = Some("acer".into());
        options.herdr_user = Some("keios".into());
        options.herdr_peer = true;
        assert_eq!(
            herdr_args(&options),
            vec![
                "herdr",
                "setup-ssh",
                "--peer",
                "acer",
                "--user",
                "keios",
                "--force"
            ]
        );
        // `--herdr-peer` alone opens the picker without naming a machine.
        options.peer = None;
        assert_eq!(
            herdr_args(&options),
            vec!["herdr", "setup-ssh", "--user", "keios", "--force"]
        );
    }

    #[test]
    fn storage_argv_carries_the_storage_options() {
        let mut options = opts();
        assert_eq!(storage_argv(&options), vec!["storage", "init"]);
        options.storage_root = Some("G:\\skoopub".into());
        options.allow_game_drives = true;
        options.min_free_gb = Some(50);
        options.migrate = true;
        options.diagnose_storage = true;
        assert_eq!(
            storage_argv(&options),
            vec![
                "storage",
                "init",
                "--root",
                "G:\\skoopub",
                "--allow-game-drives",
                "--min-free-gb",
                "50",
                "--migrate",
                "--diagnose",
            ]
        );
        // `--migrate` wins over `--partial-migrate`, as in Initialize-SkoopStorage.
        options.migrate = false;
        options.partial_migrate = true;
        assert!(storage_argv(&options).contains(&"--partial-migrate".to_string()));
    }

    #[test]
    fn inline_steps_replace_the_powershell_only_pieces() {
        let steps = build_steps(&opts(), &State::default(), &phases());
        let inline_ids: Vec<&str> = steps
            .iter()
            .filter(|step| matches!(step.action, Action::Inline(_)))
            .map(|step| step.id.as_str())
            .collect();
        for id in [
            "task-manager",
            "activation",
            "storage",
            "scoop",
            "shims",
            "backup-user",
            "git-install",
            "herdr-in-rio",
            "ssh-restore",
            "repos-restore",
            "skoop-clone",
            "rust-toolchain",
            "nushell-autorun",
            "opencode-plugin",
            "moshi",
            "wrangler",
            "sharex-tray",
        ] {
            assert!(inline_ids.contains(&id), "`{id}` is not an inline step");
        }
    }

    #[test]
    fn the_herdr_picker_steps_run_on_the_console() {
        let steps = build_steps(&opts(), &State::default(), &phases());
        let live = |id: &str| {
            steps
                .iter()
                .find(|step| step.id == id)
                .map(|step| step.interactive)
        };
        // A picker only works with the real console, never through the log pipes.
        assert_eq!(live("tailscale-tag"), Some(true));
        assert_eq!(live("tailscale-tag-again"), Some(true));
        assert_eq!(live("herdr-remote"), Some(true));
        // The QR is also drawn on the console.
        assert_eq!(live("tailscale-signin"), Some(true));
        assert_eq!(live("tailscale"), Some(false));
    }

    #[test]
    fn the_gh_login_needs_the_console_or_it_is_skipped() {
        let steps = build_steps(&opts(), &State::default(), &phases());
        let gh = steps
            .iter()
            .find(|step| step.id == "gh")
            .expect("the gh step");
        if std::io::stdin().is_terminal() {
            // `gh auth login` prints a device code and reads the answer.
            assert!(gh.interactive);
        } else {
            assert!(matches!(
                &gh.action,
                Action::Command { argv } if argv == &["gh", "setup", "--skip-login"]
            ));
        }
    }

    #[test]
    fn option_gates_remove_exactly_their_step() {
        let mut options = opts();
        options.skip_gh_login = true;
        options.skip_herdr_connect = true;
        options.no_autohide = true;
        options.skip_wallpapers = true;
        options.no_wallpaper = true;
        options.force_unikey = true;
        options.select_storage = true;
        let steps = build_steps(&options, &State::default(), &phases());
        let all = ids(&steps);
        for absent in ["gh", "herdr-remote", "taskbar-autohide", "wallpaper"] {
            assert!(
                !all.contains(&absent.to_string()),
                "`{absent}` should be skipped"
            );
        }
        // `--skip-herdr-connect` keeps the Rio/Herdr launch; `--no-herdr` stops it.
        assert!(all.contains(&"herdr-in-rio".to_string()));
        assert!(all.contains(&"storage-select".to_string()));
        assert!(position(&steps, "storage-select") < position(&steps, "storage"));
        assert!(matches!(
            steps.iter().find(|step| step.id == "unikey").map(|step| &step.action),
            Some(Action::Command { argv }) if argv == &["unikey", "--force"]
        ));
        assert!(matches!(
            steps.iter().find(|step| step.id == "yasb").map(|step| &step.action),
            Some(Action::Command { argv }) if argv.last().map(String::as_str) == Some("--no-wallpapers")
        ));

        let mut options = opts();
        options.no_herdr = true;
        let steps = build_steps(&options, &State::default(), &phases());
        assert!(!ids(&steps).contains(&"herdr-in-rio".to_string()));
        assert!(!ids(&steps).contains(&"herdr-remote".to_string()));
    }

    #[test]
    fn the_shutdown_hook_runs_the_native_command() {
        let mut options = opts();
        options.backup_user = Some("keios".into());
        let steps = build_steps(&options, &State::default(), &phases());
        assert!(matches!(
            steps.iter().find(|step| step.id == "shutdown-hook").map(|step| &step.action),
            Some(Action::Command { argv })
                if argv == &["backup", "shutdown-hook", "--user", "keios"]
        ));

        options.skip_shutdown_hook = true;
        let steps = build_steps(&options, &State::default(), &phases());
        assert!(!ids(&steps).contains(&"shutdown-hook".to_string()));
    }

    #[test]
    fn storage_output_is_applied_to_this_process() {
        let lines: Vec<String> = [
            "==> choosing the storage root",
            "storage-mode=partial",
            "storage-env SCOOP=G:\\skoopub\\scoop",
            "storage-env CARGO_HOME=G:\\skoopub\\cargo",
            "  root      G:\\skoopub",
        ]
        .iter()
        .map(|line| line.to_string())
        .collect();
        assert_eq!(storage_mode(&lines).as_deref(), Some("partial"));
        let env = storage_env(&lines);
        assert_eq!(
            env.get("SCOOP").map(String::as_str),
            Some("G:\\skoopub\\scoop")
        );
        assert_eq!(
            env.get("CARGO_HOME").map(String::as_str),
            Some("G:\\skoopub\\cargo")
        );
        assert_eq!(env.len(), 2);
    }

    #[test]
    fn the_step_timeout_is_opt_in_and_parsed_in_seconds() {
        // Unset is read as an empty value, which means no limit, like `0`.
        for text in ["", "0", "abc", "-5", "  "] {
            assert_eq!(
                parse_step_timeout(text),
                None,
                "`{text}` must mean no limit"
            );
        }
        assert_eq!(parse_step_timeout("30"), Some(Duration::from_secs(30)));
        assert_eq!(parse_step_timeout(" 45 "), Some(Duration::from_secs(45)));
    }

    #[test]
    fn log_lines_keep_the_installer_shape() {
        assert_eq!(
            step_line("Turning on Dark Mode"),
            "==> Turning on Dark Mode"
        );
        assert_eq!(
            detail_line("shims: C:\\scoop\\shims"),
            "    shims: C:\\scoop\\shims"
        );
        let path = log_path(&Options::default()).unwrap();
        assert!(path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("install-"));
        assert_eq!(path.extension().unwrap(), "log");
        assert!(log_path(&Options {
            no_log: true,
            ..Options::default()
        })
        .is_none());
    }
}
