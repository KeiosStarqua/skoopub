#Requires -Version 5.1
<#
.SYNOPSIS
    One-shot Windows bootstrap: fetch skoopub.exe and run the install.

.DESCRIPTION
    The whole setup runs inside skoopub.exe (`skoopub install`); this file only
    resolves the executable and maps its options onto that command. Nothing
    else lives here: the ordered steps are `crates/skoopub-engine/src/install.rs`
    and the per-app work is the native commands.

    The executable comes from skoopub.ps1: the `v*` release asset matching the
    checkout (SHA-256 verified), or a `cargo build --release` of the checkout
    when that version is ahead of its tag.

    A piped run (`irm ... | iex`) has no checkout: the installer and the
    bootstrapper are cached under %LOCALAPPDATA%\skoop and the newest release is
    used. `.\bootstrap.ps1` from a clone stays the offline fallback.

.PARAMETER RepoRawBase
    Where to fetch install.ps1/skoopub.ps1 from on a piped run; point it at a
    fork to run that fork.

.PARAMETER Exe
    Run an executable that is already on disk (e.g. `target\release\skoopub.exe`)
    instead of resolving a release. When the checkout in this folder declares a
    newer version than the binary reports, it is rebuilt with cargo first, so a
    stale build never runs an old flow. `$env:SKOOPUB_EXE` does the same for
    piped runs (a piped run has no checkout, so it is used as-is).

.NOTES
    `-Help` prints the PowerShell options. `skoopub install --help` prints the
    native ones. AGENTS.md indexes every file.
#>
[CmdletBinding()]
param(
    [string]$RepoRawBase = 'https://raw.githubusercontent.com/KeiosStarqua/skoopub/main',
    # Already-built executable to run instead of resolving a release.
    # Not named $Exe: PowerShell is case-insensitive and $exe below is the
    # resolved path, so the two would overwrite each other.
    [Alias('Exe')]
    [string]$ExePath = "$env:SKOOPUB_EXE",
    [switch]$ForceUniKey,
    [Alias('Force')]
    [switch]$ForceInstall,
    [switch]$SkipGhLogin,
    [switch]$HerdrPeer,
    [string]$Peer = "$env:SKOOP_HERDR_PEER",
    [string]$HerdrUser = "$env:SKOOP_HERDR_USER",
    [switch]$SkipHerdrConnect,
    [switch]$Menu,
    [switch]$NoMenu,
    [switch]$NoGum,
    # Accepted for compatibility: the native flow never re-launches into pwsh.
    [switch]$NoPwsh,
    # Accepted for compatibility: the native flow never opens a Herdr tab.
    [switch]$NoHerdrTab,
    # Storage selection (automatic by default; only used for a fresh Scoop).
    [string]$StorageRoot = "$env:SKOOP_STORAGE_ROOT",
    [switch]$AllowGameDrives,
    [int]$MinFreeGB = 30,
    [switch]$SelectStorage,
    [switch]$DiagnoseStorage,
    [switch]$MigrateScoop,
    # Keep old Scoop/apps, but install new apps under the selected root.
    [switch]$PartialMigrate,
    [switch]$NoAutoHerdr,
    [int]$MouseDpi = 1200,
    [switch]$SkipMouseDpi,
    [switch]$ForceFirefoxRestore,
    [switch]$ForceAtuinRestore,
    [switch]$SkipFirefoxRestore,
    [switch]$SkipAtuinRestore,
    [switch]$EssentialsOnly,
    [string]$BackupUser = "$env:SKOOP_BACKUP_USER",
    [switch]$SkipShutdownHook,
    [switch]$SkipSshRestore,
    [switch]$SkipRepoClones,
    # Skip the one-time wallpaper collection clone (also SKOOP_NO_WALLPAPERS=1).
    [switch]$NoWallpapers,
    # Optional wallpaper file; when empty a random image from the collection is used.
    [string]$Wallpaper = "$env:SKOOP_WALLPAPER",
    # Skip clearing the wallpaper policy and setting a desktop wallpaper.
    [switch]$NoWallpaper,
    [string]$LogPath = (Join-Path $env:LOCALAPPDATA ("skoop\install-{0}.log" -f (Get-Date -Format 'yyyyMMdd-HHmmss'))),
    [switch]$NoLog,
    # Concurrent app imports inside a phase; 1 = sequential (also SKOOP_THROTTLE).
    [int]$ThrottleLimit = 4,
    [switch]$Help
)

# Env vars let the piped (`irm ... | iex`) form pass the same options.
if ($env:SKOOP_SKIP_HERDR -eq '1') { $SkipHerdrConnect = $true }
if ($env:SKOOP_ESSENTIALS_ONLY -eq '1') { $EssentialsOnly = $true }
if ($env:SKOOP_NO_AUTO_HERDR -eq '1') { $NoAutoHerdr = $true }
if ($env:SKOOP_NO_MOUSE_DPI -eq '1') { $SkipMouseDpi = $true }
if ($env:SKOOP_NO_REPO_CLONES -eq '1') { $SkipRepoClones = $true }
if ($env:SKOOP_NO_SSH_RESTORE -eq '1') { $SkipSshRestore = $true }
if ($env:SKOOP_MOUSE_DPI -and $env:SKOOP_MOUSE_DPI -match '^\d+$') { $MouseDpi = [int]$env:SKOOP_MOUSE_DPI }
if ($env:SKOOP_FORCE_FIREFOX_RESTORE -eq '1') { $ForceFirefoxRestore = $true }
if ($env:SKOOP_FORCE_ATUIN_RESTORE -eq '1') { $ForceAtuinRestore = $true }
if ($env:SKOOP_NO_FIREFOX_RESTORE -eq '1') { $SkipFirefoxRestore = $true }
if ($env:SKOOP_NO_ATUIN_RESTORE -eq '1') { $SkipAtuinRestore = $true }
if ($env:SKOOP_MENU -eq '1') { $Menu = $true }
if ($env:SKOOP_NO_WALLPAPERS -eq '1') { $NoWallpapers = $true }
if ($env:SKOOP_NO_WALLPAPER -eq '1') { $NoWallpaper = $true }
if ($env:SKOOP_NO_GUM -eq '1') { $NoGum = $true }
if ($env:SKOOP_MIN_FREE_GB -match '^\d+$') { $MinFreeGB = [int]$env:SKOOP_MIN_FREE_GB }
if ($env:SKOOP_ALLOW_GAME_DRIVES -eq '1') { $AllowGameDrives = $true }
if ($env:SKOOP_SELECT_STORAGE -eq '1') { $SelectStorage = $true }
if ($env:SKOOP_MIGRATE_SCOOP -eq '1') { $MigrateScoop = $true }
if ($env:SKOOP_PARTIAL_MIGRATE -eq '1') { $PartialMigrate = $true }
if ($env:SKOOP_FORCE_INSTALL -eq '1') { $ForceInstall = $true }
if ($env:SKOOP_LOG_PATH) { $LogPath = $env:SKOOP_LOG_PATH }
if ($env:SKOOP_NO_LOG -eq '1') { $NoLog = $true }
if ($env:SKOOP_THROTTLE -match '^\d+$') { $ThrottleLimit = [int]$env:SKOOP_THROTTLE }

$ErrorActionPreference = 'Stop'

# `--help` binds to the first positional parameter ($RepoRawBase) with
# CmdletBinding, so check the value and the leftover arguments too.
if ($Help -or $RepoRawBase -in @('--help', '-h', '/?', 'help') -or
    ($args | Where-Object { $_ -in @('--help', '-h', '/?', 'help') }))
{
    Write-Host @'
skoop install.ps1 - interactive Windows setup

Usage:
  .\install.ps1                          # full setup, no options to choose
  .\install.ps1 -Menu                    # menu: Full / Essentials / Configure / Herdr / Quit
  .\install.ps1 -EssentialsOnly          # only pwsh, Rio, Vicinae, the Herdr TUI and Tailscale
  .\install.ps1 -HerdrPeer               # interactive peer picker
  .\install.ps1 -DiagnoseStorage         # storage report only, no install
  .\install.ps1 -StorageRoot "G:\skoopub" # explicit storage root (fresh Scoop)
  .\install.ps1 -PartialMigrate          # old apps stay on C:, new apps on selected disk
  .\install.ps1 -Peer <machine> -HerdrUser <user>
  .\install.ps1 -SkipHerdrConnect        # configure only
  .\install.ps1 -Exe .\target\release\skoopub.exe   # run a local build
  irm https://raw.githubusercontent.com/KeiosStarqua/skoopub/main/install.ps1 | iex

Options: -Exe <path> -ForceUniKey -ForceInstall -SkipGhLogin -HerdrPeer -Peer -HerdrUser -SkipHerdrConnect -Menu -NoMenu -NoGum -NoPwsh -NoHerdrTab -StorageRoot <path> -AllowGameDrives -MinFreeGB <n> -SelectStorage -DiagnoseStorage -MigrateScoop -PartialMigrate -NoAutoHerdr -MouseDpi <dpi> -SkipMouseDpi -ForceFirefoxRestore -ForceAtuinRestore -SkipFirefoxRestore -SkipAtuinRestore -SkipSshRestore -SkipRepoClones -EssentialsOnly -BackupUser -SkipShutdownHook -LogPath <file> -NoLog -ThrottleLimit <n> -Help

Everything above runs natively: `skoopub install --help` lists the same options
in their native spelling. Piped runs use env vars: SKOOPUB_EXE, SKOOP_HERDR_PEER,
SKOOP_HERDR_USER, SKOOP_SKIP_HERDR, SKOOP_MENU, SKOOP_NO_MENU, SKOOP_NO_GUM,
SKOOP_NO_PWSH, SKOOP_NO_HERDR_TAB, SKOOP_STORAGE_ROOT, SKOOP_ALLOW_GAME_DRIVES,
SKOOP_MIN_FREE_GB, SKOOP_SELECT_STORAGE, SKOOP_MIGRATE_SCOOP,
SKOOP_PARTIAL_MIGRATE, SKOOP_NO_AUTO_HERDR, SKOOP_MOUSE_DPI,
SKOOP_NO_MOUSE_DPI, SKOOP_FORCE_FIREFOX_RESTORE, SKOOP_FORCE_ATUIN_RESTORE,
SKOOP_NO_FIREFOX_RESTORE, SKOOP_NO_ATUIN_RESTORE, SKOOP_NO_SSH_RESTORE,
SKOOP_NO_REPO_CLONES, SKOOP_ESSENTIALS_ONLY, SKOOP_BACKUP_USER,
SKOOP_FORCE_INSTALL, SKOOP_LOG_PATH, SKOOP_NO_LOG, SKOOP_THROTTLE
'@
    return
}

# --- 1. The executable -------------------------------------------------------
# -Exe runs a build that cannot be published (no tag, no network): skip the
# bootstrapper completely. Otherwise skoopub.ps1 downloads the release, verifies
# its SHA-256, or builds the checkout when that version has no asset yet.
$exe = if ($ExePath) {
    (Resolve-Path -LiteralPath $ExePath -ErrorAction SilentlyContinue).Path
} else {
    $bootstrapper = if ($PSScriptRoot) { Join-Path $PSScriptRoot 'skoopub.ps1' } else { $null }
    if (-not $bootstrapper -or -not (Test-Path -LiteralPath $bootstrapper))
    {
        # A piped run has no files on disk: cache the bootstrapper next to nothing.
        $cachedDir = Join-Path $env:LOCALAPPDATA 'skoop'
        if (-not (Test-Path -LiteralPath $cachedDir)) { New-Item -ItemType Directory -Path $cachedDir -Force | Out-Null }
        $bootstrapper = Join-Path $cachedDir 'skoopub.ps1'
        if (-not (Test-Path -LiteralPath $bootstrapper))
        {
            $oldProgress = $ProgressPreference
            $ProgressPreference = 'SilentlyContinue'
            Invoke-WebRequest -UseBasicParsing -Uri "$RepoRawBase/skoopub.ps1" -OutFile $bootstrapper
            Unblock-File $bootstrapper
            $ProgressPreference = $oldProgress
        }
    }
    & $bootstrapper -EnsureOnly | Select-Object -Last 1
}

if (-not $exe -or -not (Test-Path -LiteralPath $exe))
{
    $what = if ($ExePath) { "-Exe '$ExePath' is not a file" } else { 'skoopub.exe could not be prepared' }
    throw "$what - build it with cargo build --release --locked, run .\bootstrap.ps1 from a clone, or set SKOOPUB_REPO to a fork with a published release"
}

# A local build goes stale while the checkout moves on, and an old exe then runs
# old steps without saying so. `-Exe` therefore rebuilds when the binary's
# version differs from `[workspace.package] version` in the checkout's Cargo.toml.
if ($ExePath -and $PSScriptRoot) {
    $wanted = $null
    $toml = Join-Path $PSScriptRoot 'Cargo.toml'
    if (Test-Path -LiteralPath $toml) {
        $inPackage = $false
        foreach ($line in Get-Content -LiteralPath $toml) {
            if ($line -match '^\[workspace\.package\]') { $inPackage = $true; continue }
            if ($line -match '^\[') { $inPackage = $false }
            elseif ($inPackage -and $line -match '^\s*version\s*=\s*"([^"]+)"') { $wanted = $matches[1]; break }
        }
    }
    $reported = ((& $exe version 2>$null | Out-String).Trim() -split '\s+')[-1]
    if ($wanted -and $reported -ne $wanted) {
        Write-Host "skoopub.exe reports $reported but the checkout is $wanted - rebuilding it" -ForegroundColor DarkGray
        Push-Location $PSScriptRoot
        try { & cmd /c 'cargo build --release --locked 2>&1' | ForEach-Object { Write-Host $_ } }
        finally { Pop-Location }
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release --locked failed (exit $LASTEXITCODE)" }
        $built = Join-Path $PSScriptRoot 'target\release\skoopub.exe'
        if (-not (Test-Path -LiteralPath $built)) { throw "cargo build succeeded but $built is missing" }
        if ($built -ne $exe) { Copy-Item -LiteralPath $built -Destination $exe -Force }
        $reported = ((& $exe version 2>$null | Out-String).Trim() -split '\s+')[-1]
        if ($reported -ne $wanted) { throw "the rebuilt skoopub.exe reports $reported, expected $wanted" }
    }
}

# --- 2. Map the options onto `skoopub install` -------------------------------
$installArgs = @('install')
$switches = [ordered]@{
    EssentialsOnly      = '--essentials-only'
    ForceInstall        = '--force-install'
    ForceUniKey         = '--force-unikey'
    SkipGhLogin         = '--skip-gh-login'
    SkipShutdownHook    = '--skip-shutdown-hook'
    SkipRepoClones      = '--skip-repo-clones'
    SkipFirefoxRestore  = '--skip-firefox-restore'
    SkipAtuinRestore    = '--skip-atuin-restore'
    SkipSshRestore      = '--skip-ssh-restore'
    ForceFirefoxRestore = '--force-firefox-restore'
    ForceAtuinRestore   = '--force-atuin-restore'
    SkipMouseDpi        = '--no-mouse-dpi'
    SkipHerdrConnect    = '--skip-herdr-connect'
    NoAutoHerdr         = '--no-herdr'
    HerdrPeer           = '--herdr-peer'
    NoGum               = '--no-gum'
    NoWallpapers        = '--skip-wallpapers'
    NoWallpaper         = '--no-wallpaper'
    AllowGameDrives     = '--allow-game-drives'
    SelectStorage       = '--select-storage'
    DiagnoseStorage     = '--diagnose-storage'
    MigrateScoop        = '--migrate'
    PartialMigrate      = '--partial-migrate'
    Menu                = '--menu'
    NoMenu              = '--no-menu'
    NoLog               = '--no-log'
    NoPwsh              = '--no-pwsh'
    NoHerdrTab          = '--no-herdr-tab'
}
foreach ($name in $switches.Keys)
{
    if ((Get-Variable -Name $name -ValueOnly) -eq $true) { $installArgs += $switches[$name] }
}

$values = [ordered]@{
    StorageRoot   = '--storage-root'
    MinFreeGB     = '--min-free-gb'
    MouseDpi      = '--mouse-dpi'
    BackupUser    = '--backup-user'
    Wallpaper     = '--wallpaper'
    LogPath       = '--log-path'
    ThrottleLimit = '--throttle-limit'
    Peer          = '--peer'
    HerdrUser     = '--herdr-user'
}
foreach ($name in $values.Keys)
{
    $value = Get-Variable -Name $name -ValueOnly
    if ($value) { $installArgs += @($values[$name], "$value") }
}

# --- 3. Run it ---------------------------------------------------------------
& $exe @installArgs
if ($LASTEXITCODE)
{
    Write-Host "skoopub install failed (exit $LASTEXITCODE) - the log above names the failing step" -ForegroundColor Red
}
