# Architecture

`install.ps1` is the entry point: parameters, environment-variable mapping,
`-Help`, the piped-install cache, the repo lookup and the `-Menu` / Herdr-mode
branch. Everything else is dot-sourced from `core/setup/` in this order:

| File | Holds |
|---|---|
| `console.ps1` | `Write-Step` / `Write-Ok`, Scoop Start Menu shortcuts, backup-user cache |
| `store.ps1` | storage selection and Scoop migration (uses `core/storage/select.ps1`) |
| `runtime.ps1` | Scoop executable lookup, PATH refresh, the pwsh re-launch |
| `menu.ps1` | gum picker and the `-Menu` selector |
| `herdr.ps1` | Herdr remote pairing, starting Herdr inside Rio |
| `windows.ps1` | Task Manager policy, activation check, wallpaper |
| `tailscale.ps1` | daemon/tray start and the sign-in hint |
| `apps.ps1` | pre-restore app installs, Firefox policy and default browser |
| `shell.ps1` | profile hook, execution policy, profile load test |
| `repos.ps1` | UniKey detection, Scoop shims, `~/repos` clones |
| `flow.ps1` | the ordered install steps, dot-sourced last |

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
- App-specific work stays in `apps/<app>/` and is called from `flow.ps1`.
- `docs/CLI_REFERENCE.md` documents the options; `INSTALL_ORDER.md` the order.
- Re-runs must work: installed Scoop apps are skipped and every step checks
  before it writes.

## Native engine

`skoopub.exe` is a Cargo workspace: `crates/skoopub-cli` is the only binary, the
feature crates (`doctor`, `sharex`, `scoop`, `tailscale`, `firefox`) are internal
libraries over `core` and `windows`. It is built and shipped alongside the
installer, not instead of it. v0.1.x proves the pipeline: `cargo test --workspace
--locked`, `.github/workflows/release.yml` on a `v*` tag, the exe plus its
`.sha256` as release assets, and `skoopub.ps1` which downloads, verifies and runs
it. The workspace has no external dependencies. `doctor` reads only; `sharex`
writes ShareX's `HotkeysConfig.json` (and only that file); `scoop` and `tailscale`
read package and process state; `firefox` reads sessions and repoints shell
classes — so nothing in `install.ps1` depends on the binary and it stays safe to
run by hand. Crate boundaries and dependency direction: `crates/AGENTS.md`.
`docs/ROADMAP.md` owns the order and the acceptance criteria.
