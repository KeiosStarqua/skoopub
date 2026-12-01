# core/setup

## Purpose

The two installer helpers that a still-shipping PowerShell script dot-sources.
`install.ps1` no longer runs this directory: it fetches `skoopub.exe` and calls
`skoopub install` (`crates/skoopub-engine/src/install.rs`), and the legacy flow
that used to live here is gone.

## Ownership

- `console.ps1` - `Write-Step` / `Write-Ok`, Start Menu shortcuts, backup-user cache.
- `apps.ps1` - pre-restore app installs, Firefox policy and default browser (the fallback behind `skoopub firefox policy` / `default browser`).

Both are loaded by `apps/firefox/reinstall.ps1`, the no-exe fallback for
`skoopub firefox reinstall`.

## Local Contracts

- Dot-sourced, not imported: plain function definitions, no exports and no module state.
- Read `$repoRoot` and the caller's variables directly; do not rely on installer switches that no longer exist.
- No new behaviour belongs here: a new ordered step goes in `crates/skoopub-engine/src/install.rs` and a new app command in `crates/`.
- Windows PowerShell 5.1 compatible and idempotent.

## Work Guidance

- Do not re-create a PowerShell install flow. Anything shared belongs in the native engine.
- Keep app-specific behavior in `apps/<app>/`.

## Verification

Run `tests/check-install.ps1` after any edit here; it parses every file in this directory.

## Child DOX Index

None; this directory has no durable sub-boundaries.
