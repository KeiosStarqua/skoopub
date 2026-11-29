# Keybindings and workspaces

The desktop layer is [Komorebi](https://github.com/LGUG2Z/komorebi) (tiling) + [whkd](https://github.com/LGUG2Z/whkd) (hotkey daemon) + [YASB](https://github.com/amnweb/yasb) (status bar) + [Vicinae](https://github.com/vicinaehq/vicinae) (launcher). Hotkeys live in `apps/komorebi/whkdrc`; window rules in `apps/komorebi/komorebi.json`.

## Core

| Shortcut | Action |
|---|---|
| `Ctrl` + `Space` | Open Vicinae |
| `Win` + `←` `↓` `↑` `→` | Focus a window |
| `Win` + `Shift` + arrows | Move the focused window |
| `Win` + `Ctrl` + arrows | Resize the focused window |
| `Win` + `1`–`9` | Switch workspace |
| `Win` + `Shift` + `1`–`9` | Move the focused window to a workspace |
| `Ctrl` + `Alt` + `W` / `Alt` + `E` | Wallpaper gallery (`←`/`→`, `Enter` applies; right-click = random) |
| `PrtSc` | ShareX screenshot |
| `n` | Open Nushell (PowerShell and cmd) |
| `z <dir>` | zoxide jump |

`Win` + arrows may be captured by Windows snap layouts. The `H`/`J`/`K`/`L` vim keys are deliberately unused: Windows 11 reserves `Win` + those letters. Firefox is on `Win` + `Shift` + `W`.

## Workspaces

Workspace rules assign apps on first appearance; you can still move windows manually. At 1920×1080 the Terminal workspace stays terminal-only (Columns layout) and Firefox and Pear Desktop get a workspace each instead of sharing it; the rules are static, so the same layout applies at every resolution.

| Workspace | Apps |
|---|---|
| 1 Terminal | Rio, WezTerm |
| 2 Firefox | Firefox |
| 3 Pear | Pear Desktop / YouTube Music |
| 4 Development | Zed, VS Code, YASB Themes |
| 5 Chrome | Chrome |
| 6 Communication | Discord, Telegram |
| 7 Files | Explorer |
| 8 Media | Spotify, VLC |
| 9 | Spare |

Workspace rules are loaded into Komorebi's global state; already-open windows are not moved. Relaunch the app or run `komorebic enforce-workspace-rules` to rearrange existing windows (`skoopub komorebi apply` does both the config apply and the enforcement).

## YASB

The bar is theme-driven from the community catalog (default **dots windows**). Its icon fonts come from `JetBrainsMono-NFP`; a missing glyph means a missing font family, not a broken theme. Weather needs `YASB_WEATHER_API_KEY` / `YASB_WEATHER_LOCATION` in `%USERPROFILE%\.config\yasb\.env`.

Apply a change with:

```powershell
.\apps\komorebi\configure.ps1 -Restart
.\apps\yasb\configure.ps1 -Restart
```
