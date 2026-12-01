# Development

There is no build system for the PowerShell side: the files are the product. The native engine is a small Rust crate.

## Layout

| Path | Role |
|---|---|
| `install.ps1` | Public entry point: parameters, env mapping, `-Help`, piped cache, repo lookup |
| `crates/skoopub-engine/src/install.rs` | Ordered install steps (`skoopub install`) |
| `core/*.ps1` | Offline fallbacks the bootstrap still needs (Scoop phases, restore, shutdown hook, dark mode, repo scan) |
| `core/bootstrap.ps1` | Offline fallback flow for a clone with no exe |
| `apps/<app>/` | Repo-managed configs and templates, deployed by `skoopub <app>` |
| `manifests/` | `scoop.json` (packages), `phases.json` (order), `repos.json` (checkouts) |
| `tests/check-install.ps1` | Assert-based self-check |
| `Cargo.toml`, `crates/` | Native `skoopub.exe` engine: one crate per command, one binary |

Architecture details: [ARCHITECTURE.md](ARCHITECTURE.md). Option reference: [CLI_REFERENCE.md](CLI_REFERENCE.md).

## Verify

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\check-install.ps1
```

Run it after touching `install.ps1`. It checks parsing, the option-to-flag mapping, that the entry point still prepares the exe and calls `skoopub install`, and phase coverage.

## Native engine

```powershell
cargo test --workspace --locked
cargo build --release --locked     # target\release\skoopub.exe
.\skoopub.ps1 doctor               # downloads, verifies and runs the latest release
.\skoopub.ps1 -Version 0.8.0 -BuildIfMissing -EnsureOnly   # prepare the checkout's version
```

`crates/skoopub-cli` is the only crate that produces a binary; the rest are libraries it links. A new command is a new crate plus one line in `crates/skoopub-cli/src/main.rs`. Crate boundaries: [../crates/AGENTS.md](../crates/AGENTS.md). The GNU toolchain needs the mingw `bin` on PATH (`dlltool` is not shimmed); `skoopub.ps1 -BuildIfMissing` adds it.

`install.ps1` never requires the Rust toolchain or the exe. It does call `Ensure-SkoopubExe` before the phases: the exact `Cargo.toml` version from the release, else `skoopub.ps1 -BuildIfMissing` builds it from the checkout (installing rustup + mingw when missing). A failure is non-fatal and the PowerShell steps stay the fallback. Migration order and acceptance criteria: [ROADMAP.md](ROADMAP.md).

## Release

The `Release skoopub.exe` workflow (`.github/workflows/release.yml`) runs on `v*` tags or manual dispatch:

1. `cargo test --workspace --locked`
2. `cargo build --release --locked`
3. Publishes `skoopub-x86_64-pc-windows-msvc.exe` and its `.sha256`.

```powershell
git tag v0.1.0
git push origin v0.1.0
```

Or trigger it manually:

```powershell
gh workflow run release.yml -f tag=v0.1.0
```

Keep `Cargo.toml`'s version, the tag and [ROADMAP.md](ROADMAP.md) in step.

## Documentation

- `README.md` is the project homepage and command center; keep it short.
- `AGENTS.md` is the file index and convention contract; update it when structure or behavior changes.
- `INSTALL_ORDER.md` is the exact run order.
- Child `AGENTS.md` files own their subtree (see the root Child DOX Index).

The managed-application table is maintained by hand for now. When it starts drifting, generate it from `manifests/scoop.json` behind explicit markers and fail CI on a stale section.
