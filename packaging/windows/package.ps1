# Package OpenSpace for Windows x86-64: portable .zip + Inno Setup installer
# Usage: pwsh packaging/windows/package.ps1 -BinDir <dir> -Version <v>
param(
  [Parameter(Mandatory = $true)][string]$BinDir,
  [Parameter(Mandatory = $true)][string]$Version
)
$ErrorActionPreference = "Stop"
$Version = $Version.TrimStart("v")
$Root = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$Out = Join-Path $Root "dist"
New-Item -ItemType Directory -Force -Path $Out | Out-Null
$Stage = Join-Path ([System.IO.Path]::GetTempPath()) "openspace-$Version-windows-x86_64"
if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
New-Item -ItemType Directory -Force -Path $Stage | Out-Null

Copy-Item (Join-Path $BinDir "openspace-client.exe") (Join-Path $Stage "OpenSpace.exe")
Copy-Item (Join-Path $BinDir "openspace-server.exe") (Join-Path $Stage "openspace-server.exe")
Copy-Item -Recurse (Join-Path $Root "content") (Join-Path $Stage "content")
Copy-Item (Join-Path $Root "LICENSE") (Join-Path $Stage "LICENSE.txt")
Copy-Item (Join-Path $Root "README.md") $Stage
Copy-Item (Join-Path $Root "packaging\icons\openspace.ico") $Stage
Set-Content -Path (Join-Path $Stage "PORTABLE.txt") -Value "Create an empty file named 'portable' next to OpenSpace.exe to keep saves and settings in .\data."

# Portable zip
$Zip = Join-Path $Out "openspace-$Version-windows-x86_64.zip"
if (Test-Path $Zip) { Remove-Item $Zip }
Compress-Archive -Path $Stage -DestinationPath $Zip

# Installer (Inno Setup)
$Iscc = Get-Command iscc.exe -ErrorAction SilentlyContinue
if (-not $Iscc) {
  $Candidate = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
  if (-not (Test-Path $Candidate)) { choco install innosetup -y --no-progress | Out-Null }
  $Iscc = $Candidate
} else { $Iscc = $Iscc.Source }
& $Iscc "/DAppVersion=$Version" "/DStageDir=$Stage" "/DOutDir=$Out" (Join-Path $PSScriptRoot "openspace.iss")
if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
Get-ChildItem $Out
