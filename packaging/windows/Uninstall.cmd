@echo off
setlocal EnableExtensions

set "RM_DIST_DIR=%~dp0"
set "RM_HELPER_NAME=runnermesh-package.exe"
set "RM_INSTALL_ROOT=%LOCALAPPDATA%\RunnerMesh"
set "RM_MANAGE_AUTOSTART=1"

if not "%~1"=="" (
    if /I "%~1"=="--no-autostart" (
        set "RM_MANAGE_AUTOSTART=0"
    ) else (
        set "RM_INSTALL_ROOT=%~1"
    )
)
if /I "%~2"=="--no-autostart" set "RM_MANAGE_AUTOSTART=0"

echo [RunnerMesh] Standard-user uninstall

powershell.exe -NoProfile -NonInteractive -Command ^
  "$ErrorActionPreference = 'Stop';" ^
  "$dist = $env:RM_DIST_DIR;" ^
  "$helperName = $env:RM_HELPER_NAME;" ^
  "$installRoot = [System.IO.Path]::GetFullPath($env:RM_INSTALL_ROOT);" ^
  "Write-Host ('[RunnerMesh] Target install root: ' + $installRoot);" ^
  "$manageAutostart = ($env:RM_MANAGE_AUTOSTART -eq '1');" ^
  "function Get-ExactSha256([string]$filePath) {" ^
  "  $sha = [System.Security.Cryptography.SHA256]::Create();" ^
  "  try {" ^
  "    $stream = [System.IO.File]::OpenRead($filePath);" ^
  "    try { return ([System.BitConverter]::ToString($sha.ComputeHash($stream))).Replace('-', '').ToLowerInvariant() }" ^
  "    finally { $stream.Dispose() }" ^
  "  } finally { $sha.Dispose() }" ^
  "};" ^
  "$sumsPath = Join-Path $dist 'SHA256SUMS';" ^
  "if (-not (Test-Path -LiteralPath $sumsPath -PathType Leaf)) { throw 'Missing SHA256SUMS next to Uninstall.cmd' }" ^
  "$expected = @{};" ^
  "foreach ($line in [System.IO.File]::ReadAllLines($sumsPath)) {" ^
  "  if ([string]::IsNullOrWhiteSpace($line)) { continue }" ^
  "  if ($line -notmatch '^([0-9a-f]{64})  (.+)$') { throw ('Malformed SHA256SUMS line: ' + $line) }" ^
  "  $expected[$Matches[2].Trim()] = $Matches[1];" ^
  "}" ^
  "if (-not $expected.ContainsKey($helperName)) { throw ('SHA256SUMS does not list ' + $helperName) }" ^
  "$helper = Join-Path $dist $helperName;" ^
  "if (-not (Test-Path -LiteralPath $helper -PathType Leaf)) { throw ('Missing required helper: ' + $helperName) }" ^
  "$actual = Get-ExactSha256 $helper;" ^
  "if ($actual -cne $expected[$helperName]) { throw ('SHA-256 mismatch for ' + $helperName) }" ^
  "Write-Host '[RunnerMesh] Verified SHA-256 for runnermesh-package.exe.';" ^
  "if (Test-Path -LiteralPath $installRoot -PathType Container) {" ^
  "  $stopRaw = (& $helper stop-after-drain $installRoot) -join [Environment]::NewLine;" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package stop-after-drain failed (no process was force-killed)' }" ^
  "  $stopJson = $stopRaw | ConvertFrom-Json;" ^
  "  if ($null -eq $stopJson -or (-not ($stopJson.result -is [string])) -or (-not ($stopJson.exited -is [bool]))) {" ^
  "    throw ('Malformed stop-after-drain JSON: ' + $stopRaw);" ^
  "  }" ^
  "  Write-Host ('[RunnerMesh] Drain/stop status: ' + $stopRaw);" ^
  "  if ($stopJson.exited -eq $false) {" ^
  "    if ($stopJson.result -cne 'stop-after-drain-accepted') {" ^
  "      throw ('Unexpected non-exited stop-after-drain JSON: ' + $stopRaw);" ^
  "    }" ^
  "    Write-Host '[RunnerMesh] Agent is still draining an active Runner job and has not exited yet. Uninstall aborted safely without deleting files or killing Workers.';" ^
  "    exit 3;" ^
  "  }" ^
  "  if ($stopJson.result -cne 'stopped' -and $stopJson.result -cne 'not-running') {" ^
  "    throw ('Contradictory stop-after-drain JSON result: ' + $stopRaw);" ^
  "  }" ^
  "}" ^
  "if ($manageAutostart) {" ^
  "  $autoOut = (& $helper autostart disable $installRoot) -join '';" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package autostart disable failed' }" ^
  "  Write-Host ('[RunnerMesh] Startup cleanup: ' + $autoOut);" ^
  "}" ^
  "$hasLedger = Test-Path -LiteralPath (Join-Path $installRoot '.runnermesh-installation.json') -PathType Leaf;" ^
  "$hasUninstallTx = Test-Path -LiteralPath (Join-Path $installRoot 'state\uninstall-transaction.json') -PathType Leaf;" ^
  "if ($hasLedger -and (-not $hasUninstallTx)) {" ^
  "  $trayOut = (& $helper desktop-tray disable $installRoot) -join '';" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package desktop-tray disable failed' }" ^
  "  Write-Host ('[RunnerMesh] Desktop tray cleanup: ' + $trayOut);" ^
  "}" ^
  "$uninstOut = (& $helper uninstall $installRoot) -join '';" ^
  "if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package uninstall failed' }" ^
  "Write-Host ('[RunnerMesh] Uninstalled cleanly: ' + $uninstOut);"

exit /b %ERRORLEVEL%
