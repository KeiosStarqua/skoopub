# crates

## Purpose

The Rust workspace behind `skoopub.exe`. One binary ships (`skoopub`), every other
crate is an internal library. The only external dependency is `clap`, owned by
`skoopub-cli` (top-level command list, help, version, bad-usage exit code); the
feature crates stay dependency-free. The one exception is `skoopub-default`,
which needs `uiautomation` + `windows` to drive the Settings UI, because the
`UserChoice` registry route is blocked by UCPD. The binary has to build in
CI and run on a public Windows PC with no Rust installed.

## Ownership

Parent owns the workspace manifest, version, release profile and tag rules.

- `skoopub-cli` - `main.rs`, clap owns the command list, help, version and dispatch; each command crate keeps its own flags and `--help` text. The only `[[bin]]`.
- `skoopub-core` - Scoop root discovery, `find_program`, `field`, `VERSION` and `progress`: `wait` prints an elapsed line every 2 s while a child runs, `bytes` formats the one `N% (x / y MB, z MB/s)` stream line. Every long Rust command reports through these two helpers.
- `skoopub-windows` - the only crate with `unsafe`: process/service inspection, WinHTTP `http_get`, `spawn_detached` (inherits the caller's handles), `spawn_detached_silent` (raw `CreateProcessW`, no inheritance - for a daemon whose caller may capture output), `local_stamp`; plus `volumes` (fixed NTFS discovery), `registry` (safe string/DWORD access, uninstall lookup), `shortcut` (COM `.lnk` create/read), `system` (elevation, `WM_SETTINGCHANGE`, wallpaper), `archive` (SHA-256 and zip extraction) and `shell` (My Documents). Every Win32 call is `cfg(windows)` with a portable stub so the workspace tests off Windows.
- `skoopub-doctor` - `doctor`: OS, tools on PATH, TEMP write probe.
- `skoopub-sharex` - `sharex --no-printscreen`; owns `apps/sharex/hotkeys.template.json` via `include_str!`.
- `skoopub-scoop` - `scoop installed|broken|repair|detect|install|invoke`; `detect`/`Provider` is the native package provider other commands use.
- `skoopub-tailscale` - `tailscale sign-in|tag` (QR sign-in and idempotent ACL tag, both exit 1 on failure) plus the duplicate-`tailscaled` check; once the node is connected `tag` also offers `skoopub herdr setup-ssh`, so the Tailscale phase saves the Herdr machine immediately (`SKOOP_SKIP_HERDR=1` skips it). The bare command is the installer's whole "start Tailscale" step: it starts the `Tailscale` service and sets it to Automatic, imports the package's `add-startup.reg` into HKCU Run once, stops the extra daemon and starts the tray (`tailscale-ipn.exe`) from its Scoop Apps Start Menu shortcut when it is not running, so the notification-area icon and its sign-in prompt exist and a pending login is not cancelled by a one-shot CLI call; `sign-in` starts it too. There is no PowerShell fallback any more: the installer calls these commands directly.
- `skoopub-firefox` - `firefox status|backup|restore|repair|repair-profiles|policy|reinstall`: `profiles`, `sessions`, `lz4`, `json`, `session_view`, `recovery`, `reinstall`. `policy` deploys `apps/firefox/policies.template.json` into the Scoop install and requests `--setDefaultBrowser`; `install.ps1` runs it, then `skoopub default browser firefox`. `reinstall` is the native `apps/firefox/reinstall.ps1`: stop Firefox, uninstall the Scoop package and its leftover tree, install the pinned version, deploy the policy, restore the newest snapshot (`core/restore-backup.ps1 -Only firefox`, the one step still PowerShell), repair the profile selection and start Firefox. `repair-profiles` is the post-restore fix: a snapshot brings `profiles.ini`/`installs.ini` from another install, so Firefox finds no profile for its own `[Install<hash>]` and creates an empty `-default-release-2`; the command drops the profiles whose folder is missing and points every install entry at one restored profile.
- `skoopub-default` - `default browser|list|status`: the only command with external dependencies (`uiautomation` + `windows`), because the default browser can only be changed by driving the real Settings UI - the `UserChoice` registry keys are write-protected by UCPD, and a correct hash write is still denied and then reverted by Windows. `browser` opens Default apps, raises the frame (synthetic ALT + `SetForegroundWindow`), focuses the UWP core window, clicks the "Web browser" row and the browser in the "Choose an app" flyout, then verifies http/https/.html/.htm; `InvokePattern` on the flyout item returns success without changing anything, so it clicks. Row ids: `SystemSettings_DefaultApps_Browser_Button` (Win10) / `..._DefaultBrowserWithPinToStartAndTaskbarAction_Button` (Win11, build >= 22000); an unknown layout fails instead of guessing.
- `skoopub-gh` - `gh status|setup`: the stored account read from `hosts.yml` (never `gh auth status`), and the `gh auth login` + `gh auth setup-git` flow with a credential-helper check.
- `skoopub-yasb` - `yasb deploy|wallpapers`: `.env` from `apps/yasb/.env.example` via `include_str!`, theme fetch/patch into `~/.config/yasb` (`patch_config`/`patch_styles` are pure and tested), YASB start/reload, and the detached wallpaper clone job. The installer still runs `apps/yasb/configure.ps1`, because the theme font install (Nerd Fonts via Scoop, `Rubik Light`, Segoe Fluent Icons on Windows 10) and the first-run `yasb_colors.css` reload are not in the crate.
- `skoopub-komorebi` - `komorebi apply`: `whkdrc`/`komorebi.json` from `apps/komorebi` via `include_bytes!`, byte-identical compare and `.bak` on change, `komorebi --ffm` start or `komorebic replace-configuration`, then `komorebic enforce-workspace-rules` (the window-to-workspace move), whkd start/restart. A start counts only when `komorebic state` answers, and a daemon that is alive behind a dead socket is restarted; apply exits 1 when the daemon does not come up. The daemon is spawned with `skoopub_windows::spawn_detached_silent`, because `Command::spawn` passes the caller's stdout on and a capturing installer would wait for the daemon instead of the command. `install.ps1` runs it and then the PowerShell script for the two pieces the crate does not own: the pin watcher and the taskbar auto-hide.
- `skoopub-desktop` - `desktop status|seelen|komorebi|default`: the two desktop shells are mutually exclusive, so the command stops the other side (`komorebi.exe`/`whkd.exe`/`yasb.exe` or `seelen-ui.exe`), removes its Skoop Startup shortcuts and registers the chosen side's, then starts it. Both sides write `StuckRects3\Settings` byte 8 (`0x03`) so the stock taskbar hides first: Seelen UI and YASB both occupy that strip. `seelen` installs `extras/seelen-ui` through `skoopub-scoop` when missing and leaves its own first-run setup alone; when the command itself runs elevated it starts Seelen through Explorer, because a direct child would inherit the admin token and Seelen warns about that. `komorebi` re-runs `skoopub komorebi apply` + `skoopub yasb deploy` via the current exe, reusing the tested deploy paths. `--no-start` only changes the next sign-in. `default` applies this crate's `DEFAULT_SHELL` (Seelen UI) and is what `install.ps1` calls, so Seelen is the bootstrap default; `desktop komorebi` switches back. Nothing is uninstalled. The Rio/Firefox pin watcher keeps its shortcut and idles while Komorebi is stopped.
- `skoopub-engine` - the execution engine: `Step`/`Plan` DAG with cycle and dependency validation, `run_plan` with bounded parallelism and resource-key locks, fatal `core-terminal` failures and report-and-continue for later phases. Step implementations still live in PowerShell.
- `skoopub-state` - recovery: `%LOCALAPPDATA%\skoop\state.json` with atomic writes, completed/failed steps, `.done` markers, `resume_plan` and `phase_names`; `state status|mark --step <name>|resume --phases <file>|reset|clear` records phase checkpoints and prints the first phase without one, so a handoff or a crash re-run continues instead of repeating. The `.done` files themselves stay in the installer; `-SkipInstalled` asks `skoopub scoop installed` and keeps the PowerShell scan for `-RootOnly`.
- `skoopub-storage` - `storage select|diagnose|path`: fixed-NTFS scoring and the 64 KB write probe from `select.ps1`, plus the exact 10-entry path map and `storage.json` round-trip from `store.ps1`. `Initialize-ScoopStorage` orchestration and shim seeding stay in PowerShell until verified on Windows.
- `skoopub-backup` - `backup plan|newest` (pure per-app snapshot layouts, newest-stamp lookup, exclude rules, ssh/tar command builders and the `.done` marker paths) and `backup restore --script <restore-backup.ps1> --app <name> [--user] [--force] [--fail-on]`: the once-per-machine restore the installer runs after Tailscale connects. It skips a marker that exists, closes Firefox politely (`taskkill`, then forced) and relaunches it, starts one `pwsh -File core/restore-backup.ps1 -Only <app>` child per app in parallel, writes the marker on success and exits 1 only for an app named by `--fail-on`. `backup cleanup` is the native shutdown backup + wipe: per-app staging (Firefox profiles, Vicinae + master key, Atuin, Pear Desktop with the cookie-DB check and process stop, OpenCode config/state + `auth export`, SSH keys, repo list, custom `--backup-path`), the tar-over-ssh upload with the scp fallback and 2 s progress, remote verification, Tailscale bring-up, and the auth wipes (gh/git/cmdkey, SSH keys, Herdr machines, OpenCode, the storage `persist` allow-list, `tailscale logout`, Pear data, Firefox logins) with `--backup-only`, `--dry-run`, `--no-*` and `--max-age-minutes`; `core/cleanup-before-shutdown.ps1` stays the fallback for a machine without the exe, and the restore download/staging stays in PowerShell.
- `skoopub-git`, `skoopub-rio`, `skoopub-marimo` - author identity, Rio config and the marimo theme merge; each deploys byte-identical config with `.bak` on change, and `install.ps1` runs them (falling back to the app scripts).
- `skoopub-starship` - prompt config and the Clink Lua loader; `skoopub-nushell` - the cmd `n` alias launcher (its AutoRun registry write stays in PowerShell, so `install.ps1` runs both the command and `apps/nushell/setup.ps1`).
- `skoopub-zed`, `skoopub-vicinae`, `skoopub-unikey` - Zed settings deploy, Vicinae keybinds/imports + autostart + `restore` (stops server and its node helper, writes the snapshot master key before copying, keeps the local database when the key is unusable), UniKey DWORD baseline and `.reg` backups. Registry/shortcut writes go through `skoopub-windows`.
- `skoopub-theme` - `theme dark|wallpaper`: dark-mode transition, policy clearing, random wallpaper pick and `SystemParametersInfo`. `skoopub-shell` - `shell hook|policy`: the two PowerShell profile hooks and the execution-policy decision; the pwsh re-launch stays in PowerShell.
- `skoopub-repos` - `repos scan|clone`: manifest merge from `~/repos` and git clone command building; background clone reporting stays in PowerShell.
- `skoopub-herdr` - `herdr setup-ssh`: Tailnet peer discovery (with the same gum picker as the script) and `herdr machine add` over Tailscale SSH; `install.ps1` runs it and keeps the script as the no-exe fallback.
- `skoopub-librescoll`, `skoopub-mouse-setup` - portable release download/verify/extract/Startup install for LibreScroll, and the CLI wrapper around the separately built `skoopub-mouse.exe` (`install` + `dpi --value`, used by `install.ps1`). Mouse `driver` inspection stays in PowerShell.
- `scoop installed` is what `-SkipInstalled` asks when the exe resolves; `sharex fix-printscreen` is the check-first PrtSc fix the installer runs before falling back to `apps/sharex/fix-printscreen.ps1`. `apps/firefox/reinstall.ps1` stays the no-exe fallback for `skoopub firefox reinstall`.
- `firefox policy`, `default browser` and `sharex fix-printscreen` are the commands the installer now runs for those steps; each PowerShell script stays as the fallback.

## Local Contracts

- Dependency direction: `cli` → feature crates → `core` / `windows`. No library may depend on `skoopub-cli`, and no circular dependencies.
- A command that waits over two seconds reports through `skoopub_core::progress::wait` (child process) or `progress::bytes` (byte stream); do not leave a blocking `.status()`/`.wait()` silent.
- Each command crate exposes `pub fn run(args: &[String]) -> Result<ExitCode, String>`; `doctor` exposes `pub fn run() -> ExitCode`. Everything else stays private or `pub(crate)`.
- Exit codes are behaviour: `0` ok, `1` a check failed, `2` bad usage. Keep messages and help text byte-identical when refactoring.
- `unsafe`, Win32 `extern "system"` bindings and `#[repr(C)]` structs belong in `skoopub-windows` only.
- Tests live next to the code they cover (`#[cfg(test)] mod tests`). Real fixture files go in `crates/skoopub-firefox/tests/fixtures/`.
- No new crate without code that needs it; no empty module files. A skeleton keeps its planned scope in its `lib.rs` doc comment until the port starts.
- One version: the root `[workspace.package]`; crates inherit with `version.workspace = true`.

## Work Guidance

- **Add a command:** define it in `skoopub-cli`'s clap `COMMANDS` table plus a dispatch arm, then give it a crate (`run(args)`) that parses its own flags; add a dependency and a unit test, and bump the workspace version.
- Move code between crates without behaviour changes; splitting a crate into files is fine, splitting into crates requires a real boundary.
- Keep `cargo test --workspace` green and rebuild `target/release/skoopub.exe` before tagging.

## Verification

```powershell
cargo test --workspace --locked
cargo build --release --locked
.\target\release\skoopub.exe --help
```

`apps/mouse` is excluded from the workspace and still builds with `--manifest-path apps/mouse/Cargo.toml`.

## Child DOX Index

None.
