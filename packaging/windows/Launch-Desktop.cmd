@echo off
setlocal EnableExtensions

set "RM_DIST_DIR=%~dp0"
set "RM_HELPER_NAME=runnermesh-package.exe"
set "RM_INSTALL_ROOT=%LOCALAPPDATA%\RunnerMesh"
if not "%~1"=="" set "RM_INSTALL_ROOT=%~1"
set "RM_EXTRA_ARG1=%~2"
set "RM_EXTRA_ARG2=%~3"

powershell.exe -NoProfile -NonInteractive -Command ^
  "$ErrorActionPreference = 'Stop';" ^
  "$dist = $env:RM_DIST_DIR;" ^
  "$helperName = $env:RM_HELPER_NAME;" ^
  "$installRoot = [System.IO.Path]::GetFullPath($env:RM_INSTALL_ROOT);" ^
  "$helper = Join-Path $dist $helperName;" ^
  "if (-not (Test-Path -LiteralPath $helper -PathType Leaf)) { throw ('Missing required verification helper: ' + $helper) }" ^
  "$sumsPath = Join-Path $dist 'SHA256SUMS';" ^
  "if (-not (Test-Path -LiteralPath $sumsPath -PathType Leaf)) { throw 'Missing SHA256SUMS next to Launch-Desktop.cmd' }" ^
  "$expected = @{};" ^
  "foreach ($line in [System.IO.File]::ReadAllLines($sumsPath)) {" ^
  "  if ([string]::IsNullOrWhiteSpace($line)) { continue }" ^
  "  if ($line -notmatch '^([0-9a-f]{64})  (.+)$') { throw ('Malformed SHA256SUMS line: ' + $line) }" ^
  "  $expected[$Matches[2].Trim()] = $Matches[1];" ^
  "}" ^
  "if (-not $expected.ContainsKey($helperName)) { throw ('SHA256SUMS does not list ' + $helperName) }" ^
  "$sha = [System.Security.Cryptography.SHA256]::Create();" ^
  "try {" ^
  "  $stream = [System.IO.File]::OpenRead($helper);" ^
  "  try { $actual = ([System.BitConverter]::ToString($sha.ComputeHash($stream))).Replace('-', '').ToLowerInvariant() }" ^
  "  finally { $stream.Dispose() }" ^
  "} finally { $sha.Dispose() }" ^
  "if ($actual -cne $expected[$helperName]) { throw ('SHA-256 mismatch for ' + $helperName) }" ^
  "$verifyRaw = (& $helper verify-desktop $installRoot) -join [Environment]::NewLine;" ^
  "if ($LASTEXITCODE -ne 0) {" ^
  "  throw ('Desktop installation verification failed for ' + $installRoot + ': ' + $verifyRaw);" ^
  "}" ^
  "$verifyJson = $verifyRaw | ConvertFrom-Json;" ^
  "if ($null -eq $verifyJson -or (-not ($verifyJson.result -is [string])) -or ($verifyJson.result -cne 'verified-desktop')) {" ^
  "  throw ('Malformed verify-desktop JSON for ' + $installRoot + ': ' + $verifyRaw);" ^
  "}" ^
  "$desktopExe = Join-Path $installRoot 'bin\runnermesh-desktop.exe';" ^
  "$argsList = @();" ^
  "if (-not [string]::IsNullOrEmpty($env:RM_EXTRA_ARG1)) { $argsList += $env:RM_EXTRA_ARG1 }" ^
  "if (-not [string]::IsNullOrEmpty($env:RM_EXTRA_ARG2)) { $argsList += $env:RM_EXTRA_ARG2 }" ^
  "if ($argsList.Count -gt 0) { Start-Process -FilePath $desktopExe -ArgumentList $argsList } else { Start-Process -FilePath $desktopExe }"

exit /b %ERRORLEVEL%
