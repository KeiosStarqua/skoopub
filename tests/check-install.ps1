#Requires -Version 5.1
<#
.SYNOPSIS
    Self-check for the split installer: no Pester, no network, no changes.

.DESCRIPTION
    Asserts the things a bad edit breaks silently: every installer file parses,
    every dot-sourced helper that install.ps1 loads exists, the functions the
    flow calls are defined, every app in manifests/scoop.json is assigned to
    exactly one phase, and every phase declares Scoop apps or winget ids. Run it
    after touching install.ps1 or core/setup/:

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

function Get-DefinedFunctions([string[]]$Paths) {
    $names = @()
    foreach ($p in $Paths) {
        $tokens = $null; $errors = $null
        $ast = [System.Management.Automation.Language.Parser]::ParseFile($p, [ref]$tokens, [ref]$errors)
        $names += $ast.FindAll({ $args[0] -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $false) |
            ForEach-Object { $_.Name }
    }
    return $names
}

$install = Join-Path $root 'install.ps1'
$setupFiles = @(Get-ChildItem (Join-Path $root 'core\setup\*.ps1') | ForEach-Object FullName)
# core/scoop-phases.ps1 and core/storage/select.ps1 are dot-sourced at runtime,
# so their functions count as defined too.
$dotSourced = @(
    (Join-Path $root 'core\scoop-phases.ps1'),
    (Join-Path $root 'core\storage\select.ps1')
)
$allFiles = @($install) + $setupFiles + $dotSourced

$helperNames = @($setupFiles | Where-Object { $_ -notmatch '\\flow\.ps1$' } |
    ForEach-Object { [IO.Path]::GetFileNameWithoutExtension($_) })
$loadedList = (Select-String -LiteralPath $install -Pattern "^\`$setupHelpers = @\(" |
    Select-Object -First 1).Line

Check 'install.ps1 parses' { Test-Parses $install }
Check 'skoopub.ps1 parses' { Test-Parses (Join-Path $root 'skoopub.ps1') }
foreach ($file in $setupFiles) {
    Check "core/setup/$([IO.Path]::GetFileName($file)) parses" { Test-Parses $file }
}

Check 'install.ps1 dots every core/setup helper' {
    if (-not $loadedList) { return $false }
    $missing = @($helperNames | Where-Object { $loadedList -notmatch "'$($_)'" })
    if ($missing) { Write-Host "     not in `$setupHelpers: $($missing -join ', ')" -ForegroundColor Yellow }
    return ($missing.Count -eq 0)
}

Check 'install.ps1 only names helpers that exist' {
    if (-not $loadedList) { return $false }
    $names = [regex]::Matches($loadedList, "'([a-z]+)'") | ForEach-Object { $_.Groups[1].Value }
    $absent = @($names | Where-Object { $_ -ne 'flow' -and $_ -notin $helperNames })
    if ($absent) { Write-Host "     missing on disk: $($absent -join ', ')" -ForegroundColor Yellow }
    return ($absent.Count -eq 0)
}

Check 'core/setup helpers do not use $PSScriptRoot' {
    # Inside a dot-sourced helper it points at core/setup, not the repo root.
    $offenders = @($setupFiles | Where-Object {
        @(Select-String -LiteralPath $_ -Pattern '\$PSScriptRoot' |
            Where-Object { $_.Line -notmatch '^\s*#' }).Count -gt 0
    })
    if ($offenders) { Write-Host "     $($offenders -join ', ')" -ForegroundColor Yellow }
    return ($offenders.Count -eq 0)
}

Check 'the flow dot-sources core/setup/flow.ps1' {
    (Select-String -LiteralPath $install -Pattern 'flow\.ps1' | Where-Object { $_.Line -match '^\s*\. ' }).Count -ge 1
}

Check 'every function the flow calls is defined' {
    $defined = Get-DefinedFunctions $allFiles
    $tokens = $null; $errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile(
        (Join-Path $root 'core\setup\flow.ps1'), [ref]$tokens, [ref]$errors)
    $called = $ast.FindAll({ $args[0] -is [System.Management.Automation.Language.CommandAst] }, $true) |
        ForEach-Object { $_.GetCommandName() } |
        Where-Object { $_ -match '^[A-Z][a-z]+-[A-Za-z]+$' } | Sort-Object -Unique
    $missing = @($called | Where-Object { $_ -notin $defined -and -not (Get-Command $_ -ErrorAction SilentlyContinue) })
    if ($missing) { Write-Host "     undefined: $($missing -join ', ')" -ForegroundColor Yellow }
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
