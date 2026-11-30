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

### J1. YASB: theme fonts and first-run reload (blocks deleting `apps/yasb/configure.ps1`)

`skoopub yasb deploy` does not install the theme's missing fonts (Rubik Light,
Segoe Fluent Icons on Windows 10, extra Nerd Fonts via Scoop) and does not reload
after YASB writes `yasb_colors.css` / changes the wallpaper env on first run.
Port the font resolution from `apps/yasb/configure.ps1` (parse the fetched
`styles.css` for `font-family` names, alias map, `scoop install` the font
package, per-user Rubik install, Segoe Fluent Icons from `aka.ms`, `HKCU\...\Fonts`
entry) into `crates/skoopub-yasb`, then wire `skoopub yasb deploy` in
`core/setup/flow.ps1` and drop the `yasbConfig` call.

### J2. Storage orchestration

`skoopub storage select|diagnose|path` exists; `Initialize-ScoopStorage` in
`core/setup/store.ps1` + `core/storage/select.ps1` still owns: reuse an existing
Scoop, `-MigrateScoop` / `-PartialMigrate`, passing `-ScoopDir` /
`-ScoopGlobalDir` to the Scoop installer, `scoop config cache_path`,
`Copy-ScoopCliToRoot` (seed `apps\scoop` + `scoop.cmd` / `scoop.ps1` / `scoop`
shims, `kiennq\shim.exe` template), applying the 10 env vars, and the
non-fatal fallback to Scoop's defaults. Port it as `skoopub storage init` with
the same flags, then wire it in `install.ps1` before the phases.

### J3. Registered repo clones in the background

`skoopub repos clone` is synchronous and has no detached job or log reporting;
the installer needs `Ensure-RegisteredRepos -Background` +
`Complete-RegisteredRepoClones` (`%LOCALAPPDATA%\skoop\repo-clone-<name>.log[.err]`,
report near the end, non-fatal). Add `repos clone --background` +
`repos clone --report` to `crates/skoopub-repos` using
`skoopub_windows::spawn_detached_silent`, then drop `core/setup/repos.ps1`'s
clone half.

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

### J5. Tray

`apps/tray/tray.ps1` + `configure.ps1` (notification-area icon, menu with the
cleanup shortcut, start-with-Windows) have no crate. Add `crates/skoopub-tray`
plus a `tray` command (one line in `crates/skoopub-cli/src/main.rs`), and switch
its cleanup entries to `skoopub backup cleanup` / `--backup-only`. Also change
`skoop-cleanup` in `shell/profile.ps1` to prefer `skoopub backup cleanup` when
`Get-Command skoopub` resolves.

### J6. Mouse driver inspection

`apps/mouse/driver.ps1` (read-only PnP/INF/filter/AuthentiCode/Kernel-PnP
inspection, `inspect|stack|filters|integrity|events|report`) is PowerShell only.
Port it as `skoopub mouse-setup driver <sub>` (it may stay PowerShell-only for
the WMI/CIM queries, but the wrapper should be native) and keep it read-only.

### J7. Komorebi pin watcher and taskbar auto-hide

`apps/komorebi/pin-terminal-layout.ps1` (poll `komorebic state`, reorder the
Terminal columns Rio-left/Firefox-right, hidden start + Startup shortcut) and
`apps/komorebi/set-taskbar-autohide.ps1` (byte 8 of
`StuckRects3\Settings`, `0x03` / `0x02`, one Explorer restart) stay PowerShell.
Port them to `skoopub komorebi pin-watch` and `skoopub komorebi taskbar-autohide
[--disable] [--no-restart]`, then remove the two script calls from
`apps/komorebi/configure.ps1` and `core/setup/flow.ps1`.

### J8. Firefox reinstall

`apps/firefox/reinstall.ps1` (backup, uninstall, remove the leftover
`apps\firefox\<version>` tree, reinstall the pinned manifest, write the policy,
drop duplicate shortcuts, verify the policy extensions) is not native. A
`skoopub-firefox/src/reinstall.rs` exists **uncommitted from another session** -
check that session first, finish/verify it, then wire the command.

### J9. Register repos and environment notes

`core/register-repos.ps1` should become `skoopub repos register` (the merge
rules, `.bak`, `-DryRun`, `-ScanRoot` already exist in the crate's `scan`;
verify parity first). `core/collect-environment-notes.ps1` has no equivalent:
either `skoopub doctor notes` or delete it if nothing calls it.

### J10. Install engine (the big one, not started)

`core/setup/flow.ps1` is still the ordering authority. Port in this order:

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
