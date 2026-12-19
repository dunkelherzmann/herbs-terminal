# Builds Herb's Terminal for Windows, on Windows (SPECIFICATION.md, Platforms):
#   powershell -ExecutionPolicy Bypass -File windows\scripts\build.ps1 [-Install]
# Writes to dist\:
#   HerbsTerminal.exe                          the portable program: one file that runs from anywhere
#   Herbs-Terminal-<version>-Windows-Setup.exe the installer (Program Files, Start menu, uninstaller)
#   Herbs-Terminal-<version>-Windows.zip       the installer with install-windows.ps1 beside it
# and copies the portable program to the Desktop. -Install then installs the build on this PC (install-windows.ps1).
# Needs Rust (rustup, MSVC) and Inno Setup 6.
param([switch]$Install)
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
Set-Location $root

# The version as scripts/version.sh gives it: VERSION's major.minor, then the commits since VERSION last changed.
$base = (Get-Content (Join-Path $root 'VERSION') -Raw).Trim()
$since = git log -1 --format=%H -- VERSION 2>$null
$patch = if ($since) { (git rev-list --count "$since..HEAD").Trim() } else { '0' }
$version = "$base.$patch"
$env:HT_VERSION = $version

# Panic messages keep the source paths: name the toolchain and this checkout without the home folder.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { "$env:USERPROFILE\.rustup" }
$rustflags = $env:RUSTFLAGS
$env:RUSTFLAGS = "$rustflags --remap-path-prefix=$cargoHome=/cargo --remap-path-prefix=$rustupHome=/rustup --remap-path-prefix=$root=/build".Trim()
cargo build --release --locked -p herbs-terminal
$built = $LASTEXITCODE
$env:RUSTFLAGS = $rustflags
if ($built -ne 0) { throw 'The build failed.' }
$dist = Join-Path $root 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$exe = Join-Path $dist 'HerbsTerminal.exe'
Copy-Item (Join-Path $root 'target\release\herbs-terminal.exe') $exe -Force
# A public build must not carry this PC's home folder, which holds a user name (panic messages keep source paths).
# Look for it without the drive letter, in either slash and any case, as Latin-1 so each byte is one character.
$homeTail = $env:USERPROFILE.Substring(2).TrimEnd('\')
$text = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe))
foreach ($needle in @("$homeTail\", (($homeTail -replace '\\', '/') + '/'))) {
    if ($text.IndexOf($needle, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
        Remove-Item $exe
        throw "HerbsTerminal.exe still names $env:USERPROFILE; the paths are not remapped"
    }
}

$iscc = @(
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 is missing: winget install JRSoftware.InnoSetup' }
& $iscc /Q "/DAppVersion=$version" (Join-Path $root 'windows\installer\HerbsTerminal.iss')
if ($LASTEXITCODE -ne 0) { throw 'The installer could not be built.' }
$setup = Join-Path $dist "Herbs-Terminal-$version-Windows-Setup.exe"

$zip = Join-Path $dist "Herbs-Terminal-$version-Windows.zip"
Remove-Item $zip -ErrorAction SilentlyContinue
Compress-Archive -Path $setup, (Join-Path $root 'windows\install-windows.ps1') -DestinationPath $zip

# The portable program on the Desktop as "Herb's Terminal.exe", replacing an older one, so it's easy to find.
$desktop = [Environment]::GetFolderPath('Desktop')
Copy-Item $exe (Join-Path $desktop "Herb's Terminal.exe") -Force

Write-Host "Built Herb's Terminal $version"
Write-Host "  $exe"
Write-Host "  $setup"
Write-Host "  $zip"
if ($Install) {
    & (Join-Path $root 'windows\install-windows.ps1') -Installer $setup -SkipChecksum
}
