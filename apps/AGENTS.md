# apps

## Purpose

One directory per managed application, holding that application's repo-managed configs, templates and fixes. The behavior that deploys them lives in `crates/skoopub-<app>`; there are no per-app PowerShell scripts.

## Ownership

- `apps/<app>/` - everything specific to that app: templates, `*.json` / `*.toml` configs, `.env.example`, `unikey.reg`, README notes.
- `apps/mouse/` - standalone Rust crate (`skoopub-mouse.exe`) and its diagnostics; `skoopub mouse-setup` installs and drives it.
- `apps/net-agent/` - standalone Rust crate (`net-agent.exe`): café hardware + LAN seat collection (`hardware` / `detect` / `report`), plus `push`, which POSTs `{"at":<unix>,"report":<report json>}` as JSON to `--url` (or `NET_AGENT_URL`) every `--interval-secs` (default 30, `--once` for a single tick that exits 1 on failure) via hand-declared WinHTTP in `src/http.rs`, and `setup.ps1`, which registers the per-user `\Skoop\NetAgentHeartbeat` scheduled task (AtLogOn, no execution limit, restarts on failure) with `-Status` / `-Remove` / `-NoStart`; its own `[workspace]` and a `rust-toolchain.toml` pinned to the GNU toolchain, so the root workspace and `crates/` stay untouched. Nothing calls `push` or `setup.ps1` from the installers yet.
- `apps/web/` - static consent landing page for the café agent; single `index.html`, no build step, no tracking; the form posts to a configurable `FORM_ENDPOINT` (mailto fallback when empty).
- `apps/yasb/`, `apps/komorebi/`, `apps/rio/`, `apps/zed/`, `apps/starship/`, `apps/marimo/`, `apps/vicinae/`, `apps/unikey/`, `apps/sharex/`, `apps/firefox/` - repo-managed configs and templates deployed by the matching `skoopub <app>` command.

## Local Contracts

- Lowercase kebab-case names; do not repeat the app name in a file when the directory already identifies it.
- Config files are the source of truth: deploy them from the crate with `include_str!` / `include_bytes!` so no checkout is needed.
- Never commit credentials, API keys, tokens or captured secrets; keep local secrets in untracked files.
- Never put machine names, tailnet IPs or personal paths in tracked files.

## Work Guidance

- Add or change config here, then re-run the matching `skoopub <app>` command; do not add a PowerShell script for it.
- The engine embeds these files at build time, so a config edit needs a rebuild (or a release) to reach a machine.
- Root `AGENTS.md` documents each app and the command that deploys it.

## Verification

Run the matching `skoopub <app>` command twice: the second run must print that the target is already up to date instead of rewriting it.

## Child DOX Index

None; each app directory is documented in the root File index.
