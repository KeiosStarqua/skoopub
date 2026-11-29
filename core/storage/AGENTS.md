# core/storage

## Purpose

Chooses the disk that holds the `skoopub` root and returns it, so a fresh Scoop install lands on a healthy volume instead of `C:`.

## Ownership

- `select.ps1` - `Select-ScoopStorage`, `Test-StorageWritable`, `Show-SkoopStorageDiagnostics`, `Initialize-SkoopStorage` support.

## Local Contracts

- Dot-sourced (by `install.ps1` and the cached copy under `%LOCALAPPDATA%\skoop\core\storage`); no exports.
- Read-only except for the real 64 KB write probe and the `storage.json` write done by the caller.
- Never prompt: every choice has a switch (`-StorageRoot`, `-MinFreeGB`, `-AllowGameDrives`, `-SelectStorage`).
- Windows PowerShell 5.1 compatible.

## Work Guidance

- A new root is only usable when it is fixed NTFS, writable, not a game/offline volume, and has at least `-MinFreeGB` free.
- Keep the returned shape (`Drive`, `Label`, `FreeGB`, `Root`) stable; `install.ps1` consumes it.

## Verification

Run `.\install.ps1 -DiagnoseStorage` in a fresh `powershell` process and check the ranked table.

## Child DOX Index

None.
