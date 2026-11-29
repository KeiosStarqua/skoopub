# .github

## Purpose

GitHub Actions workflows for this repository.

## Ownership

- `workflows/mouse-release.yml` - builds `skoopub-mouse.exe` on `mouse-v*` tags (or `workflow_dispatch`) with the GNU toolchain and attaches it to the GitHub Release.

## Local Contracts

- A workflow must not depend on secrets that are not documented in the root `AGENTS.md`.
- Release assets are consumable by `apps/mouse/configure.ps1`; keep the asset name and layout stable or update that script in the same change.
- Pin action versions; no floating `@main`.

## Work Guidance

- Build locally first with `.\apps\mouse\configure.ps1 -Build`; CI mirrors that command.

## Verification

Trigger `workflow_dispatch` on a branch and check the job log and attached asset before tagging.

## Child DOX Index

None.
