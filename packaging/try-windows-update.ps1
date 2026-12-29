# Installs GitTree 1.2.0 on a CI machine, updates it as 1.x does, and prints
# where the new program is.
param([Parameter(Mandatory)][string]$Installer)
$ErrorActionPreference = 'Stop'
if ($env:CI -ne 'true') { throw 'Only for CI machines' }

function Get-Installed {
  Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
    Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -like 'GitTree*' }
}

$old = Join-Path $env:RUNNER_TEMP 'old'
gh release download v1.2.0 --pattern 'GitTree-1.2.0-win-x64.exe' --dir $old
Start-Process -Wait (Join-Path $old 'GitTree-1.2.0-win-x64.exe') '/S'
$before = @(Get-Installed)
if ($before.Count -ne 1) { throw "1.2.0 left $($before.Count) entries" }
$folder = Split-Path ($before[0].DisplayIcon -replace ',\d+$', '')
if (-not (Test-Path (Join-Path $folder 'resources\app.asar'))) { throw "No 1.2.0 in $folder" }

Start-Process -Wait $Installer '--updated', '/S'
$after = @(Get-Installed)
if ($after.Count -ne 1) { throw "The update left $($after.Count) entries" }
$program = Join-Path $folder 'GitTree.exe'
if (-not (Test-Path $program)) { throw "The program is not in $folder any more" }
if (Test-Path (Join-Path $folder 'resources\app.asar')) { throw 'Files of 1.2.0 are still there' }
Get-ChildItem -Recurse $folder | Select-Object Length, FullName | Out-Host
(Get-Item $program).VersionInfo | Format-List ProductName, ProductVersion, FileVersion | Out-Host
"PROGRAM=$program" | Out-File -Append -Encoding utf8 $env:GITHUB_ENV
