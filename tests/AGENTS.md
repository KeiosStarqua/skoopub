# tests

## Purpose

Assert-based self-checks for the installer, with no Pester dependency.

## Ownership

- `check-install.ps1` - parses every installer file, checks that `install.ps1` still prepares the exe through `skoopub.ps1` and runs `skoopub install`, that a stale `-Exe` build is rebuilt from the checkout's `Cargo.toml` version, that every PowerShell option of `install.ps1` is mapped onto a native flag (an unmapped switch would be dropped silently), and that every app in `scoop.json` sits in exactly one phase that declares Scoop apps or unique winget ids.

## Local Contracts

- Plain PowerShell asserts: print a failure and exit non-zero; no external modules.
- Windows PowerShell 5.1 compatible.
- Read-only against the repo; no installs, no network unless a check explicitly says so.

## Work Guidance

- Add a check whenever you add installer wiring (a helper file, a flow step, a phase) so a forgotten registration fails loudly.
- Keep the checks cheap; this runs during normal verification, not CI-only.

## Verification

Run `powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\check-install.ps1` in a fresh process; expect exit code 0.

## Child DOX Index

None.
