# core

## Purpose

Shared orchestration for both bootstraps and the leftover PowerShell-only steps: Scoop phase imports, dark mode, repo registration, and the shutdown backup/restore pipeline.

## Ownership

- `bootstrap.ps1` - older full bootstrap kept for `-File` usage from a clone; the per-app steps call the native `skoopub <command>`.
- `scoop-phases.ps1` - validates `manifests/phases.json`, imports buckets and apps per phase, installs the phase's `Winget` ids, verifies each install. `Get-SkoopInstalledApps` asks `skoopub scoop installed` when the exe resolves and keeps the directory scan for `-RootOnly`.
- `set-dark-mode.ps1` - single place for the OS theme in the offline bootstrap.
- `cleanup-before-shutdown.ps1`, `install-shutdown-hook.ps1`, `shutdown-cleanup-guard.ps1` - the per-user shutdown backup and wipe: the hook registers `skoopub backup cleanup --user <u> --max-age-minutes <n>` and the guard delegates to it when the exe resolves; `cleanup-before-shutdown.ps1` is the fallback implementation for a machine without the exe.
- `restore-backup.ps1` - standalone snapshot restore companion (the last large PowerShell port, tracked in `docs/REMAINING_JOBS.md`).
- `register-repos.ps1` - refreshes `manifests/repos.json` from `~/repos`; prefers `skoopub repos scan` (same merge, `.bak`, `--dry-run`) when an exe resolves and keeps the PowerShell body as the fallback.

## Local Contracts

- Windows PowerShell 5.1 compatible: no PS7-only syntax, no ternaries, no `??`.
- Dot-sourced, not imported: no `.psm1`, no exports; callers rely on shared scope.
- Idempotent and independent of the current working directory; resolve paths from `$PSScriptRoot`.
- No admin requirement unless the script says so; report failures non-fatally when the caller can continue.
- Never log or commit credentials, tokens or keys.
- App configuration is never added here: it belongs in the app's crate (`crates/skoopub-<app>`).

## Work Guidance

- Keep `core/bootstrap.ps1`, the offline fallback, working when shared behavior changes; it carries its own copy of the flow and loads only `scoop-phases.ps1`.
- `scoop-phases.ps1` owns phase validation; do not bypass it with `scoop install` calls from a bootstrap.
- New per-app behavior goes into a crate and is called as `skoopub <command>`; do not add a PowerShell fallback.

## Verification

Run `tests/check-install.ps1` after touching `install.ps1` or `core/`, then re-run the affected script in a fresh `powershell` process.

## Child DOX Index

None.
