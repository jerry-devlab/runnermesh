@echo off
setlocal EnableExtensions

set "DIST_DIR=%~dp0"
set "HELPER_NAME=runnermesh-package.exe"
set "INSTALL_ROOT=%LOCALAPPDATA%\RunnerMesh"
set "MANAGE_AUTOSTART=1"

if not "%~1"=="" (
    if /I "%~1"=="--no-autostart" (
        set "MANAGE_AUTOSTART=0"
    ) else (
        set "INSTALL_ROOT=%~1"
    )
)
if /I "%~2"=="--no-autostart" set "MANAGE_AUTOSTART=0"

echo [RunnerMesh] Standard-user uninstall
echo [RunnerMesh] Target install root: %INSTALL_ROOT%

powershell.exe -NoProfile -NonInteractive -Command ^
  "$ErrorActionPreference = 'Stop';" ^
  "$dist = '%DIST_DIR%';" ^
  "$helperName = '%HELPER_NAME%';" ^
  "$installRoot = [System.IO.Path]::GetFullPath('%INSTALL_ROOT%');" ^
  "$manageAutostart = ('%MANAGE_AUTOSTART%' -eq '1');" ^
  "" ^
  "function Get-ExactSha256([string]$filePath) {" ^
  "  $sha = [System.Security.Cryptography.SHA256]::Create();" ^
  "  try {" ^
  "    $stream = [System.IO.File]::OpenRead($filePath);" ^
  "    try { return ([System.BitConverter]::ToString($sha.ComputeHash($stream))).Replace('-', '').ToLowerInvariant() }" ^
  "    finally { $stream.Dispose() }" ^
  "  } finally { $sha.Dispose() }" ^
  "};" ^
  "$sumsPath = Join-Path $dist 'SHA256SUMS';" ^
  "if (-not (Test-Path -LiteralPath $sumsPath -PathType Leaf)) { throw 'Missing SHA256SUMS next to Uninstall.cmd'; }" ^
  "$expected = @{};" ^
  "foreach ($line in [System.IO.File]::ReadAllLines($sumsPath)) {" ^
  "  if ([string]::IsNullOrWhiteSpace($line)) { continue }" ^
  "  if ($line -notmatch '^([0-9a-f]{64})  (.+)$') { throw \"Malformed SHA256SUMS line: $line\" }" ^
  "  $expected[$Matches[2].Trim()] = $Matches[1];" ^
  "}" ^
  "if (-not $expected.ContainsKey($helperName)) { throw \"SHA256SUMS does not list $helperName\" }" ^
  "$helper = Join-Path $dist $helperName;" ^
  "if (-not (Test-Path -LiteralPath $helper -PathType Leaf)) { throw \"Missing required helper: $helperName\" }" ^
  "$actual = Get-ExactSha256 $helper;" ^
  "if ($actual -cne $expected[$helperName]) { throw \"SHA-256 mismatch for $helperName\" }" ^
  "Write-Host '[RunnerMesh] Verified SHA-256 for runnermesh-package.exe.';" ^
  "" ^
  "if (Test-Path -LiteralPath $installRoot -PathType Container) {" ^
  "  $stopOut = (& $helper stop-after-drain $installRoot) -join '';" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package stop-after-drain failed (no process was force-killed)' }" ^
  "  Write-Host \"[RunnerMesh] Drain/stop status: $stopOut\";" ^
  "}" ^
  "if ($manageAutostart) {" ^
  "  $autoOut = (& $helper autostart disable $installRoot) -join '';" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package autostart disable failed' }" ^
  "  Write-Host \"[RunnerMesh] Startup cleanup: $autoOut\";" ^
  "}" ^
  "if (Test-Path -LiteralPath $installRoot -PathType Container) {" ^
  "  $trayOut = (& $helper desktop-tray disable $installRoot) -join '';" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package desktop-tray disable failed' }" ^
  "  Write-Host \"[RunnerMesh] Desktop tray cleanup: $trayOut\";" ^
  "}" ^
  "$uninstOut = (& $helper uninstall $installRoot) -join '';" ^
  "if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package uninstall failed' }" ^
  "Write-Host \"[RunnerMesh] Uninstalled cleanly: $uninstOut\";"

exit /b %ERRORLEVEL%
