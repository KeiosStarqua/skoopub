#Requires -Version 5.1
# <group:store> Installer helpers, dot-sourced into install.ps1 so they share the
# installer state (same scope, no exports).

# --- Storage selection (before logging, downloads and package installs) ------
function Initialize-SkoopStorage {
    # The native engine owns the whole decision when it resolves: it stores the
    # root, seeds the new tree with the old CLI and writes the user env. A child
    # process cannot change this shell's environment, so it prints
    # `storage-env NAME=value` lines that are applied here.
    $nativeExe = Get-SkoopubExe
    if ($nativeExe -and -not $SelectStorage) {
        $storageArgs = @('storage', 'init')
        if ($StorageRoot) { $storageArgs += @('--root', $StorageRoot) }
        if ($MigrateScoop) { $storageArgs += '--migrate' }
        if ($PartialMigrate) { $storageArgs += '--partial-migrate' }
        if ($AllowGameDrives) { $storageArgs += '--allow-game-drives' }
        if ($MinFreeGB) { $storageArgs += @('--min-free-gb', "$MinFreeGB") }
        if ($DiagnoseStorage) { $storageArgs += '--diagnose' }
        $lines = @(& $nativeExe @storageArgs)
        # PowerShell 5.1 does not throw on a native non-zero exit code.
        if ($LASTEXITCODE -ne 0) {
            Write-Host '    storage selection failed - keeping default paths' -ForegroundColor Yellow
            return
        }
        foreach ($line in $lines) {
            if ($line -like 'storage-mode=*') {
                $script:SkoopFreshInstall = ($line -eq 'storage-mode=fresh')
                $script:SkoopPartialMigrate = ($line -eq 'storage-mode=partial')
            } elseif ($line -like 'storage-env *') {
                $pair = $line.Substring(12)
                $at = $pair.IndexOf('=')
                if ($at -gt 0) { Set-Item -Path "Env:$($pair.Substring(0, $at))" -Value $pair.Substring($at + 1) }
            } else {
                Write-Host $line
            }
        }
        return
    }

    $selector = $null
    # $setupRoot, not $PSScriptRoot: inside a dot-sourced helper $PSScriptRoot is
    # core/setup. Same value anyway - the repo root, or the piped cache folder.
    if ($setupRoot) {
        $localSelector = Join-Path $setupRoot 'core\storage\select.ps1'
        if (Test-Path -LiteralPath $localSelector) { $selector = $localSelector }
    }
    if (-not $selector) {
        $cachedSelector = Join-Path $env:LOCALAPPDATA 'skoop\core\storage\select.ps1'
        if (Test-Path -LiteralPath $cachedSelector) { $selector = $cachedSelector }
    }
    if (-not $selector) {
        Write-Host '    storage selector unavailable - keeping default paths' -ForegroundColor Yellow
        return
    }
    . $selector

    if ($DiagnoseStorage) {
        Show-SkoopStorageDiagnostics -MinFreeGB $MinFreeGB -AllowGameDrives:$AllowGameDrives |
            Format-Table -AutoSize | Out-String | Write-Host
        return
    }

    $configPath = Join-Path $env:LOCALAPPDATA 'skoop\storage.json'
    $config = $null
    if (Test-Path -LiteralPath $configPath) {
        try { $config = Get-Content -Raw -LiteralPath $configPath | ConvertFrom-Json } catch { }
    }
    # A migration requested by the parent must survive a pwsh handoff even if
    # the switch was not forwarded (older cached installer).
    if ($config -and $config.migrate -and -not $MigrateScoop -and -not $StorageRoot)
    { $MigrateScoop = $true 
    }

    $existingRoot = @($env:SCOOP, (Join-Path $env:USERPROFILE 'scoop'), (Join-Path $env:ProgramData 'scoop')) |
        Where-Object { $_ -and (Test-Path -LiteralPath (Join-Path $_ 'shims\scoop.cmd')) } |
        Select-Object -First 1
    # Scoop resolves its shim template under $SCOOP\apps\scoop\current, and
    # get.scoop.sh refuses to run while scoop is on PATH: seed the new root
    # with the CLI so shims get an .exe and the installer is never needed.
    function Copy-ScoopCliToRoot {
        param([string]$SourceRoot, [string]$TargetRoot)
        if (-not $SourceRoot -or -not $TargetRoot) { return }
        if ([IO.Path]::GetFullPath($SourceRoot) -eq [IO.Path]::GetFullPath($TargetRoot)) { return }
        $srcApp = Join-Path $SourceRoot 'apps\scoop'
        $dstApp = Join-Path $TargetRoot 'apps\scoop'
        if ((Test-Path -LiteralPath (Join-Path $srcApp 'current\lib\core.ps1')) -and
            -not (Test-Path -LiteralPath (Join-Path $dstApp 'current\lib\core.ps1'))) {
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dstApp) | Out-Null
            Copy-Item -LiteralPath $srcApp -Destination $dstApp -Recurse -Force
        }
        $srcShims = Join-Path $SourceRoot 'shims'
        $dstShims = Join-Path $TargetRoot 'shims'
        New-Item -ItemType Directory -Force -Path $dstShims | Out-Null
        $oldCli = Join-Path $srcApp 'current\bin\scoop.ps1'
        $newCli = Join-Path $dstApp 'current\bin\scoop.ps1'
        foreach ($name in @('scoop.cmd', 'scoop.ps1', 'scoop')) {
            $src = Join-Path $srcShims $name
            $dst = Join-Path $dstShims $name
            if (-not (Test-Path -LiteralPath $src) -or (Test-Path -LiteralPath $dst)) { continue }
            if ($name -eq 'scoop.ps1') {
                Copy-Item -LiteralPath $src -Destination $dst -Force
            } else {
                # The cmd/posh wrappers embed the absolute CLI path; point them
                # at the copy in the new root, not back at the old disk.
                $text = [IO.File]::ReadAllText($src).Replace($oldCli, $newCli)
                [IO.File]::WriteAllText($dst, $text, (New-Object System.Text.UTF8Encoding($false)))
            }
        }
    }

    function Set-SkoopStorageHere {
        param([string]$Root, [switch]$Fresh)
        if (-not $Root) { throw 'storage root is empty' }
        $paths = [ordered]@{
            SCOOP                 = Join-Path $Root 'scoop'
            SCOOP_GLOBAL          = Join-Path $Root 'scoop-global'
            SCOOP_CACHE           = Join-Path $Root 'cache\scoop'
            TEMP                  = Join-Path $Root 'temp'
            TMP                   = Join-Path $Root 'temp'
            RUSTUP_HOME           = Join-Path $Root 'rustup'
            CARGO_HOME            = Join-Path $Root 'cargo'
            UV_CACHE_DIR          = Join-Path $Root 'cache\uv'
            BUN_INSTALL_CACHE_DIR = Join-Path $Root 'cache\bun'
            npm_config_cache      = Join-Path $Root 'cache\npm'
        }
        foreach ($dir in @($Root) + @($paths.Values | Select-Object -Unique)) {
            New-Item -ItemType Directory -Force -Path $dir | Out-Null
        }
        Copy-ScoopCliToRoot -SourceRoot $existingRoot -TargetRoot (Join-Path $Root 'scoop')
        foreach ($entry in $paths.GetEnumerator()) { Set-Item -Path "Env:$($entry.Key)" -Value $entry.Value }
        try {
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $configPath) | Out-Null
            $payload = [pscustomobject]@{ root = $Root; migrate = [bool]$Fresh; paths = $paths }
            $utf8 = New-Object System.Text.UTF8Encoding($false)
            [System.IO.File]::WriteAllText($configPath, ($payload | ConvertTo-Json -Depth 5), $utf8)
            foreach ($entry in $paths.GetEnumerator()) {
                [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value, 'User')
            }
        } catch {
            Write-Host "    could not persist storage config (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
        }
        if ($Fresh) { $script:SkoopFreshInstall = $true } else { $script:SkoopPartialMigrate = $true }
        Write-Host "==> Selected storage: $($selected.Drive) $($selected.Label) ($($selected.FreeGB) GB free)" -ForegroundColor Cyan
        Write-Host "    installation root: $Root" -ForegroundColor DarkGray
    }

    if ($PartialMigrate -and $existingRoot) {
        if (-not $StorageRoot -and $config -and $config.root -and (Test-StorageWritable -Path $config.root)) { $StorageRoot = $config.root }
        $selected = Select-ScoopStorage -MinFreeGB $MinFreeGB -AllowGameDrives:$AllowGameDrives -Interactive:$SelectStorage -OverrideRoot $StorageRoot
        Set-SkoopStorageHere -Root $selected.Root
        Write-Host "    partial migration: existing apps stay on $existingRoot; new/missing apps install to $($selected.Root)" -ForegroundColor DarkGray
        return
    }
    if (-not $StorageRoot -and $existingRoot -and -not $MigrateScoop) {
        # A stale SCOOP pointing at a half-migrated root must not win over the
        # detected install: apps would land on that root while shims and the
        # CLI come from elsewhere.
        if (-not $env:SCOOP -or -not (Test-Path -LiteralPath (Join-Path $env:SCOOP 'shims\scoop.cmd'))) {
            $env:SCOOP = $existingRoot
        }
        if ($config -and $config.paths) {
            foreach ($entry in $config.paths.PSObject.Properties) {
                if ($entry.Name -eq 'SCOOP' -and -not (Test-Path -LiteralPath (Join-Path $entry.Value 'shims\scoop.cmd'))) { continue }
                Set-Item -Path "Env:$($entry.Name)" -Value $entry.Value
            }
        }
        Write-Host "    reusing existing Scoop at $($env:SCOOP) (use -MigrateScoop to choose a new drive)" -ForegroundColor DarkGray
        return
    }
    # A persisted choice wins over re-scoring: do not change disks mid-install
    # or between the pwsh handoff and the resumed run.
    if (-not $StorageRoot -and $config -and $config.root -and (Test-StorageWritable -Path $config.root))
    { $StorageRoot = $config.root
    }

    $selected = Select-ScoopStorage -MinFreeGB $MinFreeGB -AllowGameDrives:$AllowGameDrives -Interactive:$SelectStorage -OverrideRoot $StorageRoot
    if (-not $selected -or -not $selected.Root) {
        Write-Host '    storage selection returned no usable root - keeping default paths' -ForegroundColor Yellow
        return
    }
    Set-SkoopStorageHere -Root $selected.Root -Fresh
}
