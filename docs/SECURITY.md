# Security and trust model

Skoopub runs with your user rights, changes system settings, and can move credentials between machines. Treat it accordingly.

## Executing the installer

```powershell
irm https://raw.githubusercontent.com/KeiosStarqua/skoopub/main/install.ps1 | iex
```

This downloads and executes code. Read the script first, or clone and run `.\install.ps1` from the checkout. Use `-RepoRawBase` only with a fork you trust: the piped run fetches every helper from that base.

The installer:

- Writes user environment variables, registry values under `HKCU`, and the CurrentUser execution policy (`RemoteSigned`).
- Installs packages with Scoop, which downloads and executes upstream installers.
- Registers a per-user scheduled task that runs on shutdown/logoff.
- On a connected Tailscale node, downloads and restores credentials from the backup host.

## Credentials at rest

| Item | Where it lands | Notes |
|---|---|---|
| SSH private key | `~/.ssh` | Restored only when `-Only ssh` (automatic in the Tailscale phase, opt out with `-SkipSshRestore`) |
| GitHub / git | gh keyring + git credential helper | `gh auth setup-git` makes HTTPS pushes use the gh token |
| OpenCode | `~/.config/opencode` + exported auth | Imported with `opencode auth import` |
| Firefox logins | `%APPDATA%\Mozilla\Firefox` | Backed up as `logins.json` / `key4.db` |
| Vicinae databases | `%LOCALAPPDATA%\vicinae` | SQLCipher; the master key lives in Windows Credential Manager |
| Pear Desktop | `%APPDATA%\YouTube Music` | Cookies are DPAPI-encrypted per Windows user |
| Tailscale | Windows service / tailnet node | `tailscale logout` revokes the node identity on cleanup |

The remote backup tree (`~/skoop-backups/...` on the backup host) contains all of the above. Protect it: restrict the SSH user, keep the disk encrypted, and rotate credentials if a backup leaks.

Never commit secrets. Repository-managed files (`.env`, tokens, keys) stay untracked; `apps/yasb/.env` is the only intended local-secret file.

## Shared and public PCs

- `core/cleanup-before-shutdown.ps1` removes local sign-ins only after a verified upload. A crash, power loss or hard reset skips it: nothing is guaranteed after an unexpected shutdown.
- The SSH private key is deleted on a clean shutdown. If the machine may be lost without a clean shutdown, do not restore the key there; use `-SkipSshRestore`.
- Pear Desktop cookies restore only for the same Windows user; on another machine expect a Google sign-in.
- The Tailscale tag `tag:public-client` is advertised on the node. Your tailnet ACL must allow you to own that tag and should restrict which hosts a tagged device can reach.

## Logs

`%LOCALAPPDATA%\skoop\install-<timestamp>.log` and the restore logs can contain login URLs, QR payloads, hostnames and command output. Treat them as private, and do not attach them to public issues unredacted.

## Identity

`apps/git/setup-identity.ps1` sets a default git author (`Keios <git@taquangkhoi.com>`) globally. Override it with `-Name` / `-Email`, or use `-Local` to change only the current repository.
