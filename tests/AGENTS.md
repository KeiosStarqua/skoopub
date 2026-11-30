# tests

## Purpose

Assert-based self-checks for the installer, with no Pester dependency.

## Ownership

- `check-install.ps1` - parses every installer file, checks that `install.ps1` loads exactly the `core/setup/*.ps1` files that exist, that the flow only calls defined functions, that every app in `scoop.json` sits in exactly one phase, and that every phase declares Scoop apps or unique winget ids.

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
