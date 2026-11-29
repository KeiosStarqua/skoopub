#Requires -Version 5.1
# <group:windows> Installer helpers, dot-sourced into install.ps1 so they share the
# installer state (same scope, no exports).

function Enable-TaskManager
{
    # Locked-down/public PCs can disable Task Manager with a policy. Clear it
    # for this user; HKLM is only touched when the shell is already elevated.
    Write-Step 'Enabling Task Manager (clearing DisableTaskMgr)'
    $elevated = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
    $paths = @('HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System')
    if ($elevated)
    {
        $paths += 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System'
    } else
    {
        Write-Ok 'not elevated - HKCU only (re-run elevated to clear the machine-wide policy)'
    }

    foreach ($path in $paths)
    {
        try
        {
            if (-not (Test-Path -LiteralPath $path))
            { New-Item -Path $path -Force | Out-Null 
            }
            New-ItemProperty -LiteralPath $path -Name 'DisableTaskMgr' -PropertyType DWord -Value 0 -Force | Out-Null
            Write-Ok "DisableTaskMgr=0 at $path"
        } catch
        {
            # Best-effort: a locked key should not abort the rest of the setup.
            Write-Host "    Could not update $path - $($_.Exception.Message)" -ForegroundColor Yellow
        }
    }
}

function Get-WindowsActivationStatus
{
    # Read-only check of whether Windows is activated. Returns the Windows
    # LicenseStatus code (0 = unlicensed, 1 = licensed, 2..6 = grace/notification
    # states), or -1 when the check cannot be performed. It never activates or
    # bypasses licensing. Reporting is done by the caller from the return value.
    Write-Step 'Checking Windows activation status'
    try
    {
        $lic = Get-CimInstance -ClassName SoftwareLicensingProduct -Filter "Name LIKE 'Windows%'" -ErrorAction Stop |
            Where-Object { $_.PartialProductKey } |
            Select-Object -First 1
        if (-not $lic)
        {
            return -1
        }
        return [int]$lic.LicenseStatus
    } catch
    {
        return -1
    }
}

function Enable-WallpaperChanges
{
    # Public/locked-down PCs often block wallpaper changes with policy values.
    # Clear the per-user values (and the machine-wide ones when elevated) so
    # SystemParametersInfo can set a desktop wallpaper.
    $elevated = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
    $roots = @('HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies')
    if ($elevated)
    {
        $roots += 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies'
    } else
    {
        Write-Ok 'not elevated - HKCU only (re-run elevated to clear machine-wide policy)'
    }

    foreach ($root in $roots)
    {
        $activeDesktop = Join-Path $root 'ActiveDesktop'
        $system = Join-Path $root 'System'
        foreach ($path in @($activeDesktop, $system))
        {
            try
            { if (-not (Test-Path -LiteralPath $path))
                { New-Item -Path $path -Force | Out-Null 
                } 
            } catch
            { Write-Host "    Could not create $path - $($_.Exception.Message)" -ForegroundColor Yellow 
            }
        }
        foreach ($item in @(
                @{ Path = $activeDesktop; Name = 'NoChangingWallPaper' },
                @{ Path = $system;        Name = 'NoDispBackgroundPage' }
            ))
        {
            try
            {
                New-ItemProperty -LiteralPath $item.Path -Name $item.Name -PropertyType DWord -Value 0 -Force | Out-Null
                Write-Ok "$($item.Name)=0 at $($item.Path)"
            } catch
            {
                Write-Host "    Could not clear $($item.Name) at $($item.Path) - $($_.Exception.Message)" -ForegroundColor Yellow
            }
        }
        # A forced Wallpaper/WallpaperStyle policy overrides anything we set.
        foreach ($name in @('Wallpaper', 'WallpaperStyle', 'TileWallpaper'))
        {
            try
            {
                Remove-ItemProperty -LiteralPath $system -Name $name -ErrorAction Stop
                Write-Ok "removed forced $name policy at $system"
            } catch
            {
                # Missing value is the normal case.
            }
        }
    }
}

function Set-SkoopWallpaper
{
    param([string]$Path)

    if (-not $Path)
    {
        $imagesDir = Join-Path $env:LOCALAPPDATA 'skoop\wallpapers\aesthetic-wallpapers\images'
        if (Test-Path -LiteralPath $imagesDir)
        {
            $images = @(Get-ChildItem -LiteralPath $imagesDir -File -ErrorAction SilentlyContinue |
                    Where-Object { $_.Extension -match '^\.(jpg|jpeg|png|webp|bmp)$' })
            if ($images.Count -gt 0)
            { $Path = ($images | Get-Random).FullName 
            }
        }
    }
    if (-not $Path -or -not (Test-Path -LiteralPath $Path))
    {
        Write-Ok 'no wallpaper image available - skipping desktop wallpaper'
        return
    }

    if (-not ('SkoopWallpaper' -as [type]))
    {
        Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;
public class SkoopWallpaper {
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern int SystemParametersInfo(int uAction, int uParam, string lpvParam, int fuWinIni);
}
'@
    }

    # SPI_SETDESKWALLPAPER = 0x0014; SPIF_UPDATEINIFILE | SPIF_SENDCHANGE = 0x03
    $ok = [SkoopWallpaper]::SystemParametersInfo(0x0014, 0, $Path, 0x03)
    if ($ok -eq 0)
    {
        Write-Host "    Could not set wallpaper '$Path' (Win32 error $([Runtime.InteropServices.Marshal]::GetLastWin32Error()))." -ForegroundColor Yellow
        return
    }

    # Persist the path and Fill style so Explorer keeps it after sign-out.
    $desktop = 'HKCU:\Control Panel\Desktop'
    try
    {
        New-ItemProperty -LiteralPath $desktop -Name 'Wallpaper' -PropertyType String -Value $Path -Force | Out-Null
        New-ItemProperty -LiteralPath $desktop -Name 'WallpaperStyle' -PropertyType String -Value '10' -Force | Out-Null
        New-ItemProperty -LiteralPath $desktop -Name 'TileWallpaper' -PropertyType String -Value '0' -Force | Out-Null
    } catch
    {
        Write-Host "    Wallpaper set, but could not persist the style - $($_.Exception.Message)" -ForegroundColor Yellow
    }
    Write-Ok "Desktop wallpaper set: $Path"
}
