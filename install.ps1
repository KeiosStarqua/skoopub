#Requires -Version 5.1
<#
.SYNOPSIS
    One-shot Windows bootstrap: install Scoop, restore packages, wire up the shell config.

.DESCRIPTION
    Runs the full setup by default; -Menu opts into the selector. The public
    options and the step-by-step behaviour live in docs/CLI_REFERENCE.md, the
    ordered steps in core/setup/flow.ps1 and the helpers in core/setup/*.ps1.

.NOTES
    `-Help` prints the short option list. AGENTS.md indexes every file.
#>
[CmdletBinding()]
param(
    [string]$RepoRawBase = 'https://raw.githubusercontent.com/KeiosStarqua/skoopub/main',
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
    [switch]$NoPwsh,
    # Keep the pwsh handoff in a separate window instead of a Herdr tab.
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
    # Optional wallpaper file; when empty a random image from the cloned collection is used.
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
if ($env:SKOOP_SKIP_HERDR -eq '1')
{ $SkipHerdrConnect = $true 
}
if ($env:SKOOP_ESSENTIALS_ONLY -eq '1')
{ $EssentialsOnly = $true 
}
if ($env:SKOOP_NO_AUTO_HERDR -eq '1')
{ $NoAutoHerdr = $true 
}
if ($env:SKOOP_NO_MOUSE_DPI -eq '1')
{ $SkipMouseDpi = $true 
}
if ($env:SKOOP_NO_REPO_CLONES -eq '1') { $SkipRepoClones = $true }
if ($env:SKOOP_NO_SSH_RESTORE -eq '1')
{ $SkipSshRestore = $true 
}
if ($env:SKOOP_MOUSE_DPI -and $env:SKOOP_MOUSE_DPI -match '^\d+$')
{ $MouseDpi = [int]$env:SKOOP_MOUSE_DPI 
}
if ($env:SKOOP_FORCE_FIREFOX_RESTORE -eq '1')
{ $ForceFirefoxRestore = $true 
}
if ($env:SKOOP_FORCE_ATUIN_RESTORE -eq '1')
{ $ForceAtuinRestore = $true 
}
if ($env:SKOOP_NO_FIREFOX_RESTORE -eq '1')
{ $SkipFirefoxRestore = $true 
}
if ($env:SKOOP_NO_ATUIN_RESTORE -eq '1')
{ $SkipAtuinRestore = $true 
}
if ($env:SKOOP_MENU -eq '1')
{ $Menu = $true 
}
if ($env:SKOOP_NO_WALLPAPERS -eq '1')
{ $NoWallpapers = $true 
}
if ($env:SKOOP_NO_WALLPAPER -eq '1')
{ $NoWallpaper = $true 
}
if ($env:SKOOP_NO_HERDR_TAB -eq '1')
{ $NoHerdrTab = $true 
}
if ($env:SKOOP_MIN_FREE_GB -match '^\d+$') { $MinFreeGB = [int]$env:SKOOP_MIN_FREE_GB }
if ($env:SKOOP_ALLOW_GAME_DRIVES -eq '1') { $AllowGameDrives = $true }
if ($env:SKOOP_SELECT_STORAGE -eq '1') { $SelectStorage = $true }
if ($env:SKOOP_MIGRATE_SCOOP -eq '1') { $MigrateScoop = $true }
if ($env:SKOOP_PARTIAL_MIGRATE -eq '1') { $PartialMigrate = $true }
if ($env:SKOOP_FORCE_INSTALL -eq '1')
{ $ForceInstall = $true 
}
if ($NoGum)
{ $env:SKOOP_NO_GUM = '1' 
}
if ($env:SKOOP_LOG_PATH) { $LogPath = $env:SKOOP_LOG_PATH }
if ($env:SKOOP_NO_LOG -eq '1') { $NoLog = $true }
if ($env:SKOOP_THROTTLE -match '^\d+$') { $ThrottleLimit = [int]$env:SKOOP_THROTTLE }

# Fail loudly from the very first step. Without this the storage init below ran
# under the default 'Continue', so a path error left $env:SCOOP unset and the
# run carried on into a broken Scoop install instead of stopping.
$ErrorActionPreference = 'Stop'

# One transcript per run; the pwsh re-launch stops here and appends from the child.
$script:SkoopLogActive = $false
function Start-SkoopLog
{
    if ($NoLog -or $script:SkoopLogActive) { return }
    try
    {
        $dir = Split-Path -Parent $LogPath
        if ($dir -and -not (Test-Path -LiteralPath $dir))
        { New-Item -ItemType Directory -Path $dir -Force | Out-Null 
        }
        Start-Transcript -LiteralPath $LogPath -Append -ErrorAction Stop | Out-Null
        $script:SkoopLogActive = $true
    } catch
    {
        Write-Host "    logging disabled: $($_.Exception.Message)" -ForegroundColor Yellow
    }
}
function Stop-SkoopLog
{
    if (-not $script:SkoopLogActive) { return }
    try { Stop-Transcript -ErrorAction Stop | Out-Null } catch { }
    $script:SkoopLogActive = $false
}

# `--help` arrives in $args with CmdletBinding; handle it before any side effect.
# --help binds to the first positional string parameter ($RepoRawBase) when
# the script is invoked as `& .\install.ps1 --help`, so check that too.
if ($Help -or $RepoRawBase -in @('--help', '-h', '/?', 'help') -or
    ($args | Where-Object { $_ -in @('--help', '-h', '/?', 'help') }))
{
    Write-Host @'
skoop install.ps1 - interactive Windows setup

Usage:
  .\install.ps1                          # full setup, no options to choose
  .\install.ps1 -Menu                    # menu: Full / Essentials / Configure / Herdr / Quit
  .\install.ps1 -EssentialsOnly          # only pwsh, Rio, Vicinae, the Herdr TUI and Tailscale
  .\install.ps1 -HerdrPeer              # interactive peer picker
  .\install.ps1 -DiagnoseStorage         # storage report only, no install
  .\install.ps1 -StorageRoot "G:\skoopub" # explicit storage root (fresh Scoop)
  .\install.ps1 -PartialMigrate          # old apps stay on C:, new apps on selected disk
  .\install.ps1 -Peer <machine> -HerdrUser <user>
  .\install.ps1 -SkipHerdrConnect        # configure only
  irm https://raw.githubusercontent.com/KeiosStarqua/skoopub/main/install.ps1 | iex

Options: -ForceUniKey -ForceInstall -SkipGhLogin -HerdrPeer -Peer -HerdrUser -SkipHerdrConnect -Menu -NoMenu -NoGum -NoPwsh -NoHerdrTab -StorageRoot <path> -AllowGameDrives -MinFreeGB <n> -SelectStorage -DiagnoseStorage -MigrateScoop -PartialMigrate -NoAutoHerdr -MouseDpi <dpi> -SkipMouseDpi -ForceFirefoxRestore -ForceAtuinRestore -SkipFirefoxRestore -SkipAtuinRestore -SkipSshRestore -SkipRepoClones -EssentialsOnly -BackupUser -SkipShutdownHook -LogPath <file> -NoLog -ThrottleLimit <n> -Help
Piped runs use env vars: SKOOP_HERDR_PEER, SKOOP_HERDR_USER, SKOOP_SKIP_HERDR, SKOOP_MENU, SKOOP_NO_MENU, SKOOP_NO_GUM, SKOOP_NO_PWSH, SKOOP_NO_HERDR_TAB, SKOOP_STORAGE_ROOT, SKOOP_ALLOW_GAME_DRIVES, SKOOP_MIN_FREE_GB, SKOOP_SELECT_STORAGE, SKOOP_MIGRATE_SCOOP, SKOOP_PARTIAL_MIGRATE, SKOOP_NO_AUTO_HERDR, SKOOP_MOUSE_DPI, SKOOP_NO_MOUSE_DPI, SKOOP_FORCE_FIREFOX_RESTORE, SKOOP_FORCE_ATUIN_RESTORE, SKOOP_NO_FIREFOX_RESTORE, SKOOP_NO_ATUIN_RESTORE, SKOOP_NO_SSH_RESTORE, SKOOP_NO_REPO_CLONES, SKOOP_ESSENTIALS_ONLY, SKOOP_BACKUP_USER, SKOOP_FORCE_INSTALL, SKOOP_LOG_PATH, SKOOP_NO_LOG, SKOOP_THROTTLE
'@
    Stop-SkoopLog
    return
}

# Piped runs cache install.ps1 and the storage selector before any setup; the
# re-launch below and the storage init both need those files on disk.
# core/setup is the split-up installer: helpers are dot-sourced below and the
# ordered steps (flow) last, so the cache step fetches the same list.
$setupHelpers = @('console', 'store', 'runtime', 'menu', 'herdr', 'windows', 'tailscale', 'apps', 'shell', 'repos', 'flow')
$script:InstallScriptPath = $PSCommandPath
if (-not $script:InstallScriptPath)
{
    $script:InstallScriptPath = Join-Path $env:LOCALAPPDATA 'skoop\install.ps1'
    try
    {
        $cachedDir = Split-Path -Parent $script:InstallScriptPath
        if (-not (Test-Path -LiteralPath $cachedDir))
        { New-Item -ItemType Directory -Path $cachedDir -Force | Out-Null 
        }
        $oldProgress = $ProgressPreference
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest -UseBasicParsing -Uri "$RepoRawBase/install.ps1" -OutFile $script:InstallScriptPath
        Unblock-File $script:InstallScriptPath
        $storageScript = Join-Path $cachedDir 'core\storage\select.ps1'
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $storageScript) | Out-Null
        Invoke-WebRequest -UseBasicParsing -Uri "$RepoRawBase/core/storage/select.ps1" -OutFile $storageScript
        Unblock-File $storageScript
        # The installer is split into dot-sourced helpers; the pwsh re-launch runs
        # this cached copy, so they have to sit next to it.
        foreach ($helper in $setupHelpers)
        {
            $helperFile = Join-Path $cachedDir "core\setup\$helper.ps1"
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $helperFile) | Out-Null
            Invoke-WebRequest -UseBasicParsing -Uri "$RepoRawBase/core/setup/$helper.ps1" -OutFile $helperFile
            Unblock-File $helperFile
        }
        $ProgressPreference = $oldProgress
    } catch
    {
        Write-Host "    could not cache install.ps1 for the pwsh re-launch: $($_.Exception.Message)" -ForegroundColor Yellow
        $script:InstallScriptPath = $null
    }
}

# --- Load the installer helpers (dot-sourced: same scope, so no exports) -----
# A piped run has no $PSScriptRoot, so the cached copy under %LOCALAPPDATA%\skoop
# (fetched above) is used instead; core/setup is fetched by the cache step.
$setupRoot = $PSScriptRoot
if (-not $setupRoot -or -not (Test-Path -LiteralPath (Join-Path $setupRoot 'core\setup\console.ps1')))
{
    $setupRoot = Join-Path $env:LOCALAPPDATA 'skoop'
}
foreach ($helper in $setupHelpers | Where-Object { $_ -ne 'flow' })
{
    $helperPath = Join-Path $setupRoot "core\setup\$helper.ps1"
    if (-not (Test-Path -LiteralPath $helperPath))
    {
        throw "core/setup/$helper.ps1 not found under $setupRoot - run install.ps1 from the repo or use the piped form"
    }
    . $helperPath
}

try
{
    Initialize-SkoopStorage
} catch
{
    # Storage choice is an optimisation; never take the whole install down for
    # it. Fall back to Scoop's default locations and say so.
    Write-Host "    storage selection failed - keeping default paths: $($_.Exception.Message)" -ForegroundColor Yellow
}
if ($DiagnoseStorage) { return }
Start-SkoopLog

# Prefer PowerShell 7+ when it is installed: Windows PowerShell 5.1 rewrites
# native stderr (gum's TUI becomes a NativeCommandError) and decodes BOM-less
# UTF-8 as ANSI. Phase 1 installs pwsh, so the same check runs again after that
# phase and re-launches the rest of the setup under pwsh. -NoPwsh /
# $env:SKOOP_NO_PWSH=1 stays on 5.1. A piped run caches the installer so there
# is still a script file for pwsh to re-launch.

$null = Invoke-PwshReLaunch

$ErrorActionPreference = 'Stop'
$ProgressPreference    = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$script:RepoCloneJobs = @()

# --- 0. Mode selection: full by default, menu only when asked ---------------
$runMode = 'full'
if ($Menu -and -not $NoMenu -and -not $HerdrPeer -and $env:SKOOP_NO_MENU -ne '1')
{
    $runMode = Invoke-SetupMenu
}
if ($HerdrPeer)
{ $runMode = 'herdr' 
}
if ($runMode -eq 'quit')
{
    Write-Host 'Cancelled - nothing changed.' -ForegroundColor Yellow
    Stop-SkoopLog
    return
}
if ($runMode -eq 'essentials')
{
    $EssentialsOnly = $true
    $SkipHerdrConnect = $true
}
if ($runMode -eq 'configure')
{ $SkipHerdrConnect = $true 
}

# --- 1. Locate the repo files ------------------------------------------------
$repoRoot = $null
foreach ($candidate in @($PSScriptRoot, (Get-Location).Path))
{
    if ($candidate -and (Test-Path (Join-Path $candidate 'manifests\scoop.json')))
    {
        $repoRoot = $candidate
        break
    }
}

if (-not $repoRoot)
{
    Write-Step 'No local checkout found - downloading repo files'
    $repoRoot = Join-Path $env:LOCALAPPDATA 'skoop'
    New-Item -ItemType Directory -Force -Path $repoRoot | Out-Null
    $repoFiles = @(
        'skoopub.ps1', 'Cargo.toml',
        'manifests/scoop.json', 'manifests/phases.json', 'manifests/repos.json', 'core/scoop-phases.ps1',
        'core/set-dark-mode.ps1', 'core/storage/select.ps1', 'core/restore-backup.ps1', 'shell/profile.ps1',
        'apps/sharex/fix-printscreen.ps1', 'apps/sharex/hotkeys.template.json',
        'apps/firefox/policies.template.json',
        'apps/unikey/configure.ps1', 'apps/unikey/unikey.reg',
        'apps/github/setup-auth.ps1', 'apps/zed/configure.ps1',
        'apps/herdr/setup-ssh.ps1', 'apps/tailscale/configure.ps1',
        'apps/git/setup-identity.ps1',
        'apps/vicinae/enable-autostart.ps1', 'apps/vicinae/configure.ps1',
        'apps/rio/configure.ps1', 'apps/komorebi/configure.ps1',
        'apps/yasb/configure.ps1', 'apps/yasb/setup-wallpapers.ps1', 'apps/nushell/setup.ps1',
        'apps/mouse/configure.ps1', 'apps/mouse/mouse.ps1',
        'apps/tray/configure.ps1', 'apps/tray/tray.ps1',
        'apps/librescoll/configure.ps1',
        'apps/starship/configure.ps1', 'apps/starship/starship.toml',
        'apps/marimo/configure.ps1', 'apps/marimo/config.toml',
        'apps/zed/settings.json', 'apps/zed/keymap.json', 'apps/zed/tasks.json',
        'apps/vicinae/keybinds.json', 'apps/rio/config.toml',
        'apps/komorebi/whkdrc', 'apps/komorebi/komorebi.json',
        'apps/komorebi/pin-terminal-layout.ps1', 'apps/komorebi/set-taskbar-autohide.ps1',
        'apps/yasb/.env.example'
    )
    foreach ($file in $repoFiles)
    {
        $dest = Join-Path $repoRoot $file
        New-Item -ItemType Directory -Force -Path (Split-Path $dest) | Out-Null
        Invoke-WebRequest -UseBasicParsing -Uri "$RepoRawBase/$file" -OutFile $dest
        Unblock-File $dest
        Write-Ok "fetched $file"
    }
}

$manifest       = Join-Path $repoRoot 'manifests\scoop.json'
$phasesManifest = Join-Path $repoRoot 'manifests\phases.json'
$profileScript  = Join-Path $repoRoot 'shell\profile.ps1'
$sharexFix      = Join-Path $repoRoot 'apps\sharex\fix-printscreen.ps1'
$unikeyConfig   = Join-Path $repoRoot 'apps\unikey\configure.ps1'
$firefoxPolicies = Join-Path $repoRoot 'apps\firefox\policies.template.json'
$ghAuth          = Join-Path $repoRoot 'apps\github\setup-auth.ps1'
$gitIdentity     = Join-Path $repoRoot 'apps\git\setup-identity.ps1'
$zedConfig       = Join-Path $repoRoot 'apps\zed\configure.ps1'
$rioConfig       = Join-Path $repoRoot 'apps\rio\configure.ps1'
$herdrSsh        = Join-Path $repoRoot 'apps\herdr\setup-ssh.ps1'
$tailscaleConfig = Join-Path $repoRoot 'apps\tailscale\configure.ps1'
$vicinae         = Join-Path $repoRoot 'apps\vicinae\enable-autostart.ps1'
$vicinaeConfig   = Join-Path $repoRoot 'apps\vicinae\configure.ps1'
$komorebiConfig  = Join-Path $repoRoot 'apps\komorebi\configure.ps1'
$yasbConfig      = Join-Path $repoRoot 'apps\yasb\configure.ps1'
$nuSetup         = Join-Path $repoRoot 'apps\nushell\setup.ps1'
$starshipConfig  = Join-Path $repoRoot 'apps\starship\configure.ps1'
$marimoConfig    = Join-Path $repoRoot 'apps\marimo\configure.ps1'
$darkMode        = Join-Path $repoRoot 'core\set-dark-mode.ps1'
$mouseConfig     = Join-Path $repoRoot 'apps\mouse\configure.ps1'
$trayConfig      = Join-Path $repoRoot 'apps\tray\configure.ps1'
$librescollConfig = Join-Path $repoRoot 'apps\librescoll\configure.ps1'
# One restore pass from acer-ubuntu once Tailscale connects: every snapshot is
# restored here, before GitHub auth and any repo clone. Hashtables (not string
# arrays) are required: splatting an array binds the strings positionally, so
# '-RestoreFirefox' would land in -Tag instead.
$restoreSwitches = @{
    RestoreVicinae     = $true
    RestorePearDesktop = $true
    RestoreOpenCode    = $true
}
# The credential/auth restores must succeed before any clone; the file-only
# restores stay non-fatal inside apps/tailscale/configure.ps1.
$restoreSwitches.FailOnOpenCodeRestoreError = $true
if (-not $SkipFirefoxRestore)
{
    $restoreSwitches.RestoreFirefox = $true
    $restoreSwitches.FailOnFirefoxRestoreError = $true
    if ($ForceFirefoxRestore)
    { $restoreSwitches.ForceFirefoxRestore = $true
    }
}
if (-not $SkipAtuinRestore)
{
    $restoreSwitches.RestoreAtuin = $true
    if ($ForceAtuinRestore)
    { $restoreSwitches.ForceAtuinRestore = $true
    }
}
Write-Ok "repo root: $repoRoot"

if ($runMode -eq 'herdr')
{
    Start-TailscaleDaemon
    if (Test-Path $tailscaleConfig)
    { & $tailscaleConfig -RestoreVicinae -RestorePearDesktop -BackupUser $BackupUser 
    }
    Connect-HerdrRemote
    Write-Host ''
    Write-Host 'Done. Herdr machine saved - open Herdr and pick it from the sidebar; run the full setup to configure this machine.' -ForegroundColor Green
    Stop-SkoopLog
    return
}

# --- The ordered steps -------------------------------------------------------
# Dot-sourced, so flow.ps1 reads the installer variables ($repoRoot, $scoop, ...)
# directly and stays a plain sequence of calls.
. (Join-Path $setupRoot 'core\setup\flow.ps1')
