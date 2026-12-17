# Installs Herb's Terminal on Windows 10 or 11 (64-bit) for every account, without the "Windows protected your PC"
# (SmartScreen) warning. The app isn't code-signed, and this script is how to install it cleanly anyway.
#
# Easiest: open PowerShell as administrator (right-click Start > Terminal (Admin)) and paste
#     irm https://github.com/dunkelherzmann/herbs-terminal/releases/latest/download/install-windows.ps1 | iex
# From a saved copy, or from the unzipped Herbs-Terminal-<version>-Windows.zip (a downloaded .ps1 needs the bypass):
#     powershell -ExecutionPolicy Bypass -File install-windows.ps1 [-Version NUMBER] [-Installer PATH] [-DesktopShortcut] [-SkipChecksum]
# It installs the Setup.exe given, the requested version, or the latest release, once it matches that release's
# SHA256SUMS.txt (-SkipChecksum is for a build of your own).
#
# NOTE: administrator rights. It installs into Program Files for every account, which needs them; if it isn't
# running as administrator it asks Windows for them (the UAC prompt) and starts again.
#
# NOTE: why SmartScreen stays quiet. SmartScreen only checks files that carry the "downloaded from the internet" mark
# a browser adds to what it saves. This script fetches the installer itself, or removes that mark from the one you
# give it; the installed program carries no mark either. Nothing in Windows' security settings is changed: no Defender
# exclusion, and SmartScreen stays on for everything else.
#
# NOTE: Smart App Control (Windows 11, Settings > Privacy & security > Windows Security > App & browser control) is
# the one thing it can't get past: when it's On, Windows blocks every program that isn't signed, however it got
# there. The script stops and says so rather than turning it off.
#
# Safety: what runs as administrator is put in a folder only administrators can write to and checked there right
# before it runs. Save your work first. The script asks the installed app to close and reopens it after updating.
#
# Settings, saved logins and the saved session (in %APPDATA%\HerbsTerminal) are kept when updating or uninstalling.
#
# Plain ASCII on purpose: Windows PowerShell 5.1 misreads other characters in a file without a byte order mark.

function Install-HerbsTerminal {
    param([string]$Version = '', [string]$Installer = '', [switch]$DesktopShortcut, [switch]$SkipChecksum)
    $ErrorActionPreference = 'Stop'
    $repo = 'dunkelherzmann/herbs-terminal'
    $self = "https://github.com/$repo/releases/latest/download/install-windows.ps1"
    # Windows PowerShell 5.1 on older Windows 10 offers only TLS 1.0 by default, which GitHub refuses.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    if ($Version) {
        if ($Version -cnotmatch '^v?[0-9]+(\.[0-9]+){1,3}\z' -or $Installer) {
            throw 'Use -Version with a number like 1.1.71 and without -Installer.'
        }
        $Version = $Version.TrimStart('v')
    }
    if ($Installer) { $Installer = (Resolve-Path -LiteralPath $Installer).Path }

    # 1. Administrator rights: ask for them and start again elevated.
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $admin) {
        Write-Host 'Administrator rights are needed to install for all accounts; Windows will ask for them.'
        $pass = @()
        if ($Version) { $pass += "-Version $Version" }
        if ($DesktopShortcut) { $pass += '-DesktopShortcut' }
        if ($SkipChecksum) { $pass += '-SkipChecksum' }
        if ($PSCommandPath) {
            # -File takes double-quoted arguments (a Windows path can't hold a double quote).
            if ($Installer) { $pass += "-Installer `"$Installer`"" }
            $argList = "-NoProfile -ExecutionPolicy Bypass -NoExit -File `"$PSCommandPath`" $($pass -join ' ')"
        } else {
            # Run with irm | iex: the elevated window fetches the script again.
            $argList = "-NoProfile -ExecutionPolicy Bypass -NoExit -Command `"[Net.ServicePointManager]::SecurityProtocol = 'Tls12'; & ([scriptblock]::Create((irm '$self'))) $($pass -join ' ')`""
        }
        try {
            Start-Process powershell.exe -Verb RunAs -ArgumentList $argList
        } catch {
            throw 'Administrator rights were refused, so nothing was installed. Run it again and click Yes.'
        }
        return
    }

    # 2. What stops it: Smart App Control, which blocks unsigned programs.
    $sac = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\CI\Policy' -Name VerifiedAndReputablePolicyState -ErrorAction SilentlyContinue).VerifiedAndReputablePolicyState
    if ($sac -eq 1) {
        throw ("Smart App Control is On, and it blocks every program that isn't signed, this one included. Nothing was " +
               "installed. Turning it off (Windows Security > App & browser control > Smart App Control) is your call: " +
               "Windows can't turn it back on without a reset.")
    }
    $program = Join-Path $env:ProgramFiles "Herb's Terminal\HerbsTerminal.exe"
    # 3. A folder only administrators (and the system) can write to, so nothing running as you can swap the installer
    # between its check and its start.
    $work = Join-Path $env:ProgramData ('HerbsTerminal-install-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $work | Out-Null
    try {
        & icacls.exe $work /inheritance:r /grant:r '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Couldn't restrict $work to administrators." }
        $progress = $ProgressPreference
        $ProgressPreference = 'SilentlyContinue'  # the progress bar slows 5.1 down a lot

        # 4. The installer, given or downloaded, checked against its release's SHA256SUMS.txt.
        $release = $null
        if (-not ($Installer -and $SkipChecksum)) {
            $api = "https://api.github.com/repos/$repo/releases/latest"
            if ($Version) { $api = "https://api.github.com/repos/$repo/releases/tags/v$Version" }
            if ($Installer) {
                if ((Split-Path $Installer -Leaf) -notmatch '^Herbs-Terminal-(\d+(\.\d+){1,3})-Windows-Setup\.exe$') {
                    throw "Can't tell which release $Installer is from; pass -SkipChecksum for a build of your own."
                }
                $api = "https://api.github.com/repos/$repo/releases/tags/v$($Matches[1])"
            }
            $release = Invoke-RestMethod $api -Headers @{ 'User-Agent' = 'install-windows.ps1' }
        }
        if ($Installer) {
            $name = Split-Path $Installer -Leaf
            $setup = Join-Path $work $name
            Copy-Item -LiteralPath $Installer -Destination $setup
        } else {
            if ($release.tag_name -cnotmatch '^v([0-9]+(\.[0-9]+){1,3})\z') { throw 'Unexpected release tag.' }
            $number = $Matches[1]
            if ($Version -and $number -ne $Version) { throw "Expected $Version, found $number." }
            $asset = $release.assets | Where-Object { $_.name -eq "Herbs-Terminal-$number-Windows-Setup.exe" } | Select-Object -First 1
            if (-not $asset) { throw "Release $($release.tag_name) has no Windows installer." }
            $name = $asset.name
            $setup = Join-Path $work $name
            Write-Host "Downloading $name ($($release.tag_name))"
            Invoke-WebRequest $asset.browser_download_url -OutFile $setup -UseBasicParsing
        }
        if ($release) {
            $sums = $release.assets | Where-Object { $_.name -eq 'SHA256SUMS.txt' } | Select-Object -First 1
            if (-not $sums) { throw "Release $($release.tag_name) has no SHA256SUMS.txt, so nothing can be checked; nothing was installed." }
            $text = (Invoke-WebRequest $sums.browser_download_url -UseBasicParsing).Content
            if ($text -is [byte[]]) { $text = [Text.Encoding]::ASCII.GetString($text) }
            $line = $text -split "`n" | Where-Object { $_ -match ('\s\*?' + [regex]::Escape($name) + '\s*$') } | Select-Object -Last 1
            if (-not $line) { throw "SHA256SUMS.txt of $($release.tag_name) has no line for $name; nothing was installed." }
            $want = ($line -split '\s+')[0].ToLower()
            $got = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLower()
            if ($want -ne $got) { throw "$name doesn't match SHA256SUMS.txt of $($release.tag_name) ($got, expected $want); nothing was installed." }
            Write-Host "Checksum matches SHA256SUMS.txt of $($release.tag_name)."
        } else {
            Write-Warning 'Not checked against a release (-SkipChecksum).'
        }
        $ProgressPreference = $progress

        # 5. Without the download mark SmartScreen has nothing to check; install silently for every account.
        Unblock-File -LiteralPath $setup
        $running = @(Get-Process HerbsTerminal -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $program })
        foreach ($copy in $running) {
            Write-Host "Asking Herb's Terminal to close..."
            if (-not $copy.CloseMainWindow() -or -not $copy.WaitForExit(30000)) {
                throw "Quit Herb's Terminal and try again. Nothing was installed."
            }
        }
        $tasks = if ($DesktopShortcut) { '/TASKS=desktopicon' } else { '/TASKS=' }
        Write-Host "Installing $name..."
        $run = Start-Process -FilePath $setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/NOCLOSEAPPLICATIONS', $tasks -Wait -PassThru
        if ($run.ExitCode -ne 0) { throw "The installer stopped with code $($run.ExitCode)." }
        if (-not (Test-Path -LiteralPath $program)) { throw "The installer finished, but $program isn't there." }
    } finally {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-Host "Installed: $program"
    if ($running.Count) {
        Write-Host "Reopening $program"
        # Let the desktop shell launch the terminal with the user's normal rights.
        (New-Object -ComObject Shell.Application).ShellExecute($program)
    }
    Write-Host "Open it from the Start menu (Herb's Terminal). Uninstall it in Settings > Apps > Installed apps."
}

Install-HerbsTerminal @args
