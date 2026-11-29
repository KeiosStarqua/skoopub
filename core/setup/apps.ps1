#Requires -Version 5.1
# <group:apps> Installer helpers, dot-sourced into install.ps1 so they share the
# installer state (same scope, no exports).

function Install-FirefoxBeforeRestore
{
    # The browser must exist before its profile is restored so the user can
    # launch it immediately. Reuse the pinned entry from scoop.json via
    # `scoop import`, exactly like the apps phase, so version/hold stay in sync.
    param(
        [string]$ScoopExe,
        [string]$ManifestPath,
        [switch]$Force
    )
    $installedExe = Join-Path $env:SCOOP 'apps\firefox\current\firefox.exe'
    if ((Test-Path -LiteralPath $installedExe) -and -not $Force)
    { Write-Ok 'Firefox already installed with Scoop'
      return
    }
    if (-not (Test-Path -LiteralPath $ManifestPath))
    { throw "manifest not found: $ManifestPath"
    }
    $plan = Get-Content -LiteralPath $ManifestPath -Raw | ConvertFrom-Json
    $app = @($plan.apps | Where-Object { $_.Name -eq 'firefox' })[0]
    if (-not $app)
    { throw 'firefox is missing from manifests/scoop.json'
    }
    $bucket = @($plan.buckets | Where-Object { $_.Name -eq 'extras' })[0]
    $extrasDir = Join-Path $env:SCOOP 'buckets\extras\bucket'
    if (-not (Test-Path -LiteralPath $extrasDir))
    {
        try
        {
            if ($bucket -and $bucket.Source)
            { & $ScoopExe bucket add extras $bucket.Source
            } else
            { & $ScoopExe bucket add extras
            }
            if ($LASTEXITCODE -ne 0)
            { throw "exit $LASTEXITCODE"
            }
        } catch
        {
            throw "Could not add the extras bucket for Firefox: $($_.Exception.Message)"
        }
    }
    $buckets = if ($bucket) { @($bucket) } else { @() }
    $tmp = Join-Path $env:TEMP 'skoop-firefox-early.json'
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($tmp, ([pscustomobject]@{
        buckets = $buckets
        apps    = @($app)
    } | ConvertTo-Json -Depth 12), $utf8)
    $versionLabel = if ($app.Version) { $app.Version } else { 'latest' }
    Write-Step "Installing Firefox $versionLabel with Scoop before restoring its profile"
    & $ScoopExe import $tmp
    $exit = $LASTEXITCODE
    Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
    if ($exit -ne 0)
    { throw "scoop import failed for the early Firefox install (exit $exit)."
    }
    $env:Path = "$(Split-Path $ScoopExe -Parent);$env:Path"
    Write-Ok "Firefox $versionLabel installed with Scoop"
}

function Install-PearDesktopBeforeRestore
{
    # Its signed-in userData is restored in this phase, so the app must exist
    # now rather than only in the later apps phase.
    param(
        [string]$ScoopExe,
        [string]$ManifestPath,
        [switch]$Force
    )
    $installedExe = Join-Path $env:SCOOP 'apps\pear-desktop\current\YouTube Music.exe'
    if ((Test-Path -LiteralPath $installedExe) -and -not $Force)
    { Write-Ok 'Pear Desktop already installed with Scoop'
      return
    }
    if (-not (Test-Path -LiteralPath $ManifestPath))
    { throw "manifest not found: $ManifestPath"
    }
    $plan = Get-Content -LiteralPath $ManifestPath -Raw | ConvertFrom-Json
    $app = @($plan.apps | Where-Object { $_.Name -eq 'pear-desktop' })[0]
    if (-not $app)
    { throw 'pear-desktop is missing from manifests/scoop.json'
    }
    $bucket = @($plan.buckets | Where-Object { $_.Name -eq 'extras' })[0]
    $extrasDir = Join-Path $env:SCOOP 'buckets\extras\bucket'
    if (-not (Test-Path -LiteralPath $extrasDir))
    {
        try
        {
            if ($bucket -and $bucket.Source)
            { & $ScoopExe bucket add extras $bucket.Source
            } else
            { & $ScoopExe bucket add extras
            }
            if ($LASTEXITCODE -ne 0)
            { throw "exit $LASTEXITCODE"
            }
        } catch
        {
            throw "Could not add the extras bucket for Pear Desktop: $($_.Exception.Message)"
        }
    }
    $buckets = if ($bucket) { @($bucket) } else { @() }
    $tmp = Join-Path $env:TEMP 'skoop-pear-early.json'
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($tmp, ([pscustomobject]@{
        buckets = $buckets
        apps    = @($app)
    } | ConvertTo-Json -Depth 12), $utf8)
    Write-Step 'Installing Pear Desktop with Scoop before restoring its userData'
    & $ScoopExe import $tmp
    $exit = $LASTEXITCODE
    Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
    if ($exit -ne 0)
    { throw "scoop import failed for the early Pear Desktop install (exit $exit)."
    }
    $env:Path = "$(Split-Path $ScoopExe -Parent);$env:Path"
    Write-Ok 'Pear Desktop installed with Scoop'
}

function Install-OpenCodeBeforeRestore
{
    # OpenCode's restore imports credentials with `opencode auth import`, so its
    # CLI must exist before we restore auth ahead of the Firefox profile.
    param([string]$ScoopExe, [string]$ManifestPath, [switch]$Force)
    $installed = Get-Command opencode -ErrorAction SilentlyContinue
    if ($installed -and -not $Force)
    { Write-Ok 'OpenCode already installed with Scoop'
      return
    }
    if (-not (Test-Path -LiteralPath $ManifestPath))
    { throw "manifest not found: $ManifestPath"
    }
    $plan = Get-Content -LiteralPath $ManifestPath -Raw | ConvertFrom-Json
    $app = @($plan.apps | Where-Object { $_.Name -eq 'opencode' })[0]
    if (-not $app)
    { throw 'opencode is missing from manifests/scoop.json'
    }
    $bucket = @($plan.buckets | Where-Object { $_.Name -eq $app.Source })[0]
    if (-not $bucket)
    { $bucket = @($plan.buckets | Where-Object { $_.Name -eq 'main' })[0]
    }
    $bucketDir = Join-Path $env:SCOOP ("buckets\{0}\bucket" -f $bucket.Name)
    if (-not (Test-Path -LiteralPath $bucketDir))
    {
        try
        {
            if ($bucket.Source)
            { & $ScoopExe bucket add $bucket.Name $bucket.Source
            } else
            { & $ScoopExe bucket add $bucket.Name
            }
            if ($LASTEXITCODE -ne 0)
            { throw "exit $LASTEXITCODE"
            }
        } catch
        {
            throw "Could not add the $($bucket.Name) bucket for OpenCode: $($_.Exception.Message)"
        }
    }
    $buckets = if ($bucket) { @($bucket) } else { @() }
    $tmp = Join-Path $env:TEMP 'skoop-opencode-early.json'
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($tmp, ([pscustomobject]@{
        buckets = $buckets
        apps    = @($app)
    } | ConvertTo-Json -Depth 12), $utf8)
    Write-Step 'Installing OpenCode with Scoop before restoring its credentials'
    & $ScoopExe import $tmp
    $exit = $LASTEXITCODE
    Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
    if ($exit -ne 0)
    { throw "scoop import failed for the early OpenCode install (exit $exit)."
    }
    $env:Path = "$(Split-Path $ScoopExe -Parent);$env:Path"
    Write-Ok 'OpenCode installed with Scoop'
}

function Set-FirefoxDefaultBrowser
{
    # Firefox owns its UserChoice hashes; writing them by hand is blocked on
    # modern Windows, so let Firefox set http/https/.htm/.html itself. Windows 11
    # may still open Settings for confirmation - that is fine, not a bootstrap error.
    $firefox = Get-Command firefox -ErrorAction SilentlyContinue
    if (-not $firefox)
    { Write-Ok 'firefox not on PATH - skipping default browser step'; return 
    }

    $httpChoice = 'HKCU:\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\http\UserChoice'
    $progId = (Get-ItemProperty -Path $httpChoice -ErrorAction SilentlyContinue).ProgId
    if ($progId -match '^Firefox')
    {
        Write-Ok 'Firefox is already the default browser'
        return
    }

    try
    {
        Start-Process -FilePath $firefox.Source -ArgumentList '--setDefaultBrowser' | Out-Null
        Write-Ok 'requested Firefox as default browser (confirm in Settings if prompted)'
    } catch
    {
        Write-Host "    Could not set Firefox as default browser (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
}

function Install-FirefoxPolicies
{
    param([string]$Template)

    # Scoop persists Firefox's distribution folder, so policies.json survives
    # Firefox updates. Firefox reads it at startup (about:policies shows it).
    $firefoxDir = Join-Path $env:SCOOP 'apps\firefox\current'
    if (-not (Test-Path (Join-Path $firefoxDir 'firefox.exe')))
    {
        Write-Ok 'Scoop Firefox install not found - skipping extension policy'
        return
    }
    if (-not (Test-Path $Template))
    {
        Write-Ok 'apps/firefox/policies.template.json not found - skipping extension policy'
        return
    }

    $distDir = Join-Path $firefoxDir 'distribution'
    New-Item -ItemType Directory -Force -Path $distDir | Out-Null
    Copy-Item -LiteralPath $Template -Destination (Join-Path $distDir 'policies.json') -Force
    Write-Ok 'Firefox policy installed (restart Firefox to apply it)'
    if (Get-Process -Name firefox -ErrorAction SilentlyContinue)
    {
        Write-Ok 'Firefox is running - close and reopen it to load the policy'
    }
}
