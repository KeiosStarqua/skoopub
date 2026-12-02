# Backup and restore

Skoopub turns a Windows PC into a disposable workspace: sign-ins and app state are snapshotted to a remote host, then removed locally on shutdown. Reconnect on another machine and the workspace comes back.

## What is backed up

| Snapshot | Contents |
|---|---|
| Firefox | Profiles under `~/skoop-backups/firefox/<timestamp>/firefox` |
| Vicinae | `config`, `data`, `state` and `keychain/vicinae-master-key` (the Windows Credential Manager key the SQLCipher databases need); cache excluded |
| Atuin | `config.toml`, optional `server.toml`, and `data` with history/records/meta databases plus the `key` |
| Pear Desktop | `roaming` / `local` scopes with the `YouTube Music` / `Pear Desktop` userData; Chromium caches and `lockfile` excluded |
| OpenCode | `config/`, `state/` (no `service.json`/`locks`/`pty`) and `auth/` with an `opencode auth export` dump |
| SSH | `~/.ssh` key files (`id_*`, `*.pub`, `config`; not `known_hosts`) |
| Repos | The registered repo list (`repos.json`) |
| Claude Code | `~/.claude.json` and, from `~/.claude`, the login token (`.credentials.json`), settings, `CLAUDE.md`, history, `projects/` (sessions and memory), agents, commands, skills, hooks, rules, output styles, plans, todos, tasks and `plugins/` without downloaded `cache`/`marketplaces`. Native command only |
| LINE | `%LOCALAPPDATA%\LINE\Data` at `~/skoop-backups/line/<timestamp>/line/data`: the encrypted chat database, settings and login tokens; downloaded plugins excluded. Native command only |

Each app gets its own timestamp, so a failed upload never mixes snapshots.

## Claude Code

```powershell
skoopub backup claude                           # back up now
skoopub backup claude --install --every-hours 4 # repeat with the SkoopClaudeBackup task
skoopub backup claude --remove                  # delete the task
```

It never removes anything locally, and the shutdown cleanup also keeps Claude Code signed in (`--no-claude` skips its snapshot there). The PowerShell cleanup fallback does not include it. The task runs the `skoopub.exe` that installed it, so re-run `--install` after moving or replacing that path. Snapshots are not pruned, and they contain the login token and session transcripts, so protect the remote host.

There is no automatic restore yet. Copy `~/skoop-backups/claude/<timestamp>/claude/` back by hand: `.claude.json` to your user folder and the `.claude` contents into `~/.claude`, with Claude Code closed.

## LINE

```powershell
skoopub backup line            # back up now
skoopub backup line --dry-run  # preview
```

LINE for Windows has no history export: the desktop history lives in an AES-encrypted SQLite database (`.edb`) under `%LOCALAPPDATA%\LINE\Data\db`, and the key is issued by the LINE server at sign-in and tied to the account, not the PC. The snapshot copies the whole `Data` folder (LINE is closed first, downloaded plugins excluded), and the shutdown cleanup includes it automatically: after the upload verifies, `Data` is removed, which signs the account out (`--no-line` skips both). It is native only, like Claude Code.

Restore by hand: install LINE, keep it closed, copy `~/skoop-backups/line/<timestamp>/line/data/` to `%LOCALAPPDATA%\LINE\Data`, then sign in with the same account. The server hands out the same database key, so the copied history opens. Attachments are re-downloaded from the server; cached `.eimg` thumbnails are per-file encrypted and are not restorable.

## Shutdown cleanup

`skoopub backup shutdown-hook` (the native command `skoopub install` runs; `core/install-shutdown-hook.ps1` is the no-exe fallback) registers the per-user `SkoopCleanupOnShutdown` task, which runs `skoopub backup cleanup --user <ssh-user> --max-age-minutes 10`; `core/shutdown-cleanup-guard.ps1` delegates to the same command and `core/cleanup-before-shutdown.ps1` is the fallback when no `skoopub.exe` resolves. On shutdown/logoff it:

1. Starts Tailscale when needed and waits for the remote host to resolve.
2. Stages every snapshot, uploads them together in one tar stream compressed with `zstd -19 --long=27` (`tar -z` gzip when `zstd` is missing locally or on the host), unpacks it into the per-app `~/skoop-backups/<app>/<timestamp>/<app>` layout, verifies each remote copy, then removes the local copy's secrets.
3. Clears local sign-ins only after verification: GitHub CLI/git/Credential Manager, SSH keys, `tailscale logout`, Pear Desktop userData, LINE `Data` (the account database and login tokens), OpenCode credentials and Firefox `logins.json` / `key4.db`.

Controls:

| Flag | Effect |
|---|---|
| `-DryRun` | Preview, change nothing |
| `-BackupOnly` | Upload without wiping |
| `-NoSsh` | Leave SSH keys alone |
| `-NoPear` / `-NoOpenCode` | Leave that app untouched (no snapshot, no sign-out) |
| `-BackupPath <path>` | Stage an extra file/directory as `custom-<name>` |
| `-WipeStorageAuth` | Also remove auth/token files under the second-disk Scoop persist folder |

The same switches exist in kebab-case on the native command (`skoopub backup cleanup --help`: `--dry-run`, `--backup-only`, `--no-ssh`, `--no-pear`, `--no-opencode`, `--no-claude`, `--no-line`, `--backup-path`, `--wipe-storage-auth`, `--max-age-minutes`); the guard script and the shutdown task use it when `skoopub.exe` resolves.
`-User` / `SKOOP_BACKUP_USER` selects the SSH user; `install.ps1` caches it in `%LOCALAPPDATA%\skoop\backup-user`, so unattended runs need no prompt. `skoop-cleanup` in a managed shell runs the same script.

**Limit:** a crash, power loss or hard reset skips the task. The shutdown hook is a convenience, not a guarantee; keep anything irreplaceable in the remote backup or a separate backup.

## Restore

```powershell
.\core\restore-backup.ps1 -User <ssh-user>
```

It probes only the apps you ask for, downloads the newest timestamp per app independently (ssh-to-tar with an scp fallback), and merges the files back:

- Firefox into `%APPDATA%\Mozilla\Firefox` (close Firefox first). The snapshot's `profiles.ini`/`installs.ini` come from another install, so afterwards `skoopub firefox repair-profiles` drops the profiles that are not in the snapshot and points every install entry at the restored default; without it Firefox opens a fresh empty profile with no logins or extensions.
- Vicinae into `%LOCALAPPDATA%\vicinae`; the master key is written to Credential Manager **before** the copy. `skoopub vicinae restore` stops `vicinae-server` and the `node.exe` extension helper first (a live `node.exe` used to block the copy), and when the snapshot has no usable key it leaves `vicinae.db*` / `clipboard.db*` out so the local database is kept instead of being replaced by one that cannot be opened.
- Atuin into `%USERPROFILE%\.atuin`; stale `*.db-wal` / `*.db-shm` are removed first. Close other Atuin shells.
- Pear Desktop userData under `%APPDATA%`; cookies are DPAPI-encrypted, so another Windows user or machine may still ask for a Google sign-in.
- OpenCode `config` / `state` under `~/.config/opencode` and `~/.local/state/opencode`, then `opencode auth import` of `auth/export.json` (the CLI must be installed).
- SSH keys into `~/.ssh`; the repo list to `%LOCALAPPDATA%\skoop\repos.json`, which `install.ps1` prefers when cloning.

Switches: `-List` (latest stamp per app), `-Only firefox|vicinae|atuin|pear|opencode|ssh|repos`, `-Stamp <timestamp>`, `-DryRun`, `-NoBackup` (skip `.bak.<timestamp>`), `-NoRestart` (leave a stopped Vicinae server stopped).

## Cloudflare R2 transport

`--transport r2` sends the same package through the signed-in Cloudflare Wrangler CLI instead of ssh:

```powershell
wrangler login
$env:SKOOP_R2_BUCKET = "skoopub-backups"   # default
$env:SKOOP_R2_PREFIX = "skoop-backups"     # default
skoopub backup cleanup --transport r2 --backup-only
skoopub backup restore --transport r2 --stamp 20260101-010101
```

`skoopub install` installs `wrangler` with `npm install -g wrangler`. The default transport is `tailscale`, so R2 must be asked for. Wrangler has no object-list command, so an R2 restore needs `--stamp`; the last upload stamp is cached in `%LOCALAPPDATA%\skoop\backup\r2-last-stamp.txt`. Upload success is the CLI exit code, so the R2 path has no checksum verification yet (the ssh path still runs its own package verification).

## Automatic restore

The `tailscale` phase restores everything once per machine, after the node is online and before GitHub auth and repo clones: OpenCode first, then Vicinae/Pear/Firefox/Atuin in parallel, plus the SSH key and repo list. Markers in `%LOCALAPPDATA%\skoop\` (`*-restore.done`) make re-runs a no-op.

| Switch | Effect |
|---|---|
| `-ForceFirefoxRestore` / `-ForceAtuinRestore` | Repeat one restore |
| `-SkipFirefoxRestore` / `-SkipAtuinRestore` / `-SkipSshRestore` | Opt out |
| `-BackupUser <user>` | SSH user for unattended runs |

A failed OpenCode or Firefox restore aborts before auth/clones; other failures are non-fatal. Env equivalents: `SKOOP_FORCE_FIREFOX_RESTORE`, `SKOOP_FORCE_ATUIN_RESTORE`, `SKOOP_NO_FIREFOX_RESTORE`, `SKOOP_NO_ATUIN_RESTORE`, `SKOOP_NO_SSH_RESTORE`.

The Atuin, OpenCode and Vicinae archives contain credentials (Atuin's key and history, OpenCode's auth export, Vicinae's database key). Protect the remote host and the backup tree.
