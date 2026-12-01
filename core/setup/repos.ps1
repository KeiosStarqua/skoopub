#Requires -Version 5.1
# <group:repos> Installer helpers, dot-sourced into install.ps1 so they share the
# installer state (same scope, no exports).

function Test-UniKeyInstalled
{
    # Public PCs often ship a manually installed UniKey; installing the Scoop
    # copy as well would leave two IMEs fighting over the same hotkeys.
    if (Get-Process -Name UniKeyNT -ErrorAction SilentlyContinue)
    { return $true 
    }

    $uninstallKeys = @(
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
    )
    foreach ($key in $uninstallKeys)
    {
        if (Get-ItemProperty -Path $key -ErrorAction SilentlyContinue |
                Where-Object { $_.DisplayName -match 'UniKey' })
        { return $true 
        }
    }

    $scoopRoots = @($env:SCOOP, (Join-Path $env:USERPROFILE 'scoop'), (Join-Path $env:ProgramData 'scoop'))
    foreach ($root in $scoopRoots)
    {
        if ($root -and (Test-Path (Join-Path $root 'apps\unikey\current')))
        { return $true 
        }
    }
    return $false
}

function Find-ScoopShims
{
    param([switch]$RootOnly)
    $roots = if ($RootOnly -and $env:SCOOP) {
        @($env:SCOOP)
    } else {
        @($env:SCOOP, (Join-Path $env:USERPROFILE 'scoop'), (Join-Path $env:ProgramData 'scoop'))
    }
    @($roots | ForEach-Object {
        if ($_) { $candidate = Join-Path $_ 'shims'; if (Test-Path -LiteralPath (Join-Path $candidate 'scoop.cmd')) { $candidate } }
    }) | Select-Object -First 1
}

function Ensure-SkoopClone
{
    # Every project lives in ~/repos, including this repo itself. A piped
    # (irm | iex) run has no checkout at all, so leave a local copy for later
    # re-runs and for Herdr to open. Never overwrite an existing directory.
    $reposDir = Join-Path $env:USERPROFILE 'repos'
    $cloneDir = Join-Path $reposDir 'skoopub'
    try
    {
        if (-not (Test-Path -LiteralPath $reposDir))
        {
            Write-Step "Creating $reposDir"
            New-Item -ItemType Directory -Force -Path $reposDir | Out-Null
        } else
        {
            Write-Ok "$reposDir already exists"
        }
        if (Test-Path -LiteralPath (Join-Path $cloneDir '.git'))
        {
            Write-Ok "skoopub checkout already exists at $cloneDir"
            return
        }
        if (Test-Path -LiteralPath $cloneDir)
        {
            Write-Host "    $cloneDir exists but is not a git checkout - skipping clone" -ForegroundColor Yellow
            return
        }
        $cloneUrl = 'https://github.com/KeiosStarqua/skoopub.git'
        if ($RepoRawBase -match '^(https?://)raw\.githubusercontent\.com/([^/]+)/([^/]+)')
        {
            $cloneUrl = '{0}github.com/{1}/{2}.git' -f $Matches[1], $Matches[2], $Matches[3]
        }
        $gitExe = (Get-Command git -ErrorAction Stop).Source
        Write-Step "Cloning skoopub into $cloneDir"
        # git writes progress to stderr; merge through cmd so PowerShell 5.1
        # does not raise a terminating NativeCommandError under ErrorAction=Stop.
        $out = (& cmd /c "`"$gitExe`" clone `"$cloneUrl`" `"$cloneDir`" 2>&1" | Out-String)
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath (Join-Path $cloneDir '.git')))
        {
            throw "git clone failed (exit $LASTEXITCODE): $(($out -split "`r?`n" | Select-Object -Last 3) -join ' ')"
        }
        Write-Ok "skoopub cloned into $cloneDir"
    } catch
    {
        Write-Host "    Could not prepare $cloneDir (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
}

function Ensure-RegisteredRepos
{
    param([string] $Manifest, [switch] $Background)

    if (-not (Test-Path -LiteralPath $Manifest))
    {
        Write-Ok "$Manifest not found - skipping registered repo clones"
        return
    }
    if ($Background)
    {
        # The native command starts each clone detached, logs it and records the
        # job so `repos clone --report` can finish the story. Fall back to the
        # PowerShell Start-Process path when no exe resolves.
        $nativeExe = Get-SkoopubExe
        if ($nativeExe)
        {
            try
            {
                & $nativeExe repos clone --manifest $Manifest --background
                if ($LASTEXITCODE -ne 0) { throw "exit $LASTEXITCODE" }
            } catch
            {
                Write-Host "    native repo clone failed (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
            }
            return
        }
    }
    try
    {
        $data = Get-Content -Raw -LiteralPath $Manifest | ConvertFrom-Json
    } catch
    {
        Write-Host "    Could not read $Manifest (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
        return
    }
    $reposDir = Join-Path $env:USERPROFILE 'repos'
    New-Item -ItemType Directory -Force -Path $reposDir | Out-Null
    $gitExe = (Get-Command git -ErrorAction SilentlyContinue)
    if (-not $gitExe) { Write-Host '    git not on PATH - skipping registered repo clones' -ForegroundColor Yellow; return }

    foreach ($entry in @($data.repos))
    {
        if (-not $entry.name) { continue }
        if (-not $entry.url)
        {
            Write-Ok "$($entry.name) has no origin - nothing to clone"
            continue
        }
        $target = Join-Path $reposDir $entry.name
        if (Test-Path -LiteralPath (Join-Path $target '.git'))
        {
            Write-Ok "$($entry.name) already cloned at $target"
            continue
        }
        if (Test-Path -LiteralPath $target)
        {
            Write-Host "    $target exists but is not a git checkout - skipping" -ForegroundColor Yellow
            continue
        }
        $cloneArgs = @('clone')
        if ($entry.branch) { $cloneArgs += @('-b', $entry.branch) }
        $cloneArgs += @($entry.url, $target)
        Write-Step "Cloning $($entry.name) into $target"
        if ($Background)
        {
            # Clones are independent and slow (network + disk), so they must not
            # stall the phases behind them. Start them all, report at the end.
            $log = Join-Path $env:LOCALAPPDATA ('skoop\repo-clone-{0}.log' -f $entry.name)
            $argLine = ($cloneArgs | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }) -join ' '
            try
            {
                $proc = Start-Process -FilePath $gitExe.Source -ArgumentList $argLine -RedirectStandardOutput $log `
                    -RedirectStandardError ($log + '.err') -NoNewWindow -PassThru
                $script:RepoCloneJobs += [pscustomobject]@{ Name = $entry.name; Target = $target; Log = $log; Process = $proc }
                Write-Ok "$($entry.name) cloning in the background - install continues (log: $log)"
            } catch
            {
                Write-Host "    could not start the $($entry.name) clone (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
            }
            continue
        }
        # git writes progress to stderr; merge through cmd so PowerShell 5.1
        # does not raise a terminating NativeCommandError under ErrorAction=Stop.
        $quoted = (@($cloneArgs) | ForEach-Object { '"' + $_ + '"' }) -join ' '
        $out = (& cmd /c ('"{0}" {1} 2>&1' -f $gitExe.Source, $quoted) | Out-String)
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath (Join-Path $target '.git')))
        {
            Write-Host "    clone failed for $($entry.name) (non-fatal): $(($out -split "`r?`n" | Select-Object -Last 2) -join ' ')" -ForegroundColor Yellow
        } else
        {
            Write-Ok "cloned $($entry.name)"
        }
    }
}

function Complete-RegisteredRepoClones
{
    # Report the clones started by `Ensure-RegisteredRepos -Background`. Called
    # near the end of the install; failures stay non-fatal.
    $nativeExe = Get-SkoopubExe
    if ($nativeExe -and (-not $script:RepoCloneJobs -or $script:RepoCloneJobs.Count -eq 0))
    {
        try
        {
            & $nativeExe repos clone --report
        } catch
        {
            Write-Host "    could not report the repo clones (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
        }
        return
    }
    if (-not $script:RepoCloneJobs -or $script:RepoCloneJobs.Count -eq 0) { return }
    Write-Step 'Checking the background repo clones'
    foreach ($job in $script:RepoCloneJobs)
    {
        try { $job.Process.WaitForExit() } catch { }
        if (Test-Path -LiteralPath (Join-Path $job.Target '.git'))
        {
            Write-Ok "cloned $($job.Name)"
            continue
        }
        $tail = @()
        # Parenthesise the second element: `@($a, $a + '.err')` parses as
        # `(@($a, $a)) + '.err'`, so the .err log would never be read.
        foreach ($path in @($job.Log, ($job.Log + '.err')))
        {
            if (Test-Path -LiteralPath $path)
            {
                $tail += @(Get-Content -LiteralPath $path -Tail 2 -ErrorAction SilentlyContinue)
            }
        }
        $detail = ($tail | ForEach-Object { $_.ToString().Trim() } | Where-Object { $_ } | Select-Object -Last 2) -join ' '
        Write-Host "    clone failed for $($job.Name) (non-fatal): $detail" -ForegroundColor Yellow
    }
    $script:RepoCloneJobs = @()
}
