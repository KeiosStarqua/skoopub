# Architecture

Skoopub is a declarative Windows dev setup: Scoop packages plus repo-managed
configuration, restored on a fresh machine from one manifest. The repo ships two
things that never depend on each other at run time:

| Channel | Entry point | Built with | Job |
|---|---|---|---|
| PowerShell installer | `install.ps1` | PowerShell 5.1+ | provisions the machine end to end |
| Native engine | `skoopub.exe` | Rust workspace, no external crates | owns all new behaviour; runs with no Rust toolchain |

The PowerShell installer is the product until a behaviour exists in Rust and has
been verified on a real machine. New logic is written in Rust only; the scripts
stay as they are until the matching command replaces them.

```mermaid
flowchart LR
  user --> install["install.ps1"]
  install --> helpers["core/setup/*.ps1<br/>dot-sourced"]
  helpers --> phases["core/scoop-phases.ps1"]
  phases --> manifests["manifests/<br/>scoop.json · phases.json · repos.json"]
  helpers --> apps["apps/<app>/configure.ps1"]
  user --> boot["skoopub.ps1"]
  boot -->|download + SHA-256| exe["skoopub.exe"]
  exe --> crates["crates/*"]
  install -.->|no dependency| exe
```

## Repository map

| Path | Owns |
|---|---|
| `install.ps1`, `bootstrap.ps1`, `core/bootstrap.ps1` | public entry points: parameters, env mapping, `-Help`, piped-install cache, repo lookup |
| `core/setup/*.ps1` | the installer split by area, dot-sourced in one scope (file table: `docs/ARCHITECTURE.md`) |
| `core/*.ps1`, `core/storage/` | orchestration shared by the bootstraps: phases, storage selection, dark mode, backup/restore, repo registration |
| `apps/<app>/` | everything one managed application needs: `configure.ps1`, CLI wrappers, templates, fixes |
| `manifests/` | `scoop.json` (versions, source of truth), `phases.json` (order), `repos.json` (checkouts) |
| `shell/profile.ps1` | the PowerShell profile fragment both editions dot-source |
| `crates/` | the Rust workspace behind `skoopub.exe` (`crates/AGENTS.md` owns the crate contracts) |
| `tests/check-install.ps1` | assert-based self-check of the installer wiring |
| `docs/`, `ARCHITECTURE.md` | long-form docs and this map |
| `.github/workflows/` | release builds: `v*` → `skoopub.exe` + `.sha256`, `mouse-v*` → `skoopub-mouse.exe` |

## Native engine (`crates/`)

One workspace, one shipped binary (`skoopub-cli` → `skoopub.exe`). Dependency
direction is one-way: `cli` → command crates → `core` / `windows`. `apps/mouse`
is deliberately outside the workspace: it has its own `mouse-v*` release stream
and its own `target/`.

| Layer | Crates | Rule |
|---|---|---|
| Dispatch | `skoopub-cli` | arguments, help text, one arm per command; no business logic |
| Commands | `skoopub-doctor`, `-sharex`, `-scoop`, `-tailscale`, `-firefox`, `-gh` | one `pub fn run` per command, everything else private |
| Platform | `skoopub-windows` | the only crate with `unsafe`, `extern "system"` bindings and `#[repr(C)]` |
| Foundation | `skoopub-core` | Scoop roots, PATH lookup, the `label  value` report format |
| Planned | `skoopub-storage`, `skoopub-engine` | committed skeletons; their behaviour still lives in PowerShell |

Contracts that make the engine safe to hand out on a public PC:

- No external crate. The exe builds in CI, downloads in one request, and runs
  where nothing else is installed.
- Exit codes are API: `0` ok, `1` a check failed, `2` bad usage.
- Commands are read-mostly and say what they will do; anything destructive has a
  `--dry-run` and an idempotent second run.
- State is read from directories, never parsed out of English console output
  (`scoop list` is locale-dependent; `apps/<name>/current` is not).

## PowerShell installer

`install.ps1` only fetches `skoopub.exe` (through `skoopub.ps1 -EnsureOnly`) and
maps its options onto `skoopub install`; the ordered steps are
`crates/skoopub-engine/src/install.rs`. The old dot-sourced PowerShell flow in
`core/setup/*.ps1` is deleted; `core/bootstrap.ps1` keeps its own copy and is the
offline fallback for a clone with no exe.

The run has three entry forms — a bare `.\install.ps1`, a piped install, and
`-Menu` — that converge on the same flow:

1. Dark mode, execution policy, profile hook, ShareX PrtSc fix, mouse setup.
2. Storage selection (`skoopub storage init`) with a real write probe, then
   Scoop in the chosen root.
3. Phases from `manifests/phases.json`: terminal and Herdr first, then Tailscale
   (sign-in + snapshot restores), then shell, editors and apps.
4. Per-app work via `apps/<app>/configure.ps1`, idempotent and check-first.
5. Start Tailscale and ShareX from their Scoop shortcuts.

`install.ps1` re-launches itself in a new Herdr tab or PowerShell 7 window
because 5.1 mangles native stderr and BOM-less UTF-8. Piped runs have no
`$PSCommandPath`, so the installer caches itself under `%LOCALAPPDATA%\skoop` and
re-launches from that copy.

## Data on disk

| Path | Holds |
|---|---|
| `<scoop>\apps`, `<scoop>\persist`, `<scoop>\shims` | Scoop's world; the root may be any fixed NTFS volume |
| `%LOCALAPPDATA%\skoop\storage.json` | the chosen root and the env paths derived from it |
| `%LOCALAPPDATA%\skoop\install-<stamp>.log` | one transcript per installer run |
| `%LOCALAPPDATA%\skoop\restore\`, `*-restore*.done` | snapshot downloads and the once-per-machine markers |
| `%LOCALAPPDATA%\skoop\state.json` | native checkpoints written by `skoopub install` (one per finished step and phase) and by `skoopub state mark`; `skoopub state resume` prints the first phase without one, and `skoopub state clear` resets the file |
| `%LOCALAPPDATA%\skoopub\bin\skoopub.exe` | the cached release binary `skoopub.ps1` verifies and runs |
| `%APPDATA%`, `~/.config`, `Documents` | per-app config the `apps/*/configure.ps1` scripts deploy |

## Boundaries

1. **Rust only.** New behaviour lands in `crates/` with a unit test and a
   workspace version bump. The `*.ps1` installers are frozen legacy: edit them
   only to delete code or hand a step to `skoopub.exe`. No PowerShell fix is
   accepted, however small.
2. **Neither side requires the other.** The installer works with no Rust
   toolchain and no exe; the exe never shells out to a script to do its job.
3. **Idempotent, check-first.** Every step reads current state and prints
   "already …" instead of rewriting, so re-runs are cheap and safe.
4. **Installed means usable.** A Scoop app with a version folder but no `current`
   link is a killed install, not an installed app — that is what
   `skoopub scoop broken|repair` exists for.
5. **One version, one release.** The version lives in the root
   `[workspace.package]`; a pushed `v*` tag builds and publishes the exe.
6. **No secrets in the repo.** Credentials stay in untracked files
   (`.env`, `%LOCALAPPDATA%\skoop`), never in `apps/*` templates.

## Adding things

- **A command:** new `crates/skoopub-<feature>` with `run(args) -> Result<ExitCode, String>`,
  a dependency and one dispatch arm in `skoopub-cli`, a unit test, a workspace
  version bump, then `git tag -a v<version>` + `git push --follow-tags`.
- **An app:** `apps/<app>/configure.ps1` (idempotent, `$PSScriptRoot`-relative),
  an entry in `manifests/scoop.json` **and** in exactly one phase in
  `manifests/phases.json`, then the step in `crates/skoopub-engine/src/install.rs`
  (the PowerShell flow only for the fallback).

## Verification

```powershell
cargo test --workspace --locked
.\skoopub.ps1 doctor
powershell -File .\tests\check-install.ps1
```

## Where the details live

| Question | Document |
|---|---|
| What each file is, conventions, the package inventory | `AGENTS.md` |
| Crate ownership and contracts | `crates/AGENTS.md` |
| Dot-source order and why there is no module | `docs/ARCHITECTURE.md` |
| The exact order a run executes | `INSTALL_ORDER.md` |
| Every installer option | `docs/CLI_REFERENCE.md` |
| Migration order and acceptance criteria | `docs/ROADMAP.md` |
