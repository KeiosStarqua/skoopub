#Requires -Version 5.1
<#
.SYNOPSIS
    Download, verify and run the latest skoopub.exe release.

.DESCRIPTION
    The native engine ships as one executable. This bootstrapper fetches it from
    the latest `skoopub-v*` GitHub release, verifies the published SHA-256 and
    runs it with the arguments you pass. It installs nothing itself, so the
    PowerShell installer (install.ps1) keeps working untouched.

    The exe is cached in %LOCALAPPDATA%\skoopub\bin; when that directory is not
    writable (public PCs) it falls back to %TEMP%\skoopub-bin. An unchanged
    checksum means no download on the next run. Set SKOOPUB_REPO to use a fork.

.PARAMETER Arguments
    Passed straight to skoopub.exe, e.g. `.\skoopub.ps1 doctor`.

.EXAMPLE
    .\skoopub.ps1 doctor

.EXAMPLE
    irm https://raw.githubusercontent.com/KeiosStarqua/skoopub/main/skoopub.ps1 | iex
#>
[CmdletBinding()]
param(
    # Everything after the script name goes to skoopub.exe (e.g. `doctor`).
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$Arguments = @()
)

$ErrorActionPreference = 'Stop'

# Override with SKOOPUB_REPO when running from a fork.
$Repo = if ($env:SKOOPUB_REPO) { $env:SKOOPUB_REPO } else { 'KeiosStarqua/skoopub' }
$asset = 'skoopub-x86_64-pc-windows-msvc.exe'
$base = "https://github.com/$Repo/releases/latest/download"

function Test-Writable([string]$Path) {
    try {
        New-Item -ItemType Directory -Force -Path $Path | Out-Null
        $probe = Join-Path $Path ('skoopub-probe-{0}.tmp' -f $PID)
        Set-Content -LiteralPath $probe -Value 'ok' -Encoding ASCII
        Remove-Item -LiteralPath $probe -Force
        return $true
    } catch {
        return $false
    }
}

$dir = $null
foreach ($candidate in @(
        (Join-Path $env:LOCALAPPDATA 'skoopub\bin'),
        (Join-Path ([IO.Path]::GetTempPath()) 'skoopub-bin')
    )) {
    if ($candidate -and (Test-Writable $candidate)) { $dir = $candidate; break }
}
if (-not $dir) {
    throw 'no writable directory for skoopub.exe (%LOCALAPPDATA%\skoopub\bin and %TEMP%\skoopub-bin both failed)'
}

$exe = Join-Path $dir 'skoopub.exe'
$oldProgress = $ProgressPreference
$ProgressPreference = 'SilentlyContinue'
try {
    $sumUrl = "$base/$asset.sha256"
    try {
        $sum = (Invoke-WebRequest -UseBasicParsing -Uri $sumUrl).Content
    } catch {
        throw "no skoopub release found at $base - publish a 'skoopub-v*' tag first ($($_.Exception.Message))"
    }
    $expected = ($sum -split '\s+')[0]
    if ($expected -notmatch '^[0-9a-fA-F]{64}$') {
        throw "the published checksum for $asset is not a SHA-256 digest: $expected"
    }
    $expected = $expected.ToLowerInvariant()

    $current = if (Test-Path -LiteralPath $exe) { (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant() } else { '' }
    if ($current -ne $expected) {
        $download = "$exe.download"
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile $download
        $actual = (Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            Remove-Item -LiteralPath $download -Force
            throw "checksum mismatch for $asset (expected $expected, got $actual)"
        }
        Move-Item -LiteralPath $download -Destination $exe -Force
        Write-Host "skoopub.exe downloaded to $exe" -ForegroundColor DarkGray
    }
} finally {
    $ProgressPreference = $oldProgress
}

& $exe @Arguments
exit $LASTEXITCODE
