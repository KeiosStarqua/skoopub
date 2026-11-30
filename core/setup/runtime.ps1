#Requires -Version 5.1
# <group:runtime> Installer helpers, dot-sourced into install.ps1 so they share the
# installer state (same scope, no exports).

# Scoop installs shims into a directory that a long-running shell never adds to
# its own PATH. Resolve executables from the known Scoop roots as a fallback and
# rebuild $env:Path from the registry after installs so child processes see them.
function Get-SkoopExePath
{
    param([Parameter(Mandatory)][string]$Name)
    $found = Get-Command $Name -ErrorAction SilentlyContinue
    if ($found) { return $found.Source }
    foreach ($root in @($env:SCOOP, (Join-Path $env:USERPROFILE 'scoop'), (Join-Path $env:ProgramData 'scoop')))
    {
        if (-not $root) { continue }
        foreach ($relative in @("shims\$Name.exe", "apps\$Name\current\$Name.exe", "apps\$Name\current\bin\$Name.exe"))
        {
            $candidate = Join-Path $root $relative
            if (Test-Path -LiteralPath $candidate) { return $candidate }
        }
    }
    return $null
}

function Update-SkoopProcessPath
{
    $preferred = @()
    if ($script:SkoopShimDir) { $preferred += $script:SkoopShimDir }
    if ($env:SCOOP) { $preferred += (Join-Path $env:SCOOP 'shims') }
    $entries = New-Object 'System.Collections.Generic.List[string]'
    foreach ($dir in $preferred)
    {
        if ($dir -and -not $entries.Contains($dir)) { $entries.Add($dir) }
    }
    foreach ($value in @([Environment]::GetEnvironmentVariable('Path', 'Machine'), [Environment]::GetEnvironmentVariable('Path', 'User')))
    {
        if (-not $value) { continue }
        foreach ($dir in ([Environment]::ExpandEnvironmentVariables($value) -split ';'))
        {
            if ($dir -and -not $entries.Contains($dir)) { $entries.Add($dir) }
        }
    }
    foreach ($dir in ($env:Path -split ';'))
    {
        if ($dir -and -not $entries.Contains($dir)) { $entries.Add($dir) }
    }
    $env:Path = ($entries -join ';')
}

function Ensure-SkoopubExe
{
    # Native engine: match the checkout's workspace version instead of whatever
    # release happens to be newest. skoopub.ps1 downloads that exact tag, or
    # builds it from the checkout when the tag has no asset yet (installing
    # rustup + mingw when cargo is absent). Non-fatal: the PowerShell flow below
    # stays the fallback when no exe can be produced.
    $cargoToml = Join-Path $repoRoot 'Cargo.toml'
    $bootstrapper = Join-Path $repoRoot 'skoopub.ps1'
    if (-not (Test-Path -LiteralPath $cargoToml) -or -not (Test-Path -LiteralPath $bootstrapper)) { return }
    $line = (Select-String -LiteralPath $cargoToml -Pattern '^version = "' | Select-Object -First 1).Line
    if ($line -notmatch '^version = "([^"]+)"') { return }
    $version = $Matches[1]

    $exe = Join-Path $env:LOCALAPPDATA 'skoopub\bin\skoopub.exe'
    if (Test-Path -LiteralPath $exe)
    {
        try
        {
            $current = (& $exe version 2>$null | Out-String).Trim()
            if ($current -eq "skoopub $version") { return }
        } catch { }
    }

    Write-Step "Ensuring skoopub.exe $version"
    try
    {
        $path = ([string](& $bootstrapper -Version $version -BuildIfMissing -EnsureOnly | Select-Object -Last 1)).Trim()
        if ($path) { Write-Ok "skoopub.exe $version ready ($path)" }
    } catch
    {
        Write-Host "    skoopub.exe $version unavailable (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
}

function Get-SkoopubExe
{
    # Native commands are used when the exe is installed; the PowerShell flow
    # stays the fallback for a machine that has no skoopub.exe yet.
    $found = Get-Command skoopub -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($found) { return $found.Source }
    $cached = Join-Path $env:LOCALAPPDATA 'skoopub\bin\skoopub.exe'
    if (Test-Path -LiteralPath $cached) { return $cached }
    return $null
}

function Get-SkoopReLaunchArgs
{
    param([switch]$SkipMenu)
    $list = @('-NoLogo', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script:InstallScriptPath)
    if ($SkipMenu -or $NoMenu)
    { $list += '-NoMenu' 
    }
    if ($Menu -and -not $SkipMenu)
    { $list += '-Menu' 
    }
    if ($RepoRawBase)
    { $list += @('-RepoRawBase', $RepoRawBase) 
    }
    if ($ForceUniKey)
    { $list += '-ForceUniKey' 
    }
    if ($ForceInstall)
    { $list += '-ForceInstall' 
    }
    if ($SkipGhLogin)
    { $list += '-SkipGhLogin' 
    }
    if ($SkipHerdrConnect)
    { $list += '-SkipHerdrConnect' 
    }
    if ($HerdrPeer)
    { $list += '-HerdrPeer' 
    }
    if ($EssentialsOnly)
    { $list += '-EssentialsOnly' 
    }
    if ($NoGum)
    { $list += '-NoGum' 
    }
    if ($NoAutoHerdr)
    { $list += '-NoAutoHerdr' 
    }
    if ($NoHerdrTab)
    { $list += '-NoHerdrTab' 
    }
    if ($StorageRoot)
    { $list += @('-StorageRoot', $StorageRoot) 
    }
    if ($AllowGameDrives)
    { $list += '-AllowGameDrives' 
    }
    if ($MinFreeGB -ne 30)
    { $list += @('-MinFreeGB', "$MinFreeGB") 
    }
    if ($SelectStorage)
    { $list += '-SelectStorage' 
    }
    if ($MigrateScoop)
    { $list += '-MigrateScoop' 
    }
    if ($PartialMigrate)
    { $list += '-PartialMigrate' 
    }
    if ($MouseDpi -ne 1200)
    { $list += @('-MouseDpi', "$MouseDpi") 
    }
    if ($SkipMouseDpi)
    { $list += '-SkipMouseDpi' 
    }
    if ($ForceFirefoxRestore)
    { $list += '-ForceFirefoxRestore' 
    }
    if ($ForceAtuinRestore)
    { $list += '-ForceAtuinRestore' 
    }
    if ($SkipFirefoxRestore)
    { $list += '-SkipFirefoxRestore' 
    }
    if ($SkipAtuinRestore)
    { $list += '-SkipAtuinRestore' 
    }
    if ($SkipRepoClones) { $list += '-SkipRepoClones' }
    if ($SkipSshRestore)
    { $list += '-SkipSshRestore' 
    }
    if ($SkipShutdownHook)
    { $list += '-SkipShutdownHook' 
    }
    if ($NoWallpapers)
    { $list += '-NoWallpapers' 
    }
    if ($NoWallpaper)
    { $list += '-NoWallpaper' 
    }
    if ($Wallpaper)
    { $list += @('-Wallpaper', $Wallpaper) 
    }
    if ($Peer)
    { $list += @('-Peer', $Peer) 
    }
    if ($HerdrUser)
    { $list += @('-HerdrUser', $HerdrUser) 
    }
    if ($BackupUser)
    { $list += @('-BackupUser', $BackupUser) 
    }
    if ($NoLog)
    { $list += '-NoLog' 
    } else
    { $list += @('-LogPath', $LogPath) 
    }
    if ($ThrottleLimit -ne 4)
    { $list += @('-ThrottleLimit', "$ThrottleLimit") 
    }
    return $list
}

function Start-SkoopPwshInHerdrTab
{
    param(
        [string]$PwshPath,
        [string[]]$RelaunchArgs
    )
    if ($NoHerdrTab -or $env:SKOOP_NO_HERDR_TAB -eq '1' -or $NoAutoHerdr -or $env:SKOOP_NO_AUTO_HERDR -eq '1')
    { return $false 
    }
    if (-not [Environment]::UserInteractive) { return $false }

    Update-SkoopProcessPath
    $herdrPath = Get-SkoopExePath -Name herdr
    if (-not $herdrPath) { return $false }

    # The CLI talks to a running Herdr server. A Rio window opened by the
    # phase-1 callback may still be starting, so wait briefly for the server.
    $deadline = (Get-Date).AddSeconds(30)
    $running = $false
    do
    {
        try
        {
            $state = & $herdrPath session list --json 2>$null | Out-String | ConvertFrom-Json -ErrorAction Stop
            $running = [bool]($state.sessions | Where-Object { $_.running } | Select-Object -First 1)
        } catch
        {
            $running = $false
        }
        if (-not $running -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
    } while (-not $running -and (Get-Date) -lt $deadline)
    if (-not $running) { return $false }

    $tabId = $null
    try
    {
        # The tab's shell inherits SKOOP_PWSH_RELAUNCHED from the server, not
        # this process, so pass the guard explicitly with --env.
        $created = & $herdrPath tab create --label 'skoop setup' --cwd (Get-Location).ProviderPath --env 'SKOOP_PWSH_RELAUNCHED=1' --focus 2>$null | Out-String | ConvertFrom-Json -ErrorAction Stop
        $paneId = $created.result.root_pane.pane_id
        $tabId = $created.result.tab.tab_id
        if (-not $paneId) { return $false }

        $quotedArgs = ($RelaunchArgs | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join ' '
        # Herdr's default Windows pane shell is PowerShell, so use the call
        # operator with a quoted executable path. -NoExit keeps the summary
        # visible when the installer finishes.
        $command = "& `"$PwshPath`" $quotedArgs"
        & $herdrPath pane run $paneId $command 2>$null | Out-Null
        Write-Host "    continuing in Herdr tab '$($created.result.tab.label)' ($paneId)" -ForegroundColor DarkGray
        return $true
    } catch
    {
        if ($tabId)
        { & $herdrPath tab close $tabId 2>$null | Out-Null 
        }
        Write-Host "    Herdr tab unavailable ($($_.Exception.Message)) - using a separate window" -ForegroundColor Yellow
        return $false
    }
}

function Invoke-PwshReLaunch
{
    param([switch]$SkipMenu)
    if ($NoPwsh -or $env:SKOOP_NO_PWSH -eq '1' -or $env:SKOOP_PWSH_RELAUNCHED -eq '1')
    { return $false 
    }
    if ($PSVersionTable.PSEdition -ne 'Desktop')
    { return $false 
    }
    if (-not $script:InstallScriptPath -or -not (Test-Path -LiteralPath $script:InstallScriptPath))
    { return $false 
    }
    # Phase 1 may have installed pwsh into a shim dir this shell has not seen.
    Update-SkoopProcessPath
    $pwshPath = Get-SkoopExePath -Name pwsh
    if (-not $pwshPath)
    { return $false 
    }

    Write-Host '    opening a PowerShell 7 continuation (Herdr tab when available, else a new window)' -ForegroundColor DarkGray
    # Guard inherited by the child, so a broken pwsh shim cannot loop forever.
    $env:SKOOP_PWSH_RELAUNCHED = '1'
    try
    {
        # Get-SkoopReLaunchArgs already starts with the engine flags (-NoLogo,
        # -NoProfile, -ExecutionPolicy Bypass, -File <script>). Duplicating them
        # after -File makes PowerShell bind -NoLogo as a script parameter and the
        # child dies with "A parameter cannot be found that matches parameter
        # name 'NoLogo'". Only -NoExit needs to be added here.
        $relaunchArgs = @('-NoExit') + @(Get-SkoopReLaunchArgs -SkipMenu:$SkipMenu)
        # Start-Process joins the list without quoting wrapping, so protect any
        # value that contains a space (script path, -LogPath).
        $argLine = ($relaunchArgs | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join ' '
        Stop-SkoopLog
        # Prefer a tab in the Herdr session so the setup stays in the TUI. The
        # caller (possibly a 5.1 console or Herdr pane) is never taken over; a
        # standalone window is the fallback when no Herdr server is available.
        # -NoExit keeps the summary on screen either way.
        if (-not (Start-SkoopPwshInHerdrTab -PwshPath $pwshPath -RelaunchArgs $relaunchArgs))
        {
            Start-Process -FilePath $pwshPath -ArgumentList $argLine -WorkingDirectory (Get-Location).Path | Out-Null
        }
        exit 0
    } catch
    {
        Start-SkoopLog
        Write-Host "    could not start pwsh ($($_.Exception.Message)) - continuing on Windows PowerShell 5.1" -ForegroundColor Yellow
        return $false
    } finally
    {
        # Never leave the guard in the calling console: otherwise every later
        # `.\install.ps1` in that window would skip the re-launch.
        Remove-Item Env:SKOOP_PWSH_RELAUNCHED -ErrorAction SilentlyContinue
    }
}
