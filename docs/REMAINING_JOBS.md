# Remaining jobs: PowerShell -> Rust migration

Working queue for the port. Add a row when something is found, delete the row
when the native command is wired into the installer and its PowerShell script is
only a fallback.

## Ground rules

- `install.ps1` needs `skoopub.exe`; when it is missing,
  `skoopub.ps1 -BuildIfMissing` builds the checkout (installing rustup + mingw
  when cargo is absent). `core/bootstrap.ps1` from a clone is the offline fallback.
- A PowerShell file is deleted only after its native command ran on a real
  Windows machine.
- Each job: add/extend the crate, a unit test for the pure part, wire the step in
  `crates/skoopub-engine/src/install.rs` (or `inline.rs`), run
  `cargo test --workspace --locked` and `.\tests\check-install.ps1`, then update
  the DOX chain (`AGENTS.md`, `crates/AGENTS.md`, `core/AGENTS.md`, `docs/`).
- One release per crate change: bump `[workspace.package] version`, commit, tag
  `v<version>`, `git push --follow-tags`.

## Done (reference)

- `v0.8.15`: every app-config step tries its native command first - theme
  (dark + wallpaper), shell (policy + hook), mouse-setup (install + dpi),
  vicinae (configure + autostart), rio, unikey, firefox policy, default browser,
  sharex fix-printscreen, git, zed, komorebi apply, nushell launcher, starship,
  marimo, librescoll, herdr setup-ssh, plus `scoop installed` for
  `-SkipInstalled`.
- `skoopub backup cleanup`: the shutdown snapshot + upload/verify + wipe, and
  `install-shutdown-hook.ps1` / `shutdown-cleanup-guard.ps1` now register and
  delegate to it.
- `v0.8.24`+: the dead PowerShell is deleted, not kept as a fallback:
  `core/setup/{flow,runtime,store,menu,herdr,windows,shell,repos}.ps1`,
  `core/storage/select.ps1` and `apps/drag-scroll/`. Only
  `core/setup/{console,apps}.ps1` remain, because `apps/firefox/reinstall.ps1`
  dot-sources them.

## Ownership / do not touch

- `crates/skoopub-firefox/**`, `crates/skoopub-firefox/Cargo.toml`,
  `Cargo.lock` and the untracked `crates/skoopub-firefox/src/reinstall.rs` are
  another session's in-progress Firefox `reinstall` port. Do not edit, revert or
  commit them until that session finishes.
- `apps/net-agent/` and `apps/web/` are standalone additions, outside this
  migration.

## Open jobs

### J1. YASB: theme fonts and first-run reload — DONE

`skoopub yasb fonts` (in `crates/skoopub-yasb/src/fonts.rs`) ports the font
resolution from `apps/yasb/configure.ps1`: it parses the deployed `styles.css`
for quoted `font-family`/`--*-font*` families, honors the alias map, and plans
`Scoop` Nerd Font packages, the per-user `Rubik Light` TTF from google/fonts and
`Segoe Fluent Icons` from aka.ms (with the `HKCU\...\Fonts` entry). `deploy`
runs it after deploying the styles and reloads once when `yasb_colors.css`
appears on the first start. `install.ps1` now runs `skoopub yasb deploy` and
keeps `apps/yasb/configure.ps1` as the no-exe fallback.

### J2. Storage orchestration — DONE

`skoopub storage init [--root <path>] [--scoop-dir <path>] [--scoop-global-dir <path>]
[--migrate] [--partial-migrate] [--reuse] [--force] [--allow-game-drives]
[--min-free-gb <n>] [--diagnose]` is the native `Initialize-ScoopStorage`: reuse
an existing Scoop, `--migrate` (fresh install, old tree untouched) /
`--partial-migrate`, dir creation, `Copy-ScoopCliToRoot` seeding with the CLI
path rewrite, `scoop config cache_path`, `storage.json` and the 10 user env
vars. A child cannot change the parent's environment, so it ends with
`storage-mode=<fresh|partial|reuse>` and `storage-env NAME=value` lines that the
engine applies to its own process; the interactive picker is
`skoopub install --select-storage` (`inline.rs`). Exit 1 means no usable volume
and keeps Scoop's default paths. The deleted `core/storage/select.ps1` and
`core/setup/store.ps1` were the PowerShell version.

### J3. Registered repo clones in the background — DONE

`skoopub repos clone --background` starts each clone detached with its log in
`%LOCALAPPDATA%\skoop\repo-clone-<name>.log[.err]`, records the jobs in
`repo-clone-jobs.json`, and `repos clone --report` waits on each pid (bounded)
and prints the checkout result or the log tail. `Ensure-RegisteredRepos` and
`Complete-RegisteredRepoClones` prefer these commands and keep the PowerShell
path as the no-exe fallback. (Requires `skoopub_windows::process_alive`.)

### J4. Restore download and staging (backup restore, round 2)

`skoopub backup restore` only orchestrates the per-app children. Port
`core/restore-backup.ps1` (1071 lines) into `crates/skoopub-backup`:
`-Only firefox|vicinae|atuin|pear|opencode|ssh|repos`, `-Stamp`, `-List`,
`-DryRun`, `-NoBackup`, `-NoRestart`, the newest-stamp probe per app only, the
ssh-to-tar download with the `scp` fallback, the 2 s progress with
`size-<app>-<stamp>.txt`, `restore-<app>-<stamp>.log` for each child, Firefox
close/relaunch, Vicinae server/node stop, Atuin WAL/SHM delete, Pear lockfile
handling, `skoopub firefox repair-profiles` after the profile copy. Then the
engine and `core/bootstrap.ps1` run the native command instead of
`pwsh -File core/restore-backup.ps1`.

### J5. Tray — DONE

`skoopub tray install [--no-launch]|start|status|remove` (`crates/skoopub-tray`)
is the native icon: Win32 `Shell_NotifyIconW` + message-only window + popup menu
+ `TaskbarCreated` re-add, hand-declared in `skoopub-windows/src/tray.rs` with
portable stubs; `install` writes the `Skoop Tray` Startup shortcut
(`skoopub.exe tray start`) and starts the icon detached, `start` is the
`Local\skoop-tray` single-instance loop, `remove` closes it through its window
class. The menu runs `skoopub backup cleanup` / `--backup-only`, and
`skoop-cleanup` in `shell/profile.ps1` prefers the native cleanup when
`Get-Command skoopub` resolves. `apps/tray/configure.ps1` and `tray.ps1` stay the
no-exe fallback.

### J6. Mouse driver inspection — DONE

`skoopub mouse-setup driver [inspect|stack|filters|integrity|events|report]
[--vid-pid <id>] [--days <n>] [--deep] [--json] [--out <file>]` is the native
port of `apps/mouse/driver.ps1` and stays read-only: SetupAPI/CfgMgr32 PnP,
parent chain, INF/version/provider, class filters, `WinVerifyTrust` signatures
and the `wevtutil qe` event log live in `skoopub-windows/src/wmi.rs` +
`driver.rs`. `Signer` stays empty in the JSON (it would need
`CryptQueryObject`), and `apps/mouse/mouse.ps1 driver` prefers the native
command while `driver.ps1` stays the no-exe fallback.

### J7. Komorebi pin watcher and taskbar auto-hide — DONE

`skoopub komorebi taskbar-autohide [--disable] [--no-restart]` sets byte 8 of
`StuckRects3\Settings` (`0x03` / `0x02`) and restarts Explorer only when the state
changed. `skoopub komorebi pin [--once | --watch] [--stop] [--interval-ms <ms>]`
ports `pin-terminal-layout.ps1`: `crates/skoopub-komorebi/src/json.rs` is a
just-enough reader for `komorebic state` and `pin.rs` keeps Rio left / Firefox
right in the Terminal workspace with `komorebic eager-focus` + up to eight
`move left`, gives the saved foreground window back, records the watcher pid in
`%TEMP%\skoop-komorebi-pin.pid` for `--stop`, and arms the `Skoop Komorebi Pin`
Startup shortcut. The engine runs `apply` + `pin` + `taskbar-autohide`, and
`apps/komorebi/configure.ps1` stays the no-exe fallback.

### J8. Firefox reinstall

`apps/firefox/reinstall.ps1` (backup, uninstall, remove the leftover
`apps\firefox\<version>` tree, reinstall the pinned manifest, write the policy,
drop duplicate shortcuts, verify the policy extensions) is not native. A
`skoopub-firefox/src/reinstall.rs` exists **uncommitted from another session** -
check that session first, finish/verify it, then wire the command.

### J9. Register repos and environment notes — register DONE

`core/register-repos.ps1` now runs `skoopub repos scan` (same merge rules, `.bak`,
`--dry-run`, `--scan-root`) when an exe resolves, keeping the PowerShell body as
the fallback. `core/collect-environment-notes.ps1` still has no equivalent:
nothing in the installer calls it, so it can become `skoopub doctor notes` or be
deleted once decided.

### J10. Install engine — DONE

`install.ps1` now only fetches `skoopub.exe` (`skoopub.ps1 -EnsureOnly`), maps
its parameters onto native flags and runs `skoopub install`; the whole ordered
flow is `crates/skoopub-engine/src/install.rs` (one `skoopub <command>` child per
step, phase 1 fatal, the rest report-and-continue, `--essentials-only` stopping
after the tailscale callback, per-phase checkpoints through `skoopub-state`, one
`%LOCALAPPDATA%\skoop\install-<stamp>.log` with every child's output mirrored).
The pieces with no native command live in `inline.rs` and are now native too:
Task Manager policy, `slc.dll` activation status, the gum/numbered menu and
storage/storage-root picker, the Scoop bootstrap, shim PATH, the backup-user
cache, the Rio/Herdr launch, the cmd AutoRun entry and the OpenCode plugin.
`core/scoop-phases.ps1` became `skoopub scoop phases` (embedded manifests, no
checkout needed) and `tests/check-install.ps1` now enforces the option→flag
mapping instead of the old dot-source wiring.

Still PowerShell, and deliberately: `skoopub.ps1`, `core/bootstrap.ps1` (own copy
of the old flow, the offline fallback), `shell/profile.ps1`, the shutdown-hook and
SSH/repos restore steps (J4), and every `apps/*/configure.ps1` as the manual
fallback.

Open follow-ups from the port, to verify on a real machine:

- `--stop-after <phase>` on `scoop phases` is what the engine passes three times
  (phase 1 fatal, tailscale callback, essentials); confirm the spelling matches
  if either side is edited.
- The pre-restore app installs (`scoop install firefox`) use the bucket's latest
  rather than the pinned `manifests/scoop.json` entry (161.0 + `hold`), so a
  fresh machine may end up on latest Firefox. Give `skoopub scoop install` a
  manifest look-up or route those installs through `scoop phases`.
- The activation check resolves `slc.dll` at runtime and has never run; a wrong
  `SL_LICENSING_STATUS` layout would misread the state.
- The `irm get.activated.win /HWID` bypass in `flow.ps1` was deliberately **not**
  ported.
- `storage-env` reaches the engine's children, not a later shell.

### J11. Permanent PowerShell (do not port)

- `skoopub.ps1` - downloads, verifies and runs the exe. The exe cannot fetch
  itself.
- `core/bootstrap.ps1` - `-File`-from-a-clone fallback.
- `shell/profile.ps1` - it is the shell startup file.
- Every `apps/*/configure.ps1` as the no-exe fallback until its native command
  has run on a real machine. `apps/drag-scroll/` was never used and is deleted.

## Release note

Nothing pending: pin watcher, storage init, tray and mouse driver inspection
shipped in `v0.8.19`.

## Verification recipe

```powershell
cargo test --workspace --locked
cargo build --release --locked
.\tests\check-install.ps1
.\target\release\skoopub.exe --help
```

Do not run a real `install.ps1`, `backup cleanup` or `backup restore` on a
machine you are not willing to modify.
