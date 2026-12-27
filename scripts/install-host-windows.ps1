# Builds the Windows host (host-rs/) and installs it for the signed-in user:
# %LOCALAPPDATA%\unafk\unafk-host.exe, started at sign-in, started now.
#
# Run it from your own desktop session (not over SSH or as a service): the
# host must run on the desktop it shares.
#
#   powershell -ExecutionPolicy Bypass -File scripts\install-host-windows.ps1
#
# Needs Rust (rustup, MSVC toolchain), Tailscale signed in, and ffmpeg for
# video (winget install Gyan.FFmpeg).

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$dir = Join-Path $env:LOCALAPPDATA 'unafk'
$exe = Join-Path $dir 'unafk-host.exe'

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $env:Path = "$HOME\.cargo\bin;$env:Path"
}
Push-Location (Join-Path $repo 'host-rs')
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
} finally {
    Pop-Location
}

$ffmpeg = (Get-Command ffmpeg -ErrorAction SilentlyContinue) -or
    (Test-Path (Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Links\ffmpeg.exe'))
if (-not $ffmpeg) {
    Write-Warning 'ffmpeg was not found: viewers will see a test pattern. Install it with  winget install Gyan.FFmpeg'
}

# Replace a running copy.
Get-Process unafk-host -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 500
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item (Join-Path $repo 'host-rs\target\release\unafk-host.exe') $exe -Force

# Start at sign-in, in the user's own desktop session. A scheduled task that
# runs only while the user is logged on always starts on their desktop, even
# when this script runs from SSH or another remote shell (Windows session 0,
# which has no screen to share). It runs without administrator rights.
Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'unafk host' -ErrorAction SilentlyContinue
# The account's real name (COMPUTER\user or DOMAIN\user): USERDOMAIN can
# read WORKGROUP in a remote shell, which names no account.
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$task = @{
    TaskName  = 'unafk host'
    Action    = New-ScheduledTaskAction -Execute $exe
    Trigger   = New-ScheduledTaskTrigger -AtLogOn -User $user
    Principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    Settings  = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries `
        -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
}
Register-ScheduledTask @task -Force | Out-Null

# Windows Firewall blocks incoming connections to a new program. Allow it from
# tailnet addresses only; that takes an administrator.
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
if ($admin) {
    Get-NetFirewallRule -DisplayName 'unafk host' -ErrorAction SilentlyContinue | Remove-NetFirewallRule
    New-NetFirewallRule -DisplayName 'unafk host' -Direction Inbound -Action Allow -Program $exe `
        -Protocol TCP -LocalPort 47800 -RemoteAddress 100.64.0.0/10 | Out-Null
} else {
    Write-Host 'Not an administrator, so no firewall rule was added. If devices cannot connect,'
    Write-Host 'run this script once from an administrator PowerShell, or allow unafk-host when Windows asks.'
}

Start-ScheduledTask -TaskName 'unafk host'
Start-Sleep -Seconds 2
$running = Get-CimInstance Win32_Process -Filter "Name = 'unafk-host.exe'" | Where-Object { $_.ExecutablePath -eq $exe }
if ($running) {
    Write-Host "Installed $exe and started it on the desktop (session $($running[0].SessionId)). Log: $dir\host.log"
} else {
    Write-Host "Installed $exe. It starts when $user signs in to the desktop; nobody seems to be signed in now."
}
