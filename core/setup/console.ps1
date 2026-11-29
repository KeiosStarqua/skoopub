#Requires -Version 5.1
# <group:console> Installer helpers, dot-sourced into install.ps1 so they share the
# installer state (same scope, no exports).

function Write-Step([string]$Message)
{ Write-Host "==> $Message" -ForegroundColor Cyan 
}

function Write-Ok([string]$Message)
{ Write-Host "    $Message" -ForegroundColor DarkGray 
}

function Start-ScoopAppShortcut {
    # Start a Scoop tray app from its Start Menu shortcut if it is not up yet.
    param([string]$Name, [string]$ProcessName)
    $menu = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Microsoft\Windows\Start Menu\Programs\Scoop Apps'
    $shortcut = Join-Path $menu ($Name + '.lnk')
    if (-not (Test-Path -LiteralPath $shortcut))
    { Write-Host "    $Name shortcut not found - skipping" -ForegroundColor Yellow
      return
    }
    if (Get-Process -Name $ProcessName -ErrorAction SilentlyContinue)
    { Write-Ok "$Name is already running"
      return
    }
    try
    {
        Start-Process -FilePath $shortcut
        Write-Ok "started $Name from its Scoop Apps shortcut"
    } catch
    {
        Write-Host "    Could not start $Name (non-fatal): $($_.Exception.Message)" -ForegroundColor Yellow
    }
}

function Set-SkoopBackupUserCache
{
    # Remember the acer-ubuntu SSH user so restore-backup.ps1, the Tailscale hook
    # and `skoop-cleanup` never have to prompt on later installs.
    param([string]$Name)
    if (-not $Name -or -not $Name.Trim())
    { return 
    }
    $dir = Join-Path $env:LOCALAPPDATA 'skoop'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Set-Content -LiteralPath (Join-Path $dir 'backup-user') -Value $Name.Trim() -Encoding ASCII
    Write-Ok "cached SSH user for acer-ubuntu: $($Name.Trim())"
}
