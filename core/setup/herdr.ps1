#Requires -Version 5.1
# <group:herdr> Installer helpers, dot-sourced into install.ps1 so they share the
# installer state (same scope, no exports).

function Connect-HerdrRemote
{
    if ($SkipHerdrConnect)
    { Write-Ok 'Skipping the Herdr remote step'; return 
    }
    if (-not (Test-Path $herdrSsh))
    { Write-Ok 'apps/herdr/setup-ssh.ps1 not found - skipping'; return 
    }
    Write-Step 'Picking a tailnet machine for Herdr'
    try
    {
        $skoopubExe = Get-SkoopubExe
        if ($skoopubExe)
        {
            $herdrArgs = @('herdr', 'setup-ssh')
            if ($Peer) { $herdrArgs += @('--peer', $Peer) }
            if ($HerdrUser) { $herdrArgs += @('--user', $HerdrUser) }
            # -HerdrPeer explicitly asks for the picker, so bypass the "already
            # saved" early skip in that case only.
            if ($HerdrPeer) { $herdrArgs += '--force' }
            & $skoopubExe @herdrArgs
        } else
        {
            $herdrArgs = @()
            if ($Peer) { $herdrArgs += @('-Peer', $Peer) }
            if ($HerdrUser) { $herdrArgs += @('-User', $HerdrUser) }
            if ($HerdrPeer) { $herdrArgs += '-Force' }
            & $herdrSsh @herdrArgs
        }
    } catch
    {
        Write-Host "    Herdr remote setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
}

function Start-HerdrInRio
{
    # Open the terminal first with Herdr already running, so a fresh machine is
    # usable straight after the essentials phase. Kept non-fatal and idempotent.
    if ($NoAutoHerdr -or $env:SKOOP_NO_AUTO_HERDR -eq '1')
    {
        Write-Ok 'Herdr auto-launch disabled (-NoAutoHerdr)'
        return
    }
    if (-not [Environment]::UserInteractive)
    {
        Write-Ok 'non-interactive shell - skipping the Rio/Herdr launch'
        return
    }
    if ($env:HERDR_ENV -eq '1')
    {
        # install.ps1 is sometimes run from inside a Herdr pane; launching a
        # nested client there makes herdr abort with the inception message.
        Write-Ok 'running inside Herdr - skipping the nested Rio/Herdr launch'
        return
    }
    # Re-runs must not stack Rio/Herdr windows on the desktop.
    if (Get-Process -Name 'rio' -ErrorAction SilentlyContinue)
    {
        Write-Ok 'Rio is already open - skipping the auto-launch'
        return
    }
    Update-SkoopProcessPath
    $rioPath = Get-SkoopExePath -Name rio
    $pwshPath = Get-SkoopExePath -Name pwsh
    if (-not $rioPath -or -not $pwshPath)
    {
        Write-Host '    Rio or pwsh not found in PATH/Scoop shims - skipping the auto-launch' -ForegroundColor Yellow
        return
    }
    $reposDir = Join-Path $env:USERPROFILE 'repos'
    if (-not (Test-Path -LiteralPath $reposDir))
    {
        New-Item -ItemType Directory -Force -Path $reposDir | Out-Null
    }
    # Clear markers inherited from a Herdr pane: shell/profile.ps1 does this
    # for new pwsh sessions too, but the child may be launched from a launcher.
    foreach ($name in @(
            'HERDR_ENV', 'HERDR_PANE_ID', 'HERDR_TAB_ID',
            'HERDR_WORKSPACE_ID', 'HERDR_SOCKET_PATH', 'HERDR_BIN_PATH'
        ))
    {
        Remove-Item "Env:$name" -ErrorAction SilentlyContinue
    }
    Write-Step "Opening Rio in $reposDir with Herdr"
    try
    {
        # Rio's -e command must be the last argument; run herdr through pwsh so
        # the repo-managed profile loads (and scrubs any leftover Herdr vars).
        $rioArgs = @('-w', "`"$reposDir`"", '-e', "`"$pwshPath`"", '-NoLogo', '-NoExit', '-Command', 'herdr')
        Start-Process -FilePath $rioPath -ArgumentList $rioArgs -WorkingDirectory $reposDir | Out-Null
        Write-Ok 'Rio opened - Herdr is starting in it'
    } catch
    {
        Write-Host "    Could not open Rio/Herdr (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
}
