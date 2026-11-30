# Managed applications

The authoritative package list is [`manifests/scoop.json`](../manifests/scoop.json); installation order is [`manifests/phases.json`](../manifests/phases.json) and [PACKAGES.md](PACKAGES.md). This page covers what Skoopub configures beyond `scoop install`.

## Terminals and shell

| App | Managed by | Notes |
|---|---|---|
| Rio | `apps/rio/configure.ps1` | `config.toml` (font size 16) → `%LOCALAPPDATA%\rio`; hot-reloads |
| Herdr | phase 1 + `apps/herdr/setup-ssh.ps1` | Opens Rio in `~/repos` with Herdr; remote machines over Tailscale SSH |
| Vicinae | `apps/vicinae/configure.ps1`, `enable-autostart.ps1` | `Ctrl+Space` toggle via imported `keybinds.json`; Startup shortcut |
| Nushell | `apps/nushell/setup.ps1` | `n` → `nu` in PowerShell and cmd |
| Starship | `apps/starship/configure.ps1` | `starship.toml` → `~/.config`; cmd via Clink |
| Atuin / zoxide / fzf | `shell/profile.ps1` | History search and directory jumping in every shell |

## Desktop

| App | Managed by | Notes |
|---|---|---|
| Komorebi / whkd | `apps/komorebi/configure.ps1` | Tiling, 3px/2px gaps, 3px borders, hover-to-focus, workspace rules, taskbar auto-hide; [KEYBINDINGS.md](KEYBINDINGS.md) |
| YASB | `apps/yasb/configure.ps1` | Theme downloaded from the community catalog (no theme files committed); wallpaper widget and gallery |
| Seelen UI | `skoopub desktop default` (or `seelen`) | Bootstrap default full shell; replaces Komorebi + YASB. Installed on first use, Skoop Startup shortcut, back with `skoopub desktop komorebi` |
| Wallpapers | `apps/yasb/setup-wallpapers.ps1`, `install.ps1` | Shallow clone of `D3Ext/aesthetic-wallpapers`; random wallpaper, Fill mode |
| Dark mode | `core/set-dark-mode.ps1` | Apps + system theme, no-op when already dark |
| UniKey | `apps/unikey/configure.ps1` | Unicode + VNI, Vietnamese on, no startup dialog; `-Export` / `-Restore` |
| ShareX | `apps/sharex/fix-printscreen.ps1` | Releases PrtSc from the Snipping Tool; check-first |

## Development

| App | Managed by | Notes |
|---|---|---|
| Zed | `apps/zed/configure.ps1` | `settings.json`, `keymap.json`, `tasks.json`; extensions declared in settings |
| Git | `apps/git/setup-identity.ps1` | Global author identity; `-Local`, `-Name`, `-Email` |
| GitHub CLI | `apps/github/setup-auth.ps1` | `gh auth login` when no account is stored + `gh auth setup-git` |
| Firefox | `apps/firefox/policies.template.json` | Extensions, bookmarks toolbar, homepage, password-save off; version pinned in `manifests/scoop.json` |
| marimo | `apps/marimo/configure.ps1` | Merges `[display] theme = "dark"` into `~/.marimo.toml` |
| kbots | released `kbots.exe` (personal bucket) | CLI only; does not start the daemon |
| Ollama | `extras/ollama-full` | CLI + daemon/tray; models are user-pulled |

## Hardware and recovery

| App | Managed by | Notes |
|---|---|---|
| LibreScroll | `apps/librescoll/configure.ps1` | Inertial middle-button scrolling, digest-verified release, Startup shortcut |
| `skoopub-mouse` | `apps/mouse/configure.ps1`, `mouse.ps1` | Wheel diagnostics (Raw Input vs `WM_MOUSEWHEEL`), opt-in inversion fix, Logitech HID++ DPI |
| Backup / restore | `core/cleanup-before-shutdown.ps1`, `core/restore-backup.ps1` | [BACKUP_RESTORE.md](BACKUP_RESTORE.md) |

## Re-applying a configuration

Each `configure.ps1` is idempotent and backs up a changed original as `.bak.<timestamp>` unless `-NoBackup`:

```powershell
.\apps\zed\configure.ps1
.\apps\rio\configure.ps1
.\apps\komorebi\configure.ps1 -Restart
.\apps\yasb\configure.ps1 -Restart
.\apps\unikey\configure.ps1
.\core\set-dark-mode.ps1
```

## Adding a package

```powershell
scoop install <app>
scoop export | Out-File -Encoding utf8 manifests/scoop.json
```

Then add the app name to exactly one phase in `manifests/phases.json`; the installer throws when an app is unassigned, duplicated or unknown.
