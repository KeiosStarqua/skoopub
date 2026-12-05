# .github

## Purpose

GitHub Actions workflows for this repository.

## Ownership

- `workflows/release.yml` - on `v*` tags (or `workflow_dispatch`) runs `cargo test --workspace --locked`, builds `skoopub-cli` and publishes `skoopub-x86_64-pc-windows-msvc.exe` + `.sha256`; `skoopub.ps1` consumes those assets. `Swatinem/rust-cache@v2` with `shared-key: workspace` restores main's CI cache (it saves only on `main`; a tag build would otherwise upload a tag-scoped copy nobody reads).
- `workflows/cancel-fix.yml` - on `issues: closed`, cancels the queued/running `fix.yml` run whose run name is `Fix issue #<n>` and comments once. It reads run names, so `fix.yml` must keep its `run-name:` line.
- `workflows/fix.yml` - on an issue opened with `auto-report` (or any issue labelled `opencode-fix`): `npm install --global @opencode/cli`, `opencode run --standalone` on the issue body, then push `fix/issue-<n>` and `gh pr create`. It never merges; a run that changes nothing comments on the issue. The issue body is written to a file because a log tail breaks quoted arguments.
- `workflows/ci.yml` - on every push, PR and `workflow_dispatch`: `cargo test --workspace --locked`, `tests/check-install.ps1`, a release build, `install.ps1 -DiagnoseStorage` (entry point without installing) and `scoop phases --plan-only` from a directory with no manifests (the piped-install state). Its `Swatinem/rust-cache@v2` step uses the same `shared-key: workspace` as `release.yml`, so it populates the cache the tag build restores.
- `workflows/mouse-release.yml` - builds `skoopub-mouse.exe` on `mouse-v*` tags (or `workflow_dispatch`) with the GNU toolchain and attaches it to the GitHub Release.
- `workflows/net-agent-release.yml` - builds `net-agent.exe` on `net-agent-v*` tags (or `workflow_dispatch`) with the MSVC stable toolchain and attaches the exe + `.sha256` to the GitHub Release.

## Local Contracts

- A workflow must not depend on secrets that are not documented in the root `AGENTS.md`. `fix.yml` needs `OPENCODE_API_KEY` (or `ANTHROPIC_API_KEY` with a matching `vars.OPENCODE_MODEL`) and `release.yml` bakes `SKOOP_REPORT_TOKEN` (Issues: write on this repo) into the exe; both are documented there.
- `fix.yml` opens a pull request and never merges. The agent may change any tracked file, so treat its branch as unreviewed code.
- Release assets are consumable by `skoopub mouse-setup install`; keep the asset name and layout stable or update that command in the same change.
- `net-agent.exe` plus `net-agent.exe.sha256` (lowercase hex, two spaces, ascii) are the published net-agent assets; keep those names and that layout stable.
- `apps/mouse` is excluded from the workspace, so `--manifest-path apps/mouse/Cargo.toml` keeps building into `apps/mouse/target/`. Moving it into `crates/` means updating the workflow asset path and `skoopub mouse-setup install` together.
- Pin action versions; no floating `@main`.
- The dependency cache is scoped by `shared-key`, the Rust toolchain and a hash of every `Cargo.toml`/`Cargo.lock`: a lockfile or toolchain change restores the previous key and rebuilds only the changed dependencies. Caches are branch-scoped, so workflows that only run on tags (`mouse-release`, `net-agent-release`) have nothing to restore and carry no cache step.

## Work Guidance

- Build locally first with `cargo build --release --manifest-path apps/mouse/Cargo.toml`; CI mirrors that command.

## Verification

Trigger `workflow_dispatch` on a branch and check the job log and attached asset before tagging.

## Child DOX Index

None.
