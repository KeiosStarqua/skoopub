# .github

## Purpose

GitHub Actions workflows for this repository.

## Ownership

- `workflows/release.yml` - on `v*` tags (or `workflow_dispatch`) runs `cargo test --workspace --locked`, builds `skoopub-cli` and publishes `skoopub-x86_64-pc-windows-msvc.exe` + `.sha256`; `skoopub.ps1` consumes those assets.
- `workflows/ci.yml` - on every push, PR and `workflow_dispatch`: `cargo test --workspace --locked`, `tests/check-install.ps1`, a release build, `install.ps1 -DiagnoseStorage` (entry point without installing) and `scoop phases --plan-only` from a directory with no manifests (the piped-install state).
- `workflows/mouse-release.yml` - builds `skoopub-mouse.exe` on `mouse-v*` tags (or `workflow_dispatch`) with the GNU toolchain and attaches it to the GitHub Release.
- `workflows/net-agent-release.yml` - builds `net-agent.exe` on `net-agent-v*` tags (or `workflow_dispatch`) with the MSVC stable toolchain and attaches the exe + `.sha256` to the GitHub Release.

## Local Contracts

- A workflow must not depend on secrets that are not documented in the root `AGENTS.md`.
- Release assets are consumable by `skoopub mouse-setup install`; keep the asset name and layout stable or update that command in the same change.
- `net-agent.exe` plus `net-agent.exe.sha256` (lowercase hex, two spaces, ascii) are the published net-agent assets; keep those names and that layout stable.
- `apps/mouse` is excluded from the workspace, so `--manifest-path apps/mouse/Cargo.toml` keeps building into `apps/mouse/target/`. Moving it into `crates/` means updating the workflow asset path and `skoopub mouse-setup install` together.
- Pin action versions; no floating `@main`.

## Work Guidance

- Build locally first with `cargo build --release --manifest-path apps/mouse/Cargo.toml`; CI mirrors that command.

## Verification

Trigger `workflow_dispatch` on a branch and check the job log and attached asset before tagging.

## Child DOX Index

None.
