# core/setup

## Purpose

The original PowerShell installer, split by area and dot-sourced in one scope. `install.ps1` no longer runs it: it fetches `skoopub.exe` and calls `skoopub install` (`crates/skoopub-engine/src/install.rs`), so these files are the manual/offline fallback kept until the native flow has run on a real machine.

## Ownership

- `console.ps1` - `Write-Step` / `Write-Ok`, Start Menu shortcuts, backup-user cache.
- `store.ps1` - storage selection and Scoop migration: prefers `skoopub storage init` (which returns `storage-mode=` / `storage-env NAME=value` lines the shell applies to itself) and keeps the PowerShell selector as the fallback, where `-SelectStorage` (the interactive picker) always stays.
- `runtime.ps1` - Scoop executable lookup, PATH refresh, pwsh re-launch, `Ensure-SkoopubExe` and `Get-SkoopubExe`.
- `menu.ps1` - gum picker and `-Menu`.
- `herdr.ps1` - Herdr remote (`skoopub herdr setup-ssh`, else `apps/herdr/setup-ssh.ps1`) and Herdr in Rio.
- `windows.ps1` - Task Manager policy, activation status, wallpaper (the fallback behind `skoopub theme wallpaper`).
- `apps.ps1` - pre-restore app installs, Firefox policy and default browser (the fallback behind `skoopub firefox policy` / `default browser`).
- `shell.ps1` - profile hook and execution policy (the fallback behind `skoopub shell hook|policy`).
- `repos.ps1` - UniKey detection, registered repo clones (background jobs, still PowerShell), shim lookup.
- `flow.ps1` - the ordered install steps.
- `flow.ps1` runs each step's native command when `Get-SkoopubExe` resolves the exe and keeps the PowerShell script as the fallback for a machine with no exe; `-SkipInstalled` asks `skoopub scoop installed`.
- `flow.ps1` checkpoints each finished phase with `skoopub state mark --step <phase>` (`%LOCALAPPDATA%\skoop\state.json`) and starts at `skoopub state resume --phases` on the next run, so a pwsh handoff, a crash or a re-run skips the phases that already ran. Mark after the phase callback: a phase whose callback threw must be retried.

## Local Contracts

- Dot-sourced in one scope; no exports, no context object, no module state. Nothing in the public install path loads them any more.
- Read `$repoRoot`, `$scoop`, the switches and `$script:` variables directly.
- No new behaviour belongs here: a new ordered step goes in `crates/skoopub-engine/src/install.rs` and a new app command in `crates/`.
- Keep the files working as the fallback; edit them only to delete code or hand a step to the native engine.
- Windows PowerShell 5.1 compatible and idempotent.

## Work Guidance

- Keep app-specific behavior in `apps/<app>/`; only genuinely shared logic belongs here.
- Piped installs (`irm ... | iex`) fetch these files to `%LOCALAPPDATA%\skoop`; a new file must be reachable there too.

## Verification

Run `tests/check-install.ps1` after any edit here. It parses every file, checks the `$setupHelpers` wiring and resolves the functions the flow calls.

## Child DOX Index

None; this directory has no durable sub-boundaries.
