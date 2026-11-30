# apps

## Purpose

One directory per managed application, holding that application's scripts, repo-managed configs, templates and fixes.

## Ownership

- `apps/<app>/` - everything specific to that app: `configure.ps1`, `setup.ps1`, `verify.ps1`, `uninstall.ps1`, templates and helpers.
- `apps/mouse/` - Rust wheel diagnostics source and its CLI wrapper.
- `apps/net-agent/` - standalone Rust crate (`net-agent.exe`): café hardware + LAN seat collection (`hardware` / `detect` / `report`), plus `push`, which POSTs `{"at":<unix>,"report":<report json>}` as JSON to `--url` (or `NET_AGENT_URL`) every `--interval-secs` (default 30, `--once` for a single tick that exits 1 on failure) via hand-declared WinHTTP in `src/http.rs`, and `setup.ps1`, which registers the per-user `\Skoop\NetAgentHeartbeat` scheduled task (AtLogOn, no execution limit, restarts on failure) with `-Status` / `-Remove` / `-NoStart`; its own `[workspace]` and a `rust-toolchain.toml` pinned to the GNU toolchain, so the root workspace and `crates/` stay untouched. Nothing calls `push` or `setup.ps1` from the installers yet.
- `apps/web/` - static consent landing page for the café agent; single `index.html`, no build step, no tracking; the form posts to a configurable `FORM_ENDPOINT` (mailto fallback when empty).
- `apps/yasb/`, `apps/komorebi/`, `apps/rio/`, `apps/zed/`, `apps/starship/` - repo-managed configs deployed to `%APPDATA%` / `%LOCALAPPDATA%` / `~`.

## Local Contracts

- Lowercase kebab-case names; do not repeat the app name in a file when the directory already identifies it.
- Standard script names: `configure.ps1`, `setup.ps1`, `install.ps1`, `uninstall.ps1`, `update.ps1`, `verify.ps1`, `enable-autostart.ps1`, `fix-<issue>.ps1`, `*.template.json`.
- Idempotent: check the current state before writing, starting or registering anything.
- Independent of the working directory; resolve repo paths from `$PSScriptRoot` + `Join-Path`.
- Windows PowerShell 5.1 compatible, no admin unless explicitly elevated.
- Never commit credentials, API keys, tokens or captured secrets; keep local secrets in untracked files.

## Work Guidance

- Deploy configs with timestamped backups unless `-NoBackup`; the scripts share that convention.
- Keep piped-install fetch lists in `install.ps1` in sync when adding a script that must exist before the checkout does.
- Root `AGENTS.md` documents each app and where it is called from.

## Verification

Re-run the affected script in a fresh `powershell` process and check the idempotent second run prints "already" instead of rewriting.

## Child DOX Index

None; each app directory is documented in the root File index.
