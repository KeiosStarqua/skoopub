# Roadmap: native `skoopub.exe`

The PowerShell installer stays the product until the binary reaches parity.
`skoopub.exe` is built and shipped alongside it, one command at a time; nothing
in `install.ps1` depends on it. **Rule: no PowerShell behaviour is deleted before
the Rust command that replaces it has been verified on a real machine.**

## Distribution first

`v0.1.0` is the distribution pipeline, not installation logic: prove that a
release can be built, downloaded, verified and run on a public Windows PC with no
Rust installed.

| Piece | Where |
|---|---|
| crates | `Cargo.toml` (workspace) + `crates/skoopub-*`; only `skoopub-cli` builds a binary |
| release build | `.github/workflows/release.yml` on `v*` tags (or manual dispatch) |
| assets | `skoopub-x86_64-pc-windows-msvc.exe` + `.sha256` |
| bootstrapper | `skoopub.ps1` — downloads, verifies the checksum, runs, forwards the exit code |

Releases use plain `v*` tags. `apps/mouse/` keeps its own `mouse-v*` stream, so
the two never collide.

## Order

| Priority | Module | Verified by |
|---|---|---|
| P0 | CLI (`doctor`) | exe runs without Rust; exit codes |
| P0 | GitHub Actions | tag produces a release with the exe + checksum |
| P0 | `skoopub.ps1` | downloads, verifies, launches; unwritable target falls back |
| P1 | system detection | Windows version, architecture, privileges |
| P1 | storage manager | disk discovery, real write probe, automatic selection |
| P1 | logging | console + file with fallback |
| P2 | process manager | run external commands, capture errors |
| P2 | Scoop provider | detect, install, invoke |
| P3 | task engine | dependency resolution, parallel execution |
| P3 | state manager | checkpoints, retry, resume |
| P4 | app configuration | port `apps/*/configure.ps1` | done (scripts deleted) |
| P4 | backup/restore | port `core/cleanup-before-shutdown.ps1` / `restore-backup.ps1` | cleanup done; restore open |
| done | `firefox status\|backup\|restore\|repair` | real 1 MB session: 31 tabs and 2 tab groups listed, backup round-trips, `repair` repoints a stale class and is idempotent |

## Release history

- **v0.1.0** — executable distribution: `skoopub doctor` (OS/arch, tools on PATH,
  TEMP writability), release workflow, checksum, `skoopub.ps1` bootstrapper.
- **v0.1.1** — first app-configuration slice, pulled ahead of order because a
  laptop keyboard has no PrtSc key: `skoopub sharex --no-printscreen` writes
  ShareX `HotkeysConfig.json` with `Ctrl+Alt+S` (region) / `Ctrl+Alt+F` (full
  screen) from `apps/sharex/hotkeys.template.json`, restarting ShareX only when
  it is running. No flag means no change, because Windows cannot report whether a
  keyboard has the key.
- **v0.2.0** — native package and process state: `skoopub scoop installed`
  (Scoop's installed apps without parsing `scoop list`, so a run stopped
  mid-install no longer reads as "not installed" once the shim is there) and
  `skoopub tailscale` (keep exactly one `tailscaled`, stop the duplicate a Scoop
  storage move leaves behind, skip its `/subproc` DNS children).
- **v0.2.1** — `skoopub scoop broken` / `skoopub scoop repair [--dry-run]`: the
  install/repair logic for an app Scoop calls "isn't installed correctly" (a
  version folder with no `current`, what a stopped run leaves). `repair` runs one
  `scoop install` per app instead of the app being re-imported on every run;
  `apps\scoop` and `<name>.disabled` are not packages.
- **v0.2.2** — workspace split, no behaviour change: `src/main.rs` becomes
  `crates/skoopub-{cli,core,windows,doctor,sharex,scoop,tailscale,firefox}`, one
  binary, same commands and tests. `skoopub-storage` and `skoopub-engine` exist as
  empty skeletons for the two ports below.
- **v0.2.3** - pulled ahead of order: `skoopub gh status [--hostname] [--quiet]`
  answers "is gh logged in" from gh's own `hosts.yml`, not by testing the token
  against the API. `gh auth status` exits 1 on a network hiccup or a token due
  for its hourly refresh, which made `skoopub gh setup` ask for a login
  that already existed; it now uses the native check when the exe is on PATH and
  `gh auth token` (also offline) otherwise.
- **v0.2.4** — app configuration pulled ahead of order: `skoopub yasb deploy` writes
  `~/.config/yasb/.env` from `apps/yasb/.env.example`, fetches the catalog theme
  over WinHTTP, applies the same `config.yaml`/`styles.css` patches as
  `skoopub yasb deploy` (wallpaper env paths, weather `location: "env"`, icon
  fonts, the wallpapers widget and its bar entry) and starts or reloads YASB. The
  ~645 MB wallpaper clone is no longer in the install's path: it runs as a
  detached `skoopub yasb wallpapers` child that writes its own log and reloads the
  bar when the gallery is ready. Fonts stay with the PowerShell script until that
  is ported.
- **v0.2.5** — app configuration pulled ahead of order: `skoopub komorebi apply`
  writes `~/.config/whkdrc` and `~/.config/komorebi.json` from
  `apps/komorebi/*` (`include_bytes!`, byte-identical compare, timestamped `.bak`
  of a changed file), starts `komorebi --ffm` when it is not running and otherwise
  runs `komorebic replace-configuration`, then runs
  `komorebic enforce-workspace-rules` so windows that were already open move into
  the workspaces the rules name. whkd is started, and restarted when the hotkeys
  changed. The workspace rules are now the 1920x1080 layout: Terminal only on 1,
  Firefox on 2, Pear Desktop on 3. The Rio/Firefox pin watcher and the taskbar
  auto-hide stay in the PowerShell scripts.
- **v0.2.6** — CLI framework: `skoopub-cli` uses `clap` for the top-level command
  list, `--help`/`--version`, unknown-command suggestions and the exit-2
  bad-usage code (default features trimmed to std/help/usage/error-context/
  suggestions). Each command crate still parses its own flags and prints its own
  `--help`; the leftover arguments are forwarded untouched, so the crates can
  migrate to clap one at a time. `clap` is the workspace's only external
  dependency.
- **v0.2.7** - system diagnostics: Windows build, admin state, free space.
- **v0.7.0** — the native engine's core and the app-configuration migration, ahead of
  verification on a second machine: `storage select|diagnose|path` (fixed-NTFS
  scoring, 64 KB write probe, `storage.json` and the 10-path map), `scoop
  detect|install|invoke`, a `Step`/`Plan` DAG with bounded parallel execution and
  resource locks, `state` checkpoints/.done markers/resume, the pure
  backup/restore planner, and native config commands for git, starship, rio,
  marimo, nushell, vicinae, zed, unikey, theme, shell, repos and the remaining
  apps. `skoopub-windows` gained volume discovery, a safe registry API, COM
  `.lnk` create/read, elevation, settings broadcast and wallpaper calls; every
  Win32 call is `cfg(windows)` so the workspace also builds and tests off
  Windows. No PowerShell behaviour was deleted: the installer stays
  authoritative until each command is verified on a real Windows machine.
- **v0.8.5** — `skoopub vicinae restore`: stops `vicinae-server` **and** its
  `node.exe` extension helper (a live node.exe blocked the previous copy), writes
  the snapshot master key to Credential Manager before copying, and keeps the
  local `vicinae.db*` / `clipboard.db*` when the snapshot key is missing or not
  32 bytes. `core/restore-backup.ps1` calls it when the exe is present. The
  build path also puts the mingw `bin` on PATH, because `dlltool` is not shimmed.
- **v0.8.0** — install-path fix: `skoopub tailscale sign-in [--timeout <s>]`
  runs `tailscale up --qr` in the current console and polls `status --json`,
  which removes the startup race that made the PowerShell QR window report
  failure while it was still opening; `skoopub tailscale tag [--tag <tag>]`
  advertises an ACL tag only when it is missing and the node is online.
  `apps/tailscale/configure.ps1` uses both when the exe is installed and keeps
  its PowerShell flow otherwise; the tag error now also says to sign in first
  (the PowerShell flow was deleted in v0.8.8).
  `install.ps1` calls `Ensure-SkoopubExe` before the phases: the exact
  `Cargo.toml` version from the release, else a local
  `cargo build --release --locked` (rustup + mingw installed on demand).
- **v0.8.1** — resume checkpoints: `skoopub state mark --step <phase>` records a
  finished install phase in `%LOCALAPPDATA%\skoop\state.json`, `skoopub state
  resume --phases <phases.json>` prints the first phase without a checkpoint,
  and `skoopub state reset` starts a fresh run (markers kept). The pwsh handoff
  and a re-run after a crash can continue at the next phase instead of
  repeating the one-time setup and the phases already imported.
- **v0.3.0** — storage engine: disk scoring and writable-directory fallback
  (same rules as the deleted `core/storage/select.ps1`).
- **v0.4.0** — package provider: Scoop detection/installation/invocation.
- **v0.5.0** — execution engine: DAG scheduler with resource locks.
- **v0.6.0** — recovery: persistent state, checkpoints, resume.
- **v0.7.0** - feature migration of the remaining PowerShell steps.
- **v0.8.10** - the Tailscale phase is native only: `apps/tailscale/configure.ps1`
  and `core/setup/tailscale.ps1` are deleted. `skoopub tailscale` now also starts
  the service, sets it to Automatic and registers the tray in HKCU Run (the old
  `Start-TailscaleDaemon`), and `skoopub backup restore --script
  core/restore-backup.ps1 --app <name> [--user] [--force] [--fail-on]` owns the
  once-per-machine restore: markers, the polite Firefox close/relaunch and the
  parallel per-app copies. `install.ps1` and `core/bootstrap.ps1` call those
  commands; a missing exe now means the restores are skipped instead of falling
  back to PowerShell.
- **v0.8.15** - the installer runs the native config commands: `theme
  dark|wallpaper`, `shell policy|hook`, `mouse-setup install|dpi`, `vicinae
  configure|autostart`, `rio`, `unikey`, `firefox policy`, `default browser`,
  `sharex fix-printscreen`, `git`, `zed`, `komorebi apply`, `nushell`,
  `starship`, `marimo`, `librescoll`, `herdr setup-ssh` and `scoop installed`
  for `-SkipInstalled` (except `-RootOnly`, which must not count the old disk).
  Each step keeps its PowerShell script as the fallback when no exe resolves.
  The Komorebi pin watcher and taskbar auto-hide and the Nushell AutoRun entry
  still run from their scripts. YASB stays PowerShell until `yasb deploy`
  installs the theme's missing fonts; storage selection and the background repo
  clones stay PowerShell too.
- **v0.8.19** - four more PowerShell steps go native. `skoopub komorebi pin`
  (with a just-enough `komorebic state` JSON reader) keeps Rio left and Firefox
  right in the Terminal workspace, records its pid for `--stop` and arms its
  Startup shortcut; `skoopub storage init` ports `Initialize-ScoopStorage`
  (reuse / `--migrate` / `--partial-migrate`, dir creation, CLI seeding,
  `storage.json`, user env) and prints `storage-mode=` / `storage-env` lines for
  the shell, since a child cannot change its parent's environment;
  `skoopub tray install|start|status|remove` is the notification-area icon with
  a hand-declared `Shell_NotifyIconW` message loop, whose menu runs
  `skoopub backup cleanup`, and `skoop-cleanup` prefers the native cleanup;
  `skoopub mouse-setup driver inspect|stack|filters|integrity|events|report`
  ports the read-only PnP/INF/filter/signature inspection (the WMI twin lives in
  `skoopub-windows/src/wmi.rs`). Every PowerShell script stays as the no-exe
  fallback; `-SelectStorage` (interactive picker) and the PowerShell tray icon
  remain the only PowerShell paths in those areas.
- **v0.8.23** - the installer moves into the exe. `install.ps1` keeps its
  parameters, env mapping and `-Help`, then resolves `skoopub.exe` through
  `skoopub.ps1 -EnsureOnly` and runs `skoopub install`; nothing else happens in
  PowerShell. The flow (`crates/skoopub-engine/src/install.rs`) is one ordered
  list of `skoopub <command>` children with phase 1 fatal, the rest reported and
  continued, `--essentials-only` stopping after tailscale, per-phase checkpoints
  and one log with every child's output; the last PowerShell-only steps
  (Task Manager policy, activation, menu and storage picker, Scoop bootstrap,
  shim PATH, Rio/Herdr launch, AutoRun, OpenCode plugin) are inline. The phase
  runner is `skoopub scoop phases` with the manifests embedded, so an install
  needs no checkout. The `apps/*/configure.ps1` fallbacks are deleted in v0.8.34;
  `core/bootstrap.ps1` calls the native commands for the same steps.
- **v1.0.0** - native skoopub with parity; the Windows PowerShell installer can
  then be retired.

## v0.1.0 acceptance

Verified on 2026-11-29 with release `v0.1.0` (CI run 46246371467) and
`.\skoopub.ps1 doctor` on this machine:

- [x] CI builds and publishes the exe
- [x] release carries the exe and its SHA-256 (161,280 bytes + `.sha256`)
- [x] `skoopub.ps1` downloads, verifies the checksum and launches it
- [x] meaningful exit codes (`0` ok, `2` bad usage)

Still open, needs a second machine:

- [ ] runs with no Rust/Cargo installed (nothing in the exe shells out to cargo)
- [ ] runs on Windows 10 and 11
- [ ] no administrator rights needed
- [ ] an unwritable target directory falls back instead of failing
