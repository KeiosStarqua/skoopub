# Quick start

Skoopub provisions a complete Windows workspace from one repository: Scoop packages, a managed PowerShell profile, terminal and desktop configuration, and optional workspace recovery.

## Requirements

- Windows 10/11 (or Server 2016+), x64
- PowerShell 5.1+ (the installer prefers PowerShell 7 and continues there)
- Internet access; no admin required

## One command

```powershell
irm https://raw.githubusercontent.com/KeiosStarqua/skoopub/main/install.ps1 | iex
```

If the execution policy blocks `iex`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -Command "irm https://raw.githubusercontent.com/KeiosStarqua/skoopub/main/install.ps1 | iex"
```

The installer sets the CurrentUser execution policy to `RemoteSigned`, so the managed profile loads in every new shell (including Rio). The bypass above is only needed for the first piped run.

> **Security:** the piped command executes code downloaded from this repository. The installer changes system settings and, when Tailscale is connected, can restore credentials (SSH key, GitHub, OpenCode, Firefox logins, Vicinae database key). Only run it on a machine you own or are allowed to provision. See [SECURITY.md](SECURITY.md).

## From a clone

```powershell
git clone https://github.com/KeiosStarqua/skoopub.git
cd skoopub
.\install.ps1
```

## Modes

| I want to | Run |
|---|---|
| Full setup (default, no prompt) | `.\install.ps1` |
| Interactive selector | `.\install.ps1 -Menu` |
| Terminal, launcher and Tailscale only | `.\install.ps1 -EssentialsOnly` |
| Skip the wallpaper collection clone | `.\install.ps1 -NoWallpapers` |
| Re-import installed packages | `.\install.ps1 -ForceInstall` |
| See every option | `.\install.ps1 --help` |

A bare run is the full setup; there is no startup menu. `-Menu` (or `SKOOP_MENU=1`) opts into the gum selector; `SKOOP_NO_MENU=1` overrides it. If gum cannot draw in your terminal, add `-NoGum` (or `SKOOP_NO_GUM=1`) for the numbered prompt.

## Herdr over Tailscale

After Tailscale connects, `install.ps1` asks you to pick a tailnet machine and saves it in Herdr (`herdr machine add`, Tailscale SSH, no keys stored). Supply it up front to skip the prompts:

```powershell
.\install.ps1 -Peer <machine-or-ip> -HerdrUser <user> -SkipGhLogin
```

Piped runs use `SKOOP_HERDR_PEER` / `SKOOP_HERDR_USER`. Use `-SkipHerdrConnect` to only configure the machine, or `-HerdrPeer` to force the picker. Never commit a machine name or tailnet IP.

## Logs

Every run writes `%LOCALAPPDATA%\skoop\install-<timestamp>.log`. Override with `-LogPath` / `SKOOP_LOG_PATH`, opt out with `-NoLog` / `SKOOP_NO_LOG=1`. Logs can contain login URLs/QRs; treat them as private.

The install adds `%LOCALAPPDATA%\skoopub\bin` to your user `PATH` (as `REG_EXPAND_SZ`, once), so after the first run a new shell can call `skoopub doctor`, `skoopub tui`, `skoopub desktop status` and the rest without a path.

## Updating later

Re-run `.\install.ps1`. Every finished step is recorded in `%LOCALAPPDATA%\skoop\state.json`, so a re-run only does what is left: a finished phase is not imported at all and a finished setup step (dark mode, shell policy/hook, mouse DPI, storage root, config deploys) is skipped with `N step(s) already done`. `-ForceInstall` re-installs existing packages, and `skoopub state clear` wipes the checkpoints so the next run redoes everything. Restores run once per machine; the force/skip switches are in [BACKUP_RESTORE.md](BACKUP_RESTORE.md).

Full option reference: [CLI_REFERENCE.md](CLI_REFERENCE.md). Exact execution order: [INSTALL_ORDER.md](../INSTALL_ORDER.md).
