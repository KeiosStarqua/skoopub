# apps/github/setup-auth.ps1
# Makes `git push` use your GitHub CLI login instead of prompting for a username.
# Being logged in to `gh` is not enough: git needs gh registered as a credential
# helper (`gh auth setup-git`). This script does both, and is safe to re-run.
#
# The flow is `skoopub gh setup` (crates/skoopub-gh). This script locates gh
# (installing it with Scoop when missing) and delegates; the same steps stay
# inline below for a machine that has no skoopub.exe yet.
#
# The login check is local (`skoopub gh status`, else `gh auth token`) because
# `gh auth status` tests the token against GitHub: a network hiccup or a token
# due for its hourly refresh exits 1 and makes the installer ask for a login
# that already exists.
#
#   .\apps/github/setup-auth.ps1
#   .\apps/github/setup-auth.ps1 -SkipLogin     # non-interactive: only wire up an existing login
#   .\apps/github/setup-auth.ps1 -ForceLogin    # re-authenticate even if already logged in
[CmdletBinding()]
param(
    # Do not launch `gh auth login`; if not logged in, print the command and stop.
    [switch]$SkipLogin,
    # Run `gh auth login` even when GitHub CLI is already authenticated.
    [switch]$ForceLogin
)

$ErrorActionPreference = 'Stop'

function Write-Step([string]$Message) { Write-Host "==> $Message" -ForegroundColor Cyan }
function Write-Ok([string]$Message)   { Write-Host "    $Message" -ForegroundColor DarkGray }

function Test-GhAuth {
    # `gh auth status` tests the token against GitHub, so a network hiccup or a
    # token due for its hourly refresh exits 1 and reads as "not logged in".
    # skoopub gh status answers from gh's own config; the fallback stays offline
    # too (gh auth token prints a stored token instead of validating it).
    $skoopub = Get-Command skoopub -ErrorAction SilentlyContinue
    if ($skoopub) {
        & $skoopub.Source gh status --quiet 2>$null
        if ($LASTEXITCODE -eq 0) { return $true }
        if ($LASTEXITCODE -eq 1) { return $false }
    }
    $null = & cmd /c 'gh auth token --hostname github.com 2>&1'
    return ($LASTEXITCODE -eq 0)
}

if ($SkipLogin -and $ForceLogin) { throw '-SkipLogin and -ForceLogin cannot be combined.' }

# --- 1. Locate gh (or install it with Scoop) ----------------------------------
if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    $shimDir = @(
        (Join-Path $env:SCOOP 'shims'),
        (Join-Path $env:USERPROFILE 'scoop\shims'),
        (Join-Path $env:ProgramData 'scoop\shims')
    ) | Where-Object { $_ -and (Test-Path (Join-Path $_ 'scoop.cmd')) } | Select-Object -First 1
    if ($shimDir) { $env:Path = "$shimDir;$env:Path" }
}

if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    $scoopCmd = @(
        (Join-Path $env:SCOOP 'shims\scoop.cmd'),
        (Join-Path $env:USERPROFILE 'scoop\shims\scoop.cmd'),
        (Join-Path $env:ProgramData 'scoop\shims\scoop.cmd')
    ) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if (-not $scoopCmd) {
        throw 'gh not found. Run install.ps1 first (it installs gh via scoop.json), or install GitHub CLI manually.'
    }
    Write-Step 'Installing gh with Scoop'
    & $scoopCmd install gh
    if ($LASTEXITCODE -ne 0) { throw "scoop install gh failed with exit code $LASTEXITCODE." }
    $env:Path = "$(Split-Path $scoopCmd -Parent);$env:Path"
}
Write-Ok "gh found: $((Get-Command gh).Source)"

# --- 2. Hand the flow to the native command when it is there ----------------
$skoopubExe = @(
    (Get-Command skoopub -ErrorAction SilentlyContinue | Select-Object -First 1).Source
    (Join-Path $env:LOCALAPPDATA 'skoopub\bin\skoopub.exe')
) | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1

if ($skoopubExe) {
    $setupArgs = @('gh', 'setup')
    if ($SkipLogin -or -not [Environment]::UserInteractive) { $setupArgs += '--skip-login' }
    if ($ForceLogin) { $setupArgs += '--force-login' }
    & $skoopubExe @setupArgs
    if ($LASTEXITCODE -ne 0) { throw "skoopub gh setup failed with exit code $LASTEXITCODE." }
    return
}

# --- 2b. Fallback without the exe: the same steps inline --------------------

# --- 2. Log in when there is no account, then let gh do the interactive part --
# Prefer expiring credentials: gh refreshes them automatically, so a leaked
# token dies on its own. This is also set as a config so a manual `gh auth login`
# gets the same treatment. git 2.46+ (what Scoop installs) marks the token
# non-cacheable, so an expired one is never reused by a credential helper.
if (Get-Command gh -ErrorAction SilentlyContinue) {
    $null = & cmd /c 'gh config set expiring_credentials enabled 2>&1'
}

if (-not $ForceLogin -and (Test-GhAuth)) {
    Write-Ok 'GitHub CLI is already logged in to github.com'
} elseif ($SkipLogin -or -not [Environment]::UserInteractive) {
    Write-Host 'GitHub CLI is not logged in to github.com.' -ForegroundColor Yellow
    Write-Host 'Run "gh auth login" yourself, then re-run this script.' -ForegroundColor Yellow
    return
} else {
    # No confirmation prompt: a stored account is the only thing that skips this,
    # so asking Y/n would only add a click before the same gh prompts.
    Write-Step 'Running gh auth login (follow the prompts)'
    # HTTPS matches this repo's remote; skip the unused SSH key prompt. -c copies
    # the one-time device code to the clipboard, so the browser flow only needs a
    # paste; --expiring is enabled through `gh config set expiring_credentials`.
    & cmd /c 'gh auth login --hostname github.com --git-protocol https --skip-ssh-key -c'
    if ($LASTEXITCODE -ne 0) { throw "gh auth login failed with exit code $LASTEXITCODE." }
    Write-Ok 'GitHub CLI is logged in'
}

# --- 3. Register gh as git's credential helper for GitHub --------------------
Write-Step 'Applying the login to git (gh auth setup-git)'
$null = & cmd /c 'gh auth setup-git 2>&1'
if ($LASTEXITCODE -ne 0) { throw "gh auth setup-git failed with exit code $LASTEXITCODE." }

# Query git directly: cmd wraps long values at the console width, which breaks
# a plain "gh auth git-credential" match.
$helper = ((& git config --global --get 'credential.https://github.com.helper' 2>$null) -join ' ').Trim()
if ($helper -notmatch 'auth\s+git-credential') {
    throw "git credential helper was not configured: $helper"
}
Write-Ok "credential.https://github.com.helper -> $helper"

Write-Host ''
Write-Host 'Done. git push will now use your gh login - no username prompt.' -ForegroundColor Green
