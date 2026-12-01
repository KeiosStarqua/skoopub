# Architecture

`install.ps1` is the entry point: parameters, environment-variable mapping,
`-Help`, the piped-install cache, the repo lookup and the `-Menu` / Herdr-mode
branch. Everything else is dot-sourced from `core/setup/` in this order:

| File | Holds |
|---|---|
| `console.ps1` | `Write-Step` / `Write-Ok`, Scoop Start Menu shortcuts, backup-user cache |
| `store.ps1` | storage selection and Scoop migration: prefers `skoopub storage init`, keeps `core/storage/select.ps1` for the no-exe / `-SelectStorage` path |
| `runtime.ps1` | Scoop executable lookup, PATH refresh, the pwsh re-launch |
| `menu.ps1` | gum picker and the `-Menu` selector |
| `herdr.ps1` | Herdr remote pairing, starting Herdr inside Rio |
| `windows.ps1` | Task Manager policy, activation check, wallpaper |
| `tailscale.ps1` | daemon/tray start and the sign-in hint |
| `apps.ps1` | pre-restore app installs, Firefox policy and default browser |
| `shell.ps1` | profile hook, execution policy, profile load test |
| `repos.ps1` | UniKey detection, Scoop shims, `~/repos` clones |
| `flow.ps1` | the ordered install steps of the legacy PowerShell flow (`core/bootstrap.ps1`); `skoopub install` is the live one |

Dot-sourcing keeps everything in the installer's own scope: the steps and the
helpers read `$repoRoot`, `$scoop`, `$script:RepoCloneJobs`, the switches and the
phase callbacks directly, and a helper that sets `$script:` state is visible to
the flow without exports. A `.psm1` module would isolate that scope and need every
installer variable handed over explicitly, which this repo cannot verify (there is
no test runner) and which a piped `irm ... | iex` run would have to bootstrap
before the first phase. Same reason there is no JSON manifest for the configure
steps: several of them need app-specific arguments (`-NoStart`, `-Restart`) and
their order follows the restore.

Rules that keep it simple:

- A helper is idempotent and only touches its own subject.
- App-specific work stays in `apps/<app>/` and is called from `flow.ps1`; the live installer calls the app's native `skoopub <command>` instead (`crates/`).
- `docs/CLI_REFERENCE.md` documents the options; `INSTALL_ORDER.md` the order.
- Re-runs must work: installed Scoop apps are skipped and every step checks
  before it writes.

## Native engine

`skoopub.exe` is the Cargo workspace under `crates/`: `skoopub-cli` is the only
binary, the feature crates are internal libraries over `core` and `windows`,
and `clap` (top-level help and dispatch) is the only external dependency.
Crate contracts live in `crates/AGENTS.md`,
the layer map in the root `ARCHITECTURE.md`. `skoopub.ps1` downloads the `v*`
release, verifies its SHA-256 and runs it. `install.ps1` runs the native command
for every step that has one and falls back to that step's PowerShell script when
no exe resolves, so the binary stays optional. `docs/ROADMAP.md` owns the order
and the acceptance criteria.
