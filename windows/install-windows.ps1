# Installs Herb's Terminal on Windows 10 or 11 (64-bit) for every account, without the "Windows protected your PC"
# (SmartScreen) warning. The installer isn't code-signed, and this script is how to install it cleanly anyway.
#
# How to use it: unzip Herbs-Terminal-<version>-Windows.zip, then right-click install-windows.ps1 and choose
# "Run with PowerShell". Or, in PowerShell:
#     powershell -ExecutionPolicy Bypass -File install-windows.ps1 [-Installer PATH] [-DesktopShortcut]
# Without -Installer it uses the Herbs-Terminal-*-Windows-Setup.exe next to it.
#
# NOTE: administrator rights. It installs into Program Files for every account, which needs them; if it isn't
# running as administrator it asks Windows for them (the UAC prompt) and starts again.
#
# NOTE: why SmartScreen stays quiet. SmartScreen only checks files that carry the "downloaded from the internet" mark
# a browser adds to what it saves. This script removes that mark from the installer and runs it silently; the
# installed program carries no mark either, so it opens without a warning. Nothing in Windows' security settings is
# changed: no Defender exclusion, and SmartScreen stays on for everything else. Only run it on a zip you trust.
#
# NOTE: Smart App Control (Windows 11, Settings > Privacy & security > Windows Security > App & browser control) is
# the one thing it can't get past: when it's On, Windows blocks every program that isn't signed, however it got
# there. The script stops and says so rather than turning it off.
#
# Without this script: double-click the Setup.exe; when SmartScreen says "Windows protected your PC", click
# More info > Run anyway.
#
# Settings, saved logins and the saved session (in %APPDATA%\HerbsTerminal) are kept when updating or uninstalling.
#
# Plain ASCII on purpose: Windows PowerShell 5.1 misreads other characters in a file without a byte order mark.

param(
    [string]$Installer = '',
    [switch]$DesktopShortcut
)
$ErrorActionPreference = 'Stop'

if (-not $Installer) {
    $found = Get-ChildItem -Path $PSScriptRoot -Filter 'Herbs-Terminal-*-Windows-Setup.exe' | Sort-Object LastWriteTime | Select-Object -Last 1
    if (-not $found) { throw "No Herbs-Terminal-*-Windows-Setup.exe next to this script. Unzip the whole zip first, or pass -Installer." }
    $Installer = $found.FullName
}
$Installer = (Resolve-Path $Installer).Path

# 1. Administrator rights: ask for them and start again elevated.
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) {
    Write-Host 'Administrator rights are needed to install for all accounts; Windows will ask for them.'
    $arguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", '-Installer', "`"$Installer`"")
    if ($DesktopShortcut) { $arguments += '-DesktopShortcut' }
    $process = Start-Process powershell -Verb RunAs -ArgumentList $arguments -Wait -PassThru
    exit $process.ExitCode
}

# 2. Smart App Control blocks unsigned programs whatever is done here: say so and stop.
$sac = Get-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -Name VerifiedAndReputablePolicyState -ErrorAction SilentlyContinue
if ($sac -and $sac.VerifiedAndReputablePolicyState -eq 1) {
    throw "Smart App Control is On, and it blocks every program that isn't signed. Herb's Terminal can't run while it's On (Settings > Privacy & security > Windows Security > App & browser control > Smart App Control)."
}

# 3. Remove the download mark (SmartScreen's trigger) and install silently.
Unblock-File -Path $Installer
$tasks = if ($DesktopShortcut) { '/TASKS=desktopicon' } else { '/TASKS=' }
Write-Host "Installing $(Split-Path $Installer -Leaf)..."
$setup = Start-Process -FilePath $Installer -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CLOSEAPPLICATIONS', $tasks -Wait -PassThru
if ($setup.ExitCode -ne 0) {
    throw "The installer stopped with code $($setup.ExitCode). If Herb's Terminal is open, quit it and try again."
}
$program = Join-Path $env:ProgramFiles "Herb's Terminal\HerbsTerminal.exe"
if (-not (Test-Path $program)) { throw "The installer finished, but $program isn't there." }
Write-Host "Installed: $program"
Write-Host "Open it from the Start menu (Herb's Terminal). Uninstall it in Settings > Apps > Installed apps."
