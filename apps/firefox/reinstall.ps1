#Requires -Version 5.1
<#
.SYNOPSIS
    Backup Firefox, remove it, reinstall it and prove the policy extensions
    install on a clean profile.

.DESCRIPTION
    The chain used when the policy extensions (Bitwarden, mymind, IDCAC) did not
    install, typically after a profile restore:

    1. back up the Firefox profiles with core/cleanup-before-shutdown.ps1
       -BackupOnly (verified upload to the backup host, nothing is deleted),
    2. close Firefox,
    3. scoop uninstall firefox, remove the leftover app directory (its persist
       junctions broke the next extraction) and delete %APPDATA%\Mozilla\Firefox
       plus the persisted profile, so the next start builds a clean profile,
    4. reinstall the pinned version from manifests/scoop.json through
       core/setup/apps.ps1 and write the policy,
    5. start Firefox, wait for every extension in the policy to appear and fail
       when one is still missing.

    Nothing is deleted before the backup returns success. -SkipBackup is the
    explicit way to run it without one (it is not implied by -KeepProfile).

.PARAMETER BackupUser
    SSH user on the backup host. Defaults to SKOOP_BACKUP_USER, then the cached
    backup user written by install.ps1.

.PARAMETER SkipBackup
    Do not back up first. The profile deletion below then has no safety copy.

.PARAMETER KeepProfile
    Reinstall the package but keep the existing profiles, so the extensions are
    not re-proven on a clean profile.

.PARAMETER WaitSeconds
    How long to wait for the extensions to download and install (default 90).

.PARAMETER NoStart
    Install and write the policy, but do not start Firefox or wait for the
    extensions.

.EXAMPLE
    .\apps\firefox\reinstall.ps1 -BackupUser keios

.EXAMPLE
    .\apps\firefox\reinstall.ps1 -SkipBackup -WaitSeconds 120
#>
[CmdletBinding()]
param(
    [string]$BackupUser = $env:SKOOP_BACKUP_USER,
    [switch]$SkipBackup,
    [switch]$KeepProfile,
    [int]$WaitSeconds = 90,
    [switch]$NoStart
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$manifest = Join-Path $repoRoot 'manifests\scoop.json'
$policies = Join-Path $PSScriptRoot 'policies.template.json'

# core/setup/*.ps1 are plain function definitions, dot-sourced into one scope;
# reusing them keeps the install path and the policy identical to install.ps1.
. (Join-Path $repoRoot 'core\setup\console.ps1')
. (Join-Path $repoRoot 'core\setup\apps.ps1')

$scoop = Get-Command scoop -ErrorAction SilentlyContinue
if (-not $scoop)
{ throw 'scoop is not on PATH - run install.ps1 first.'
}
if (-not $env:SCOOP)
{ throw '$env:SCOOP is not set - run install.ps1 first, or open a new shell.'
}

if (-not $SkipBackup -and -not $KeepProfile)
{
    Write-Step 'Backing up the Firefox profiles to the backup host'
    $backup = @{
        BackupOnly   = $true
        NoVicinae    = $true
        NoAtuin      = $true
        NoPear       = $true
        NoOpenCode   = $true
        NoSsh        = $true
        NoRepos      = $true
    }
    if ($BackupUser)
    { $backup.User = $BackupUser
    }
    & (Join-Path $repoRoot 'core\cleanup-before-shutdown.ps1') @backup
    Write-Ok 'Firefox backup finished - safe to remove the local profiles'
} else
{
    Write-Ok 'Firefox backup skipped (-SkipBackup / -KeepProfile)'
}

Write-Step 'Stopping Firefox'
Get-Process -Name firefox -ErrorAction SilentlyContinue | Stop-Process -Force
# A half-dead instance still holding the profile would make the next start adopt
# the old process instead of the fresh install.
$deadline = (Get-Date).AddSeconds(20)
while (@(Get-Process -Name firefox -ErrorAction SilentlyContinue).Count -gt 0 -and (Get-Date) -lt $deadline)
{ Start-Sleep -Milliseconds 500 
}
Get-Process -Name firefox -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 2

Write-Step 'Removing the Scoop Firefox package'
& $scoop.Source uninstall firefox
if ($LASTEXITCODE -ne 0)
{ throw "scoop uninstall firefox failed (exit $LASTEXITCODE)."
}

# Uninstall leaves apps\firefox\<version> behind with its distribution/profile
# junctions. Extracting a new version over that tree produced a firefox.exe that
# died in MSVCP140.dll, while a copy of the same files ran, so drop the tree and
# let the install extract into an empty directory.
$appDir = Join-Path $env:SCOOP 'apps\firefox'
if (Test-Path -LiteralPath $appDir)
{
    Write-Step 'Removing the leftover Firefox app directory'
    # Delete the junctions themselves first: Remove-Item -Recurse would walk into
    # the persist folder behind them.
    Get-ChildItem -LiteralPath $appDir -Directory -Force -ErrorAction SilentlyContinue |
        ForEach-Object {
            foreach ($name in @('distribution', 'profile'))
            {
                $candidate = Join-Path $_.FullName $name
                if (Test-Path -LiteralPath $candidate)
                { [System.IO.Directory]::Delete($candidate)
                }
            }
        }
    Remove-Item -LiteralPath $appDir -Recurse -Force -ErrorAction SilentlyContinue
}

if (-not $KeepProfile)
{
    Write-Step 'Removing the Firefox profiles and the persisted profile'
    foreach ($path in @((Join-Path $env:APPDATA 'Mozilla\Firefox'), (Join-Path $env:SCOOP 'persist\firefox')))
    {
        if (Test-Path -LiteralPath $path)
        { Remove-Item -LiteralPath $path -Recurse -Force
        }
    }
}

Install-FirefoxBeforeRestore -ScoopExe $scoop.Source -ManifestPath $manifest -Force
# The manifest pins Version 161.0 so the deployed policy keeps matching it.
& $scoop.Source hold firefox | Out-Null
Install-FirefoxPolicies $policies

$firefoxExe = Join-Path $env:SCOOP 'apps\firefox\current\firefox.exe'
if (-not (Test-Path -LiteralPath $firefoxExe))
{ throw "Firefox was installed but $firefoxExe is missing."
}

if ($NoStart)
{
    Write-Ok 'Firefox not started (-NoStart) - the extensions install on the next start'
    return
}

Write-Step 'Starting Firefox so the policy installs the extensions'
Start-Process -FilePath $firefoxExe

$ids = @((Get-Content -LiteralPath $policies -Raw | ConvertFrom-Json).policies.ExtensionSettings.PSObject.Properties.Name)

# A fresh install either uses the Scoop profile in persist or, when profiles.ini
# was removed too, a new default-release under %APPDATA%; check every candidate.
$profilesDir = Join-Path $env:APPDATA 'Mozilla\Firefox\Profiles'
$ini = Join-Path $env:APPDATA 'Mozilla\Firefox\profiles.ini'
function Get-FirefoxProfileDirs
{
    $dirs = @()
    if (Test-Path -LiteralPath $ini)
    {
        $base = Split-Path -Parent $ini
        foreach ($line in (Get-Content -LiteralPath $ini))
        {
            if ($line -match '^Path=(.+)$')
            {
                $path = $Matches[1].Trim()
                $dirs += $(if ([IO.Path]::IsPathRooted($path))
                { $path 
                } else
                { Join-Path $base $path 
                })
            }
        }
    }
    $dirs += (Join-Path $env:SCOOP 'persist\firefox\profile')
    $dirs += @(Get-ChildItem -LiteralPath $profilesDir -Directory -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName })
    return $dirs
}

$deadline = (Get-Date).AddSeconds($WaitSeconds)
$found = @()
do
{
    Start-Sleep -Seconds 3
    $found = @(Get-FirefoxProfileDirs | ForEach-Object {
            Get-ChildItem -LiteralPath (Join-Path $_ 'extensions') -Filter '*.xpi' -ErrorAction SilentlyContinue
        } | ForEach-Object { $_.BaseName } | Select-Object -Unique)
} while (@($ids | Where-Object { $found -notcontains $_ }).Count -gt 0 -and (Get-Date) -lt $deadline)

$missing = @($ids | Where-Object { $found -notcontains $_ })
if ($missing.Count -gt 0)
{ throw ("Firefox did not install {0} within {1}s - open about:policies to see why." -f ($missing -join ', '), $WaitSeconds)
}
Write-Ok ("Firefox policy extensions installed: {0}" -f ($ids -join ', '))
