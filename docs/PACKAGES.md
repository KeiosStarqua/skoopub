# Packages and software skoopub installs

Every package the installer pulls in, with its disk footprint and the install
time measured on the reference machine.

**How the numbers were measured** (2026-11-29, `MAY-119`, Scoop root `B:\skoopub\scoop`):

- **Installed size** — files under `apps\<name>\<version>\`, i.e. what the package
  takes on disk after extraction. Download size is smaller; Scoop deletes the
  archive after a successful install unless caching is on.
- **Install time** — the per-package line from the `package times:` table that
  `core/scoop-phases.ps1` writes to `%LOCALAPPDATA%\skoop\install-*.log`.
- Phases 3–5 import up to four packages at a time (PowerShell 7), so those times
  **overlap** and the columns do not add up to a wall clock. Phase 1's `git` time
  includes the cold bucket import, which is why it looks slow.
- `—` means not measured: the package was already installed during the logged run,
  or the run was interrupted. Both are noted in the table.

Scoop is the package manager for everything it carries: `manifests/scoop.json`
decides *what*; this document only reports what that ends up costing. LINE is
the exception, installed from winget by the `line` phase in `manifests/phases.json`.

## Phase 1 — core-terminal

Terminal, Herdr TUI, Vicinae and the fonts; installed before anything else.

| Package | Bucket | What it is | Installed size | Install time |
|---|---|---|---|---|
| `git` | main | Git for Windows | 388.2 MB | 127.0 s (cold run, includes bucket import) |
| `pwsh` | main | PowerShell 7 | 256.0 MB | 4.6 s |
| `rio` | extras | GPU terminal, the default shell host | 25.7 MB | 2.8 s |
| `alacritty` | extras | GPU terminal | 5.7 MB | 2.1 s |
| `wezterm` | extras | GPU terminal | 179.7 MB | 5.1 s |
| `herdr` | main | Herdr TUI / agent session manager | 27.8 MB | 1.9 s |
| `herdr-core` | main | Herdr's Rust runtime | 11.1 MB | 1.4 s |
| `vicinae` | extras | Raycast-style launcher (`Ctrl+Space`) | 178.1 MB | 4.8 s |
| `JetBrainsMono-NF` | nerd-fonts | JetBrains Mono Nerd Font (terminals, Herdr) | 231.9 MB | 6.6 s |
| `JetBrainsMono-NF-Propo` | nerd-fonts | Proportional `NFP` family (YASB icon fonts) | 231.9 MB | 4.4 s |

## Phase 2 — tailscale

| Package | Bucket | What it is | Installed size | Install time |
|---|---|---|---|---|
| `tailscale` | extras | Tailnet client + `tailscaled` | 70.7 MB | 122.9 s |

The same phase also installs `firefox` and `pear-desktop` with a one-app
`scoop install` just before their snapshots are restored, so their times are not in
the phase table (see phase 5 for their sizes).

## Phase 3 — shell

CLI tools, prompt and history search.

| Package | Bucket | What it is | Installed size | Install time |
|---|---|---|---|---|
| `7zip` | main | Archive tool | 5.6 MB | — (already present in the logged run) |
| `zstd` | main | Compression for the shutdown backup upload | 4.2 MB | — (installed separately while testing) |
| `charm-gum` | main | Gum TUI helpers for the `-Menu` picker | 14.1 MB | 3.2 s |
| `nu` | main | Nushell (`n` alias) | 188.0 MB | 23.1 s |
| `zoxide` | main | Smarter `cd` | 1.3 MB | 1.7 s |
| `atuin` | main | Shell history (synced, restored from backup) | 59.7 MB | 10.8 s |
| `starship` | main | Prompt for PowerShell and cmd | 12.9 MB | 2.8 s |
| `clink` | main | cmd.exe line editor (runs Starship) | 9.8 MB | 2.1 s |
| `delta` | main | Git diff pager | 12.6 MB | 1.6 s |
| `fzf` | main | Fuzzy finder | 6.0 MB | 1.5 s |
| `ripgrep` | main | `rg` search | 4.3 MB | 1.6 s |
| `fd` | main | `fd` find | 4.1 MB | 1.6 s |
| `bat` | main | `cat` with syntax colour | 8.2 MB | 2.2 s |
| `jq` | main | JSON processor | 1.0 MB | 1.3 s |
| `less` | main | Pager | 0.5 MB | 1.6 s |
| `btop-lhm` | main | `btop` with LibreHardwareMonitor sensors | 3.7 MB | 2.1 s |
| `mise` | main | Polyglot runtime version manager | 250.9 MB | 16.9 s |
| `uv` | main | Python package/venv manager | 31.9 MB | 13.0 s |
| `gh` | main | GitHub CLI (auth + git credential helper) | 40.1 MB | 0.4 s |
| `opencode` | main | OpenCode agent CLI | 265.6 MB | 4.6 s |
| `cursor-cli` | main | Cursor CLI | — (install failed, 0 MB) | 302.3 s (failed) |

## Phase 4 — editors

| Package | Bucket | What it is | Installed size | Install time |
|---|---|---|---|---|
| `vscode` | extras | Visual Studio Code | 1088.5 MB | 29.2 s |
| `zed` | extras | Zed editor (auto-update off) | 256.5 MB | 38.8 s |
| `opencode-desktop` | extras | OpenCode desktop app (GUI for the `opencode` CLI) | 879.2 MB | — (not in the logged run) |
| `lazygit` | extras | Terminal git UI | 20.4 MB | 1.8 s |
| `rustup` | main | Rust toolchain (GNU default) | 12.2 MB | 78.5 s |
| `mingw` | main | MinGW-w64 GCC (Rust GNU target, `kbots` build) | 752.8 MB | 87.9 s |
| `bun` | main | Bun JS runtime | 330.1 MB | 12.8 s |

The phase took 90.2 s wall time for 6 packages — they run four at a time.

`claude-code` and `nodejs` are installed right after the phases by `skoopub install` with a direct `scoop install main/<app>`, so they are deliberately absent from `scoop.json` and `phases.json`.

## Phase 5 — apps

Browsers, desktop shell, Ollama and the heavy applications.

| Package | Bucket | What it is | Installed size | Install time |
|---|---|---|---|---|
| `firefox` | extras (held at 161.0) | Browser, with the repo's enterprise policy | 360.9 MB | — (installed in the tailscale phase) |
| `sharex` | extras | Screenshot / upload tool | 516.7 MB | 90.0 s |
| `mpv` | extras | Video / audio player (`portable_config` is persisted) | 153.1 MB | — (installed by hand after a failed first attempt) |
| `grok-bot` | extras | Grok desktop client | 423.3 MB | 27.2 s |
| `pear-desktop` | extras | YouTube Music desktop client | 399.3 MB | — (installed in the tailscale phase) |
| `chatgpt` | extras | ChatGPT desktop app | 1740.5 MB | 95.3 s |
| `blender` | extras | 3D suite | 946.9 MB | 113.1 s |
| `yasb` | extras | Windows status bar (theme fetched at install) | 120.7 MB | 123.7 s |
| `komorebi` | extras | Tiling window manager | 71.6 MB | 2.7 s |
| `whkd` | extras | Hotkey daemon for Komorebi | 1.5 MB | 1.7 s |
| `cava` | lemon | Audio visualiser (YASB widget) | 1.2 MB | 5.1 s |
| `ollama-full` | extras | Ollama CLI + daemon/tray, with CUDA libs | 3934.2 MB | — (run interrupted) |
| `unikey` | zeldrisho | Vietnamese IME | 2.4 MB | 1.8 s |
| `kbots` | kbots | Local workflow orchestrator (released exe, CLI only) | 1.5 MB | ~1 s |

`ollama-full` is the biggest single item: ~2.0 GB of Ollama plus CUDA runtimes,
and a 1.95 GB `OllamaSetup.exe` that stays inside the package folder. No models
are downloaded — pull those yourself into `%USERPROFILE%\.ollama`.

## Totals

| Measure | Value |
|---|---|
| Packages from `manifests/scoop.json` | 51 |
| Installed size, all packages | ≈ 13.5 GB |
| Installed size, without `ollama-full` | ≈ 9.6 GB |
| Phase 1 wall time (warm) | 34.6 s |
| Phase 2 wall time | 123.3 s |
| Phase 3 wall time | ≈ 320 s (dominated by the failing `cursor-cli`) |
| Phase 4 wall time | 90.2 s |
| Phase 5 wall time | ≈ 125 s+ (cut short in the logged run) |

Implicit additions: Scoop's own CLI (`scoop`, ~2.3 MB) and `innounp` (1.8 MB,
pulled in as Zed's installer dependency) are installed but are not in
`manifests/scoop.json`.

## Not installed by Scoop

`install.ps1` downloads the first two straight from GitHub and installs LINE with winget:

| Software | Where it lands | Size |
|---|---|---|
| `skoopub-mouse` | `%LOCALAPPDATA%\skoop\mouse` | 0.5 MB (+ Rust toolchain to build it, `-Build`) |
| LibreScroll | `%LOCALAPPDATA%\skoop\librescoll\<tag>` | not installed on this machine, so not measured |
| LINE (`XPFCC4CD725961`, Microsoft Store id) | winget's own install location | not measured |

## Other space the setup uses

Not packages, but the largest things `install.ps1` writes:

| Item | Size |
|---|---|
| Aesthetic wallpapers clone (`skoopub yasb wallpapers`) | ≈ 645 MB |
| Restored Vicinae / Pear Desktop / Firefox / Atuin / OpenCode snapshots | hundreds of MB, depends on the snapshot |
| Scoop shims, buckets and `persist` folders | tens of MB |
