# Installs, updates and removes Gema for real. Only for a computer that is thrown
# away afterwards: it ends every running Gema and uninstalls it.
#
#   packaging\windows\test-installer.ps1 -New NEW-setup.exe -Old OLD-setup.exe -Version X.Y.Z
param(
    [Parameter(Mandatory)][string]$New,
    [Parameter(Mandatory)][string]$Old,
    [Parameter(Mandatory)][string]$Version,
    [string]$Pictures = 'pictures'
)
$ErrorActionPreference = 'Stop'
$New = Resolve-Path $New
$Old = Resolve-Path $Old
New-Item -ItemType Directory -Force $Pictures | Out-Null
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{0B7E5C0E-3C0B-4F0E-9E55-6B1D3A6E2F41}_is1'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Gema Terminal.lnk'

function Check([string]$What, [bool]$Ok) {
    if (-not $Ok) { Save-Desktop 'failed'; throw "FAILED: $What" }
    Write-Output "ok: $What"
}
function Save-Desktop([string]$Name) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $area = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $image = New-Object System.Drawing.Bitmap $area.Width, $area.Height
    [System.Drawing.Graphics]::FromImage($image).CopyFromScreen($area.Location, [System.Drawing.Point]::Empty, $area.Size)
    $image.Save((Join-Path (Resolve-Path $Pictures) "$Name.png"))
}
function Get-Gema { @(Get-Process gema-terminal -ErrorAction SilentlyContinue) }
function Stop-Gema { Get-Gema | Stop-Process -Force; Start-Sleep 2 }
function Get-InstalledVersion { (Get-ItemProperty $uninstallKey -ErrorAction SilentlyContinue).DisplayVersion }
function Wait-For([int]$Seconds, [scriptblock]$Condition) {
    for ($i = 0; $i -lt $Seconds * 2; $i++) { if (& $Condition) { return $true }; Start-Sleep -Milliseconds 500 }
    return $false
}
function Install([string]$Setup, [string[]]$Options) {
    $process = Start-Process $Setup -ArgumentList $Options -PassThru
    if (-not $process.WaitForExit(120000)) { Save-Desktop 'setup-hangs'; throw "$Setup did not finish" }
    $process.ExitCode
}

function Test-Everything([string]$Dir, [string[]]$DirOption) {
    $program = Join-Path $Dir 'gema-terminal.exe'
    # A name that people have and that careless code breaks.
    $data = Join-Path $env:RUNNER_TEMP "Gema tést $(New-Guid)"
    $env:GEMA_DATA_DIR = $data
    $vault = Join-Path $data 'vault.db'

    Check 'the older version installs' ((Install $Old (@('/VERYSILENT') + $DirOption)) -eq 0)
    foreach ($file in 'gema-terminal.exe', 'unins000.exe', 'licenses\LICENSE.txt', 'licenses\THIRD-PARTY-LICENSES.txt', 'licenses\OpenSans-OFL.txt', 'licenses\NotoSansMono-OFL.txt') {
        Check "$file is installed" (Test-Path -LiteralPath (Join-Path $Dir $file))
    }
    Check 'the Start menu has an entry' (Test-Path -LiteralPath $shortcut)
    Check 'the program has the right version' ((Get-Item -LiteralPath $program).VersionInfo.ProductVersion -eq $Version)

    # Both setups contain the same program. Only a changed one shows whether the
    # update replaces it. Data after the end of a program is ignored.
    [IO.File]::AppendAllText($program, 'old')

    $first = Start-Process -FilePath $program -PassThru
    $second = Start-Process -FilePath $program -PassThru
    Start-Sleep 10
    Check 'the program keeps running' (-not $first.HasExited -and -not $second.HasExited)
    Check 'the vault exists' (Test-Path -LiteralPath $vault)
    Save-Desktop "running-$($DirOption.Count)"

    $update = Start-Process $New -ArgumentList (@('/SILENT', '/UPDATE=1') + $DirOption) -PassThru
    # Setup asks after 10 seconds, and nobody would answer here.
    Start-Sleep 4
    Check 'an update waits for Gema' (-not $update.HasExited -and (Get-InstalledVersion) -eq '0.0.1')
    Stop-Process $first
    Start-Sleep 3
    Check 'an update waits for the second Gema too' (-not $update.HasExited -and (Get-InstalledVersion) -eq '0.0.1')
    Stop-Process $second
    Check 'the update finishes' ($update.WaitForExit(60000) -and $update.ExitCode -eq 0)
    Check 'the new version is registered' ((Get-InstalledVersion) -eq $Version)
    Check 'the program was replaced' ((Get-FileHash -LiteralPath $program).Hash -eq (Get-FileHash 'target\release\gema-app.exe').Hash)
    Check 'Gema starts again' (Wait-For 20 { (Get-Gema).Count -eq 1 })
    Start-Sleep 5
    Check 'and keeps running' ((Get-Gema).Count -eq 1)
    Stop-Gema

    $before = (Get-FileHash -LiteralPath $vault).Hash
    Check 'installing again works' ((Install $New (@('/VERYSILENT') + $DirOption)) -eq 0)
    Check 'a silent installation starts nothing' ((Get-Gema).Count -eq 0)
    Check 'the vault is unchanged' ((Get-FileHash -LiteralPath $vault).Hash -eq $before)

    Check 'uninstalling works' ((Install (Join-Path $Dir 'unins000.exe') '/VERYSILENT') -eq 0)
    Check 'the program is gone' (Wait-For 20 { -not (Test-Path -LiteralPath $Dir) })
    Check 'the Start menu entry is gone' (-not (Test-Path -LiteralPath $shortcut))
    Check 'the vault is still there' ((Get-FileHash -LiteralPath $vault).Hash -eq $before)
}

$latin1 = [Text.Encoding]::Latin1
Check 'setup never asks for an administrator' $latin1.GetString([IO.File]::ReadAllBytes($New)).Contains('level="asInvoker"')
$bytes = [IO.File]::ReadAllBytes((Resolve-Path 'target\release\gema-app.exe'))
Check 'the program needs no Visual C++ runtime' (-not $latin1.GetString($bytes).ToLowerInvariant().Contains('vcruntime140'))
$header = [BitConverter]::ToInt32($bytes, 0x3c)
Check 'the program opens no console' ([BitConverter]::ToUInt16($bytes, $header + 0x5c) -eq 2)

Test-Everything (Join-Path $env:LOCALAPPDATA 'Programs\Gema Terminal') @()
$odd = Join-Path $env:RUNNER_TEMP 'Tést user\Gema Terminal'
Test-Everything $odd @("/DIR=`"$odd`"")

Start-Process $New
Start-Sleep 5
Save-Desktop 'wizard'
Get-Process gema-terminal_* | Stop-Process -Force
Write-Output 'ALL CHECKS PASSED'
