#Requires -Version 5.1
<#
.SYNOPSIS
    Download, build if needed, verify and run skoopub.exe.

.DESCRIPTION
    The native engine ships as one executable. This bootstrapper fetches it from
    the matching `v*` GitHub release (or the newest one), verifies the published
    SHA-256 and runs it with the arguments you pass.

    A version that has no published release asset is built from the checkout
    this script lives in (`cargo build --release --locked`); rustup + mingw are
    installed with Scoop when cargo is absent. That is the path for a repo
    version that is ahead of its tag; without a checkout it asks for a tag.

    The exe is cached in %LOCALAPPDATA%\skoopub\bin; when that directory is not
    writable (public PCs) it falls back to %TEMP%\skoopub-bin. An unchanged
    checksum means no download on the next run. Set SKOOPUB_REPO to use a fork.

.PARAMETER Version
    Exact release to use, e.g. 0.8.0 or v0.8.0. Defaults to the newest release.

.PARAMETER BuildIfMissing
    Accepted for compatibility; a missing release is built from the checkout
    automatically. Needs the repo next to this script (Cargo.toml, Cargo.lock
    and crates/).

.PARAMETER EnsureOnly
    Download or build without running the exe, and print its path.

.PARAMETER Arguments
    Passed straight to skoopub.exe, e.g. `.\skoopub.ps1 doctor`.

.EXAMPLE
    .\skoopub.ps1 doctor

.EXAMPLE
    .\skoopub.ps1 -Version 0.8.0 -BuildIfMissing -EnsureOnly

.EXAMPLE
    irm https://raw.githubusercontent.com/KeiosStarqua/skoopub/main/skoopub.ps1 | iex
#>
[CmdletBinding()]
param(
    # Exact release tag to use (with or without the leading `v`).
    [string]$Version,
    # Build from the checkout when that exact release has no asset.
    [switch]$BuildIfMissing,
    # Prepare the exe but do not run it; print its path instead.
    [switch]$EnsureOnly,
    # Everything else goes to skoopub.exe (e.g. `doctor`).
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$Arguments = @()
)

$ErrorActionPreference = 'Stop'

# Override with SKOOPUB_REPO when running from a fork.
$Repo = if ($env:SKOOPUB_REPO) { $env:SKOOPUB_REPO } else { 'KeiosStarqua/skoopub' }
$asset = 'skoopub-x86_64-pc-windows-msvc.exe'
# Scripts bind the first positional token to -Version, so `desktop status`
# would ask for release "vdesktop". Anything that is not a version goes back
# to the exe arguments.
if ($Version -and $Version -notmatch '^v?\d+(\.\d+){1,3}$') {
    $Arguments = @($Version) + $Arguments
    $Version = ''
}
$wanted = if ($Version) { $Version.Trim().TrimStart('v', 'V') } else { '' }
$base = if ($wanted) { "https://github.com/$Repo/releases/download/v$wanted" } else { "https://github.com/$Repo/releases/latest/download" }

# SHA-256 via .NET: Get-FileHash can be shadowed by a pwsh Modules dir on
# PSModulePath when this script runs under Windows PowerShell 5.1.
function Get-Sha256Hex([string]$Path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $stream = [System.IO.File]::OpenRead($Path)
        try { return ([System.BitConverter]::ToString($sha.ComputeHash($stream)) -replace '-', '').ToLowerInvariant() }
        finally { $stream.Dispose() }
    } finally { $sha.Dispose() }
}

function Test-Writable([string]$Path) {    try {
        New-Item -ItemType Directory -Force -Path $Path | Out-Null
        $probe = Join-Path $Path ('skoopub-probe-{0}.tmp' -f $PID)
        Set-Content -LiteralPath $probe -Value 'ok' -Encoding ASCII
        Remove-Item -LiteralPath $probe -Force
        return $true
    } catch {
        return $false
    }
}

function Invoke-LocalBuild([string]$Wanted, [string]$Destination) {
    # A piped install fetches Cargo.toml but not the sources, so require all
    # three markers before treating this directory as a buildable checkout.
    $source = $null
    if ($PSScriptRoot -and
        (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'Cargo.toml')) -and
        (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'Cargo.lock')) -and
        (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'crates'))) {
        $source = $PSScriptRoot
    }
    if (-not $source) {
        throw "no source checkout next to the script - run this from the repo root, or publish a v$Wanted release"
    }

    # Scoop root: hosts the toolchain and the mingw bin. Optional when cargo
    # already exists but Scoop does not.
    $scoop = $null
    foreach ($root in @($env:SCOOP, (Join-Path $env:USERPROFILE 'scoop'), (Join-Path $env:ProgramData 'scoop'))) {
        if (-not $root) { continue }
        $candidate = Join-Path $root 'shims\scoop.cmd'
        if (Test-Path -LiteralPath $candidate) { $scoop = $candidate; break }
    }
    $scoopRoot = if ($scoop) { Split-Path (Split-Path $scoop -Parent) -Parent } else { $null }

    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        if (-not $scoop) {
            throw "cargo is not installed and Scoop was not found - install rustup + mingw, or publish a v$Wanted release"
        }
        Write-Host 'skoopub.exe: installing the Rust toolchain (rustup + mingw)' -ForegroundColor DarkGray
        # 2>&1 keeps native stderr from becoming a terminating error on 5.1;
        # Write-Host keeps the progress visible when this script is captured.
        & $scoop install rustup mingw 2>&1 | ForEach-Object { Write-Host $_ }
        if ($LASTEXITCODE -ne 0) { throw "scoop install rustup mingw failed (exit $LASTEXITCODE)" }
        # cargo lives under CARGO_HOME (storage.json can move it) or the Scoop
        # persist dir; the rustup manifest adds neither to this process's PATH.
        $bins = @()
        if ($env:CARGO_HOME) { $bins += (Join-Path $env:CARGO_HOME 'bin') }
        $bins += (Join-Path $scoopRoot 'persist\rustup\.cargo\bin')
        foreach ($bin in $bins) {
            if ((Test-Path -LiteralPath (Join-Path $bin 'cargo.exe')) -and
                (($env:Path -split ';') -notcontains $bin)) {
                $env:Path = "$bin;$env:Path"
                break
            }
        }
        $null = & cmd /c 'rustup show active-toolchain 2>&1'
        if ($LASTEXITCODE -ne 0) {
            & cmd /c 'rustup default stable-x86_64-pc-windows-gnu 2>&1' | ForEach-Object { Write-Host $_ }
            if ($LASTEXITCODE -ne 0) { throw "rustup default failed (exit $LASTEXITCODE)" }
        }
    }

    # The GNU toolchain links with gcc (a Scoop shim) and dlltool (not shimmed),
    # so a crate that ships import libs fails without the mingw bin on PATH.
    if ($scoopRoot) {
        $mingwBin = Join-Path $scoopRoot 'apps\mingw\current\bin'
        if ((Test-Path -LiteralPath (Join-Path $mingwBin 'dlltool.exe')) -and
            (($env:Path -split ';') -notcontains $mingwBin)) {
            $env:Path = "$mingwBin;$env:Path"
        }
    }

    Write-Host "skoopub.exe: building $Wanted from $source" -ForegroundColor DarkGray
    Push-Location $source
    try {
        & cmd /c 'cargo build --release --locked 2>&1' | ForEach-Object { Write-Host $_ }
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release --locked failed (exit $LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
    $built = Join-Path $source 'target\release\skoopub.exe'
    if (-not (Test-Path -LiteralPath $built)) { throw "cargo build succeeded but $built is missing" }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Destination) | Out-Null
    Copy-Item -LiteralPath $built -Destination $Destination -Force
    if ($Wanted) {
        $builtVersion = (& $Destination version 2>$null | Out-String).Trim()
        if ($builtVersion -ne "skoopub $Wanted") {
            throw "the build reports '$builtVersion', expected 'skoopub $Wanted'"
        }
    }
    Write-Host "skoopub.exe built at $Destination" -ForegroundColor DarkGray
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
    $sum = $null
    try {
        $sum = (Invoke-WebRequest -UseBasicParsing -Uri $sumUrl).Content
        # PowerShell 5.1 hands back a byte[] for non-text content types (GitHub
        # serves the asset as application/octet-stream), so decode it explicitly.
        if ($sum -is [byte[]]) { $sum = [System.Text.Encoding]::ASCII.GetString($sum) }
    } catch {
        # Only a missing tag/asset (404) means "build this version"; a network
        # error should not start a multi-minute compile.
        $status = $null
        try { $status = [int]$_.Exception.Response.StatusCode } catch { }
        if ($status -eq 404) {
            Invoke-LocalBuild -Wanted $wanted -Destination $exe
        } else {
            throw "no skoopub release found at $base - publish a 'v*' tag first ($($_.Exception.Message))"
        }
    }
    if ($sum) {
        $expected = ($sum -split '\s+')[0]
        if ($expected -notmatch '^[0-9a-fA-F]{64}$') {
            throw "the published checksum for $asset is not a SHA-256 digest: $expected"
        }
        $expected = $expected.ToLowerInvariant()

        $current = if (Test-Path -LiteralPath $exe) { Get-Sha256Hex $exe } else { '' }
        if ($current -ne $expected) {
            $download = "$exe.download"
            Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile $download
            $actual = Get-Sha256Hex $download
            if ($actual -ne $expected) {
                Remove-Item -LiteralPath $download -Force
                throw "checksum mismatch for $asset (expected $expected, got $actual)"
            }
            Move-Item -LiteralPath $download -Destination $exe -Force
            Write-Host "skoopub.exe downloaded to $exe" -ForegroundColor DarkGray
        }
    }
} finally {
    $ProgressPreference = $oldProgress
}

if ($EnsureOnly) {
    Write-Output $exe
    exit 0
}

& $exe @Arguments
exit $LASTEXITCODE
