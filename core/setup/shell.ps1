#Requires -Version 5.1
# <group:shell> Installer helpers, dot-sourced into install.ps1 so they share the
# installer state (same scope, no exports).

function Get-ProfileTargets
{
    # Windows PowerShell 5.1 and PowerShell 7+ keep separate profile files, and
    # the bootstraps may run under either edition (install.ps1 re-launches into
    # pwsh when it is available). Hook both so zoxide, atuin, Starship and the
    # `n` alias work no matter which one is opened.
    $targets = @($PROFILE)
    $documents = [Environment]::GetFolderPath('MyDocuments')
    if ($documents)
    {
        $other = if ($PSVersionTable.PSEdition -eq 'Desktop')
        { 'PowerShell' 
        } else
        { 'WindowsPowerShell' 
        }
        $targets += Join-Path (Join-Path $documents $other) 'Microsoft.PowerShell_profile.ps1'
    }
    return @($targets | Where-Object { $_ } | Select-Object -Unique)
}

function Set-SkoopExecutionPolicy
{
    # The profile hook below dot-sources shell/profile.ps1. Windows defaults to
    # Restricted, which makes every new shell print "running scripts is disabled
    # on this system". Allow local scripts for this user; downloaded files still
    # need a signature. Non-fatal when Group Policy locks the scope down.
    try
    {
        $current = Get-ExecutionPolicy -Scope CurrentUser -ErrorAction Stop
        if ($current -in @('RemoteSigned', 'Unrestricted', 'Bypass'))
        {
            Write-Ok "execution policy for CurrentUser is already $current"
            return
        }
    } catch
    {
        Write-Host "    could not read the execution policy (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
        return
    }

    try
    {
        Set-ExecutionPolicy -Scope CurrentUser -ExecutionPolicy RemoteSigned -Force -ErrorAction SilentlyContinue | Out-Null
    } catch
    {
        # A process launched with -ExecutionPolicy Bypass can raise
        # ExecutionPolicyOverride even though CurrentUser was written; verify
        # with a read-back below instead of trusting the exception.
    }
    $after = Get-ExecutionPolicy -Scope CurrentUser -ErrorAction SilentlyContinue
    if ($after -eq 'RemoteSigned')
    {
        Write-Ok 'execution policy for CurrentUser set to RemoteSigned'
    } else
    {
        Write-Host "    could not set the execution policy (non-fatal, CurrentUser is $after)" -ForegroundColor Yellow
    }
}

function Test-SkoopProfileLoads
{
    # Regression guard for the two things that broke before: a Restricted
    # execution policy and a stale/missing dot-source hook. A fresh Windows
    # PowerShell process must load $PROFILE and expose Clear-HerdrEnv from
    # shell/profile.ps1. No -NoProfile, and no inherited process-scope Bypass.
    $shell51 = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    if (-not (Test-Path -LiteralPath $shell51))
    { return $true 
    }
    try
    {
        $probe = 'if (Get-Command Clear-HerdrEnv -ErrorAction SilentlyContinue) { ''ok'' }'
        $out = & $shell51 -NoLogo -Command $probe 2>$null
        return (((@($out) -join "`n") -match '\bok\b'))
    } catch
    {
        return $false
    }
}

function Install-ProfileHook
{
    # Wire the repo-managed profile into $PROFILE early so zoxide/atuin are
    # configured even if a later (optional) step fails.
    Write-Step 'Wiring profile.ps1 into your PowerShell profiles'
    $hook = "# Load the repo-managed shell config. Edit that file, not this one.`r`n. `"$profileScript`""
    $normalize = { param([string]$Text) ($Text -replace "`r`n", "`n").TrimEnd() }

    foreach ($target in Get-ProfileTargets)
    {
        New-Item -ItemType Directory -Force -Path (Split-Path $target) | Out-Null
        $lines = if (Test-Path $target)
        { @(Get-Content -Path $target) 
        } else
        { @() 
        }

        # Replace any hook we previously installed instead of trusting it. A
        # stale one can point at a profile.ps1 that no longer exists (e.g. the
        # old repo-root path from before the move into `shell`) and then silently
        # load nothing, which looks like the packages are missing. Match our
        # marker comment plus the dot-source line after it, so this works no
        # matter where the repo is cloned or what its folder was renamed from.
        $kept = [System.Collections.Generic.List[string]]::new()
        for ($i = 0; $i -lt $lines.Count; $i++)
        {
            $line = [string]$lines[$i]
            if ($line -match '^# Load the repo-managed shell config')
            {
                if ($i + 1 -lt $lines.Count -and
                    $lines[$i + 1] -match '^\s*\.\s+[''"]' -and
                    $lines[$i + 1] -match 'profile\.ps1')
                {
                    $i++
                }
                continue
            }
            if ($line -match '\$skoopProfile' -or
                $line -match [regex]::Escape($profileScript) -or
                ($line -match '^\s*\.\s+[''"]' -and
                $line -match [regex]::Escape($repoRoot) -and
                $line -match 'profile\.ps1'))
            {
                continue
            }
            $kept.Add($line)
        }
        $body = ($kept -join "`r`n").TrimEnd()
        $desired = if ($body)
        { "$body`r`n$hook" 
        } else
        { $hook 
        }

        $existing = if (Test-Path $target)
        { Get-Content -Raw -Path $target 
        } else
        { '' 
        }
        if ((& $normalize $existing) -eq (& $normalize $desired))
        {
            Write-Ok "already present in $target"
        } else
        {
            Set-Content -Path $target -Value $desired -Encoding UTF8
            Write-Ok "wired into $target"
        }
    }
}
