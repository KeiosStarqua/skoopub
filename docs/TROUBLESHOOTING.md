# Troubleshooting

| Symptom | Cause and fix |
|---|---|
| `z` / `atuin` not found | The profile hook is missing or points at a deleted `shell/profile.ps1`, or the window predates the install. Check `Get-Content $PROFILE` in the shell that is missing it; re-run `.\install.ps1`. Windows PowerShell 5.1 and 7+ use separate profile files, and both are hooked. |
| `git push` asks for a username | Being logged in to `gh` is not enough. Run `.\apps\github\setup-auth.ps1` (or `gh auth setup-git`). |
| `herdr` says "nested herdr" / inception | A launcher inherited `HERDR_ENV=1`. Run `.\apps\vicinae\enable-autostart.ps1 -Restart`, then reopen the terminal. `shell/profile.ps1` clears the markers for new PowerShell shells. |
| gum prompt draws nothing / no choice | gum writes its UI to stderr; if the terminal cannot render it, add `-NoGum` or set `SKOOP_NO_GUM=1` for the numbered prompt. |
| Installer continues in a new window | Expected on Windows PowerShell 5.1: it re-launches under pwsh in a `skoop setup` Herdr tab (or a new window) so 5.1 stops mangling stderr and UTF-8. Use `-NoPwsh` / `SKOOP_NO_PWSH=1` to stay on 5.1, `-NoHerdrTab` for a standalone window. |
| Task Manager disabled by policy | Two different policies: the installer clears `DisableTaskMgr` for the current user (and machine-wide when elevated), but the *"This operation has been cancelled due to restrictions in effect on this computer"* dialog is Explorer's `DisallowRun` blocklist, which lists `taskmgr.exe` (plus Cheat Engine, Process Hacker, procexp, NetLimiter, ...) next to `DisallowCpl`, `NoLogoff` and `DisableLockWorkstation`. Run `skoopub restrictions status` to list them and `skoopub restrictions clear` to delete them (this user always, the machine only when already elevated). A domain policy can reapply either one. |
| Firefox is not the default browser | The installer runs `firefox --setDefaultBrowser`; Windows 11 may open Settings for confirmation. A failure is non-fatal. When Windows ignores it, `skoopub default browser firefox` drives Default apps through UI Automation (`default list` / `default status` for the current handlers) and verifies the stored ProgIds. The `UserChoice` registry keys are write-protected by the UCPD driver, so no hash tool can do this any more. |
| Firefox extensions missing | Policies are read at startup: restart Firefox once, then check `about:policies`. Every `install_url` needs an `https://` scheme. To rebuild the browser and prove the extensions install on a clean profile: `.\apps\firefox\reinstall.ps1` (backs up first, then uninstall + reinstall + verify; keeps your profiles, add `-CleanProfile` for a fresh one). |
| Firefox appears twice in Vicinae | Firefox leaves a second `Firefox.lnk` in the Start Menu root beside Scoop's `Scoop Apps` one, both pointing at the same exe. `.\apps\firefox\reinstall.ps1` deletes those duplicates and keeps the Scoop Apps shortcut. |
| Firefox opens an empty profile | Firefox 161 tracks profiles in `Profile Groups\*.sqlite` and an `[Install<hash>]` entry in `profiles.ini`; editing `Profile0` alone is ignored. A snapshot restore copies `profiles.ini`/`installs.ini` from another install, so Firefox finds nothing for its own hash and creates a fresh `-default-release-2` (no logins, no extensions): `skoopub firefox repair-profiles` drops the profiles whose folder is missing and points every install entry at the restored profile (close Firefox first). `skoopub firefox restore` copies the session into the profile Firefox actually wrote last, and `skoopub firefox repair` repoints the `FirefoxURL/HTML/PDF-*` shell classes at the Scoop install so links stop opening the old copy. |
| YASB icons show boxes | A font family used by the theme CSS is missing. `apps/yasb/configure.ps1` installs the Nerd Fonts it finds; re-run it after adding a theme. |
| Wallpaper gallery empty | The wallpaper clone was skipped or failed. Run `.\apps\yasb\setup-wallpapers.ps1` (needs network, ~645 MB). |
| Rust toolchain is GNU | GNU is set only when no toolchain is active. Switch with `rustup default stable-x86_64-pc-windows-msvc` (needs MSVC Build Tools). |
| UniKey already installed | An existing copy is detected and kept. `-ForceUniKey` installs the Scoop build anyway. |
| Mouse diagnosis sees no `WM_MOUSEWHEEL` | LibreScroll blocks physical wheel events while active. Pause it from the tray before `apps/mouse/mouse.ps1 diagnose`. |
| `kbots` not running | The Scoop package installs the CLI only and does not start the daemon. Run `bun run daemon` from a kbots source checkout, then `kb status`. |
| Ollama model missing | The apps phase installs `extras/ollama-full` (CLI + daemon/tray). Models are not pulled automatically; run `ollama pull <model>`. |
| Scoop landed on the wrong disk | Re-run with `-DiagnoseStorage` to see the ranking, then `-StorageRoot <path>` or `-MigrateScoop`. See [STORAGE.md](STORAGE.md). |
| Everything else | The install log is at `%LOCALAPPDATA%\skoop\install-<timestamp>.log`; restore logs are next to it. |

## Verify a checkout

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\check-install.ps1
```

It parses every installer file, checks that every `install.ps1` option maps onto a native flag, and confirms every app in `manifests/scoop.json` sits in exactly one phase.
