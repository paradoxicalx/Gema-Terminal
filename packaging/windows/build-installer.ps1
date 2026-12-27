# Builds Gema and packs it into dist\gema-terminal_VERSION_x64-setup.exe.
# Needs Rust and Inno Setup 6. CI and releases use this script too.
#
#   packaging\windows\build-installer.ps1
#
# -SkipBuild packs the program that was built before. -Version labels such a
# package differently, which the test uses to have something older to update.
param([string]$Version, [switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Resolve-Path "$PSScriptRoot\..\..")

$section = (Get-Content Cargo.toml -Raw) -split '(?m)^\[workspace\.package\]' | Select-Object -Last 1
if ($section -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') { throw 'No version in Cargo.toml' }
if (-not $Version) { $Version = $Matches[1] }

if (-not $SkipBuild) {
    # Puts the C runtime into the program. Windows does not come with it.
    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    cargo build --release --locked -p gema-app
}
$program = Resolve-Path 'target\release\gema-app.exe'
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Qp "/DAppVersion=$Version" "/DProgram=$program" packaging\windows\gema.iss
Write-Output "Built dist\gema-terminal_${Version}_x64-setup.exe"
