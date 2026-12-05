# Storage selection

A fresh install does not have to land on `C:`. Before logging or downloading anything, `skoopub install` asks `skoopub storage init` for a root (the picker is `--select-storage`).

## How a disk is chosen

- Fixed NTFS volumes only, with at least `-MinFreeGB` free (default 30).
- A real 64 KB write probe, not just a free-space reading.
- Unhealthy, offline and game-labelled volumes are excluded.
- A different physical disk or a `userdisk` volume scores higher than the system disk, but only when it has at least as much free space. A smaller drive never wins, so `C:` with 100+ GB free keeps the install even if a `userdisk` exists.
- The winner is persisted and reused, so the disk never changes between the pwsh handoff and resumed runs.
- A persisted or previously installed root is re-checked against the free-space rule. If its drive no longer has at least as much free space as the system drive (for example a diskless `B:` volume that shrank), selection re-runs and moves to the roomier drive instead of reusing it.

## What is redirected

The chosen root becomes `skoopub\scoop` plus `scoop-global`, `cache\scoop`, `temp`, `rustup`, `cargo`, and the uv/bun/npm caches. `SCOOP`, `SCOOP_GLOBAL`, `SCOOP_CACHE`, `TEMP`/`TMP`, `RUSTUP_HOME`, `CARGO_HOME`, `UV_CACHE_DIR`, `BUN_INSTALL_CACHE_DIR` and `npm_config_cache` are applied to the process and persisted as user variables. The choice is stored at `%LOCALAPPDATA%\skoop\storage.json`.

A fresh install passes `-ScoopDir` / `-ScoopGlobalDir` to the Scoop installer and sets `scoop config cache_path`. When a new root is chosen while Scoop already runs from another disk, the Scoop CLI (`apps\scoop`) and its shims are copied into the new root so package shims get a real `kiennq\shim.exe` template.

## Modes

| Mode | Command | Behaviour |
|---|---|---|
| Reuse existing Scoop | default | Keeps the detected root |
| Fresh install elsewhere | `.\install.ps1 -MigrateScoop` | New root, old one left alone |
| Partial migration | `.\install.ps1 -PartialMigrate` | Old apps/shims stay usable; only missing apps go to the new root |
| Pick a root | `.\install.ps1 -StorageRoot D:\skoopub` | Override scoring |
| Allow game drives | `.\install.ps1 -AllowGameDrives` | Include game-labelled volumes |
| Change the free-space floor | `.\install.ps1 -MinFreeGB 50` | Default 30 |
| Numbered prompt | `.\install.ps1 -SelectStorage` | Interactive choice |
| Report only | `.\install.ps1 -DiagnoseStorage` | Ranked table, changes nothing |

If selection fails, the installer warns and falls back to Scoop's default paths rather than failing the run.
