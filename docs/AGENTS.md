# docs

## Purpose

Long-form documentation that would overload the root `AGENTS.md`: installer architecture, the full option reference, and the package inventory.

## Ownership

- `ARCHITECTURE.md` - installer internals: the dot-source order and why there is no module. The repo-wide layer map is the root `ARCHITECTURE.md`.
- `CLI_REFERENCE.md` - long-form option reference for the installer and its scripts.
- `PACKAGES.md` - every package with installed size and measured install time.
- `QUICKSTART.md` - install scenarios, modes, logs and updates.
- `STORAGE.md` - disk selection and Scoop migration.
- `BACKUP_RESTORE.md` - snapshots, shutdown cleanup and restore.
- `SECURITY.md` - trust model, credentials and limits.
- `APPLICATIONS.md` - per-app configuration.
- `KEYBINDINGS.md` - desktop shortcuts and workspaces.
- `TROUBLESHOOTING.md` - known errors and fixes.
- `DEVELOPMENT.md` - build, test and release.
- `ROADMAP.md` - native engine migration plan.

## Local Contracts

- Markdown, no generated content committed without the command that produced it.
- Keep option names, defaults and env vars identical to the code; the root `AGENTS.md` and `README.md` stay the short form.
- No machine names, tailnet IPs, tokens or personal paths.

## Work Guidance

- Update the matching doc when a switch, default, env var or layout changes, in the same commit as the code.
- Prefer editing the existing section over adding a new one.

## Verification

Cross-check every documented switch against `install.ps1 -Help` and the script's parameter block.

## Child DOX Index

None.
