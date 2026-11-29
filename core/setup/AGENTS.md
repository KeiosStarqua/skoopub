# core/setup

## Purpose

The implementation behind `install.ps1`, split by area and dot-sourced in one scope.

## Ownership

- `console.ps1` - `Write-Step` / `Write-Ok`, Start Menu shortcuts, backup-user cache.
- `store.ps1` - storage selection and Scoop migration.
- `runtime.ps1` - Scoop executable lookup, PATH refresh, pwsh re-launch.
- `menu.ps1` - gum picker and `-Menu`.
- `herdr.ps1` - Herdr remote setup and Herdr in Rio.
- `windows.ps1` - Task Manager policy, activation status, wallpaper.
- `tailscale.ps1` - daemon/tray start and sign-in hint.
- `apps.ps1` - pre-restore app installs, Firefox policy and default browser.
- `shell.ps1` - profile hook and execution policy.
- `repos.ps1` - UniKey detection, registered repo clones, shim lookup.
- `flow.ps1` - the ordered install steps.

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
