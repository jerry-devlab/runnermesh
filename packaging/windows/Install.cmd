@echo off
setlocal EnableExtensions

set "RM_DIST_DIR=%~dp0"
set "RM_VERSION=0.2.0-rc.4"
set "RM_ARCHIVE_NAME=runnermesh-%RM_VERSION%-windows-x64.zip"
set "RM_HELPER_NAME=runnermesh-package.exe"
set "RM_INSTALL_ROOT=%LOCALAPPDATA%\RunnerMesh"
set "RM_ENABLE_AUTOSTART=1"

if not "%~1"=="" (
    if /I "%~1"=="--no-autostart" (
        set "RM_ENABLE_AUTOSTART=0"
    ) else (
        set "RM_INSTALL_ROOT=%~1"
    )
)
if /I "%~2"=="--no-autostart" set "RM_ENABLE_AUTOSTART=0"

echo [RunnerMesh] Standard-user install/upgrade for %RM_VERSION%

powershell.exe -NoProfile -NonInteractive -Command ^
  "$ErrorActionPreference = 'Stop';" ^
  "$dist = $env:RM_DIST_DIR;" ^
  "$version = $env:RM_VERSION;" ^
  "$archiveName = $env:RM_ARCHIVE_NAME;" ^
  "$helperName = $env:RM_HELPER_NAME;" ^
  "$installRoot = [System.IO.Path]::GetFullPath($env:RM_INSTALL_ROOT);" ^
  "Write-Host ('[RunnerMesh] Target install root: ' + $installRoot);" ^
  "$enableAutostart = ($env:RM_ENABLE_AUTOSTART -eq '1');" ^
  "function Get-ExactSha256([string]$filePath) {" ^
  "  $sha = [System.Security.Cryptography.SHA256]::Create();" ^
  "  try {" ^
  "    $stream = [System.IO.File]::OpenRead($filePath);" ^
  "    try { return ([System.BitConverter]::ToString($sha.ComputeHash($stream))).Replace('-', '').ToLowerInvariant() }" ^
  "    finally { $stream.Dispose() }" ^
  "  } finally { $sha.Dispose() }" ^
  "};" ^
  "$sumsPath = Join-Path $dist 'SHA256SUMS';" ^
  "if (-not (Test-Path -LiteralPath $sumsPath -PathType Leaf)) { throw 'Missing SHA256SUMS next to Install.cmd' }" ^
  "$expected = @{};" ^
  "foreach ($line in [System.IO.File]::ReadAllLines($sumsPath)) {" ^
  "  if ([string]::IsNullOrWhiteSpace($line)) { continue }" ^
  "  if ($line -notmatch '^([0-9a-f]{64})  (.+)$') { throw ('Malformed SHA256SUMS line: ' + $line) }" ^
  "  $expected[$Matches[2].Trim()] = $Matches[1];" ^
  "}" ^
  "foreach ($member in @($helperName, $archiveName)) {" ^
  "  if (-not $expected.ContainsKey($member)) { throw ('SHA256SUMS does not list ' + $member) }" ^
  "  $memberPath = Join-Path $dist $member;" ^
  "  if (-not (Test-Path -LiteralPath $memberPath -PathType Leaf)) { throw ('Missing required distribution file: ' + $member) }" ^
  "  $actual = Get-ExactSha256 $memberPath;" ^
  "  if ($actual -cne $expected[$member]) { throw ('SHA-256 mismatch for ' + $member) }" ^
  "}" ^
  "Write-Host '[RunnerMesh] Verified SHA-256 for runnermesh-package.exe and paired runtime ZIP.';" ^
  "$wv2Guid = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';" ^
  "$wv2Paths = @(" ^
  "  ('HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\' + $wv2Guid)," ^
  "  ('HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\' + $wv2Guid)," ^
  "  ('HKCU:\Software\Microsoft\EdgeUpdate\Clients\' + $wv2Guid)" ^
  ");" ^
  "$wv2Version = $null;" ^
  "foreach ($regPath in $wv2Paths) {" ^
  "  if (Test-Path -LiteralPath $regPath) {" ^
  "    $pv = (Get-ItemProperty -LiteralPath $regPath -Name pv -ErrorAction SilentlyContinue).pv;" ^
  "    if ($pv -and $pv -ne '0.0.0.0') { $wv2Version = $pv; break }" ^
  "  }" ^
  "}" ^
  "if (-not $wv2Version) {" ^
  "  throw 'Microsoft Edge WebView2 Runtime was not detected. RunnerMesh Desktop requires WebView2 Runtime. Install it from Microsoft: https://developer.microsoft.com/en-us/microsoft-edge/webview2/ and re-run Install.cmd.';" ^
  "}" ^
  "Write-Host ('[RunnerMesh] Detected Microsoft Edge WebView2 Runtime ' + $wv2Version + '.');" ^
  "$helper = Join-Path $dist $helperName;" ^
  "$archive = Join-Path $dist $archiveName;" ^
  "$archiveSha = $expected[$archiveName];" ^
  "$stageDir = Join-Path $env:TEMP ('runnermesh-stage-' + [guid]::NewGuid().ToString('N'));" ^
  "try {" ^
  "  $installRaw = (& $helper install $archive $archiveSha $stageDir $installRoot) -join [Environment]::NewLine;" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package install failed' }" ^
  "  $installJson = $installRaw | ConvertFrom-Json;" ^
  "  if ($null -eq $installJson -or (-not ($installJson.result -is [string])) -or ($installJson.result -cne 'installed')) { throw ('Malformed install JSON: ' + $installRaw) }" ^
  "  Write-Host ('[RunnerMesh] Installed slot: ' + $installRaw);" ^
  "  $activateRaw = (& $helper activate $installRoot $version) -join [Environment]::NewLine;" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package activate failed' }" ^
  "  $activateJson = $activateRaw | ConvertFrom-Json;" ^
  "  if ($null -eq $activateJson -or (-not ($activateJson.result -is [string]))) { throw ('Malformed activate JSON: ' + $activateRaw) }" ^
  "  if ($activateJson.result -ceq 'deferred-for-active-job') {" ^
  "    Write-Host '[RunnerMesh] An active Runner job is currently running. Activation was safely deferred without stopping the Worker.';" ^
  "    Write-Host ('[RunnerMesh] Once idle, run: ' + [char]34 + $helper + [char]34 + ' activate ' + [char]34 + $installRoot + [char]34 + ' ' + $version);" ^
  "    exit 3;" ^
  "  }" ^
  "  if ($activateJson.result -cne 'activated' -and $activateJson.result -cne 'already-active') {" ^
  "    throw ('runnermesh-package activate did not commit: ' + $activateRaw);" ^
  "  }" ^
  "  Write-Host ('[RunnerMesh] Activated: ' + $activateRaw);" ^
  "  $trayOut = (& $helper desktop-tray enable $installRoot) -join '';" ^
  "  if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package desktop-tray enable failed' }" ^
  "  Write-Host ('[RunnerMesh] Enabled Desktop tray: ' + $trayOut);" ^
  "  if ($enableAutostart) {" ^
  "    $autoOut = (& $helper autostart enable $installRoot) -join '';" ^
  "    if ($LASTEXITCODE -ne 0) { throw 'runnermesh-package autostart enable failed' }" ^
  "    Write-Host ('[RunnerMesh] Enabled current-user startup: ' + $autoOut);" ^
  "  } else {" ^
  "    Write-Host '[RunnerMesh] Skipped current-user startup (--no-autostart).';" ^
  "  }" ^
  "  Write-Host ('[RunnerMesh] Done. Start Agent from ' + [char]34 + (Join-Path $installRoot 'bin\runnermesh-agent.exe') + [char]34 + ' and Desktop via Launch-Desktop.cmd.');" ^
  "} finally {" ^
  "  if (Test-Path -LiteralPath $stageDir) { Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue }" ^
  "}"

exit /b %ERRORLEVEL%
