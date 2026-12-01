# Backup package + native restore

Status: implemented, unit-tested, **not yet run against the real remote**.
This file is the checklist for the first real run.

## What changed

1. **One package per run.** `skoopub backup cleanup` stages every app and
   uploads a single file, `~/skoop-backups/<stamp>.tar.zst`
   (`tar -cf - | zstd -19 --long=27 -T4`). It is written to
   `<stamp>.tar.zst.partial` and renamed only after ssh exits 0, so a broken
   upload never looks like a backup. Compression falls back to `tar -z` gzip
   when zstd is missing on either side; a host without `tar` still gets the old
   per-app `scp -r` folders.
2. **Verification before any wipe.** The remote runs `zstd -t` and then
   `zstd -dc <pkg> | tar -tf -`, and every app folder must appear with at least
   its `min_files` entries plus its required paths. Nothing is wiped on failure.
3. **Native restore.** `core/restore-backup.ps1` is deleted. `skoopub backup
   restore` (`crates/skoopub-backup/src/restore/`) finds the newest package (or
   a pinned `--stamp`), downloads it **once** with a 2 s progress line, unpacks
   the requested apps on this machine, and merges them with `.bak.<stamp>`
   copies. A machine without local zstd (first install, before the shell phase)
   has the remote decompress each app folder instead.
4. **Old snapshots still restore.** A stamp with no package is read from the
   legacy `~/skoop-backups/<app>/<stamp>/<app>` folders.
5. `main/zstd` is in `manifests/scoop.json` and the `shell` phase.

## Measured on the real 478 MB Firefox staging folder

| Method | Size | Time (12 cores) |
|---|---|---|
| gzip -6 (before) | 246.7 MB | 12.9 s |
| zstd -9 | 221.0 MB | 3.5 s |
| zstd -19 | 216.3 MB | 26.1 s |
| **zstd -19 --long=27** | **182.3 MB** | 29.6 s |

## First real run

1. `skoopub backup cleanup --backup-only --user keios --force`
   Expect: `compression: zstd -19 --long=27, one package`, one
   `stream command:`, `upload verified: package <n> files at
   <peer>:~/skoop-backups/<stamp>.tar.zst`.
2. On the peer: `ls ~/skoop-backups` must hold `<stamp>.tar.zst` and no
   `*.partial`, `*.tar.zst` must pass `zstd -t`.
3. `skoopub backup restore --list` then `--dry-run`, then one small app
   (`--app repos --force`) before a full restore.
4. Bump `Cargo.toml` and tag `v0.8.39` after that (the tag is deliberately not
   pushed from untested backup code).
5. Delete the leftover staging folder `%LOCALAPPDATA%\skoop\backup\2026-12-02-000338`.
