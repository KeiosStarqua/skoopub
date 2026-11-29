# crates

## Purpose

The Rust workspace behind `skoopub.exe`. One binary ships (`skoopub`), every other
crate is an internal library. No external dependencies: the binary has to build in
CI and run on a public Windows PC with no Rust installed.

## Ownership

Parent owns the workspace manifest, version, release profile and tag rules.

- `skoopub-cli` - `main.rs`, the help text, argument dispatch. The only `[[bin]]`.
- `skoopub-core` - Scoop root discovery, `find_program`, `field`, `VERSION`.
- `skoopub-windows` - process/service inspection, WinHTTP `http_get`, `spawn_detached`, `local_stamp`; the only crate with `unsafe`.
- `skoopub-doctor` - `doctor`: OS, tools on PATH, TEMP write probe.
- `skoopub-sharex` - `sharex --no-printscreen`; owns `apps/sharex/hotkeys.template.json` via `include_str!`.
- `skoopub-scoop` - `scoop installed|broken|repair`.
- `skoopub-tailscale` - `tailscale`: keep exactly one `tailscaled`.
- `skoopub-firefox` - `firefox status|backup|restore|repair`: `profiles`, `sessions`, `lz4`, `json`, `session_view`, `recovery`.
- `skoopub-gh` - `gh status|setup`: the stored account read from `hosts.yml` (never `gh auth status`), and the `gh auth login` + `gh auth setup-git` flow with a credential-helper check.
- `skoopub-yasb` - `yasb deploy|wallpapers`: `.env` from `apps/yasb/.env.example` via `include_str!`, theme fetch/patch into `~/.config/yasb` (`patch_config`/`patch_styles` are pure and tested), YASB start/reload, and the detached wallpaper clone job.
- `skoopub-komorebi` - `komorebi apply`: `whkdrc`/`komorebi.json` from `apps/komorebi` via `include_bytes!`, byte-identical compare and `.bak` on change, `komorebi --ffm` start or `komorebic replace-configuration`, then `komorebic enforce-workspace-rules` (the window-to-workspace move), whkd start/restart. The pin watcher and taskbar auto-hide stay in the PowerShell scripts.
- `skoopub-storage`, `skoopub-engine` - committed skeletons, no code yet. Their behaviour is still `core/storage/select.ps1` and `core/setup/flow.ps1`; fill them in the roadmap order.

## Local Contracts

- Dependency direction: `cli` → feature crates → `core` / `windows`. No library may depend on `skoopub-cli`, and no circular dependencies.
- Each command crate exposes `pub fn run(args: &[String]) -> Result<ExitCode, String>`; `doctor` exposes `pub fn run() -> ExitCode`. Everything else stays private or `pub(crate)`.
- Exit codes are behaviour: `0` ok, `1` a check failed, `2` bad usage. Keep messages and help text byte-identical when refactoring.
- `unsafe`, Win32 `extern "system"` bindings and `#[repr(C)]` structs belong in `skoopub-windows` only.
- Tests live next to the code they cover (`#[cfg(test)] mod tests`). Real fixture files go in `crates/skoopub-firefox/tests/fixtures/`.
- No new crate without code that needs it; no empty module files. A skeleton keeps its planned scope in its `lib.rs` doc comment until the port starts.
- One version: the root `[workspace.package]`; crates inherit with `version.workspace = true`.

## Work Guidance

- Add a command: new `crates/skoopub-<feature>` (Cargo.toml + `lib.rs` with `run`), a dependency plus one dispatch arm in `skoopub-cli`, a unit test, and a workspace version bump.
- Move code between crates without behaviour changes; splitting a crate into files is fine, splitting into crates requires a real boundary.
- Keep `cargo test --workspace` green and rebuild `target/release/skoopub.exe` before tagging.

## Verification

```powershell
cargo test --workspace --locked
cargo build --release --locked
.\target\release\skoopub.exe --help
```

`apps/mouse` is excluded from the workspace and still builds with `--manifest-path apps/mouse/Cargo.toml`.

## Child DOX Index

None.
