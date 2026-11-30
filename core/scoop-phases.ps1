#Requires -Version 5.1
<#
.SYNOPSIS
    Install manifests/scoop.json in the ordered phases declared by
    manifests/phases.json.

.DESCRIPTION
    scoop.json stays the single source of truth (it is still what `scoop export`
    writes), while phases.json only decides which app belongs to which phase.
    That keeps versions in one place and makes a missing assignment a hard
    error instead of a silently skipped package.

    Each app in a phase is imported from its own generated manifest so its
    install time can be reported; buckets are added on the first app only, so
    the first phase does not clone buckets that only the heavy phase uses.
    A phase may also list Winget installer ids for apps Scoop does not carry
    (`winget install -e --id <id>`); those run after that phase's Scoop imports
    and are skipped when `winget list --id` already finds them.
    Phase 1 failures abort; later phase failures are reported and the remaining
    phases still run, so the essentials are never lost to a slow download.

    Dot-source this file from install.ps1 / core/bootstrap.ps1. Loading it has
    no side effects.

.EXAMPLE
    . .\core\scoop-phases.ps1
    Invoke-SkoopPhases -Scoop $scoop -ManifestPath .\manifests\scoop.json `
        -PhasesPath .\manifests\phases.json
#>

function Get-SkoopPhasePlan {
    # Parse scoop.json + phases.json and validate the mapping before installing
    # anything. Unknown, duplicated or unassigned apps all throw.
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)][string]$ManifestPath,
        [Parameter(Mandatory)][string]$PhasesPath
    )

    if (-not (Test-Path -LiteralPath $ManifestPath)) { throw "Scoop manifest not found: $ManifestPath" }
    if (-not (Test-Path -LiteralPath $PhasesPath)) { throw "Phase manifest not found: $PhasesPath" }

    $manifest = Get-Content -Raw -LiteralPath $ManifestPath | ConvertFrom-Json
    $phaseDoc = Get-Content -Raw -LiteralPath $PhasesPath | ConvertFrom-Json
    $phases = @($phaseDoc.phases)
    if ($phases.Count -eq 0) { throw "No phases declared in $PhasesPath" }

    $apps = @($manifest.apps)
    $appsByName = @{}
    foreach ($app in $apps) { $appsByName[[string]$app.Name] = $app }

    $buckets = @($manifest.buckets)
    $bucketsByName = @{}
    foreach ($bucket in $buckets) { $bucketsByName[[string]$bucket.Name] = $bucket }

    $assigned = @{}
    foreach ($phase in $phases) {
        if (-not $phase.Name) { throw "A phase in $PhasesPath has no Name." }
        # A phase without a list parses as $null, and @($null) yields one null entry,
        # which would look like an app/id named ''. Normalize to empty arrays.
        $phase | Add-Member -NotePropertyName Apps -NotePropertyValue @($phase.Apps | Where-Object { $_ }) -Force
        $phase | Add-Member -NotePropertyName Buckets -NotePropertyValue @($phase.Buckets | Where-Object { $_ }) -Force
        $phase | Add-Member -NotePropertyName Winget -NotePropertyValue @($phase.Winget | Where-Object { $_ }) -Force
        foreach ($name in @($phase.Apps)) {
            if (-not $appsByName.ContainsKey($name)) {
                throw "Phase '$($phase.Name)' lists '$name', which is not in $ManifestPath."
            }
            if ($assigned.ContainsKey($name)) {
                throw "App '$name' is listed in both '$($assigned[$name])' and '$($phase.Name)'."
            }
            $assigned[$name] = $phase.Name
        }
        foreach ($bucketName in @($phase.Buckets)) {
            if (-not $bucketsByName.ContainsKey($bucketName)) {
                throw "Phase '$($phase.Name)' lists bucket '$bucketName', which is not in $ManifestPath."
            }
        }
        foreach ($id in @($phase.Winget)) {
            if (-not ($id -is [string]) -or $id -notmatch '^[A-Za-z0-9._-]+$') {
                throw "Phase '$($phase.Name)' has an invalid Winget id: '$id'."
            }
        }
    }

    $unassigned = @($apps | Where-Object { -not $assigned.ContainsKey([string]$_.Name) } | ForEach-Object { [string]$_.Name })
    if ($unassigned.Count -gt 0) {
        throw "These apps are not assigned to any phase in ${PhasesPath}: $($unassigned -join ', ')"
    }

    return [pscustomobject]@{
        Manifest      = $manifest
        Phases        = $phases
        AppsByName    = $appsByName
        BucketsByName = $bucketsByName
    }
}

function New-SkoopPhaseManifest {
    # Write a temporary scoop export ({ buckets, apps }) for one phase, in the
    # same shape `scoop export` produces, so `scoop import` can replay it.
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)]$Plan,
        [Parameter(Mandatory)]$Phase,
        [string[]]$ExcludeApps = @(),
        [string[]]$OnlyApps = @(),
        [switch]$BucketsOnly,
        [switch]$NoBuckets,
        [string]$TempDir = $env:TEMP
    )

    $apps = @()
    if (-not $BucketsOnly) {
        $names = if ($OnlyApps.Count -gt 0) { $OnlyApps } else { @($Phase.Apps) }
        foreach ($name in $names) {
            if ($ExcludeApps -contains $name) { continue }
            $app = $Plan.AppsByName[$name]
            if ($NoBuckets -and $app.Source -and $Plan.BucketsByName.ContainsKey([string]$app.Source)) {
                # `scoop import` only maps Source to "<bucket>/<app>" when that
                # bucket is declared in the same Scoopfile. Per-app manifests
                # carry no buckets (they were added once by the buckets-only
                # import), so qualify the source here or Scoop tries to install
                # the bucket name itself - and still exits 0 on that failure.
                $app = $app.PSObject.Copy()
                $app.Source = "$($app.Source)/$($app.Name)"
            }
            $apps += $app
        }
    }

    $buckets = @()
    if (-not $NoBuckets) {
        foreach ($name in @($Phase.Buckets)) { $buckets += $Plan.BucketsByName[$name] }
    }

    $payload = [pscustomobject]@{ buckets = $buckets; apps = $apps }
    $suffix = if ($BucketsOnly) { '-buckets' } elseif ($OnlyApps.Count -eq 1) { '-' + $OnlyApps[0] } else { '' }
    $path = Join-Path $TempDir ('skoop-phase-{0}{1}.json' -f $Phase.Name, $suffix)
    $json = $payload | ConvertTo-Json -Depth 20

    # BOM-less UTF-8: PowerShell 5.1's Set-Content -Encoding UTF8 adds a BOM.
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($path, $json, $utf8)
    return $path
}

function Get-SkoopInstalledApps {
    # Names of Scoop apps that have a live `current` entry. Reading the app dirs
    # avoids parsing `scoop list` (locale-dependent) and works even when the
    # scoop shim itself is not on PATH yet.
    [CmdletBinding()]
    param([string]$ScoopRoot = '', [switch]$RootOnly)

    # `skoopub scoop installed` is the same rule in Rust and reads every Scoop
    # root. A fresh install keeps the scan below: -RootOnly must not count apps
    # from the old disk.
    if (-not $RootOnly -and (Get-Command Get-SkoopubExe -ErrorAction SilentlyContinue)) {
        $exe = Get-SkoopubExe
        if ($exe) {
            $names = @(& $exe scoop installed | ForEach-Object { "$_".Trim() } | Where-Object { $_ })
            if ($LASTEXITCODE -eq 0) { return $names }
        }
    }

    $roots = @()
    if ($RootOnly) {
        if ($ScoopRoot) { $roots += $ScoopRoot }
    } else {
    if ($ScoopRoot) { $roots += $ScoopRoot }
    if ($env:SCOOP) { $roots += $env:SCOOP }
    if ($env:USERPROFILE) { $roots += (Join-Path $env:USERPROFILE 'scoop') }
    if ($env:ProgramData) { $roots += (Join-Path $env:ProgramData 'scoop') }
    }

    $appsDir = $null
    foreach ($root in $roots) {
        $candidate = Join-Path $root 'apps'
        if (Test-Path -LiteralPath $candidate) { $appsDir = $candidate; break }
    }
    if (-not $appsDir) { return @() }

    return @(Get-ChildItem -LiteralPath $appsDir -Directory -ErrorAction SilentlyContinue |
        Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'current') } |
        ForEach-Object { $_.Name })
}

function Test-SkoopAppInstalled {
    # `scoop import` ignores the exit code of its child `scoop install`, so a
    # failed import still exits 0. Verify the app directory afterwards instead
    # of trusting that exit code.
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)][string]$Name,
        [string]$ScoopRoot = '',
        [switch]$RootOnly
    )

    $roots = @()
    if ($RootOnly) {
        if ($ScoopRoot) { $roots += $ScoopRoot }
    } else {
    if ($ScoopRoot) { $roots += $ScoopRoot }
    if ($env:SCOOP) { $roots += $env:SCOOP }
    if ($env:USERPROFILE) { $roots += (Join-Path $env:USERPROFILE 'scoop') }
    if ($env:ProgramData) { $roots += (Join-Path $env:ProgramData 'scoop') }
    }
    foreach ($root in $roots) {
        if ($root -and (Test-Path -LiteralPath (Join-Path $root ("apps\{0}\current" -f $Name)))) {
            return $true
        }
    }
    return $false
}

function Invoke-SkoopPhases {
    <#
        Install every phase in order. -AfterPhase runs after a phase imports
        successfully (install.ps1 uses it to finish the phase 1 setup and to
        re-launch under pwsh). -StopAfterPhase ends the loop after that phase,
        which is what -EssentialsOnly uses. -SkipInstalled drops apps that are
        already present in Scoop from the generated manifests, so re-runs only
        import what is missing; -Force defeats that check (but never overrides
        an explicit -ExcludeApps such as an existing UniKey). Apps within one
        phase are imported in parallel on PowerShell 7 (bounded by
        -ThrottleLimit); 1 means sequential, and 5.1 always runs sequentially.
        -ResumeFrom skips every phase before the named checkpoint, so a re-run
        continues where `skoopub state resume` left off; a name that matches no
        phase (the '-' sentinel) skips them all.
    #>
    [CmdletBinding()]
    param(
        [string]$Scoop = 'scoop',
        [Parameter(Mandatory)][string]$ManifestPath,
        [Parameter(Mandatory)][string]$PhasesPath,
        [string[]]$ExcludeApps = @(),
        [switch]$SkipInstalled,
        [switch]$Force,
        [string]$ScoopRoot = '',
        [scriptblock]$AfterPhase,
        [string]$StopAfterPhase = '',
        [int]$ThrottleLimit = 4,
        [switch]$RootOnly,
        [string]$ResumeFrom = ''
    )

    $plan = Get-SkoopPhasePlan -ManifestPath $ManifestPath -PhasesPath $PhasesPath
    $effectiveExclude = @($ExcludeApps)
    if ($SkipInstalled -and -not $Force) {
        $installed = @(Get-SkoopInstalledApps -ScoopRoot $ScoopRoot -RootOnly:$RootOnly)
        if ($installed.Count -gt 0) {
            $alreadyPresent = @()
            foreach ($app in @($plan.Manifest.apps)) {
                $name = [string]$app.Name
                if ($installed -contains $name -and $effectiveExclude -notcontains $name) {
                    $effectiveExclude += $name
                    $alreadyPresent += $name
                }
            }
            if ($alreadyPresent.Count -gt 0) {
                Write-Host ('    already installed, skipping: {0}' -f ($alreadyPresent -join ', ')) -ForegroundColor DarkGray
            }
        }
    }
    $failed = New-Object 'System.Collections.Generic.List[string]'
    $index = 0

    foreach ($phase in $plan.Phases) {
        $index++
        # `skoopub state resume` named the first phase without a checkpoint, so
        # everything before it already ran (a name no phase matches skips all).
        if ($ResumeFrom) {
            if ($phase.Name -eq $ResumeFrom) { $ResumeFrom = '' }
            else {
                Write-Host ('    {0} - checkpointed, skipping' -f $phase.Name) -ForegroundColor DarkGray
                continue
            }
        }
        $label = if ($phase.Description) { '{0} - {1}' -f $phase.Name, $phase.Description } else { [string]$phase.Name }
        Write-Host ('==> Phase {0}/{1}: {2}' -f $index, $plan.Phases.Count, $label) -ForegroundColor Cyan

        $pending = @($Phase.Apps | Where-Object { $effectiveExclude -notcontains $_ })
        $exit = 0
        $timer = [System.Diagnostics.Stopwatch]::StartNew()
        $timings = @()
        if ($pending.Count -eq 0) {
            # A winget-only phase has no Scoop apps, so the skip message would lie.
            if (@($phase.Apps).Count -gt 0) {
                Write-Host '    all apps already installed - skipping scoop import' -ForegroundColor DarkGray
            }
            $timer.Stop()
            $timer = $null
        } else {
            # Buckets must exist before any app import starts.
            $bucketFile = New-SkoopPhaseManifest -Plan $plan -Phase $phase -BucketsOnly
            try {
                & $Scoop import $bucketFile
                $exit = $LASTEXITCODE
            } catch {
                $exit = 1
                Write-Host "    $($_.Exception.Message)" -ForegroundColor Yellow
            }
            if ($exit -eq 0) {
                $items = @()
                foreach ($name in $pending) {
                    $items += [pscustomobject]@{
                        Name      = [string]$name
                        AppName   = [string]$name
                        Scoop     = $Scoop
                        ScoopRoot = $ScoopRoot
                        RootOnly  = [bool]$RootOnly
                        File      = New-SkoopPhaseManifest -Plan $plan -Phase $phase -OnlyApps @($name) -NoBuckets
                    }
                }
                $results = @()
                # Without this the phase looks frozen until every import finishes;
                # phase 5 can run for minutes.
                Write-Host ('    importing {0} package(s): {1}' -f $items.Count, (($items | ForEach-Object { $_.Name }) -join ', ')) -ForegroundColor DarkGray
                # A native warning on stderr (e.g. rustup's "installing msvc
                # toolchain without its prerequisites") becomes a terminating
                # error under the caller's Stop preference. Suppressing it only
                # inside each worker is not enough: the parent pipeline still
                # stops. Scope the suppression around the whole import section.
                $parentEap = $ErrorActionPreference
                $parentNative = $PSNativeCommandUseErrorActionPreference
                $ErrorActionPreference = 'Continue'
                $PSNativeCommandUseErrorActionPreference = $false
                try
                {
                if ($ThrottleLimit -gt 1 -and $PSVersionTable.PSVersion.Major -ge 7) {
                    $results = @($items | ForEach-Object -Parallel {
                        $item = $_
                        $scoopExe = $item.Scoop
                        $file = $item.File
                        # Scoop/rustup write warnings to stderr (e.g. "installing
                        # msvc toolchain without its prerequisites"); a parallel
                        # runspace turns that into a terminating error under the
                        # caller's Stop preference. Judge the import by its exit
                        # code and the app directory instead.
                        $ErrorActionPreference = 'Continue'
                        $PSNativeCommandUseErrorActionPreference = $false
                        Write-Host ('      {0} - installing' -f $item.Name) -ForegroundColor DarkGray
                        $watch = [System.Diagnostics.Stopwatch]::StartNew()
                        $errorText = ''
                        # Nerd Font packages copy the same .ttf files into the
                        # per-user Fonts dir. Installing them in parallel makes
                        # Copy-Item fail with "used by another process" and can
                        # stop the whole pipeline. Serialize just those imports.
                        $fontLock = $null
                        if ($item.Name -match '-NF(-|$)') {
                            $fontLock = New-Object System.Threading.Mutex($false, 'SkoopNerdFontInstall')
                            $fontLock.WaitOne() | Out-Null
                        }
                        try {
                            & $scoopExe import $file
                            $code = $LASTEXITCODE
                        } catch {
                            $code = 1
                            $errorText = $_.Exception.Message
                        } finally {
                            if ($fontLock) {
                                $fontLock.ReleaseMutex()
                                $fontLock.Dispose()
                            }
                        }
                        $watch.Stop()
                        Write-Host ('      {0} - {1} ({2:n1}s)' -f $item.Name, $(if ($code -eq 0) { 'done' } else { 'failed' }), $watch.Elapsed.TotalSeconds) -ForegroundColor DarkGray
                        [pscustomobject]@{
                            Name    = $item.Name
                            Seconds = $watch.Elapsed.TotalSeconds
                            Exit    = $code
                            Error   = $errorText
                        }
                    } -ThrottleLimit $ThrottleLimit)
                } else {
                    foreach ($item in $items) {
                        $scoopExe = $item.Scoop
                        $file = $item.File
                        # Same reason as the parallel branch: a stderr warning
                        # must not be mistaken for a failed import. Scoped so the
                        # rest of this function keeps the caller's Stop.
                        $previousEap = $ErrorActionPreference
                        $ErrorActionPreference = 'Continue'
                        $PSNativeCommandUseErrorActionPreference = $false
                        Write-Host ('      {0} - installing' -f $item.Name) -ForegroundColor DarkGray
                        $watch = [System.Diagnostics.Stopwatch]::StartNew()
                        $errorText = ''
                        try {
                            & $scoopExe import $file
                            $code = $LASTEXITCODE
                        } catch {
                            $code = 1
                            $errorText = $_.Exception.Message
                        } finally {
                            $ErrorActionPreference = $previousEap
                        }
                        $watch.Stop()
                        Write-Host ('      {0} - {1} ({2:n1}s)' -f $item.Name, $(if ($code -eq 0) { 'done' } else { 'failed' }), $watch.Elapsed.TotalSeconds) -ForegroundColor DarkGray
                        $results += [pscustomobject]@{
                            Name    = $item.Name
                            Seconds = $watch.Elapsed.TotalSeconds
                            Exit    = $code
                            Error   = $errorText
                        }
                    }
                }
                } finally
                {
                    $ErrorActionPreference = $parentEap
                    $PSNativeCommandUseErrorActionPreference = $parentNative
                }
                foreach ($item in $items) {
                    $result = @($results | Where-Object { $_.Name -eq $item.Name })[0]
                    if ($result.Exit -eq 0 -and -not (Test-SkoopAppInstalled -Name $item.AppName -ScoopRoot $item.ScoopRoot -RootOnly:$item.RootOnly)) {
                        $result.Exit = 1
                        $result.Error = "scoop import reported success but '$($item.AppName)' is not installed"
                    }
                    if ($result.Error) { Write-Host "    $($result.Error)" -ForegroundColor Yellow }
                    $timings += [pscustomobject]@{
                        Name    = $result.Name
                        Seconds = $result.Seconds
                        Ok      = ($result.Exit -eq 0)
                    }
                    if ($result.Exit -ne 0 -and $exit -eq 0) { $exit = $result.Exit }
                }
            }
            $timer.Stop()
        }

        # Winget packages that have no Scoop manifest. `winget list --id` exits
        # non-zero when the package is absent, which is the already-installed
        # check without parsing winget's localized output.
        foreach ($wingetId in @($phase.Winget)) {
            $watch = [System.Diagnostics.Stopwatch]::StartNew()
            $wingetOk = $true
            $wingetError = ''
            # winget draws progress on stderr; under the caller's Stop preference
            # that becomes a terminating NativeCommandError.
            $previousEap = $ErrorActionPreference
            $ErrorActionPreference = 'Continue'
            try {
                $wingetExe = Get-Command winget -ErrorAction SilentlyContinue
                if (-not $wingetExe) {
                    throw 'winget not found - update App Installer from the Microsoft Store, then re-run'
                }
                & $wingetExe.Source list --id $wingetId --exact --accept-source-agreements *> $null
                if ($LASTEXITCODE -eq 0) {
                    Write-Host ('      {0} - already installed' -f $wingetId) -ForegroundColor DarkGray
                } else {
                    Write-Host ('      {0} - installing with winget' -f $wingetId) -ForegroundColor DarkGray
                    & $wingetExe.Source install -e --id $wingetId --accept-package-agreements --accept-source-agreements
                    if ($LASTEXITCODE -ne 0) {
                        $wingetOk = $false
                        $wingetError = "winget install exited $LASTEXITCODE"
                    }
                }
            } catch {
                $wingetOk = $false
                $wingetError = $_.Exception.Message
            } finally {
                $ErrorActionPreference = $previousEap
            }
            $watch.Stop()
            Write-Host ('      {0} - {1} ({2:n1}s)' -f $wingetId, $(if ($wingetOk) { 'done' } else { 'failed' }), $watch.Elapsed.TotalSeconds) -ForegroundColor DarkGray
            if ($wingetError) { Write-Host "    $wingetError" -ForegroundColor Yellow }
            $timings += [pscustomobject]@{ Name = $wingetId; Seconds = $watch.Elapsed.TotalSeconds; Ok = $wingetOk }
            if (-not $wingetOk -and $exit -eq 0) { $exit = 1 }
        }

        if ($timings.Count -gt 0) {
            Write-Host '    package times:' -ForegroundColor DarkGray
            foreach ($row in $timings) {
                $status = if ($row.Ok) { '' } else { '  failed' }
                Write-Host ('      {0,-24} {1,7:n1}s{2}' -f $row.Name, $row.Seconds, $status) -ForegroundColor DarkGray
            }
        }

        if ($exit -ne 0) {
            if ($index -eq 1) {
                throw "scoop import failed for phase '$($phase.Name)' (exit $exit)."
            }
            Write-Host ("    phase '{0}' failed (exit {1}) - continuing with the next phase" -f $phase.Name, $exit) -ForegroundColor Yellow
            $failed.Add([string]$phase.Name)
        } elseif ($timer) {
            Write-Host ('    done in {0:n1}s' -f $timer.Elapsed.TotalSeconds) -ForegroundColor DarkGray
        }

        if ($AfterPhase) { & $AfterPhase $phase $index }
        if ($StopAfterPhase -and $phase.Name -eq $StopAfterPhase) { break }
    }

    return [pscustomobject]@{
        Phases = $plan.Phases
        Failed = @($failed)
    }
}
