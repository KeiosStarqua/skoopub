# manifests

## Purpose

Declarative inputs for the installer: which packages to install and in what order, and which git checkouts belong on the machine.

## Ownership

- `scoop.json` - single source of truth for Scoop buckets and apps, in `scoop export` shape (`{ Info, Source, Name }`, held packages may add `Version`).
- `phases.json` - ordered install phases; every app in `scoop.json` must appear in exactly one phase. A phase may also carry a `Winget` array of installer ids for apps Scoop does not have (the `line` phase installs LINE, `XPFCC4CD725961`, from the Store).
- `repos.json` - registered checkouts (`name`, HTTPS `url`, `branch`); `install.ps1` clones missing ones into `~/repos`.

## Local Contracts

- Keep the `{ Info, Source, Name }` shape and group apps by source; regenerate with `scoop export` and verify the diff.
- Every app added to `scoop.json` must also be assigned to a phase in `phases.json`; `core/scoop-phases.ps1` throws on an unassigned, duplicated or unknown app.
- A phase with no Scoop apps may list `Winget` ids instead; `core/scoop-phases.ps1` rejects ids that are not plain `Publisher.Product` style (`A-Za-z0-9._-`) and installs them with `winget install -e --id`.
- Buckets must exist before their apps; declare the bucket on the phase that needs it.
- Firefox is the deliberate exception: it keeps a pinned `Version` with `Info: "Held package"` and needs `scoop unhold` before an upgrade.
- No credentials, machine names or tailnet IPs.

## Work Guidance

- Adding a package: edit both manifests, then update the root inventory and `docs/PACKAGES.md`. Winget-only apps need only a `Winget` entry on a phase (no `scoop.json` change).
- `repos.json` is refreshed by `core/register-repos.ps1` (merge, not replace); manual entries are fine.

## Verification

Run `tests/check-install.ps1` for phase coverage and `scoop export` for manifest fidelity before committing.

## Child DOX Index

None.
