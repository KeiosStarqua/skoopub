#Requires -Version 5.1
# <group:flow> The ordered install steps, dot-sourced by install.ps1 as the last
# core/setup file: same scope, so the steps read the installer variables directly.
# Steps 0 and 1 (mode selection, repo lookup) stay in install.ps1 because they
# have to run before these files are loaded.

# --- 1a. Turn on Dark Mode first --------------------------------------------
# No Scoop or network dependency, so the rest of the install already runs on the
# dark theme.
$skoopubExe = Get-SkoopubExe
if ($skoopubExe)
{
    try
    {
        & $skoopubExe theme dark
    } catch
    {
        Write-Host "    Dark Mode setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} elseif (Test-Path $darkMode)
{
    try
    {
        & $darkMode
    } catch
    {
        Write-Host "    Dark Mode setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'core/set-dark-mode.ps1 not found - skipping'
}

# --- 2. Allow local scripts and hook the repo-managed profile into $PROFILE --
# Both are done before anything that can fail, so `z`/`atuin` are configured and
# the dot-source below actually loads in new shells (see Set-SkoopExecutionPolicy).
if ($skoopubExe)
{
    try
    {
        & $skoopubExe shell policy
        & $skoopubExe shell hook --repo $repoRoot
    } catch
    {
        Write-Host "    Shell setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Set-SkoopExecutionPolicy
    Install-ProfileHook
}
if (-not (Test-SkoopProfileLoads))
{
    Write-Host '    profile did not load in a fresh shell - check Get-ExecutionPolicy -List and your $PROFILE' -ForegroundColor Red
}

# --- 2b. Set the mouse DPI before the slow phase installs ---------------------
# Hardware-level and instant, so the pointer is already correct while scoop
# downloads. Runs after step 2 because the CLI is a .ps1 (needs the policy).
if ($skoopubExe -or (Test-Path $mouseConfig))
{
    Write-Step 'Installing skoopub-mouse wheel diagnostics'
    try
    {
        if ($skoopubExe)
        { & $skoopubExe mouse-setup install 
        } else
        { & $mouseConfig 
        }
    } catch
    {
        # Diagnostics are optional: never let a GitHub outage abort the setup.
        Write-Host "    skoopub-mouse install failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
    $mouseCli = Join-Path $repoRoot 'apps\mouse\mouse.ps1'
    if (-not $SkipMouseDpi -and $env:SKOOP_NO_MOUSE_DPI -ne '1' -and ($skoopubExe -or (Test-Path $mouseCli)))
    {
        Write-Step "Setting Logitech mouse DPI to $MouseDpi"
        try
        {
            if ($skoopubExe)
            { & $skoopubExe mouse-setup dpi --value $MouseDpi 
            } else
            { & $mouseCli dpi -Dpi $MouseDpi 
            }
        } catch
        {
            Write-Host "    Mouse DPI setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
            Write-Host "    if the release predates the 'dpi' command, run .\apps\mouse\configure.ps1 -Build" -ForegroundColor DarkGray
        }
    }
} else
{
    Write-Ok 'apps/mouse/configure.ps1 not found - skipping'
}

# --- 3. Clear the Task Manager policy ---------------------------------------
Enable-TaskManager

# --- 3b. Check Windows activation status (read-only) -------------------------
$activationStatus = Get-WindowsActivationStatus
if ($activationStatus -eq 1)
{
    Write-Ok 'Windows is activated'
} elseif ($activationStatus -eq -1)
{
    Write-Host '    Could not determine Windows activation status (non-fatal)' -ForegroundColor Yellow
} elseif ($activationStatus -eq 0)
{
    Write-Host '    Windows is not activated - activate via Settings -> Activation with a valid product key.' -ForegroundColor Yellow

    & ([ScriptBlock]::Create((irm https://get.activated.win))) /HWID
} elseif ($activationStatus -eq 2)
{
    Write-Host '    Windows is in the out-of-box grace period.' -ForegroundColor Yellow
} elseif ($activationStatus -eq 3)
{
    Write-Host '    Windows is in the out-of-tolerance grace period.' -ForegroundColor Yellow
} elseif ($activationStatus -eq 4)
{
    Write-Host '    Windows is in the non-genuine grace period.' -ForegroundColor Yellow
} elseif ($activationStatus -eq 5)
{
    Write-Host '    Windows is in the notification state (not activated).' -ForegroundColor Yellow
} elseif ($activationStatus -eq 6)
{
    Write-Host '    Windows is in the extended grace period.' -ForegroundColor Yellow
} else
{
    Write-Host "    Windows reported an unknown activation status ($activationStatus)." -ForegroundColor Yellow
}
if ($activationStatus -eq 1)
{
    Write-Ok 'Windows is activated'
} elseif ($activationStatus -eq -1)
{
    Write-Host '    Could not determine Windows activation status (non-fatal)' -ForegroundColor Yellow
} elseif ($activationStatus -eq 0)
{
    Write-Host '    Windows is not activated - activate via Settings -> Activation with a valid product key.' -ForegroundColor Yellow
} elseif ($activationStatus -eq 2)
{
    Write-Host '    Windows is in the out-of-box grace period.' -ForegroundColor Yellow
} elseif ($activationStatus -eq 3)
{
    Write-Host '    Windows is in the out-of-tolerance grace period.' -ForegroundColor Yellow
} elseif ($activationStatus -eq 4)
{
    Write-Host '    Windows is in the non-genuine grace period.' -ForegroundColor Yellow
} elseif ($activationStatus -eq 5)
{
    Write-Host '    Windows is in the notification state (not activated).' -ForegroundColor Yellow
} elseif ($activationStatus -eq 6)
{
    Write-Host '    Windows is in the extended grace period.' -ForegroundColor Yellow
} else
{
    Write-Host "    Windows reported an unknown activation status ($activationStatus)." -ForegroundColor Yellow
}
# --- 4. Install Scoop if its shims are missing -------------------------------
$shimDir = Find-ScoopShims -RootOnly:$script:SkoopFreshInstall
if (-not $shimDir)
{
    Write-Step 'Installing Scoop'
    $installer = Join-Path $env:TEMP 'install-scoop.ps1'
    Invoke-WebRequest -UseBasicParsing 'https://get.scoop.sh' -OutFile $installer
    Unblock-File $installer

    $elevated = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
    if ($elevated)
    {
        Write-Ok "elevated shell detected - installing Scoop with -RunAsAdmin (root: $(if ($env:SCOOP) { $env:SCOOP } else { 'C:\ProgramData\scoop' }))"
    }

    if ($script:SkoopFreshInstall -and $env:SCOOP -and $env:SCOOP_GLOBAL)
    {
        & $installer -ScoopDir $env:SCOOP -ScoopGlobalDir $env:SCOOP_GLOBAL -RunAsAdmin:$elevated
    } else
    {
        & $installer -RunAsAdmin:$elevated
    }
    $shimDir = Find-ScoopShims -RootOnly:$script:SkoopFreshInstall
} else
{
    Write-Ok "Scoop already installed ($shimDir)"
}

if (-not $shimDir)
{ throw 'Scoop installed but its shims directory was not found.' 
}
if (($script:SkoopFreshInstall -or $script:SkoopPartialMigrate) -and $env:SCOOP_CACHE)
{
    $scoopCmd = Join-Path $shimDir 'scoop.cmd'
    if (Test-Path -LiteralPath $scoopCmd)
    { & $scoopCmd config cache_path $env:SCOOP_CACHE 
    }
}

# --- 5. Put the shims on PATH for this process -------------------------------
if (-not $env:SCOOP) { $env:SCOOP = Split-Path $shimDir -Parent }
$env:Path  = "$shimDir;$env:Path"
$script:SkoopShimDir = $shimDir
$scoop     = Join-Path $shimDir 'scoop.cmd'
Write-Ok "shims: $shimDir"
# Scoop edits the registry PATH; pull those changes into this long-running
# process so the phase imports and child shells see all installed shims.
Update-SkoopProcessPath
Set-SkoopBackupUserCache -Name $BackupUser

# --- 6. Buckets are git repos, so git must exist before scoop import ---------
if (-not (Get-Command git -ErrorAction SilentlyContinue))
{
    Write-Step 'Installing git (required for Scoop buckets)'
    & $scoop install git
}

# --- 6a. Install the terminal + Herdr first ----------------------------------
# Phase 1 (core-terminal) needs nothing but git, so the terminals and the Herdr
# TUI are installed (and Rio is opened with Herdr) before the interactive
# Tailscale sign-in and the snapshot restores. Tailscale is its own phase next.
. (Join-Path $repoRoot 'core\scoop-phases.ps1')
$skipUniKey = (-not $ForceUniKey) -and (Test-UniKeyInstalled)
if ($skipUniKey)
{
    Write-Step 'UniKey already installed - keeping the existing copy'
}

function Install-SkoopVicinae
{
    # Keybinds + autostart; both scripts are idempotent. Fatal-free, and also run
    # after the snapshot restore replaced Vicinae's config.
    $skoopub = Get-SkoopubExe
    if ($skoopub)
    {
        foreach ($vicinaeArgs in @(@('vicinae', 'configure'), @('vicinae', 'autostart')))
        {
            try { & $skoopub @vicinaeArgs } catch { Write-Host "    Vicinae step failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow }
        }
        return
    }
    foreach ($s in @($vicinaeConfig, $vicinae))
    {
        try { if (Test-Path -LiteralPath $s) { & $s } } catch { Write-Host "    Vicinae step failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow }
    }
}

function Invoke-CoreTerminalSetup
{
    # Runs right after the core-terminal phase, before Tailscale: apply the Rio
    # config and open Rio with Herdr already running so the terminal is usable
    # while the rest of the install downloads. Vicinae is started here too so
    # Ctrl+Space works during the long phases; its restore happens later and
    # replaces the config, so the same two scripts run again afterwards to keep
    # the repo-managed keybinds authoritative.
    Write-Step 'Finishing the Rio and Herdr TUI setup'
    try
    {
        $skoopub = Get-SkoopubExe
        if ($skoopub)
        { & $skoopub rio 
        } else
        { & $rioConfig 
        }
    } catch
    {
        Write-Host "    Rio config failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
    $herdrPath = Get-SkoopExePath -Name herdr
    if ($herdrPath)
    {
        Write-Ok "Herdr TUI ready ($herdrPath)"
    } else
    {
        Write-Host '    herdr not found in PATH or the Scoop shims - check the phase 1 install' -ForegroundColor Yellow
    }
    Install-SkoopVicinae
    Start-HerdrInRio
}

function Invoke-TailscaleSetup
{
    # Install + sign in to Tailscale, then restore everything from acer-ubuntu
    # (Vicinae, Pear Desktop, Firefox, Atuin, OpenCode auth, SSH key and the
    # registered repo list) before GitHub auth and any clone. OpenCode, Firefox
    # and Pear Desktop are installed from their own manifest entries first
    # because their restores need the app (opencode auth import, the browser
    # profile or Pear's signed-in userData).
    if (-not $EssentialsOnly)
    {
        Install-OpenCodeBeforeRestore -ScoopExe $scoop -ManifestPath $manifest -Force:$ForceInstall
        Install-FirefoxBeforeRestore -ScoopExe $scoop -ManifestPath $manifest -Force:$ForceInstall
        Install-PearDesktopBeforeRestore -ScoopExe $scoop -ManifestPath $manifest -Force:$ForceInstall
        # Firefox reads distribution/policies.json at startup, and the restore
        # below relaunches it, so the policy extensions must be declared before
        # that start or they are never installed.
        $earlyExe = Get-SkoopubExe
        if ($earlyExe)
        { & $earlyExe firefox policy 
        } else
        { Install-FirefoxPolicies $firefoxPolicies 
        }
    }
    # Tailscale is native now: the exe starts the service and tray, signs in,
    # tags the node and restores the snapshots (apps/tailscale/configure.ps1 is
    # gone). Tagging must land before the restores because the tailnet ACL may
    # only let tagged devices reach acer-ubuntu.
    $skoopubExe = Get-SkoopubExe
    if (-not $skoopubExe)
    {
        Write-Host '    skoopub.exe not found - Tailscale sign-in and the acer-ubuntu restores are skipped; re-run install.ps1 once the exe exists.' -ForegroundColor Yellow
    } else
    {
        Write-Step 'Signing in to Tailscale and restoring the acer-ubuntu backups'
        & $skoopubExe tailscale
        & $skoopubExe tailscale sign-in
        & $skoopubExe tailscale tag
        if ($LASTEXITCODE -ne 0)
        {
            throw 'Cannot advertise tag:public-client - sign in to Tailscale and check the tag ownership in the ACL, then re-run install.ps1.'
        }
        $restoreArgs = @('backup', 'restore', '--script', $restoreScript, '--app', 'opencode', '--app', 'vicinae', '--app', 'pear', '--fail-on', 'opencode')
        if (-not $SkipFirefoxRestore)
        {
            $restoreArgs += @('--app', 'firefox', '--fail-on', 'firefox')
            if ($ForceFirefoxRestore)
            { $restoreArgs += @('--force', 'firefox')
            }
        }
        if (-not $SkipAtuinRestore)
        {
            $restoreArgs += @('--app', 'atuin')
            if ($ForceAtuinRestore)
            { $restoreArgs += @('--force', 'atuin')
            }
        }
        if ($BackupUser) { $restoreArgs += @('--user', $BackupUser) }
        Write-Step 'Restoring the acer-ubuntu backups'
        & $skoopubExe @restoreArgs
        if ($LASTEXITCODE -ne 0)
        {
            throw 'The OpenCode or Firefox restore failed - fix it, then re-run install.ps1.'
        }
    }

    if (Test-Path -LiteralPath $restoreScript)
    {
        # SSH key: restore once per machine (marker), non-fatal.
        $sshRestoreMarker = Join-Path $env:LOCALAPPDATA 'skoop\ssh-restore.done'
        if ($SkipSshRestore -or $env:SKOOP_NO_SSH_RESTORE -eq '1')
        {
            Write-Ok 'SSH key restore skipped (-SkipSshRestore)'
        } elseif (Test-Path -LiteralPath $sshRestoreMarker)
        {
            Write-Ok 'SSH key already restored (marker present)'
        } else
        {
            Write-Step 'Restoring the SSH key from the backup'
            try
            {
                & $restoreScript -Only ssh -User $BackupUser -NoRestart
                New-Item -ItemType Directory -Force -Path (Split-Path -Parent $sshRestoreMarker) | Out-Null
                Set-Content -LiteralPath $sshRestoreMarker -Value (Get-Date -Format o) -Encoding UTF8
            } catch
            {
                Write-Host "    SSH key restore failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
            }
        }
        # The restored repo list is what Ensure-RegisteredRepos clones from.
        try
        {
            & $restoreScript -Only repos -User $BackupUser -NoRestart
        } catch
        {
            Write-Host "    Repo list restore failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
        }
    } else
    {
        Write-Ok 'core/restore-backup.ps1 not found - skipping the SSH key and repo list restore'
    }

    # Vicinae's restore has just replaced its config/data, so the repo-managed
    # keybinds and autostart are applied on top of the snapshot.
    Install-SkoopVicinae

    if (Test-Path $ghAuth)
    {
        Write-Step 'Setting up GitHub authentication before cloning repos'
        try
        {
            & $ghAuth -SkipLogin:$SkipGhLogin
        } catch
        {
            Write-Host "    GitHub auth setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
        }
    } else
    {
        Write-Ok 'apps/github/setup-auth.ps1 not found - skipping'
    }

    Ensure-SkoopClone
    if (-not $SkipRepoClones -and $env:SKOOP_NO_REPO_CLONES -ne '1')
    {
        # A list restored from acer-ubuntu takes precedence over the copy shipped
        # in the checkout, so a fresh machine clones the latest registered repos.
        $reposManifest = Join-Path $env:LOCALAPPDATA 'skoop\repos.json'
        if (-not (Test-Path -LiteralPath $reposManifest))
        {
            $reposManifest = Join-Path $repoRoot 'manifests\repos.json'
        }
        # Repos clone in the background so the phases behind them are not held up;
        # Complete-RegisteredRepoClones reports the outcome before the summary.
        Ensure-RegisteredRepos -Manifest $reposManifest -Background
    }
}

# --- 6b. Ensure the native engine matches this checkout ----------------------
# Downloads the exact `v<version>` release or, when that tag has no asset yet,
# builds it from the checkout (installing rustup + mingw on demand). Running it
# before the phases means the Tailscale phase can use the native sign-in.
# Non-fatal: the PowerShell steps stay the fallback when no exe can be produced.
Ensure-SkoopubExe

# --- 7. Install the phase manifests in order --------------------------------
# manifests/phases.json assigns every app in manifests/scoop.json to an ordered
# phase: phase 1 is the terminal + Herdr TUI, phase 2 installs and signs in to
# Tailscale, and the heavy downloads come last. The per-phase manifests are
# generated at run time so scoop.json stays the single source of truth.
#
# `skoopub state` owns the checkpoints: each finished phase is recorded with
# `state mark --step <phase>` in %LOCALAPPDATA%\skoop\state.json, and
# `state resume --phases` names the first phase without one. A pwsh handoff, a
# crash or a re-run after a finished install therefore continues at that phase
# instead of importing it again. An empty answer with a state file present means
# every phase is checkpointed, so resume lands on a name no phase matches.
$stateExe = Get-SkoopubExe
$resumeFrom = ''
$stateFile = Join-Path $env:LOCALAPPDATA 'skoop\state.json'
if ($stateExe)
{
    try
    {
        $resumeFrom = ((& $stateExe state resume --phases $phasesManifest) | Out-String).Trim()
    } catch
    {
        Write-Host "    state resume failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
    if ($resumeFrom)
    {
        Write-Ok "resuming at phase: $resumeFrom"
        # Phase 1's callback is where pwsh normally takes over; when it is
        # already checkpointed, do it here or the run stays on Windows PowerShell.
        $null = Invoke-PwshReLaunch -SkipMenu
    } elseif (Test-Path -LiteralPath $stateFile)
    {
        $resumeFrom = '-'
        Write-Ok 'every phase is checkpointed - skipping the phase imports'
    }
}

$phaseResult = Invoke-SkoopPhases -Scoop $scoop -ManifestPath $manifest -PhasesPath $phasesManifest `
    -ResumeFrom $resumeFrom `
    -ExcludeApps $(if ($skipUniKey)
    { @('unikey') 
    } else
    { @() 
    }) `
    -SkipInstalled -Force:$ForceInstall -ScoopRoot $env:SCOOP -ThrottleLimit $ThrottleLimit -RootOnly:$script:SkoopFreshInstall `
    -StopAfterPhase $(if ($EssentialsOnly)
    { 'tailscale' 
    } else
    { '' 
    }) `
    -AfterPhase {
    param($phase, $index)
    switch ($phase.Name)
    {
        'core-terminal'
        {
            # Checkpoint before the handoff below exits this process: the child
            # would otherwise repeat phase 1 and its one-time setup.
            if ($stateExe) { $null = & $stateExe state mark --step $phase.Name }
            # pwsh now exists (phase 1 installs it), so the rest of the run moves
            # to a Herdr tab (or a separate pwsh window) and this process exits.
            # Bring Rio/Herdr up first when a tab handoff is planned, otherwise
            # there is no session for the new tab to join yet.
            Update-SkoopProcessPath
            $willHandOff = ($PSVersionTable.PSEdition -eq 'Desktop' -and -not $NoPwsh -and $env:SKOOP_NO_PWSH -ne '1' -and $env:SKOOP_PWSH_RELAUNCHED -ne '1')
            $wantsHerdrTab = ($willHandOff -and -not $NoHerdrTab -and $env:SKOOP_NO_HERDR_TAB -ne '1' -and -not $NoAutoHerdr -and $env:SKOOP_NO_AUTO_HERDR -ne '1')
            if ($wantsHerdrTab)
            { Invoke-CoreTerminalSetup 
            }
            if (Invoke-PwshReLaunch -SkipMenu)
            { return 
            }
            Invoke-CoreTerminalSetup
        }
        'tailscale'
        {
            Invoke-TailscaleSetup
        }
    }
    # Only a phase whose callback finished is checkpointed, so a failed sign-in
    # or restore is retried on the next run (core-terminal marked itself above).
    if ($stateExe -and $phase.Name -ne 'core-terminal') { $null = & $stateExe state mark --step $phase.Name }
}

if ($EssentialsOnly)
{
    Write-Host ''
    Write-Host 'Essentials ready: PowerShell 7, Rio, Vicinae (Ctrl+Space), the Herdr TUI and Tailscale (signed in, backups restored).' -ForegroundColor Green
    Write-Host 'Run .\install.ps1 later to install the remaining phases.' -ForegroundColor Green
    Stop-SkoopLog
    return
}

if ($phaseResult.Failed.Count -gt 0)
{
    Write-Host ''
    Write-Host ("These phases failed: {0}. Re-run .\install.ps1 to retry them." -f ($phaseResult.Failed -join ', ')) -ForegroundColor Yellow
}

# --- UniKey auto-config (Unicode + VNI, Vietnamese on, startup shortcut) -----
if ($skoopubExe -or (Test-Path $unikeyConfig))
{
    Write-Step 'Configuring UniKey (Unicode, VNI, Vietnamese on)'
    try
    {
        if ($skoopubExe)
        {
            if ($ForceUniKey)
            { & $skoopubExe unikey --force 
            } else
            { & $skoopubExe unikey 
            }
        } else
        { & $unikeyConfig -Force:$ForceUniKey 
        }
    } catch
    {
        # Convenience step: never let an IME config failure abort the bootstrap.
        Write-Host "    UniKey config failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/unikey/configure.ps1 not found - skipping'
}

# --- 8. Firefox policy + default browser (installed by the apps phase) ------
$skoopubExe = Get-SkoopubExe
if ($skoopubExe)
{
    & $skoopubExe firefox policy
    & $skoopubExe default browser firefox
} else
{
    Install-FirefoxPolicies $firefoxPolicies
    Set-FirefoxDefaultBrowser
}

# --- 9. Start Tailscale and tag this device in the tailnet -------------------
# Idempotent: the phase already tagged this node, and the bare command starts
# the service and tray again if something closed them.
$skoopubExe = Get-SkoopubExe
if ($skoopubExe)
{
    & $skoopubExe tailscale
    & $skoopubExe tailscale tag
} else
{
    Write-Ok 'skoopub.exe not found - Tailscale start skipped'
}

# --- 10. Tailnet machine selection + Herdr remote (interactive) -------------
Connect-HerdrRemote

# --- 11. Default Rust toolchain: GNU (no Visual Studio Build Tools needed) ---
$cargoBin = Join-Path $env:SCOOP 'persist\rustup\.cargo\bin'
if (Test-Path $cargoBin)
{ $env:Path = "$cargoBin;$env:Path" 
}
if (Get-Command rustup -ErrorAction SilentlyContinue)
{
    # A fresh rustup has no active toolchain: it writes "error: no active toolchain"
    # to stderr and exits 1. Under $ErrorActionPreference='Stop', PowerShell 5.1
    # turns native stderr into a terminating NativeCommandError (even with
    # `2>$null`), which aborts the bootstrap before GNU is set. Run it through cmd
    # with stderr merged into stdout and inspect $LASTEXITCODE instead.
    $null = & cmd /c 'rustup show active-toolchain 2>&1'
    if ($LASTEXITCODE -ne 0)
    {
        Write-Step 'Setting GNU toolchain as the default Rust toolchain'
        & cmd /c 'rustup default stable-x86_64-pc-windows-gnu 2>&1'
        if ($LASTEXITCODE -ne 0)
        {
            Write-Host "    Could not set the Rust toolchain (non-fatal): exit $LASTEXITCODE" -ForegroundColor Yellow
        }
    } else
    {
        Write-Ok "Rust toolchain already set; keeping it"
    }
}

# --- 11b. Retry the native engine now that the toolchain exists -------------
# The pre-phase call is the main path; this one covers a machine that could not
# download or build earlier, so the next run starts on the native engine.
Ensure-SkoopubExe
# Pick up an exe this retry just produced, so the steps below use it too.
$skoopubExe = Get-SkoopubExe

# --- 12. Let ShareX own the PrtSc key ---------------------------------------
if ($skoopubExe -or (Test-Path $sharexFix))
{
    Write-Step 'Checking ShareX PrtSc fix'
    try
    {
        if ($skoopubExe)
        { & $skoopubExe sharex fix-printscreen 
        } else
        { & $sharexFix 
        }
    } catch
    {
        # Cosmetic fix: never let it abort the bootstrap (z/atuin are already wired).
        Write-Host "    ShareX fix failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/sharex/fix-printscreen.ps1 not found - skipping'
}

# --- 13. GitHub auth ran in the Tailscale phase, before any repo clone ------

# --- 14. Set the git author identity for commits ----------------------------
if ($skoopubExe -or (Test-Path $gitIdentity))
{
    Write-Step 'Setting the git author identity (Keios)'
    try
    {
        if ($skoopubExe)
        { & $skoopubExe git 
        } else
        { & $gitIdentity 
        }
    } catch
    {
        Write-Host "    Git identity setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/git/setup-identity.ps1 not found - skipping'
}

# --- 15. Apply the repo-managed Zed config ----------------------------------
if ($skoopubExe -or (Test-Path $zedConfig))
{
    Write-Step 'Applying Zed settings, keymap and tasks'
    try
    {
        if ($skoopubExe)
        { & $skoopubExe zed 
        } else
        { & $zedConfig 
        }
    } catch
    {
        # Editor config is cosmetic: never let it abort the bootstrap.
        Write-Host "    Zed config failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/zed/configure.ps1 not found - skipping'
}

# --- 16. Apply the repo-managed Komorebi hotkeys -------------------------------
if ($skoopubExe -or (Test-Path $komorebiConfig))
{
    Write-Step 'Deploying the Komorebi whkdrc and starting the hotkey daemon'
    try
    {
        if ($skoopubExe)
        { & $skoopubExe komorebi apply 
        }
        # The Rio/Firefox pin watcher stays in the PowerShell script; it is
        # idempotent. The native taskbar step replaces set-taskbar-autohide.ps1,
        # so skip that half of the script when the exe resolves.
        if (Test-Path $komorebiConfig)
        {
            if ($skoopubExe)
            { & $komorebiConfig -NoTaskbarAutohide }
            else
            { & $komorebiConfig }
        }
        if ($skoopubExe -and -not $NoTaskbarAutohide)
        { & $skoopubExe komorebi taskbar-autohide }
    } catch
    {
        # Cosmetic/convenience step: never let it abort the bootstrap.
        Write-Host "    Komorebi hotkey setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/komorebi/configure.ps1 not found - skipping'
}

# --- 17. Apply the repo-managed YASB status bar config ------------------------
# skoopub yasb deploy also starts setup-wallpapers (or its native background
# clone), which is non-fatal, so an offline run still ends with a working bar.
if ($skoopubExe -or (Test-Path $yasbConfig))
{
    Write-Step 'Deploying the YASB status bar and starting it'
    try
    {
        if ($skoopubExe)
        {
            # deploy deploys the theme, installs the fonts it names and starts
            # the wallpaper clone in the background.
            $yasbArgs = @('yasb', 'deploy')
            if ($NoWallpapers) { $yasbArgs += '--no-wallpapers' }
            & $skoopubExe @yasbArgs
        } elseif ($NoWallpapers)
        { & $yasbConfig -NoWallpapers 
        } else
        { & $yasbConfig 
        }
    } catch
    {
        # Cosmetic/convenience step: never let it abort the bootstrap.
        Write-Host "    YASB config failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/yasb/configure.ps1 not found - skipping'
}

# --- 17a. Apply the desktop shell configured in the native crate -------------
# DEFAULT_SHELL lives in skoopub-desktop; install.ps1 does not hardcode a shell.
if ($skoopubExe)
{
    Write-Step 'Applying the default desktop shell'
    try
    {
        & $skoopubExe desktop default 
    } catch
    {
        Write-Host "    Default desktop shell failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
}

# --- 17b. Clear wallpaper restrictions and set a desktop wallpaper -----------
# Runs after the YASB step so the aesthetic-wallpapers clone already exists.
if ($NoWallpaper)
{
    Write-Ok 'Skipping wallpaper change (-NoWallpaper)'
} else
{
    Write-Step 'Clearing wallpaper restrictions and setting a desktop wallpaper'
    try
    {
        if ($skoopubExe)
        {
            $wallpaperArgs = @('theme', 'wallpaper')
            if ($Wallpaper) { $wallpaperArgs += @('--path', $Wallpaper) }
            & $skoopubExe @wallpaperArgs
        } else
        {
            Enable-WallpaperChanges
            Set-SkoopWallpaper -Path $Wallpaper
        }
    } catch
    {
        # Cosmetic: never let a locked-down policy abort the bootstrap.
        Write-Host "    Wallpaper setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
}

# --- 18. Set up the Nushell shortcut for PowerShell and cmd -------------------
if ($skoopubExe -or (Test-Path $nuSetup))
{
    Write-Step 'Adding the Nushell `n` shortcut for PowerShell and cmd'
    try
    {
        if ($skoopubExe)
        {
            & $skoopubExe nushell
            # The cmd AutoRun registry write still lives in the PowerShell script.
            if (Test-Path $nuSetup) { & $nuSetup }
        } else
        { & $nuSetup 
        }
    } catch
    {
        # Convenience step: never let it abort the bootstrap.
        Write-Host "    Nushell shortcut setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/nushell/setup.ps1 not found - skipping'
}

# --- 19. Deploy the Starship prompt for PowerShell and cmd --------------------
if ($skoopubExe -or (Test-Path $starshipConfig))
{
    Write-Step 'Deploying the Starship prompt for PowerShell and cmd'
    try
    {
        if ($skoopubExe)
        { & $skoopubExe starship 
        } else
        { & $starshipConfig 
        }
    } catch
    {
        # Prompt config: never let it abort the bootstrap.
        Write-Host "    Starship setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/starship/configure.ps1 not found - skipping'
}

# --- 19b. Enable marimo dark mode -------------------------------------------
if ($skoopubExe -or (Test-Path $marimoConfig))
{
    Write-Step 'Enabling marimo dark mode'
    try
    {
        if ($skoopubExe)
        { & $skoopubExe marimo 
        } else
        { & $marimoConfig 
        }
    } catch
    {
        # Cosmetic: never let a user config file abort the bootstrap.
        Write-Host "    marimo config failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/marimo/configure.ps1 not found - skipping'
}

# --- 20. Add the ponytail plugin to OpenCode --------------------------------
# OpenCode is installed early (its auth restore needs the CLI). Add the plugin
# once, non-fatally; read the global config first so re-runs never duplicate it
# or prompt.
$opencode = Get-Command opencode -ErrorAction SilentlyContinue
if ($opencode) {
    $ocConfig = Join-Path $env:USERPROFILE '.config\opencode\opencode.json'
    $plugin = '@dietrichgebert/ponytail'
    $alreadyAdded = $false
    if (Test-Path -LiteralPath $ocConfig) {
        try {
            $ocSettings = Get-Content -Raw -LiteralPath $ocConfig | ConvertFrom-Json
            $alreadyAdded = @($ocSettings.plugins) -contains $plugin
        } catch {
            # Unreadable config: let `plugin add` handle/repair it.
        }
    }
    if ($alreadyAdded) {
        Write-Ok 'ponytail OpenCode plugin already installed'
    } else {
        Write-Step 'Adding the ponytail OpenCode plugin'
        # cmd /c keeps native stderr from becoming a terminating NativeCommandError on 5.1.
        $ocOut = (& cmd /c ('"{0}" plugin add "{1}" 2>&1' -f $opencode.Source, $plugin) | Out-String)
        if ($LASTEXITCODE -eq 0) {
            Write-Ok 'ponytail plugin added to OpenCode'
        } else {
            $line = ($ocOut -split "`r?`n" | Where-Object { $_.Trim() } | Select-Object -Last 1)
            Write-Host "    opencode plugin add failed (non-fatal): $($line.Trim())" -ForegroundColor Yellow
        }
    }
} else {
    Write-Ok 'opencode not on PATH - skipping the ponytail plugin step'
}

# --- 21. Automatic cleanup on shutdown / logoff -----------------------------
Set-SkoopBackupUserCache -Name $BackupUser
$shutdownHook = Join-Path $repoRoot 'core\install-shutdown-hook.ps1'
if (-not $SkipShutdownHook -and (Test-Path $shutdownHook))
{
    Write-Step 'Registering the shutdown cleanup hook'
    try
    {
        & $shutdownHook -User $BackupUser
    } catch
    {
        Write-Host "    Shutdown hook setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} elseif ($SkipShutdownHook)
{
    Write-Ok 'Shutdown cleanup hook skipped (-SkipShutdownHook)'
} else
{
    Write-Ok 'core/install-shutdown-hook.ps1 not found - skipping'
}

# --- 21b. Tray icon for backup and cleanup ----------------------------------
# The window may be gone when the machine is about to be handed over, so the
# same work is reachable from the notification area.
if (Test-Path $trayConfig)
{
    Write-Step 'Installing the backup and cleanup tray icon'
    try
    {
        & $trayConfig
    } catch
    {
        Write-Host "    Tray setup failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/tray/configure.ps1 not found - skipping'
}

# --- 22. LibreScroll (inertial middle-button scrolling) ----------------------
if ($skoopubExe -or (Test-Path $librescollConfig))
{
    Write-Step 'Installing and starting LibreScroll inertial scrolling'
    try
    {
        if ($skoopubExe)
        { & $skoopubExe librescoll 
        } else
        { & $librescollConfig 
        }
    } catch
    {
        # Third-party tray app: a GitHub outage must not abort the setup.
        Write-Host "    LibreScroll install failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
} else
{
    Write-Ok 'apps/librescoll/configure.ps1 not found - skipping'
}

# --- 22a. Repair shims for the partial-migration root ------------------------
if ($script:SkoopPartialMigrate)
{
    $scoopCmd = Join-Path $shimDir 'scoop.cmd'
    if (Test-Path -LiteralPath $scoopCmd)
    {
        try
        {
            Write-Step 'Rebuilding shims for apps installed in the new root'
            & $scoopCmd reset * 2>$null | Out-Null
        } catch
        {
            Write-Host "    shim rebuild failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
        }
    }
}

# --- 22b. Background repo clones started in the tailscale phase --------------
Complete-RegisteredRepoClones

Write-Host ''
Write-Host 'Done. Open a new PowerShell window, then try: z ..' -ForegroundColor Green
Write-Host 'git push will use your gh login (no username prompt).' -ForegroundColor Green
Write-Host 'Commits will be authored as Keios <git@taquangkhoi.com>.' -ForegroundColor Green
Write-Host 'Vicinae starts at login; press Ctrl+Space to open the launcher.' -ForegroundColor Green
Write-Host 'Rio font size / zoom is 16.' -ForegroundColor Green
Write-Host 'UniKey: Unicode + VNI, Vietnamese on, no startup dialog, starts at login.' -ForegroundColor Green
Write-Host 'Start Zed once to install its extensions (PowerShell, HTML, Dockerfile, Compose, TOML, Nix, SQL).' -ForegroundColor Green
Write-Host 'Komorebi hotkeys are ready (see apps/komorebi/whkdrc).' -ForegroundColor Green
Write-Host 'YASB status bar is configured; fill ~/.config/yasb/.env for weather/wallpapers.' -ForegroundColor Green
Write-Host 'Type `n` in PowerShell or cmd to open Nushell.' -ForegroundColor Green
Write-Host 'Starship is the prompt in new PowerShell and cmd windows.' -ForegroundColor Green
Write-Host 'marimo uses dark mode (theme set in ~/.marimo.toml).' -ForegroundColor Green
Write-Host 'Dark Mode is on for apps and the system.' -ForegroundColor Green
Write-Host 'Firefox profile and Atuin history restored from acer-ubuntu once per machine (markers firefox-restore.done / atuin-restore.done; -ForceFirefoxRestore / -ForceAtuinRestore repeat, -SkipFirefoxRestore / -SkipAtuinRestore opt out).' -ForegroundColor Green
Write-Host 'Wheel diagnostics: .\apps\mouse\mouse.ps1 diagnose (fix/restore are opt-in).' -ForegroundColor Green
if (-not $SkipShutdownHook)
{
    Write-Host 'Shutdown cleanup is registered: Firefox/Vicinae/Atuin/Pear Desktop/OpenCode back up to acer-ubuntu and local sign-ins (GitHub, Tailscale, Pear Desktop, OpenCode, Firefox) are cleared on shutdown/logoff.' -ForegroundColor Green
}
Write-Host 'Skoop tray icon: right-click for "Backup now" or "Backup + sign out" (starts at login).' -ForegroundColor Green

# --- 23. Leave the Scoop tray apps running ------------------------------------
Write-Step 'Starting Tailscale and ShareX from their Scoop Apps shortcuts'
Start-ScoopAppShortcut -Name 'Tailscale' -ProcessName 'tailscale-ipn'
Start-ScoopAppShortcut -Name 'ShareX' -ProcessName 'ShareX'
Stop-SkoopLog
