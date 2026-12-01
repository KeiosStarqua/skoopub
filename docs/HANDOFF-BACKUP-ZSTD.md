# Handoff: one-package zstd backup upload

Status: code done and unit-tested, **not yet exercised against the real remote**.
Read this before tagging.

## What changed

`skoopub backup cleanup` used to stage one app, upload it (`tar -czf` gzip), verify
it, and repeat per app: 9+ ssh connections and ~2.5x the bytes gzip leaves behind.

Now it stages every snapshot first, then uploads them in **one** `tar` stream
compressed with `zstd -19 --long=27` (`-T4`), unpacks it on the remote into a temp
folder and moves each app folder into the unchanged layout
`~/skoop-backups/<app>/<stamp>/<app>`, then verifies each app exactly as before.
Nothing is wiped until every verification passes.

Files:

- `crates/skoopub-backup/src/cleanup/upload.rs` - `send_all(staging, stamp, peer, &[Bundle], log)`:
  one home probe, one stream, per-app `verify`, `unpack_script` (pure, tested).
- `crates/skoopub-backup/src/cleanup/mod.rs` - `upload_all` stages everything, collects
  `Bundle`s, calls `send_all` once.
- `cleanup/claude.rs`, `cleanup/line.rs` - split into `stage_snapshot` + a standalone
  `send` that reuses `send_all` (so `backup claude` / `backup line` still work alone).
- `manifests/scoop.json`, `manifests/phases.json` - `main/zstd` added to phase 3 (`shell`).
- Docs: root `AGENTS.md`, `crates/AGENTS.md`, `docs/BACKUP_RESTORE.md`, `docs/PACKAGES.md`.

## Both ways stay supported

1. **New:** local `zstd` and remote `zstd` both found -> one zstd stream.
2. **Old compression:** `zstd` missing on either side -> the stream falls back to
   `tar -czf` gzip, still one package. (Windows bsdtar has no zstd and no xz:
   `-J` is advertised in its help but fails at runtime, so gzip is the only
   in-process fallback.)
3. **Old transport:** no `tar` locally or remotely -> per-folder `scp -r`, as before.

The remote layout is byte-for-byte what `core/restore-backup.ps1` already reads, so
restore needs no change. Restore stays one uncompressed `tar` archive **per app**
(remote `tar -cf -` into a local `.tar`, then `tar -xf` into the profile folder), so
the download side never sees the single package and is larger than what was uploaded:
Firefox alone is ~478 MB there vs 182 MB in the stream. Compressing the download is a
separate change.

## Measured on the real 478 MB Firefox staging folder

| Method | Size | Time (12 cores) |
|---|---|---|
| gzip -6 (before) | 246.7 MB | 12.9 s |
| zstd -9 | 221.0 MB | 3.5 s |
| zstd -19 | 216.3 MB | 26.1 s |
| **zstd -19 --long=27** | **182.3 MB** | 29.6 s |

64 MB less than gzip. At the café uplink (~0.5-1 MB/s) that is a minute of transfer
saved per run, and the 30 s of CPU hides behind the link.

## Remaining work

1. **First real run** (nothing above has touched the network):
   `skoopub backup cleanup --backup-only --user keios --force`
   Expect in the log: `compression: zstd -19 --long=27, one tar stream`,
   one `stream command:` line, `remote destination:` per app, one `upload verified:`
   line per app, then `remote backups verified`.
2. Check the remote: `ls ~/skoop-backups/*/*/` on the peer; each stamp must hold the
   app folder, and `.skoop-upload-*` must be gone.
3. Check the restore still reads it: `core/restore-backup.ps1 -List`.
4. **Then** bump `Cargo.toml` to 0.8.39 and `git tag -a v0.8.39` (skipped on purpose:
   a release was not tagged from unverified backup code).
5. Existing machines need `scoop install main/zstd`; the manifests cover fresh
   installs only. Without it the run silently uses gzip (by design).
6. Delete the leftover staging folder `%LOCALAPPDATA%\skoop\backup\2026-12-02-000338`
   (478 MB, from the interrupted run used for the measurement).
