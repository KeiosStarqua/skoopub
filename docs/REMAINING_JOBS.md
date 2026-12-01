# Remaining jobs: PowerShell -> Rust migration

Working queue for the port. Add a row when something is found, delete the row
when the native command is wired into the installer and its PowerShell script is
only a fallback.

## Ground rules

- `install.ps1` must keep running with no Rust toolchain and no `skoopub.exe`.
  Every step tries `Get-SkoopubExe` first and falls back to the old script.
- A PowerShell file is deleted only after its native command ran on a real
  Windows machine. Until then it is the fallback.
- Each job: add/extend the crate, a unit test for the pure part, wire the step in
  `core/setup/flow.ps1`, run `cargo test --workspace --locked` and
  `.\tests\check-install.ps1`, then update the DOX chain
  (`AGENTS.md`, `crates/AGENTS.md`, `core/AGENTS.md`, `docs/`).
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
  delegate to it. **Not committed yet** (working tree); commit it and bump the
  version before anything else.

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
`storage-mode=<fresh|partial|reuse>` and `storage-env NAME=value` lines and
`core/setup/store.ps1` applies them; the PowerShell selector stays the fallback,
and `-SelectStorage` (the interactive picker) always takes it. Exit 1 means no
usable volume and keeps Scoop's default paths.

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
handling, `skoopub firefox repair-profiles` after the profile copy. Then
`core/setup/flow.ps1` and `core/bootstrap.ps1` run the native command instead of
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

### J6. Mouse driver inspection

`apps/mouse/driver.ps1` (read-only PnP/INF/filter/AuthentiCode/Kernel-PnP
inspection, `inspect|stack|filters|integrity|events|report`) is PowerShell only.
Port it as `skoopub mouse-setup driver <sub>` (it may stay PowerShell-only for
the WMI/CIM queries, but the wrapper should be native) and keep it read-only.

### J7. Komorebi pin watcher and taskbar auto-hide — DONE

`skoopub komorebi taskbar-autohide [--disable] [--no-restart]` sets byte 8 of
`StuckRects3\Settings` (`0x03` / `0x02`) and restarts Explorer only when the state
changed. `skoopub komorebi pin [--once | --watch] [--stop] [--interval-ms <ms>]`
ports `pin-terminal-layout.ps1`: `crates/skoopub-komorebi/src/json.rs` is a
just-enough reader for `komorebic state` and `pin.rs` keeps Rio left / Firefox
right in the Terminal workspace with `komorebic eager-focus` + up to eight
`move left`, gives the saved foreground window back, records the watcher pid in
`%TEMP%\skoop-komorebi-pin.pid` for `--stop`, and arms the `Skoop Komorebi Pin`
Startup shortcut. `flow.ps1` runs `apply` + `pin` + `taskbar-autohide` when the
exe resolves and keeps `apps/komorebi/configure.ps1` as the no-exe fallback.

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

### J10. Install engine (the big one) — `scoop plan` DONE, the rest open

`skoopub scoop plan` now validates `phases.json` against `scoop.json` (unknown,
duplicate, unassigned app; unknown bucket; malformed winget id) and prints the
ordered phases. Still PowerShell: the `scoop phases` run (bucket import, per-app
manifest with the `bucket/app` Source rewrite, `scoop import` ordering, timings,
post-import `current` check, winget), `flow.ps1` orchestration, the `install.ps1`
shim and the remaining helper files. Port in this order:

1. `core/scoop-phases.ps1` -> `skoopub scoop plan|phases`: `phases.json`
   validation (unassigned/duplicate/unknown), one bucket import per phase,
   per-app `{buckets, apps}` manifest with the `bucket/app` Source rewrite,
   `scoop import` ordering, `package times:` table, post-import `current` check,
   `Winget` ids (`winget list --id --exact`, `winget install -e --id ...
   --accept-package-agreements --accept-source-agreements`), `-SkipInstalled`
   (fresh `-RootOnly` keeps the PowerShell scan), `-ExcludeApps`,
   `-ForceInstall`, `-ThrottleLimit`, `-ResumeFrom`.
2. `core/setup/flow.ps1` -> a `skoopub install` `Plan` of `skoopub-engine`
   `Step`s, same order, phase 1 fatal / later phases report-and-continue,
   `-EssentialsOnly` stops after `tailscale`, same `skoopub state` checkpoints,
   same `%LOCALAPPDATA%\skoop\install-<ts>.log`.
3. `install.ps1` becomes a shim: params + env mapping + `-Help` + piped cache +
   repo lookup + `Ensure-SkoopubExe` + `& $skoopubExe install <args>`; with no
   exe it runs the current PowerShell flow.
4. Port the remaining helper files: `runtime.ps1` (exe lookup, PATH refresh,
   pwsh re-launch), `console.ps1` (Write-Step/Write-Ok, Start Menu shortcut
   start, backup-user cache), `menu.ps1` (gum picker + numbered fallback),
   `store.ps1` orchestration (J2), `windows.ps1` (Task Manager policy,
   activation check).
5. Only then shrink `tests/check-install.ps1` to what still exists.

### J11. Permanent PowerShell (do not port)

- `skoopub.ps1` - downloads, verifies and runs the exe. The exe cannot fetch
  itself.
- `core/bootstrap.ps1` - `-File`-from-a-clone fallback.
- `shell/profile.ps1` - it is the shell startup file.
- Every `apps/*/configure.ps1` as the no-exe fallback until its native command
  has run on a real machine.

## Release pending

The `skoopub backup cleanup` port (`crates/skoopub-backup`, two hook scripts) is
in the working tree, not committed. It needs: commit, `version` bump in the root
`Cargo.toml`, `cargo test --workspace --locked`, tag `v<next>`, `git push
--follow-tags`. Do it after the other session's `skoopub-firefox` work is
committed so `Cargo.lock` is consistent.

## Verification recipe

```powershell
cargo test --workspace --locked
cargo build --release --locked
.\tests\check-install.ps1
.\target\release\skoopub.exe --help
```

Do not run a real `install.ps1`, `backup cleanup` or `backup restore` on a
machine you are not willing to modify.
