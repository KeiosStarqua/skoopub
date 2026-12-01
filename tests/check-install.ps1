#Requires -Version 5.1
<#
.SYNOPSIS
    Self-check for the installer entry point and its manifests: no Pester, no
    network, no changes.

.DESCRIPTION
    `install.ps1` only resolves skoopub.exe and forwards to `skoopub install`;
    the ordered steps live in `crates/skoopub-engine/src/install.rs`. What this
    check protects is the wiring that can rot silently: every installer file
    parses, every PowerShell option of `install.ps1` is mapped onto a native
    flag (a new switch that is not mapped would be dropped), the entry point
    still calls the native flow, and every app in `manifests/scoop.json` sits in
    exactly one phase that declares Scoop apps or unique winget ids.

        powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\check-install.ps1
#>
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$script:failed = 0

function Check([string]$Name, [scriptblock]$Test) {
    try { $ok = & $Test } catch { $ok = $false }
    if ($ok) { Write-Host "ok   $Name" -ForegroundColor DarkGray }
    else { Write-Host "FAIL $Name" -ForegroundColor Red; $script:failed++ }
}

function Test-Parses([string]$Path) {
    $tokens = $null; $errors = $null
    [void][System.Management.Automation.Language.Parser]::ParseFile($Path, [ref]$tokens, [ref]$errors)
    return ($errors.Count -eq 0)
}

$install = Join-Path $root 'install.ps1'
$helperFiles = @(Get-ChildItem (Join-Path $root 'core\*.ps1'), (Join-Path $root 'shell\*.ps1') -ErrorAction SilentlyContinue | ForEach-Object FullName)
$installText = Get-Content -Raw -LiteralPath $install

Check 'install.ps1 parses' { Test-Parses $install }
Check 'skoopub.ps1 parses' { Test-Parses (Join-Path $root 'skoopub.ps1') }
foreach ($file in $helperFiles) {
    Check "$([IO.Path]::GetFileName($file)) parses" { Test-Parses $file }
}

Check 'install.ps1 runs the native install' {
    ($installText -match "'install'") -and ($installText -match '&\s+\$exe')
}

Check 'install.ps1 prepares skoopub.exe through skoopub.ps1' {
    $installText -match '-EnsureOnly'
}

Check 'install.ps1 can run an already-built exe (-Exe / SKOOPUB_EXE)' {
    # The local-build escape hatch: skips skoopub.ps1 entirely.
    ($installText -match 'SKOOPUB_EXE') -and ($installText -match '(?m)^\s+\[string\]\$ExePath\s+=')
}

Check 'install.ps1 rebuilds a stale -Exe from the checkout' {
    # An older binary would silently run the old flow; compare with Cargo.toml.
    ($installText -match 'workspace\\\.package') -and ($installText -match 'cargo build --release --locked')
}

Check 'every install.ps1 option is mapped onto a native flag' {
    # RepoRawBase, ExePath and Help never reach skoopub. Everything else must
    # appear as a key of $switches or $values, or the option is silently ignored.
    $exempt = @('RepoRawBase', 'ExePath', 'Help')
    $tokens = $null; $errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($install, [ref]$tokens, [ref]$errors)
    $params = @($ast.ParamBlock.Parameters | ForEach-Object { $_.Name.VariablePath.UserPath })
    $missing = @($params | Where-Object {
        $_ -notin $exempt -and $installText -notmatch "(?m)^\s+$_\s+="
    })
    if ($missing) { Write-Host "     unmapped: $($missing -join ', ')" -ForegroundColor Yellow }
    return ($missing.Count -eq 0)
}

Check 'every manifests/scoop.json app is in exactly one phase' {
    $apps = @((Get-Content -Raw (Join-Path $root 'manifests\scoop.json') | ConvertFrom-Json).apps.Name)
    $phases = @((Get-Content -Raw (Join-Path $root 'manifests\phases.json') | ConvertFrom-Json).phases)
    $assigned = @($phases | ForEach-Object { $_.Apps })
    $dupes = @($assigned | Group-Object | Where-Object { $_.Count -gt 1 } | ForEach-Object Name)
    $unknown = @($assigned | Where-Object { $_ -notin $apps })
    $unassigned = @($apps | Where-Object { $_ -notin $assigned })
    if ($dupes -or $unknown -or $unassigned) {
        Write-Host "     duplicate: $($dupes -join ', '); unknown: $($unknown -join ', '); unassigned: $($unassigned -join ', ')" -ForegroundColor Yellow
    }
    return (-not ($dupes -or $unknown -or $unassigned))
}

Check 'every phase declares Scoop apps or winget ids, with unique winget ids' {
    $phases = @((Get-Content -Raw (Join-Path $root 'manifests\phases.json') | ConvertFrom-Json).phases)
    $empty = @($phases | Where-Object { @($_.Apps | Where-Object { $_ }).Count -eq 0 -and @($_.Winget | Where-Object { $_ }).Count -eq 0 } | ForEach-Object { [string]$_.Name })
    $wingetIds = @($phases | ForEach-Object { @($_.Winget) } | Where-Object { $_ })
    $dupes = @($wingetIds | Group-Object | Where-Object { $_.Count -gt 1 } | ForEach-Object Name)
    if ($empty -or $dupes) {
        Write-Host "     empty phases: $($empty -join ', '); duplicate winget ids: $($dupes -join ', ')" -ForegroundColor Yellow
    }
    return (-not ($empty -or $dupes))
}

Write-Host ''
if ($script:failed) {
    Write-Host "$($script:failed) check(s) failed" -ForegroundColor Red
    exit 1
}
Write-Host 'all checks passed' -ForegroundColor Green
