#Requires -Version 5.1
<#
.SYNOPSIS
    Backup Firefox, remove it, reinstall it and prove the policy extensions
    install on a clean profile.

.DESCRIPTION
    The chain used when the policy extensions (Bitwarden, mymind, IDCAC) did not
    install, and to clear up the two Firefox entries Vicinae can list:

    1. back up the Firefox profiles with core/cleanup-before-shutdown.ps1
       -BackupOnly (verified upload to the backup host, nothing is deleted),
    2. close Firefox,
    3. scoop uninstall firefox and remove the leftover app directory (its persist
       junctions broke the next extraction),
    4. reinstall the pinned version from manifests/scoop.json through
       core/setup/apps.ps1, write the policy and drop duplicate Firefox
       shortcuts that point at the same exe,
    5. start Firefox, wait for every extension in the policy to appear and fail
       when one is still missing.

    The profiles are kept by default: the policy installs the extensions into
    whatever profile Firefox opens, so deleting them is never needed. -CleanProfile
    moves them aside (never deletes) when a from-scratch check is wanted.

.PARAMETER BackupUser
    SSH user on the backup host. Defaults to SKOOP_BACKUP_USER, then the cached
    backup user written by install.ps1.

.PARAMETER SkipBackup
    Do not back up first.

.PARAMETER CleanProfile
    Move %APPDATA%\Mozilla\Firefox aside to Firefox.bak-<timestamp> and drop the
    persisted Scoop profile, so the extensions install into a fresh profile.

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
    [switch]$CleanProfile,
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

function Remove-DuplicateFirefoxShortcuts
{
    # Firefox can leave a shortcut in the Start Menu root next to Scoop's
    # "Scoop Apps" one; both start the same exe and Vicinae then lists Firefox
    # twice. Keep the Scoop Apps shortcut and drop the others.
    param([string]$Exe)

    $scoopApps = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Scoop Apps'
    $roots = @(
        (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'),
        (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs'),
        (Join-Path $env:USERPROFILE 'Desktop'),
        (Join-Path $env:PUBLIC 'Desktop')
    )
    $shell = New-Object -ComObject WScript.Shell
    $removed = 0
    foreach ($root in $roots)
    {
        if (-not (Test-Path -LiteralPath $root))
        { continue 
        }
        foreach ($lnk in @(Get-ChildItem -LiteralPath $root -Recurse -Filter '*.lnk' -ErrorAction SilentlyContinue))
        {
            if ($lnk.FullName.StartsWith($scoopApps, [StringComparison]::OrdinalIgnoreCase))
            { continue 
            }
            try
            { $target = $shell.CreateShortcut($lnk.FullName).TargetPath 
            } catch
            { continue 
            }
            if ($target -and $target -ieq $Exe)
            {
                Remove-Item -LiteralPath $lnk.FullName -Force
                $removed++
            }
        }
    }
    if ($removed -gt 0)
    { Write-Ok "Removed $removed duplicate Firefox shortcut(s) from the Start Menu and Desktop"
    } else
    { Write-Ok 'No duplicate Firefox shortcuts found'
    }
}

if (-not $SkipBackup)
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
    Write-Ok 'Firefox backup finished'
} else
{
    Write-Ok 'Firefox backup skipped (-SkipBackup)'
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

if ($CleanProfile)
{
    # Move the profiles aside instead of deleting them: the policy installs the
    # extensions into whatever profile Firefox opens, so a clean one is only
    # needed to prove that from scratch, never to make the extensions appear.
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    $profiles = Join-Path $env:APPDATA 'Mozilla\Firefox'
    if (Test-Path -LiteralPath $profiles)
    {
        $aside = "$profiles.bak-$stamp"
        Write-Step "Moving the Firefox profiles aside to $aside"
        Move-Item -LiteralPath $profiles -Destination $aside
    }
    $persisted = Join-Path $env:SCOOP 'persist\firefox'
    if (Test-Path -LiteralPath $persisted)
    { Remove-Item -LiteralPath $persisted -Recurse -Force
    }
} else
{
    Write-Ok 'Keeping the Firefox profiles (pass -CleanProfile to test a fresh one)'
}

Install-FirefoxBeforeRestore -ScoopExe $scoop.Source -ManifestPath $manifest -Force
# The manifest pins Version 161.0 so the deployed policy keeps matching it.
& $scoop.Source hold firefox | Out-Null
Install-FirefoxPolicies $policies

Remove-DuplicateFirefoxShortcuts -Exe (Join-Path $env:SCOOP 'apps\firefox\current\firefox.exe')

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
