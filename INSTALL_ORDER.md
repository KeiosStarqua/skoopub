# Install order

`skoopub install` runs every step **sequentially**; there is no DAG. Package order
comes from `manifests/phases.json` (phase order, then app order inside a phase)
and versions from `manifests/scoop.json`. On PowerShell 7, app imports **within
one phase** may run concurrently (default `-ThrottleLimit 4`); the script waits
for all of them before the next phase or callback, so phase order is unchanged.
`-ThrottleLimit 1` and Windows PowerShell 5.1 run app imports sequentially.
This file mirrors the engine; when the order changes, change
`crates/skoopub-engine/src/install.rs` (or the manifest) first and then update
this page.

`install.ps1` only fetches the exe and forwards its options: the steps below
are `crates/skoopub-engine/src/install.rs` (the native flow), and the PowerShell
file that used to hold them (`core/setup/flow.ps1`) is the offline fallback run
by `core/bootstrap.ps1`.

Every step that has a native command runs `skoopub <command>` when
`Get-SkoopubExe` resolves the exe, and keeps the PowerShell script as the
fallback for a machine with no exe yet. `Ensure-SkoopubExe` runs before the
phases, so the steps above it (dark mode, shell, mouse) only go native when a
previous run already left the exe; the rest use it on every run. The steps with
no native command (Task Manager policy, activation, Scoop itself, YASB, the
background repo clones) stay PowerShell.

`core/bootstrap.ps1` is the older `-File` bootstrap and does not follow this list.

## Phase 1 — `core-terminal` (fatal on failure)

Terminal and launcher first, so the rest of the run has a usable shell.

1. git, pwsh, rio, alacritty, wezterm
2. herdr, herdr-core
3. vicinae
4. JetBrainsMono-NF, JetBrainsMono-NF-Propo

After the phase, in this order:

1. Refresh this process's `PATH` from the registry and resolve Scoop executables
   from the Scoop roots, so apps installed in this phase are visible without
   opening a new shell.
2. When a Herdr tab handoff is planned, deploy the Rio config (`skoopub rio`,
   else `apps/rio/configure.ps1`: font size / zoom) and open Rio in `~/repos`
   with Herdr already running, using the
   resolved pwsh 7 executable (`-NoAutoHerdr` opts out). Skipped when a Rio
   window is already open, so repeated install runs do not stack terminals.
   Before Rio opens, `skoopub vicinae configure` + `autostart` (else
   `apps/vicinae/configure.ps1` + `enable-autostart.ps1`) run and start the
   server, so the launcher is usable during the download phases.
3. The pwsh handoff: a Windows PowerShell 5.1 process stops here and the rest
   runs in a new **`skoop setup` Herdr tab** when Herdr is available; otherwise
   a **new PowerShell 7 window** is used. Both keep `-NoExit` so the summary
   stays on screen, and piped runs use a cached copy of `install.ps1`.
   `-NoHerdrTab` / `SKOOP_NO_HERDR_TAB=1` forces the standalone window.
4. The child re-runs the script (installed apps are skipped) and deploys the Rio
   config / opens Rio with Herdr itself, so steps 2 and 4 are idempotent.

Rio is deliberately installed before Herdr; Vicinae is only installed here and
configured later, after its backup restore.

## Phase 2 — `tailscale` (fatal on failure; `-EssentialsOnly` stops here)

Installs Tailscale, then the callback does everything that needs the network:

1. Install OpenCode, Firefox and Pear Desktop from their `manifests/scoop.json`
   entries (their restores need the CLI / the browser profile / the app's
   signed-in userData; skipped with `-EssentialsOnly`), then write the Firefox
   policy (`skoopub firefox policy`, else `Install-FirefoxPolicies`), because the
   restore relaunches Firefox and only that start installs the policy extensions
   (mymind, IDCAC).
2. Start the Tailscale daemon.
3. `skoopub tailscale sign-in`: `tailscale up --qr` in the current console (the
   installer already runs in pwsh 7), wait until online, then
   `skoopub tailscale tag` to advertise `tag:public-client` (the tailnet ACL may
   only let tagged devices reach acer-ubuntu). `skoopub backup restore` then
   restores OpenCode first, followed by Vicinae, Pear Desktop, Firefox and Atuin
   in parallel child processes with the once-per-machine markers. The native
   `skoopub tailscale tag` also offers
   `skoopub herdr setup-ssh` the moment the node is connected, so the Herdr
   machine is saved during this phase (and before the restores block) instead of
   after the apps phase; `SKOOP_SKIP_HERDR=1` skips the offer and the later
   `Connect-HerdrRemote` step stays as the fallback for a machine without the
   exe.
4. Restore the SSH key (`core/restore-backup.ps1 -Only ssh`).
5. Restore the registered repo list (`-Only repos`).
6. Apply the Vicinae config (Ctrl+Space) and autostart on top of the restored data
   (`skoopub vicinae configure` + `autostart`).
7. `gh auth login` / `gh auth setup-git`, so private checkouts can authenticate.
8. Clone skoopub into `~/repos\skoopub`, then every missing repo from the restored
   (or shipped) `repos.json` **in the background** (`%LOCALAPPDATA%\skoop\repo-clone-<name>.log`).
   Phase 3 starts immediately; `Complete-RegisteredRepoClones` reports each clone
   near the end of the run.

## Phase 3 — `shell`

7zip, charm-gum, nu, zoxide, atuin, starship, clink, delta, fzf, ripgrep, fd, bat,
jq, less, btop-lhm, mise, uv, gh, opencode, cursor-cli.

## Phase 4 — `editors`

vscode, zed, opencode-desktop, lazygit, rustup, mingw, bun.

## Phase 5 — `apps` (`unikey` is skipped when it is already installed)

firefox, sharex, grok-bot, pear-desktop, chatgpt, blender, yasb, komorebi, whkd,
cava, ollama-full, unikey, kbots.

## Phase 6 — `line` (winget)

`LINE.LINE`, the LINE messaging app, because no Scoop bucket carries it. Each id
on a phase's `Winget` list is skipped when `winget list --id <id> --exact` finds
it, otherwise installed with `winget install -e --id <id>`, and timed in the
same `package times:` table. A missing `winget` (App Installer absent) marks the
phase failed without aborting the run.

Each phase adds its buckets first, then imports its apps in the order above —
concurrently on PowerShell 7 (up to `-ThrottleLimit`, so completion order can
differ from the list). Apps already installed are left out (`-ForceInstall`
re-imports them). A phase 1 failure aborts the run; later phase failures are
reported and the remaining phases still run.

## Before the phases (every run)

1. Storage selection (`core/storage/select.ps1`), before logging or any download:
   for a fresh Scoop only, rank fixed NTFS volumes with at least `-MinFreeGB`
   (30) free, exclude game labels and non-writable volumes, prefer another disk
   or `userdisk`, then persist the choice to `%LOCALAPPDATA%\skoop\storage.json`
   and the user environment. An existing Scoop is reused unless `-MigrateScoop`
   (fresh root, C: apps not counted as installed) or `-PartialMigrate` (old
   apps/shims stay, only missing apps install on the new root); `-StorageRoot`
   overrides, `-SelectStorage` prompts, `-DiagnoseStorage` exits after the report.
2. Mode selection: Full by default; `-Menu` opts into the selector, `-HerdrPeer`
   runs only the Herdr connection.
3. Locate the checkout, or download the repo files to `%LOCALAPPDATA%\skoop`.
4. Dark Mode (`skoopub theme dark`, else `core/set-dark-mode.ps1`) — no network,
   so the rest is already dark.
5. Execution policy + the repo-managed profile hook (`skoopub shell policy` and
   `skoopub shell hook`, else `Set-SkoopExecutionPolicy` + `Install-ProfileHook`),
   then verify the profile loads in a fresh shell.
6. skoopub-mouse install + the Logitech DPI value (`skoopub mouse-setup install`
   and `dpi --value <n>`, else `apps/mouse/configure.ps1` + `mouse.ps1 dpi`),
   early, before the slow downloads; the PowerShell fallback needs step 5
   because that CLI is a `.ps1`.
7. Clear the Task Manager policy.
8. Check Windows activation (and activate when it is not).
9. Install Scoop when its shims are missing; a fresh install receives
   `-ScoopDir` / `-ScoopGlobalDir` from the selected root and sets
   `scoop config cache_path` to its cache.
10. Put the shims on PATH and cache the backup user.
11. Install git when missing — buckets are git repos.
12. Run the phases above.

## After the phases

1. UniKey config (`skoopub unikey [--force]`, else `apps/unikey/configure.ps1`):
   Unicode + VNI, Vietnamese on, startup shortcut.
2. Firefox policies (`skoopub firefox policy`) and default browser
   (`skoopub default browser firefox`), else the two PowerShell helpers.
3. Start Tailscale and tag this device.
4. Herdr remote peer (`skoopub herdr setup-ssh`, else `apps/herdr/setup-ssh.ps1`;
   interactive; `-HerdrPeer` / `-Peer`).
5. Default Rust toolchain: GNU, only when no toolchain is active.
6. ShareX PrtSc fix (`skoopub sharex fix-printscreen`, check-first).
7. Git author identity (`skoopub git`).
8. Zed settings, keymap and tasks (`skoopub zed`).
9. Komorebi: `skoopub komorebi apply` deploys whkdrc/komorebi.json, starts the
   daemon and whkd, then `apps/komorebi/configure.ps1` adds the Rio/Firefox
   column watcher and the taskbar auto-hide (its Explorer restart runs last).
10. YASB theme, fonts and the wallpaper clone, then start the bar
    (`apps/yasb/configure.ps1`; the theme font install and the first-run reload
    are not in `skoopub yasb deploy`).
10a. `skoopub desktop default` applies the shell configured by `DEFAULT_SHELL`
    in the Rust desktop crate (Seelen UI): it installs Seelen on first use,
    stops Komorebi/whkd/YASB and registers the Skoop Seelen Startup shortcut.
11. Wallpaper restrictions + a random desktop wallpaper (`skoopub theme
    wallpaper [--path <file>]`, needs the YASB clone).
12. Nushell `n` shortcut: `skoopub nushell` writes the launcher, then
    `apps/nushell/setup.ps1` writes the cmd AutoRun entry.
13. Starship prompt (`skoopub starship`: PowerShell + Clink for cmd).
14. marimo dark mode (`skoopub marimo`).
15. ponytail plugin for OpenCode (skipped when already listed).
16. Shutdown cleanup hook.
17. LibreScroll install + startup shortcut (`skoopub librescoll`).
18. Start Tailscale and ShareX from their `Scoop Apps` Start Menu shortcuts when
    they are not already running.

Why these boundaries matter:

- Scoop before git, because the git install uses Scoop; git before the phases,
  because bucket setup is git.
- Tailscale and its restores before GitHub auth and any clone, because the
  snapshots and private repos live behind the tailnet.
- OpenCode and Firefox before their restores, because one needs `opencode auth
  import` and the other needs its profile in place.
- Vicinae config/autostart after its restore, so the repo-managed keybinds win;
  the same two scripts also run right after phase 1 so Ctrl+Space works during
  the downloads (both are idempotent, the later run wins).
- YASB before the wallpaper step, because that step reuses the wallpaper clone.
- Tray apps last, so nothing they spawn is disturbed by an Explorer restart.
- A phase boundary is a barrier: buckets and every app import in that phase
  finish (or fail) before `AfterPhase` or the next phase starts.

## Where to change the order

- Package order: `manifests/phases.json` (phase and app order). It is the
  machine-readable plan - there is no separate `install-plan.json` or DAG, and
  `core/scoop-phases.ps1` rejects unassigned, duplicated or unknown apps. A
  `Winget` list on a phase adds winget installs after that phase's Scoop apps.
- Step order: the numbered sections of `crates/skoopub-engine/src/install.rs`; keep the
  help text, `README.md`, `AGENTS.md` and this file in sync.
- Concurrency inside a phase: `-ThrottleLimit` on `install.ps1` /
  `Invoke-SkoopPhases` (or `SKOOP_THROTTLE`); it never changes the order above.
