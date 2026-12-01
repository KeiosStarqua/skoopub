# core/setup

## Purpose

The implementation behind `install.ps1`, split by area and dot-sourced in one scope.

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

- Dot-sourced by `install.ps1`; no exports, no context object, no module state.
- Read `$repoRoot`, `$scoop`, the switches and `$script:` variables directly.
- A new helper file must be added to `$setupHelpers` in `install.ps1` (the same list drives the piped cache fetch).
- A new ordered step goes in `flow.ps1`, not in `install.ps1`.
- Windows PowerShell 5.1 compatible and idempotent.

## Work Guidance

- Keep app-specific behavior in `apps/<app>/`; only genuinely shared logic belongs here.
- Piped installs (`irm ... | iex`) fetch these files to `%LOCALAPPDATA%\skoop`; a new file must be reachable there too.

## Verification

Run `tests/check-install.ps1` after any edit here. It parses every file, checks the `$setupHelpers` wiring and resolves the functions the flow calls.

## Child DOX Index

None; this directory has no durable sub-boundaries.
