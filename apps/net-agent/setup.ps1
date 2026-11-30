#Requires -Version 5.1
<#
.SYNOPSIS
    Registers the per-user NetAgentHeartbeat task that runs `net-agent push` at logon.

.DESCRIPTION
    Default: register (or update) \Skoop\NetAgentHeartbeat for the current user and
    start it. The task runs `net-agent push --url <url> --interval-secs <n>` until
    sign-out, so a cafe PC reports its hardware and NBMS seats on its own.
    Re-runs replace the existing definition; -Status, -Remove and -NoStart control
    it without touching anything else. No admin needed.

.EXAMPLE
    .\setup.ps1 -Url https://cafe.example/api/heartbeat

.EXAMPLE
    .\setup.ps1 -Status
#>
[CmdletBinding()]
param(
    [string]$Url = '',
    [int]$IntervalSecs = 30,
    [string]$Cidr = '',
    [string]$ExePath = '',
    [switch]$Status,
    [switch]$Remove,
    [switch]$NoStart
)

$ErrorActionPreference = 'Stop'

$taskPath = '\Skoop\'
$taskName = 'NetAgentHeartbeat'

function Resolve-NetAgentExe {
    $candidates = @()
    if ($ExePath) { $candidates += $ExePath }
    if ($env:LOCALAPPDATA) { $candidates += (Join-Path $env:LOCALAPPDATA 'skoop\net-agent\net-agent.exe') }
    $cmd = Get-Command net-agent -ErrorAction SilentlyContinue
    if ($cmd) { $candidates += $cmd.Source }
    $candidates += (Join-Path $PSScriptRoot 'target\x86_64-pc-windows-gnu\release\net-agent.exe')
    $candidates += (Join-Path $PSScriptRoot 'target\release\net-agent.exe')
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) {
            return (Resolve-Path -LiteralPath $candidate).ProviderPath
        }
    }
    throw 'net-agent.exe not found. Download it to %LOCALAPPDATA%\skoop\net-agent, pass -ExePath, or build it with: cargo build --release --target x86_64-pc-windows-gnu --manifest-path <repo>\apps\net-agent\Cargo.toml'
}

if ($Status) {
    $task = Get-ScheduledTask -TaskPath $taskPath -TaskName $taskName -ErrorAction SilentlyContinue
    if (-not $task) {
        Write-Host "$taskPath$taskName is not registered"
        return
    }
    $info = Get-ScheduledTaskInfo -TaskPath $taskPath -TaskName $taskName
    $result = '{0:X8}' -f $info.LastTaskResult
    Write-Host "task   : $taskPath$taskName"
    Write-Host "state  : $($task.State)"
    Write-Host "last   : $($info.LastRunTime) (result 0x$result)"
    return
}

if ($Remove) {
    if (Get-ScheduledTask -TaskPath $taskPath -TaskName $taskName -ErrorAction SilentlyContinue) {
        Unregister-ScheduledTask -TaskPath $taskPath -TaskName $taskName -Confirm:$false
        Write-Host "removed $taskPath$taskName"
    } else {
        Write-Host "$taskPath$taskName is not registered"
    }
    return
}

if ($IntervalSecs -lt 1) { throw '-IntervalSecs must be at least 1' }
if (-not $Url) { $Url = $env:NET_AGENT_URL }
if (-not $Url) { throw 'registering needs -Url <http(s)://host/path> (or NET_AGENT_URL)' }

$exe = Resolve-NetAgentExe
$argument = 'push --url "{0}" --interval-secs {1}' -f $Url, $IntervalSecs
if ($Cidr) { $argument += ' --cidr {0}' -f $Cidr }

<#
    Register-ScheduledTask cannot create a missing folder, and New-ScheduledTaskFolder
    throws when \Skoop\ is already there; only the first registration needs it.
#>
try { New-ScheduledTaskFolder -Path '\' -TaskPath 'Skoop' | Out-Null } catch { }

$action = New-ScheduledTaskAction -Execute $exe -Argument $argument
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$principal = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType Interactive -RunLevel Limited
$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -RestartCount 999 `
    -RestartInterval (New-TimeSpan -Minutes 1) `
    -MultipleInstances IgnoreNew `
    -StartWhenAvailable

Register-ScheduledTask -TaskPath $taskPath -TaskName $taskName `
    -Action $action -Trigger $trigger -Principal $principal -Settings $settings `
    -Description 'Skoop net-agent heartbeat: POSTs hardware and NBMS seats to the cafe server.' `
    -Force | Out-Null
Write-Host "registered $taskPath$taskName -> $exe $argument"

if (-not $NoStart) {
    Start-ScheduledTask -TaskPath $taskPath -TaskName $taskName
    Write-Host 'started'
}
