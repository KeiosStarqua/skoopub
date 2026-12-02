# Architecture

`install.ps1` is a thin entry point: parameters, environment-variable mapping,
`-Help`, the `-Exe` escape hatch, the piped-install cache and the bootstrapper
lookup. It prepares `skoopub.exe` through `skoopub.ps1 -EnsureOnly` and forwards
every option to `skoopub install`. The ordered steps are
`crates/skoopub-engine/src/install.rs`; the per-app work is the native commands
in `crates/`.

The only PowerShell left in the repo is what the engine and the offline bootstrap
still call:

| File | Holds |
|---|---|
| `core/scoop-phases.ps1` | phase validation, bucket/app imports, winget ids, the install time table (`core/bootstrap.ps1`) |
| `core/bootstrap.ps1` | the offline fallback flow, for a machine with no exe |
| `crates/skoopub-backup/src/restore/` | the native snapshot restore (package download, per-app merge) |
| `core/install-shutdown-hook.ps1`, `core/shutdown-cleanup-guard.ps1` | the no-exe fallback for the scheduled cleanup task (`skoopub backup shutdown-hook`) |
| `core/cleanup-before-shutdown.ps1`, `core/set-dark-mode.ps1`, `core/register-repos.ps1` | no-exe fallbacks for the native backup cleanup, theme and repo scan |

There are no per-app scripts any more: `apps/<app>/` holds only configs and
templates, and `skoopub <app>` deploys them. The storage picker, PATH refresh,
pwsh re-launch, `-Menu`, Herdr launch, wallpaper, profile hook and repo clones are
all native (`crates/skoopub-storage`, `skoopub-shell`, `skoopub-theme`,
`skoopub-repos`, `skoopub-engine/src/inline.rs`).

Rules that keep it simple:

- A helper is idempotent and only touches its own subject.
- App-specific work stays in `apps/<app>/`; the live installer calls the app's native `skoopub <command>` instead (`crates/`).
- `docs/CLI_REFERENCE.md` documents the options; `INSTALL_ORDER.md` the order.
- Re-runs must work: installed Scoop apps are skipped and every step checks
  before it writes.

## Native engine

`skoopub.exe` is the Cargo workspace under `crates/`: `skoopub-cli` is the only
binary, the feature crates are internal libraries over `core` and `windows`,
and `clap` (top-level help and dispatch) is the only external dependency.
Crate contracts live in `crates/AGENTS.md`,
the layer map in the root `ARCHITECTURE.md`. `skoopub.ps1` downloads the `v*`
release, verifies its SHA-256 and runs it. `install.ps1` is only the fetcher and
the option mapping; the engine runs every step, so the binary is required and
`core/bootstrap.ps1` from a clone is the offline fallback. `docs/ROADMAP.md` owns
the order and the acceptance criteria.
