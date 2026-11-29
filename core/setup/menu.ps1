#Requires -Version 5.1
# <group:menu> Installer helpers, dot-sourced into install.ps1 so they share the
# installer state (same scope, no exports).

function Invoke-GumPicker
{
    # gum draws its UI on stderr and writes only the answer to stdout.
    # Redirecting or piping stderr (2>&1, | Out-String) leaves gum without a
    # terminal, so it renders nothing and returns no choice; letting PowerShell
    # inherit stderr instead turns every UI frame into a NativeCommandError under
    # $ErrorActionPreference='Stop'. So: capture stdout with a .NET process and
    # leave stderr on the console, where gum can draw.
    param([string]$GumPath, [string[]]$Arguments)
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $GumPath
    $psi.Arguments = (@($Arguments | ForEach-Object { '"' + $_ + '"' }) -join ' ')
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $false
    $process = [System.Diagnostics.Process]::Start($psi)
    $output = $process.StandardOutput.ReadToEnd()
    $process.WaitForExit()
    return [pscustomobject]@{
        ExitCode = $process.ExitCode
        Output   = $output
    }
}

function Invoke-SetupMenu
{
    # Interactive CLI entry point. gum is used when available (charm-gum from
    # scoop.json); otherwise fall back to a numbered prompt. Returns a mode.
    $items = @(
        @{ Key = 'full';       Label = 'Full setup + connect Herdr' },
        @{ Key = 'essentials'; Label = 'Essentials only (pwsh, Rio, Vicinae, Herdr, Tailscale)' },
        @{ Key = 'configure';  Label = 'Configure only (skip Herdr)' },
        @{ Key = 'herdr';      Label = 'Connect Herdr only' },
        @{ Key = 'quit';       Label = 'Quit' }
    )
    if (-not [Environment]::UserInteractive)
    {
        Write-Ok 'Non-interactive shell - running the full setup (omit -Menu next time)'
        return 'full'
    }

    $gum = Get-Command gum -ErrorAction SilentlyContinue
    if ($gum -and $env:SKOOP_NO_GUM -ne '1')
    {
        Write-Host 'Choose an action:' -ForegroundColor Cyan
        try
        {
            $gumArgs = @('choose', '--header', 'skoop setup') + @($items.Label)
            $result = Invoke-GumPicker -GumPath $gum.Source -Arguments $gumArgs
            $lines = @($result.Output -split "`r?`n" | ForEach-Object { $_ -replace "`e\[[0-9;?]*[a-zA-Z]", '' })
            $choice = ''
            foreach ($line in $lines)
            {
                foreach ($item in $items)
                {
                    if ($line.Trim() -eq $item.Label)
                    { $choice = $item.Label; break 
                    }
                }
                if ($choice)
                { break 
                }
            }
            if ($result.ExitCode -eq 0 -and $choice)
            {
                foreach ($item in $items)
                { if ($choice -eq $item.Label)
                    { return $item.Key 
                    } 
                }
                return 'full'
            }
            Write-Ok 'gum menu did not return a choice - using the numbered prompt'
        } catch
        {
            Write-Ok "gum menu failed ($($_.Exception.Message)) - using the numbered prompt"
        }
    }

    Write-Host 'Choose an action (install gum for a nicer menu):' -ForegroundColor Cyan
    for ($i = 0; $i -lt $items.Count; $i++)
    {
        Write-Host ('  [{0}] {1}' -f ($i + 1), $items[$i].Label)
    }
    $answer = Read-Host 'Action [1 = full, Enter = full]'
    if (-not $answer)
    { return 'full' 
    }
    if ($answer -notmatch '^\d+$')
    { return 'quit' 
    }
    $n = [int]$answer
    if ($n -lt 1 -or $n -gt $items.Count)
    { return 'quit' 
    }
    return $items[$n - 1].Key
}
