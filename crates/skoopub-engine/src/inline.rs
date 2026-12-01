//! The steps of `core/setup/flow.ps1` that still have no native command: the
//! Task Manager policy, the read-only activation check, the storage picker, the
//! Scoop bootstrap, the shim PATH, the backup-user cache, the Herdr/Rio launch,
//! the cmd AutoRun entry, the OpenCode plugin and the two tray-shortcut launches.
//!
//! Each function either returns a one-line detail for the log or an error the
//! caller reports and continues from (every one of these steps is non-fatal in
//! `flow.ps1`; the fatal ones are phase 1, the Tailscale tag and the restore).

use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use skoopub_core::{find_program, path_dirs, scoop_roots};
use skoopub_windows::licensing;
use skoopub_windows::processes_named;
use skoopub_windows::registry::{
    command_processor_autorun, reg_get_string, reg_set_dword, reg_set_expand_string,
    set_command_processor_autorun,
};
use skoopub_windows::system::is_elevated;
use skoopub_windows::volumes::{logical_volumes, VolumeInfo};

use crate::install::{storage_argv, storage_env, storage_mode, Ctx, Mode, Sink};

const PLUGIN: &str = "@dietrichgebert/ponytail";
const HERDR_MARKERS: [&str; 6] = [
    "HERDR_ENV",
    "HERDR_PANE_ID",
    "HERDR_TAB_ID",
    "HERDR_WORKSPACE_ID",
    "HERDR_SOCKET_PATH",
    "HERDR_BIN_PATH",
];

/// The five menu entries of `core/setup/menu.ps1`, in its order.
const MENU_ITEMS: [(&str, &str); 5] = [
    ("full", "Full setup + connect Herdr"),
    (
        "essentials",
        "Essentials only (pwsh, Rio, Vicinae, Herdr, Tailscale)",
    ),
    ("configure", "Configure only (skip Herdr)"),
    ("herdr", "Connect Herdr only"),
    ("quit", "Quit"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Inline {
    TaskManagerPolicy,
    ActivationStatus,
    SelectStorage,
    StorageInit,
    ScoopEnsure,
    ShimPath,
    BackupUser,
    GitIfMissing,
    HerdrPresent,
    HerdrInRio,
    SshRestore,
    ReposListRestore,
    SkoopClone,
    RustToolchain,
    NushellAutorun,
    OpenCodePlugin,
    Moshi,
    Wrangler,
    ShutdownHook,
    ScoopAppsSharex,
}

pub(crate) fn run(kind: Inline, ctx: &mut Ctx) -> Result<String, String> {
    match kind {
        Inline::TaskManagerPolicy => task_manager_policy(),
        Inline::ActivationStatus => Ok(match licensing::activation_status() {
            Some(code) => licensing::status_note(i64::from(code)).to_string(),
            None => "Could not determine Windows activation status (non-fatal)".to_string(),
        }),
        Inline::SelectStorage => select_storage(ctx),
        Inline::StorageInit => storage_init(ctx),
        Inline::ScoopEnsure => scoop_ensure(ctx),
        Inline::ShimPath => shim_path(),
        Inline::BackupUser => backup_user_cache(ctx),
        Inline::GitIfMissing => git_if_missing(ctx),
        Inline::HerdrPresent => Ok(match find_program("herdr", &path_dirs()) {
            Some(path) => format!("Herdr TUI ready ({})", path.display()),
            None => {
                "herdr not found in PATH or the Scoop shims - check the phase 1 install".to_string()
            }
        }),
        Inline::HerdrInRio => herdr_in_rio(ctx),
        Inline::SshRestore => ssh_restore(ctx),
        Inline::ReposListRestore => repos_list_restore(ctx),
        Inline::SkoopClone => skoop_clone(ctx),
        Inline::RustToolchain => rust_toolchain(ctx),
        Inline::NushellAutorun => nushell_autorun(ctx),
        Inline::OpenCodePlugin => opencode_plugin(ctx),
        Inline::Moshi => moshi(ctx),
        Inline::Wrangler => wrangler(ctx),
        Inline::ShutdownHook => shutdown_hook(ctx),
        Inline::ScoopAppsSharex => start_sharex(),
    }
}

// --- Task Manager policy ---------------------------------------------------

const POLICY_SYSTEM: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System";

/// `Enable-TaskManager`: clear `DisableTaskMgr` for this user, and for the
/// machine only when this shell is already elevated (never require admin).
fn task_manager_policy() -> Result<String, String> {
    let hkcu = format!("HKCU\\{POLICY_SYSTEM}");
    reg_set_dword(&hkcu, "DisableTaskMgr", 0)
        .map_err(|err| format!("could not clear the Task Manager policy: {err}"))?;
    let mut note = format!("DisableTaskMgr=0 at {hkcu}");
    if is_elevated() {
        let hklm = format!("HKLM\\{POLICY_SYSTEM}");
        reg_set_dword(&hklm, "DisableTaskMgr", 0)
            .map_err(|err| format!("could not clear the machine policy: {err}"))?;
        note.push_str(&format!(" and {hklm}"));
    } else {
        note.push_str(" (not elevated - HKCU only)");
    }
    Ok(note)
}

// --- the menu and the storage picker ---------------------------------------

/// `choose --header <header> <labels...>`: gum draws on stderr and writes only
/// the answer to stdout, so stdout is captured and stderr is left on the
/// console (see the `gum pickers` note in the root `AGENTS.md`).
pub(crate) fn gum_args(header: &str, labels: &[String]) -> Vec<String> {
    let mut args = vec![
        "choose".to_string(),
        "--header".to_string(),
        header.to_string(),
    ];
    args.extend(labels.iter().cloned());
    args
}

pub(crate) fn strip_ansi(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for escape in chars.by_ref() {
                    if escape.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn match_label(output: &str, labels: &[String]) -> Option<usize> {
    for line in output.lines() {
        let clean = strip_ansi(line).trim().to_string();
        if let Some(index) = labels.iter().position(|label| label == &clean) {
            return Some(index);
        }
    }
    None
}

pub(crate) fn parse_number(answer: &str, len: usize) -> Option<usize> {
    let text = answer.trim();
    if text.is_empty() {
        return None;
    }
    text.parse::<usize>()
        .ok()
        .filter(|value| *value >= 1 && *value <= len)
        .map(|value| value - 1)
}

/// gum when it is installed, the numbered prompt otherwise. `None` means no
/// choice was made (empty answer, non-interactive shell, bad number).
fn choose(labels: &[String], header: &str, no_gum: bool) -> Option<usize> {
    if !io::stdin().is_terminal() {
        return None;
    }
    let gum_allowed = !no_gum && env::var("SKOOP_NO_GUM").as_deref() != Ok("1");
    if gum_allowed {
        if let Some(gum) = find_program("gum", &path_dirs()) {
            println!("Choose {header}:");
            let mut command = Command::new(gum);
            command
                .args(gum_args(header, labels))
                .stderr(Stdio::inherit());
            if let Ok(output) = command.output() {
                if output.status.success() {
                    if let Some(index) =
                        match_label(&String::from_utf8_lossy(&output.stdout), labels)
                    {
                        return Some(index);
                    }
                }
            }
            println!("    gum did not return a choice - using the numbered prompt");
        }
    }
    println!("Choose {header} (install gum for a nicer menu):");
    for (index, label) in labels.iter().enumerate() {
        println!("  [{}] {label}", index + 1);
    }
    print!("Number (Enter = default): ");
    io::stdout().flush().ok();
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer).is_err() {
        return None;
    }
    parse_number(&answer, labels.len())
}

/// The `--menu` picker; `Full` on an empty answer or without a terminal.
pub(crate) fn pick_mode(no_gum: bool, sink: &Arc<Mutex<Sink>>) -> Mode {
    let labels: Vec<String> = MENU_ITEMS
        .iter()
        .map(|(_, label)| (*label).to_string())
        .collect();
    if !io::stdin().is_terminal() {
        sink.lock()
            .unwrap()
            .detail("Non-interactive shell - running the full setup (omit --menu next time)");
        return Mode::Full;
    }
    match choose(&labels, "skoop setup", no_gum) {
        Some(index) => match MENU_ITEMS[index].0 {
            "essentials" => Mode::Essentials,
            "configure" => Mode::Configure,
            "herdr" => Mode::Herdr,
            "quit" => Mode::Quit,
            _ => Mode::Full,
        },
        None => Mode::Full,
    }
}

fn volume_label(volume: &VolumeInfo) -> String {
    let free = volume.free_bytes / 1_000_000_000;
    let name = if volume.label.is_empty() {
        String::new()
    } else {
        format!("  ({})", volume.label)
    };
    format!("{}{name}  {free} GB free", volume.path.display())
}

fn select_storage(ctx: &mut Ctx) -> Result<String, String> {
    let volumes: Vec<VolumeInfo> = logical_volumes()
        .into_iter()
        .filter(|volume| {
            volume.fixed && volume.ntfs && volume.healthy && volume.online && volume.free_bytes > 0
        })
        .collect();
    if volumes.is_empty() {
        return Err("no fixed NTFS volume to install Scoop on".to_string());
    }
    if !io::stdin().is_terminal() {
        return Ok("non-interactive shell - letting `storage init` score the drive".to_string());
    }
    let labels: Vec<String> = volumes.iter().map(volume_label).collect();
    let index = choose(&labels, "Scoop drive", ctx.opts.no_gum).unwrap_or(0);
    let root = volumes[index].path.join("skoopub");
    ctx.opts.storage_root = Some(root.display().to_string());
    Ok(format!("storage root: {}", root.display()))
}

fn storage_init(ctx: &mut Ctx) -> Result<String, String> {
    let argv = storage_argv(&ctx.opts);
    let (lines, code) = ctx.capture(&argv)?;
    // The child cannot change this process's environment, so the caller applies
    // the `storage-env NAME=value` lines itself - even on exit 1, which keeps
    // whatever root it already resolved.
    for (name, value) in storage_env(&lines) {
        env::set_var(name, value);
    }
    if matches!(storage_mode(&lines).as_deref(), Some("fresh" | "partial")) {
        ctx.opts.root_only = true;
    }
    if code != 0 {
        return Err(format!("skoopub storage init exited {code}"));
    }
    Ok(match storage_mode(&lines) {
        Some(mode) => format!("storage mode: {mode}"),
        None => String::new(),
    })
}

// --- Scoop bootstrap and the shim PATH -------------------------------------

/// The root whose `shims\scoop.cmd` exists, so an installed Scoop is found
/// exactly as `Find-ScoopShims` does.
fn scoop_shims() -> Option<PathBuf> {
    scoop_roots()
        .into_iter()
        .map(|root| root.join("shims"))
        .find(|shims| shims.join("scoop.cmd").is_file())
}

fn shell_program() -> String {
    find_program("pwsh", &path_dirs())
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "powershell.exe".to_string())
}

fn scoop_ensure(ctx: &Ctx) -> Result<String, String> {
    if let Some(shims) = scoop_shims() {
        return Ok(format!("Scoop already installed ({})", shims.display()));
    }
    let body = skoopub_windows::http_get("https://get.scoop.sh")?;
    let script = env::temp_dir().join("install-scoop.ps1");
    fs::write(&script, body).map_err(|err| format!("cannot write {}: {err}", script.display()))?;
    let mut args = vec![
        "-NoProfile".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-File".to_string(),
        script.display().to_string(),
    ];
    if let Some(dir) = env::var_os("SCOOP") {
        args.push("-ScoopDir".to_string());
        args.push(PathBuf::from(dir).display().to_string());
    }
    if let Some(dir) = env::var_os("SCOOP_GLOBAL") {
        args.push("-ScoopGlobalDir".to_string());
        args.push(PathBuf::from(dir).display().to_string());
    }
    if is_elevated() {
        args.push("-RunAsAdmin".to_string());
    }
    let code = ctx.run(&shell_program(), &args)?;
    if code != 0 {
        return Err(format!("the Scoop installer exited {code}"));
    }
    match scoop_shims() {
        Some(shims) => Ok(format!("Scoop installed ({})", shims.display())),
        None => Err("Scoop installed but its shims directory was not found".to_string()),
    }
}

fn shim_path() -> Result<String, String> {
    let shims = scoop_shims().ok_or("the Scoop shims directory was not found")?;
    if env::var_os("SCOOP").is_none() {
        if let Some(root) = shims.parent() {
            env::set_var("SCOOP", root);
        }
    }
    let mut entries = vec![shims.clone()];
    entries.extend(path_dirs());
    let joined = env::join_paths(entries).map_err(|err| format!("bad PATH: {err}"))?;
    env::set_var("PATH", joined);
    let mut detail = format!("shims: {}", shims.display());
    match cli_on_path() {
        Ok(line) => detail.push_str(&format!("; {line}")),
        Err(err) => detail.push_str(&format!("; skoopub on PATH failed (non-fatal): {err}")),
    }
    Ok(detail)
}

/// `skoopub` itself: the exe lives in `%LOCALAPPDATA%\skoopub\bin`, which is not
/// on PATH until we put it there, so a plain `skoopub ...` works in a new shell.
fn cli_on_path() -> Result<String, String> {
    let Some(bin) = env::var_os("LOCALAPPDATA")
        .map(|dir| PathBuf::from(dir).join("skoopub").join("bin"))
    else {
        return Ok("LOCALAPPDATA is not set - skoopub is not on PATH".to_string());
    };
    let dir = bin.display().to_string();
    if !bin.join("skoopub.exe").is_file() {
        return Ok(format!("{dir} has no skoopub.exe - PATH left alone"));
    }
    if !path_dirs().iter().any(|entry| entry == &bin) {
        let mut entries = vec![bin.clone()];
        entries.extend(path_dirs());
        let joined = env::join_paths(entries).map_err(|err| format!("bad PATH: {err}"))?;
        env::set_var("PATH", joined);
    }
    const KEY: &str = "HKCU\\Environment";
    let current = reg_get_string(KEY, "Path").unwrap_or_default();
    match path_with_entry(&current, &dir) {
        Some(next) => {
            reg_set_expand_string(KEY, "Path", &next)?;
            let _ = skoopub_windows::system::broadcast_setting_change("Environment");
            Ok(format!("added {dir} to the user PATH"))
        }
        None => Ok(format!("skoopub is already on PATH ({dir})")),
    }
}

/// Append `dir` to a `;`-separated PATH value unless an entry already names it.
/// `None` means the value is unchanged.
fn path_with_entry(current: &str, dir: &str) -> Option<String> {
    if current
        .split(';')
        .any(|entry| entry.trim().eq_ignore_ascii_case(dir))
    {
        return None;
    }
    let mut next = current.trim_end_matches(';').to_string();
    if !next.is_empty() {
        next.push(';');
    }
    next.push_str(dir);
    Some(next)
}

fn backup_user_cache(ctx: &Ctx) -> Result<String, String> {
    let Some(name) = ctx
        .opts
        .backup_user
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    else {
        return Ok("no --backup-user given - the cached SSH user is unchanged".to_string());
    };
    let dir = ctx
        .local_app_data()
        .ok_or("LOCALAPPDATA is not set")?
        .join("skoop");
    fs::create_dir_all(&dir).map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    fs::write(dir.join("backup-user"), name)
        .map_err(|err| format!("cannot cache the SSH user: {err}"))?;
    Ok(format!("cached SSH user for acer-ubuntu: {name}"))
}

fn git_if_missing(ctx: &Ctx) -> Result<String, String> {
    if find_program("git", &path_dirs()).is_some() {
        return Ok("git is on PATH".to_string());
    }
    ctx.command(&["scoop".into(), "install".into(), "git".into()])?;
    Ok("git installed with Scoop".to_string())
}

// --- Rio with Herdr inside -------------------------------------------------

/// `rio -w <repos> -e <pwsh> -NoLogo -NoExit -Command herdr`: the `-e` command
/// must stay last, and Herdr runs through pwsh so the repo profile loads.
pub(crate) fn rio_args(repos_dir: &str, pwsh: &str) -> Vec<String> {
    [
        "-w", repos_dir, "-e", pwsh, "-NoLogo", "-NoExit", "-Command", "herdr",
    ]
    .iter()
    .map(|arg| (*arg).to_string())
    .collect()
}

fn herdr_in_rio(ctx: &Ctx) -> Result<String, String> {
    if ctx.opts.no_herdr {
        return Ok("Herdr auto-launch disabled (--no-herdr)".to_string());
    }
    if !io::stdin().is_terminal() {
        return Ok("non-interactive shell - skipping the Rio/Herdr launch".to_string());
    }
    if env::var("HERDR_ENV").as_deref() == Ok("1") {
        // Running from inside a Herdr pane: a nested client aborts with the
        // inception message.
        return Ok("running inside Herdr - skipping the nested Rio/Herdr launch".to_string());
    }
    if !processes_named("rio.exe").is_empty() {
        return Ok("Rio is already open - skipping the auto-launch".to_string());
    }
    let (Some(rio), Some(pwsh)) = (
        find_program("rio", &path_dirs()),
        find_program("pwsh", &path_dirs()),
    ) else {
        return Err(
            "Rio or pwsh not found in PATH/the Scoop shims - skipping the auto-launch".to_string(),
        );
    };
    let repos = ctx
        .user_profile()
        .ok_or("USERPROFILE is not set")?
        .join("repos");
    fs::create_dir_all(&repos)
        .map_err(|err| format!("cannot create {}: {err}", repos.display()))?;
    let mut command = Command::new(rio);
    command
        .args(rio_args(
            &repos.display().to_string(),
            &pwsh.display().to_string(),
        ))
        .current_dir(&repos);
    // A launcher may not have scrubbed the markers a Herdr pane exports.
    for name in HERDR_MARKERS {
        command.env_remove(name);
    }
    // Rio outlives the install; inheriting the engine's stdio would keep its
    // pipe open, and the engine joins its readers on EOF.
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    skoopub_windows::spawn_detached(&mut command)?;
    Ok("Rio opened - Herdr is starting in it".to_string())
}

// --- the snapshot pieces the engine runs natively --------------------------

fn restore_app_args(ctx: &Ctx, app: &str) -> Vec<String> {
    let mut args = vec![
        "backup".to_string(),
        "restore".to_string(),
        "--app".to_string(),
        app.to_string(),
        "--no-restart".to_string(),
    ];
    if let Some(user) = &ctx.opts.backup_user {
        args.push("--user".to_string());
        args.push(user.clone());
    }
    args
}

fn ssh_restore(ctx: &Ctx) -> Result<String, String> {
    if ctx.opts.skip_ssh_restore {
        return Ok("SSH key restore skipped (--skip-ssh-restore)".to_string());
    }
    let marker = ctx
        .local_app_data()
        .ok_or("LOCALAPPDATA is not set")?
        .join("skoop")
        .join("ssh-restore.done");
    if marker.is_file() {
        return Ok("SSH key already restored (marker present)".to_string());
    }
    let exe = std::env::current_exe().map_err(|err| format!("cannot locate skoopub.exe: {err}"))?;
    let args = restore_app_args(ctx, "ssh");
    let code = ctx.run(&exe.to_string_lossy(), &args)?;
    if code != 0 {
        return Err(format!("the SSH key restore exited {code}"));
    }
    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&marker, skoopub_windows::local_stamp())
        .map_err(|err| format!("cannot write {}: {err}", marker.display()))?;
    Ok("SSH key restored from the backup".to_string())
}

fn repos_list_restore(ctx: &Ctx) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|err| format!("cannot locate skoopub.exe: {err}"))?;
    let args = restore_app_args(ctx, "repos");
    let code = ctx.run(&exe.to_string_lossy(), &args)?;
    if code == 0 {
        Ok("registered repo list restored".to_string())
    } else {
        Err(format!("the repo list restore exited {code}"))
    }
}

fn skoop_clone(ctx: &Ctx) -> Result<String, String> {
    let repos = ctx
        .user_profile()
        .ok_or("USERPROFILE is not set")?
        .join("repos");
    fs::create_dir_all(&repos)
        .map_err(|err| format!("cannot create {}: {err}", repos.display()))?;
    let clone = repos.join("skoopub");
    if clone.join(".git").is_dir() {
        return Ok(format!(
            "skoopub checkout already exists at {}",
            clone.display()
        ));
    }
    if clone.exists() {
        return Ok(format!(
            "{} exists but is not a git checkout - skipping clone",
            clone.display()
        ));
    }
    let git = find_program("git", &path_dirs()).ok_or("git is not on PATH")?;
    let args: Vec<String> = vec![
        "clone".to_string(),
        "https://github.com/KeiosStarqua/skoopub.git".to_string(),
        clone.display().to_string(),
    ];
    let code = ctx.run(&git.display().to_string(), &args)?;
    if code != 0 || !clone.join(".git").is_dir() {
        return Err(format!("git clone exited {code}"));
    }
    Ok(format!("skoopub cloned into {}", clone.display()))
}

// --- toolchain, cmd AutoRun, OpenCode plugin ------------------------------

fn rust_toolchain(ctx: &Ctx) -> Result<String, String> {
    if let Some(root) = scoop_roots().first() {
        let cargo = root
            .join("persist")
            .join("rustup")
            .join(".cargo")
            .join("bin");
        if cargo.is_dir() {
            let mut entries = vec![cargo];
            entries.extend(path_dirs());
            if let Ok(joined) = env::join_paths(entries) {
                env::set_var("PATH", joined);
            }
        }
    }
    let Some(rustup) = find_program("rustup", &path_dirs()) else {
        return Ok("rustup is not installed - keeping the default toolchain".to_string());
    };
    let rustup = rustup.display().to_string();
    let probe = ctx.run(&rustup, &["show".into(), "active-toolchain".into()])?;
    if probe == 0 {
        return Ok("Rust toolchain already set; keeping it".to_string());
    }
    let code = ctx.run(
        &rustup,
        &["default".into(), "stable-x86_64-pc-windows-gnu".into()],
    )?;
    if code == 0 {
        Ok("GNU toolchain is now the default".to_string())
    } else {
        Ok(format!(
            "Could not set the Rust toolchain (non-fatal): exit {code}"
        ))
    }
}

/// The cmd AutoRun entry for the `n` -> `nu` launcher; `None` means it is
/// already there and the value must be left alone.
pub(crate) fn append_autorun(existing: Option<&str>, launcher: &str) -> Option<String> {
    let current = existing.unwrap_or("").trim();
    if current.split('&').any(|part| part.trim() == launcher) {
        return None;
    }
    if current.is_empty() {
        Some(launcher.to_string())
    } else {
        Some(format!("{current} & \"{launcher}\""))
    }
}

fn nushell_autorun(ctx: &Ctx) -> Result<String, String> {
    let launcher = ctx
        .local_app_data()
        .ok_or("LOCALAPPDATA is not set")?
        .join("skoop")
        .join("nu-autostart.cmd");
    let existing = command_processor_autorun().unwrap_or(None);
    match append_autorun(existing.as_deref(), &launcher.display().to_string()) {
        None => Ok("the `n` launcher is already in the cmd AutoRun value".to_string()),
        Some(value) => {
            set_command_processor_autorun(&value)?;
            Ok("added the `n` launcher to the cmd AutoRun value".to_string())
        }
    }
}

/// The global OpenCode config does not list the plugin yet.
pub(crate) fn needs_plugin(config: &str) -> bool {
    !config.contains(PLUGIN)
}

fn opencode_plugin(ctx: &Ctx) -> Result<String, String> {
    if find_program("opencode", &path_dirs()).is_none() {
        return Ok("opencode not on PATH - skipping the ponytail plugin step".to_string());
    }
    let config = ctx
        .user_profile()
        .ok_or("USERPROFILE is not set")?
        .join(".config")
        .join("opencode")
        .join("opencode.json");
    let text = fs::read_to_string(&config).unwrap_or_default();
    if !needs_plugin(&text) {
        return Ok("ponytail OpenCode plugin already installed".to_string());
    }
    let args: Vec<String> = vec![
        "/c".to_string(),
        "opencode".to_string(),
        "plugin".to_string(),
        "add".to_string(),
        PLUGIN.to_string(),
    ];
    let code = ctx.run("cmd", &args)?;
    if code == 0 {
        Ok("ponytail plugin added to OpenCode".to_string())
    } else {
        Err(format!("opencode plugin add exited {code}"))
    }
}

/// The vendor's one-liner, kept in one place. The hook runs in the same shell as
/// the installer so it sees the PATH that `iex` just changed.
pub(crate) const MOSHI_COMMAND: &str = "irm https://getmoshi.app/install.ps1 | iex; moshi-hook host setup";

fn moshi(ctx: &Ctx) -> Result<String, String> {
    let args = vec![
        "-NoProfile".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-Command".to_string(),
        MOSHI_COMMAND.to_string(),
    ];
    let code = ctx.run(&shell_program(), &args)?;
    if code == 0 {
        Ok("moshi installed and the host hook configured".to_string())
    } else {
        Err(format!("moshi install exited {code}"))
    }
}

/// `wrangler` (Cloudflare's CLI) is npm-only; install it globally when absent.
/// `skoopub backup cleanup --transport r2` then uses the signed-in CLI.
fn wrangler(ctx: &Ctx) -> Result<String, String> {
    let mut dirs = path_dirs();
    if let Some(appdata) = env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    if find_program("wrangler", &dirs).is_some() {
        return Ok("wrangler already installed".to_string());
    }
    let args = vec![
        "/c".to_string(),
        "npm".to_string(),
        "install".to_string(),
        "-g".to_string(),
        "wrangler".to_string(),
    ];
    let code = ctx.run("cmd", &args)?;
    if code == 0 {
        Ok("wrangler installed (run `wrangler login` to use R2)".to_string())
    } else {
        Err(format!("npm install -g wrangler exited {code}"))
    }
}

// --- shutdown hook and the tray app shortcuts -----------------------------

fn shutdown_hook(ctx: &Ctx) -> Result<String, String> {
    if ctx.opts.skip_shutdown_hook {
        return Ok("Shutdown cleanup hook skipped (--skip-shutdown-hook)".to_string());
    }
    let script = ctx.repo.join("core").join("install-shutdown-hook.ps1");
    if !script.is_file() {
        return Ok("core/install-shutdown-hook.ps1 not found - skipping".to_string());
    }
    let mut args = vec![
        "-NoProfile".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-File".to_string(),
        script.display().to_string(),
    ];
    if let Some(user) = &ctx.opts.backup_user {
        args.push("-User".to_string());
        args.push(user.clone());
    }
    let code = ctx.run(&shell_program(), &args)?;
    if code == 0 {
        Ok("shutdown cleanup task registered".to_string())
    } else {
        Err(format!("install-shutdown-hook.ps1 exited {code}"))
    }
}

fn start_sharex() -> Result<String, String> {
    if !processes_named("ShareX.exe").is_empty() {
        return Ok("ShareX is already running".to_string());
    }
    let shortcut = match env::var_os("APPDATA").map(PathBuf::from) {
        Some(appdata) => appdata
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Scoop Apps")
            .join("ShareX.lnk"),
        None => return Ok("APPDATA is not set - skipping the ShareX launch".to_string()),
    };
    if !shortcut.is_file() {
        return Ok("ShareX shortcut not found - skipping".to_string());
    }
    let mut command = Command::new("cmd");
    command
        .args(["/C", "start", ""])
        .arg(&shortcut)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    skoopub_windows::spawn_detached(&mut command)?;
    Ok("started ShareX from its Scoop Apps shortcut".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gum_gets_the_header_then_every_label() {
        let labels: Vec<String> = MENU_ITEMS.iter().map(|(_, l)| (*l).to_string()).collect();
        let args = gum_args("skoop setup", &labels);
        assert_eq!(&args[..3], ["choose", "--header", "skoop setup"]);
        assert_eq!(args.len(), 3 + labels.len());
        assert_eq!(args[3], "Full setup + connect Herdr");
        assert_eq!(args.last().unwrap(), "Quit");
    }

    #[test]
    fn gum_output_is_ansi_stripped_and_matched_to_a_label() {
        let labels: Vec<String> = MENU_ITEMS.iter().map(|(_, l)| (*l).to_string()).collect();
        let answer = "\u{1b}[?25l\n\u{1b}[1mConfigure only (skip Herdr)\u{1b}[0m\n";
        assert_eq!(strip_ansi(answer), "\nConfigure only (skip Herdr)\n");
        assert_eq!(match_label(answer, &labels), Some(2));
        assert_eq!(match_label("nothing here", &labels), None);
    }

    #[test]
    fn a_numbered_answer_maps_to_an_index_and_a_bad_one_to_none() {
        assert_eq!(parse_number("1", 5), Some(0));
        assert_eq!(parse_number(" 5 \r\n", 5), Some(4));
        assert_eq!(parse_number("", 5), None);
        assert_eq!(parse_number("0", 5), None);
        assert_eq!(parse_number("6", 5), None);
        assert_eq!(parse_number("two", 5), None);
    }

    #[test]
    fn the_herdr_launch_puts_the_command_last() {
        let args = rio_args("C:\\Users\\keios\\repos", "C:\\scoop\\shims\\pwsh.exe");
        assert_eq!(args[0], "-w");
        assert_eq!(args[1], "C:\\Users\\keios\\repos");
        assert_eq!(args[2], "-e");
        assert_eq!(args[3], "C:\\scoop\\shims\\pwsh.exe");
        assert_eq!(&args[4..], ["-NoLogo", "-NoExit", "-Command", "herdr"]);
        assert_eq!(HERDR_MARKERS.len(), 6);
    }

    #[test]
    fn autorun_appends_once_and_keeps_existing_entries() {
        let launcher = "C:\\Users\\keios\\AppData\\Local\\skoop\\nu-autostart.cmd";
        assert_eq!(append_autorun(None, launcher).as_deref(), Some(launcher));
        assert_eq!(
            append_autorun(Some("clink autorun install"), launcher).as_deref(),
            Some(format!("clink autorun install & \"{launcher}\"").as_str())
        );
        assert_eq!(
            append_autorun(Some(launcher), launcher),
            None,
            "the launcher must not be added twice"
        );
    }

    #[test]
    fn the_ponytail_plugin_is_added_only_when_missing() {
        assert!(needs_plugin("{}"));
        assert!(needs_plugin("{\"plugins\": [\"other\"]}"));
        assert!(!needs_plugin(
            "{\"plugins\": [\"@dietrichgebert/ponytail\"]}"
        ));
    }

    #[test]
    fn an_unknown_volume_family_is_still_labelled() {
        let volume = VolumeInfo {
            path: PathBuf::from("D:\\"),
            label: "data".into(),
            free_bytes: 64_000_000_000,
            fixed: true,
            ntfs: true,
            healthy: true,
            online: true,
            is_system: false,
            is_userdisk: false,
        };
        assert_eq!(volume_label(&volume), "D:\\  (data)  64 GB free");
    }

    #[test]
    fn a_path_entry_is_added_once_and_never_duplicated() {
        assert_eq!(
            path_with_entry("C:\\a;C:\\b", "C:\\skoopub"),
            Some("C:\\a;C:\\b;C:\\skoopub".to_string())
        );
        // A trailing separator does not become an empty entry.
        assert_eq!(
            path_with_entry("C:\\a;", "C:\\skoopub"),
            Some("C:\\a;C:\\skoopub".to_string())
        );
        // Windows paths are case-insensitive, so an existing entry is left alone.
        assert_eq!(path_with_entry("c:\\skoopub", "C:\\skoopub"), None);
        assert_eq!(path_with_entry("C:\\a; C:\\skoopub ", "C:\\skoopub"), None);
        assert_eq!(
            path_with_entry("", "C:\\skoopub"),
            Some("C:\\skoopub".to_string())
        );
    }
}
