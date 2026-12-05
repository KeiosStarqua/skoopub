# shell

## Purpose

The shared PowerShell profile fragment that both PowerShell editions dot-source.

## Ownership

- `profile.ps1` - zoxide, atuin, Starship, the `n` -> `nu` alias, btop aliases, Herdr environment scrubbing and the `skoop-cleanup` shortcut.

## Local Contracts

- Dot-sourced from Windows PowerShell 5.1 and PowerShell 7+ profiles; keep it 5.1 compatible.
- Guard optional commands with `Get-Command ... -ErrorAction Ignore`; a missing tool must not break the shell. `SilentlyContinue` still records the error in `$Error`, which `skoopub shell verify` reads and would report as a broken profile.
- Never print output, prompt, or change the working directory at load time.
- No secrets.

## Work Guidance

- Add behavior only when it is useful in every shell on the machine; app-specific setup belongs in `apps/<app>/`.
- Update the profile hook only through `Install-ProfileHook`; never append to `$PROFILE` from this file.

## Verification

Open a new `powershell.exe` (profile on) and a `pwsh` session and confirm the prompt, aliases and no errors.

## Child DOX Index

None.
