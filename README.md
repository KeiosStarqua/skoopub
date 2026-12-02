<div align="center">

# Skoopub

**Your workspace. Any Windows PC.**

Declarative Windows provisioning, a portable terminal-first development environment,
and automated workspace recovery — rebuilt from one repository on any machine.

[![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11-0078D4?logo=windows&logoColor=white)](docs/QUICKSTART.md)
[![PowerShell](https://img.shields.io/badge/engine-PowerShell%205.1%2B-5391FE?logo=powershell&logoColor=white)](docs/ARCHITECTURE.md)
[![Rust](https://img.shields.io/badge/native-Rust%20engine-000000?logo=rust&logoColor=white)](docs/ROADMAP.md)
[![Scoop](https://img.shields.io/badge/packages-Scoop-14B8A6)](manifests/scoop.json)

[Quick start](#quick-start) · [Commands](#command-center) · [Applications](#managed-applications) · [Shortcuts](#keyboard-shortcuts) · [Docs](#documentation)

</div>

---

## Quick start

On a machine you are authorized to configure, paste this one line in PowerShell (Windows
PowerShell 5.1 or PowerShell 7). No admin rights and no prior setup:

```powershell
Set-ExecutionPolicy Bypass -Scope Process -Force; irm https://raw.githubusercontent.com/KeiosStarqua/skoopub/main/install.ps1 | iex
```

`-Scope Process` lifts script restrictions for this PowerShell session only — the command writes
no persistent execution-policy setting. The installer dot-sources its helper scripts in that same
session and starts its PowerShell 7 continuation with its own bypass, so the whole flow runs
under the temporary policy.

**Requirements:** Windows 10/11 or Server 2016+, PowerShell 5.1+, internet access.

> [!WARNING]
> The command executes downloaded code. The installer changes system settings and, with Tailscale
> connected, can restore credentials (SSH key, GitHub, OpenCode, Firefox logins). Run it only on
> machines you own or are allowed to provision. Read the full
> [security and trust model](docs/SECURITY.md).

If Group Policy enforces an execution policy, this command cannot override it; Skoopub does not
attempt to defeat administrator-enforced policy — ask the machine owner instead. Execution policy
is a guard, not a security boundary; only run scripts you trust.

A bare install runs the full setup without asking. `-Menu` opens the optional selector,
`-EssentialsOnly` stops after the terminal and Tailscale, and `--help` lists every option.
Details and scenarios: [Quick start](docs/QUICKSTART.md).

## Command center

<details open>
<summary><b>Installation</b></summary>

| Task | Command |
|---|---|
| Full setup | `.\install.ps1` |
| Interactive selector | `.\install.ps1 -Menu` |
| Essentials only (terminal, launcher, Tailscale) | `.\install.ps1 -EssentialsOnly` |
| Re-import installed packages | `.\install.ps1 -ForceInstall` |
| Show all options | `.\install.ps1 --help` |

</details>

<details>
<summary><b>Storage</b></summary>

| Task | Command |
|---|---|
| See the ranked disks | `.\install.ps1 -DiagnoseStorage` |
| Pin a root | `.\install.ps1 -StorageRoot D:\skoopub` |
| Move Scoop to a new disk | `.\install.ps1 -MigrateScoop` |
| Keep old apps, fill missing ones on the new disk | `.\install.ps1 -PartialMigrate` |

</details>

<details>
<summary><b>Workspace recovery</b></summary>

| Task | Command |
|---|---|
| Restore everything for this user | `.\skoopub.ps1 backup restore --user <ssh-user>` |
| List snapshots | `.\skoopub.ps1 backup restore --list` |
| Restore one app | `.\skoopub.ps1 backup restore --app firefox` |
| Repeat the automatic Firefox restore | `.\install.ps1 -ForceFirefoxRestore` |
| Back up without wiping local sign-ins | `skoopub backup cleanup --backup-only` |
| Preview the shutdown cleanup | `skoopub backup cleanup --dry-run` |

Details: [Backup and restore](docs/BACKUP_RESTORE.md).

</details>

<details>
<summary><b>Configuration</b></summary>

| Task | Command |
|---|---|
| Re-apply Zed | `.\skoopub.ps1 zed` |
| Re-apply Rio | `.\skoopub.ps1 rio` |
| Reload tiling + hotkeys | `.\skoopub.ps1 komorebi apply` |
| Reload the status bar | `.\skoopub.ps1 yasb deploy` |
| Seelen UI (bootstrap default) | `.\skoopub.ps1 desktop default` |
| Switch back to Komorebi + YASB | `.\skoopub.ps1 desktop komorebi` |
| Re-apply UniKey | `.\skoopub.ps1 unikey` |
| Set dark mode | `.\skoopub.ps1 theme dark` |
| Connect a tailnet machine in Herdr | `.\skoopub.ps1 herdr setup-ssh` |

</details>

<details>
<summary><b>Diagnostics</b></summary>

| Task | Command |
|---|---|
| Native system check | `.\skoopub.ps1 doctor` |
| ShareX hotkeys on a keyboard without PrtSc | `.\skoopub.ps1 sharex --no-printscreen` |
| Installed apps | `.\skoopub.ps1 scoop installed` |
| Broken Scoop installs | `.\skoopub.ps1 scoop broken` (repair: `scoop repair`)
| Duplicate `tailscaled` check | `.\skoopub.ps1 tailscale --dry-run` |
| Verify the checkout | `powershell -File .\tests\check-install.ps1` |
| Wheel diagnostics | `.\skoopub.ps1 mouse-setup diagnose --seconds 30` |
| Read-only driver report | `.\skoopub.ps1 mouse-setup driver` |
| Latest install log | `%LOCALAPPDATA%\skoop\install-<timestamp>.log` |

</details>

<details>
<summary><b>Remote access</b></summary>

| Task | Command |
|---|---|
| Pick a machine for Herdr | `.\install.ps1 -HerdrPeer` |
| Skip prompts | `.\install.ps1 -Peer <machine> -HerdrUser <user>` |
| Sign in to Tailscale | `.\skoopub.ps1 tailscale sign-in` |
| Advertise the tailnet ACL tag | `.\skoopub.ps1 tailscale tag` |
| Tailscale sign-in and restore | `.\skoopub.ps1 tailscale sign-in` then `.\skoopub.ps1 backup restore --app opencode --app firefox` |

</details>

## What you get

- **Fast bootstrap** — the terminal, PowerShell 7 and Herdr land before the heavy downloads.
- **Smart storage** — the installer picks a healthy disk, persists it and migrates Scoop when asked.
- **Terminal-first shell** — Rio, Herdr, Nushell, zoxide, Atuin, Starship and fzf wired together.
- **Managed desktop** — Seelen UI is the shell a fresh install applies (`skoopub desktop default`, configured by `DEFAULT_SHELL` in Rust); Komorebi tiling, YASB bar, Vicinae launcher, themes and wallpapers are still deployed, and `skoopub desktop komorebi` swaps back.
- **Reproducible dev toolchain** — Rust, Bun, uv, mise, Zed, VS Code and AI coding tools.
- **Workspace recovery** — app state and credentials are snapshotted remotely and restored on a new PC.
- **Session lifecycle** — sign-ins are cleared on shutdown only after the backup is verified.
- **Native engine** - a signed-off release pipeline plus the commands the installer already runs: `doctor`, ShareX hotkeys, `scoop installed`, Tailscale sign-in/tag, backup and restore, dark mode and wallpaper, the shell profile hook, the app configs (Rio, Vicinae, UniKey, Zed, git, Starship, marimo, Komorebi, Nushell, LibreScroll), Firefox policy and the default browser. Every step falls back to its PowerShell script when no exe is present.

## Installation pipeline

```mermaid
flowchart TD
    A[PowerShell bootstrap<br/>storage selection · environment prep] --> B[Phase 1 — Core terminal<br/>Git · PowerShell 7 · Rio · Herdr · Vicinae · fonts]
    B --> C[Phase 2 — Connectivity<br/>Tailscale · snapshots · GitHub auth · repos]
    C -->|Essentials ready| C2[-EssentialsOnly stops here]
    C --> D[Phase 3 — Shell<br/>Nushell · Atuin · zoxide · Starship]
    D --> E[Phase 4 — Development<br/>Zed · VS Code · Rust · Bun]
    E --> F[Phase 5 — Applications<br/>Firefox · Ollama · Blender · ShareX]
    F --> F2[Phase 6 — LINE<br/>winget install]
    F2 --> G[Desktop configuration · shutdown hook]
    G --> H[Workspace ready]
```

Phase 1 failures abort; later phases are reported and skipped. The exact order, callbacks and
failure handling are in [INSTALL_ORDER.md](INSTALL_ORDER.md); the layout is in
[ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Managed applications

| Category | Applications |
|---|---|
| Terminals | Rio, Alacritty, WezTerm, Herdr |
| Shell | PowerShell 7, Nushell, Clink, Starship |
| Navigation | zoxide, Atuin, fzf, Vicinae |
| Development | Zed, VS Code, Git, LazyGit, delta |
| Toolchains | Rust, MinGW, Bun, uv, mise |
| AI engineering | OpenCode, Cursor CLI, Ollama, kbots |
| Networking | Tailscale, GitHub CLI |
| Desktop | Seelen UI (bootstrap default), Komorebi, whkd, YASB (`skoopub desktop komorebi` to switch) |
| Productivity | ShareX, Firefox, UniKey, marimo |
| Communication | LINE (winget) |
| Media | Pear Desktop, cava, Blender |
| Hardware & recovery | LibreScroll, `skoopub-mouse`, backup/restore |

The authoritative list, with versions and phases, is [`manifests/scoop.json`](manifests/scoop.json);
LINE is the winget install in [`manifests/phases.json`](manifests/phases.json).
Per-app configuration: [Managed applications](docs/APPLICATIONS.md) · [PACKAGES.md](docs/PACKAGES.md).

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl` + `Space` | Open Vicinae |
| `Win` + arrows | Focus a window |
| `Win` + `Shift` + arrows | Move the focused window |
| `Win` + `Ctrl` + arrows | Resize the focused window |
| `Win` + `1`–`9` | Switch workspace |
| `Win` + `Shift` + `1`–`9` | Move window to workspace |
| `Ctrl` + `Alt` + `W` / `Alt` + `E` | Wallpaper gallery |
| `PrtSc` | ShareX |
| `n` / `z <dir>` | Nushell / zoxide jump |

Workspace 1 Terminal · 2 Firefox · 3 Pear Desktop · 4 Development · 5 Chrome · 6 Communication · 7 Files · 8 Media · 9 spare.
Full layout and rules: [Keybindings and workspaces](docs/KEYBINDINGS.md).

## Security and data lifecycle

When a step fails, `skoopub install` files a GitHub issue with the version, the Windows build, the failed steps and a redacted excerpt of the install log (the home directory becomes `%USERPROFILE%`; tokens and passwords are cut). A public machine therefore needs no GitHub login; `--no-report` opts out. A maintainer labels the issue `opencode-fix` (or leaves the installer's `auto-report` label) and the `Fix a reported install failure` workflow asks an agent for a minimal fix and opens a pull request for review.

The shutdown hook uploads Firefox, Vicinae, Atuin, Pear Desktop, OpenCode, SSH and the repo list,
verifies each upload, then clears local sign-ins and runs `tailscale logout`. A crash or hard reset
skips it, so it is not a guarantee. Credential handling, DPAPI limits and the shared-PC guidance live
in [SECURITY.md](docs/SECURITY.md).

## Documentation

| Document | Contents |
|---|---|
| [Quick start](docs/QUICKSTART.md) | Install scenarios, modes, logs, updates |
| [CLI reference](docs/CLI_REFERENCE.md) | Every installer option and environment variable |
| [Architecture](docs/ARCHITECTURE.md) | Installer layout and the native engine |
| [Install order](INSTALL_ORDER.md) | Exact execution order and dependencies |
| [Storage](docs/STORAGE.md) | Disk selection and Scoop migration |
| [Backup and restore](docs/BACKUP_RESTORE.md) | Snapshots, shutdown cleanup, restore |
| [Security](docs/SECURITY.md) | Trust model, credentials, limits |
| [Applications](docs/APPLICATIONS.md) | Per-app configuration |
| [Keybindings](docs/KEYBINDINGS.md) | Shortcuts and workspaces |
| [Troubleshooting](docs/TROUBLESHOOTING.md) | Known errors and fixes |
| [Roadmap](docs/ROADMAP.md) | Native engine migration |
| [Development](docs/DEVELOPMENT.md) | Build, test, release |

## Native engine

`skoopub.exe` ships first as a verified distribution pipeline and grows command by command. The
PowerShell installer keeps working with no Rust toolchain and no exe present. Before the phases it
makes the cached exe match the checkout (`Cargo.toml`): the exact release, or a local
`cargo build --release --locked` when that tag has no asset (rustup + mingw are installed on demand).

| Capability | Status |
|---|---|
| Executable distribution (`skoopub.ps1`, SHA-256) | Implemented |
| `doctor` system check | Implemented |
| ShareX hotkeys without a PrtSc key | Implemented |
| Installed-app state without `scoop list` | Implemented, used by `-SkipInstalled` |
| Broken-install detection and repair | Implemented |
| One `tailscaled` after a storage move | Implemented |
| Tailscale sign-in and ACL tag | Implemented |
| Storage detection | Implemented (the installer still runs its PowerShell selector) |
| Package orchestration | Implemented (the phase imports stay PowerShell) |
| Configuration management | Implemented, install.ps1 calls it per step |
| Backup and restore engine | Implemented |

```powershell
.\skoopub.ps1 doctor                    # downloads the latest release, verifies it, runs it
.\skoopub.ps1 sharex --no-printscreen   # Ctrl+Alt+S / Ctrl+Alt+F on a laptop without PrtSc
```

## Development

```powershell
cargo test --workspace --locked
powershell -File .\tests\check-install.ps1
```

Releases are cut with a `v*` tag or `gh workflow run release.yml -f tag=v0.1.0`.
See [DEVELOPMENT.md](docs/DEVELOPMENT.md) for build, release and documentation rules.

<div align="center"><sub>Built for one operator, documented for everyone. Windows 10/11 · PowerShell · Rust · Scoop</sub></div>
