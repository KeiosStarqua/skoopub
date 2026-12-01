# Managed applications

The authoritative package list is [`manifests/scoop.json`](../manifests/scoop.json); installation order is [`manifests/phases.json`](../manifests/phases.json) and [PACKAGES.md](PACKAGES.md). This page covers what Skoopub configures beyond `scoop install`.

## Terminals and shell

| App | Managed by | Notes |
|---|---|---|
| Rio | `skoopub rio` | `config.toml` (font size 16) → `%LOCALAPPDATA%\rio`; hot-reloads |
| Herdr | phase 1 + `skoopub herdr setup-ssh` | Opens Rio in `~/repos` with Herdr; remote machines over Tailscale SSH |
| Vicinae | `skoopub vicinae configure`, `skoopub vicinae autostart` | `Ctrl+Space` toggle via imported `keybinds.json`; Startup shortcut |
| Nushell | `skoopub nushell` | `n` → `nu` in PowerShell and cmd |
| Starship | `skoopub starship` | `starship.toml` → `~/.config`; cmd via Clink |
| Atuin / zoxide / fzf | `shell/profile.ps1` | History search and directory jumping in every shell |

## Desktop

| App | Managed by | Notes |
|---|---|---|
| Komorebi / whkd | `skoopub komorebi apply` | Tiling, 3px/2px gaps, 3px borders, hover-to-focus, workspace rules, taskbar auto-hide; [KEYBINDINGS.md](KEYBINDINGS.md) |
| YASB | `skoopub yasb deploy` | Theme downloaded from the community catalog (no theme files committed); wallpaper widget and gallery |
| Seelen UI | `skoopub desktop default` (or `seelen`) | Bootstrap default full shell; replaces Komorebi + YASB. Installed on first use, Skoop Startup shortcut, back with `skoopub desktop komorebi` |
| Wallpapers | `skoopub yasb wallpapers`, `install.ps1` | Shallow clone of `D3Ext/aesthetic-wallpapers`; random wallpaper, Fill mode |
| Dark mode | `core/set-dark-mode.ps1` | Apps + system theme, no-op when already dark |
| UniKey | `skoopub unikey` | Unicode + VNI, Vietnamese on, no startup dialog; `--export` / `--restore` |
| ShareX | `skoopub sharex fix-printscreen` | Releases PrtSc from the Snipping Tool; check-first |

## Development

| App | Managed by | Notes |
|---|---|---|
| Zed | `skoopub zed` | `settings.json`, `keymap.json`, `tasks.json`; extensions declared in settings |
| Git | `skoopub git` | Global author identity; `--local`, `--name`, `--email` |
| GitHub CLI | `skoopub gh setup` | `gh auth login` when no account is stored + `gh auth setup-git` |
| Firefox | `apps/firefox/policies.template.json` | Extensions, bookmarks toolbar, homepage, password-save off; version pinned in `manifests/scoop.json` |
| marimo | `skoopub marimo` | Merges `[display] theme = "dark"` into `~/.marimo.toml` |
| kbots | released `kbots.exe` (personal bucket) | CLI only; does not start the daemon |
| Ollama | `extras/ollama-full` | CLI + daemon/tray; models are user-pulled |

## Hardware and recovery

| App | Managed by | Notes |
|---|---|---|
| LibreScroll | `skoopub librescoll` | Inertial middle-button scrolling, digest-verified release, Startup shortcut |
| `skoopub-mouse` | `skoopub mouse-setup install`, `skoopub mouse-setup` | Wheel diagnostics (Raw Input vs `WM_MOUSEWHEEL`), opt-in inversion fix, Logitech HID++ DPI |
| Backup / restore | `core/cleanup-before-shutdown.ps1`, `core/restore-backup.ps1` | [BACKUP_RESTORE.md](BACKUP_RESTORE.md) |

## Re-applying a configuration

Every command is idempotent and backs up a changed original as `.bak.<timestamp>` unless `--no-backup`:

```powershell
skoopub zed
skoopub rio
skoopub komorebi apply
skoopub yasb deploy
skoopub unikey
skoopub theme dark
```

## Adding a package

```powershell
scoop install <app>
scoop export | Out-File -Encoding utf8 manifests/scoop.json
```

Then add the app name to exactly one phase in `manifests/phases.json`; the installer throws when an app is unassigned, duplicated or unknown.
