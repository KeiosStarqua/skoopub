# core

## Purpose

Shared orchestration for both bootstraps and for the per-app scripts: Scoop phase imports, storage selection, dark mode, repo registration, and the shutdown backup/restore pipeline.

## Ownership

- `bootstrap.ps1` - older full bootstrap kept for `-File` usage from a clone.
- `scoop-phases.ps1` - validates `manifests/phases.json`, imports buckets and apps per phase, installs the phase's `Winget` ids, verifies each install. `Get-SkoopInstalledApps` asks `skoopub scoop installed` when the exe resolves and keeps the directory scan for `-RootOnly`.
- `storage/` - `select.ps1`, the NTFS volume picker and `skoopub` root resolver.
- `set-dark-mode.ps1` - single place for the OS theme.
- `cleanup-before-shutdown.ps1`, `install-shutdown-hook.ps1`, `shutdown-cleanup-guard.ps1` - the per-user shutdown backup and wipe: the hook registers `skoopub backup cleanup --user <u> --max-age-minutes <n>` and the guard delegates to it when the exe resolves; `cleanup-before-shutdown.ps1` is the fallback implementation for a machine without the exe.
- `restore-backup.ps1` - standalone snapshot restore companion.
- `register-repos.ps1` - refreshes `manifests/repos.json` from `~/repos`; prefers `skoopub repos scan` (same merge, `.bak`, `--dry-run`) when an exe resolves and keeps the PowerShell body as the fallback.
- `collect-environment-notes.ps1`, `setup/` - environment capture and the split installer helpers.

## Local Contracts

- Windows PowerShell 5.1 compatible: no PS7-only syntax, no ternaries, no `??`.
- Dot-sourced, not imported: no `.psm1`, no exports; callers rely on shared scope.
- Idempotent and independent of the current working directory; resolve paths from `$PSScriptRoot`.
- No admin requirement unless the script says so; report failures non-fatally when the caller can continue.
- Never log or commit credentials, tokens or keys.

## Work Guidance

- Keep the two bootstraps (`core/bootstrap.ps1` and `install.ps1` + `core/setup/`) consistent when shared behavior changes.
- `scoop-phases.ps1` owns phase validation; do not bypass it with `scoop install` calls from a bootstrap.

## Verification

Run `tests/check-install.ps1` after touching `install.ps1` or `core/setup/`, then re-run the affected script in a fresh `powershell` process.

## Child DOX Index

- [setup/AGENTS.md](setup/AGENTS.md) - the split installer helpers dot-sourced by `install.ps1`.
- [storage/AGENTS.md](storage/AGENTS.md) - the storage-root selector.
