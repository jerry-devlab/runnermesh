<#
.SYNOPSIS
  Generates exact-SHA256 WinGet 1.6.0 and Scoop manifests from a verified RunnerMesh
  Windows x64 distribution archive `.sha256` file (zero network, zero mutation of release assets).
.EXAMPLE
  pwsh packaging/winget/generate-winget.ps1 `
    -Version 1.2.0 `
    -DistSha256File C:\path\to\runnermesh-desktop-1.2.0-windows-x64-dist.zip.sha256 `
    -OutputDir C:\tmp\runnermesh-manifests
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$')]
    [string]$Version,

    [Parameter(Mandatory = $true)]
    [string]$DistSha256File,

    [Parameter(Mandatory = $true)]
    [string]$OutputDir
)

$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $DistSha256File -PathType Leaf)) {
    throw "SHA-256 file not found: $DistSha256File"
}

$raw = (Get-Content -LiteralPath $DistSha256File -Raw).Trim()
if ($raw -notmatch '^([0-9a-fA-F]{64})\s+\*?([^\r\n]+)$') {
    throw "Unexpected SHA-256 file format in $DistSha256File"
}
$shaLower = $Matches[1].ToLowerInvariant()
$shaUpper = $Matches[1].ToUpperInvariant()
$expectedArchive = "runnermesh-desktop-$Version-windows-x64-dist.zip"
$listedName = $Matches[2].Trim()
if ($listedName -cne $expectedArchive) {
    throw "Archive name mismatch: expected '$expectedArchive', got '$listedName'"
}

$wingetDir = Join-Path $OutputDir 'winget'
$scoopDir = Join-Path $OutputDir 'scoop'
New-Item -ItemType Directory -Force -Path $wingetDir, $scoopDir | Out-Null

$utf8NoBom = [Text.UTF8Encoding]::new($false)
$releaseUrl = "https://github.com/jerry-devlab/runnermesh/releases/download/v$Version/$expectedArchive"
$notesUrl = "https://github.com/jerry-devlab/runnermesh/releases/tag/v$Version"

$versionYaml = @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.version.1.6.0.schema.json
PackageIdentifier: JerryDevLab.RunnerMesh
PackageVersion: $Version
DefaultLocale: en-US
ManifestType: version
ManifestVersion: 1.6.0
"@ -replace "`r`n", "`n"

$installerYaml = @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.installer.1.6.0.schema.json
PackageIdentifier: JerryDevLab.RunnerMesh
PackageVersion: $Version
InstallerLocale: en-US
InstallerType: zip
NestedInstallerType: portable
NestedInstallerFiles:
  - RelativeFilePath: Install.cmd
    PortableCommandAlias: runnermesh-install
  - RelativeFilePath: runnermesh-package.exe
    PortableCommandAlias: runnermesh-package
UpgradeBehavior: install
Installers:
  - Architecture: x64
    InstallerUrl: $releaseUrl
    InstallerSha256: $shaUpper
ManifestType: installer
ManifestVersion: 1.6.0
"@ -replace "`r`n", "`n"

$localeYaml = @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.defaultLocale.1.6.0.schema.json
PackageIdentifier: JerryDevLab.RunnerMesh
PackageVersion: $Version
PackageLocale: en-US
Publisher: JerryDevLab
PublisherUrl: https://github.com/jerry-devlab
PublisherSupportUrl: https://github.com/jerry-devlab/runnermesh/issues
PackageName: RunnerMesh
PackageUrl: https://github.com/jerry-devlab/runnermesh
License: MIT
LicenseUrl: https://github.com/jerry-devlab/runnermesh/blob/main/LICENSE
ShortDescription: Workstation-friendly GitHub Actions self-hosted runner governor and mesh controller
Description: >-
  RunnerMesh is a local-first GitHub Actions self-hosted runner governor and optional
  multi-node mesh controller. It protects interactive work and gaming with automatic
  admission withdrawal, non-destructive Windows Job Object CPU/EcoQoS throttling,
  supply budgets, and offline workflow security auditing without ever force-killing
  active CI jobs. Release binaries are currently unsigned (SmartScreen prompt expected
  until EV code signing is added); always verify SHA256SUMS against the GitHub Release.
Moniker: runnermesh
Tags:
  - github-actions
  - self-hosted-runner
  - ci-cd
  - devops
  - workstation
ReleaseNotesUrl: $notesUrl
ManifestType: defaultLocale
ManifestVersion: 1.6.0
"@ -replace "`r`n", "`n"

$scoopObj = [ordered]@{
    version = $Version
    description = 'Workstation-friendly GitHub Actions self-hosted runner governor and mesh controller (unsigned binaries; verify SHA256SUMS)'
    homepage = 'https://github.com/jerry-devlab/runnermesh'
    license = 'MIT'
    architecture = [ordered]@{
        '64bit' = [ordered]@{
            url = $releaseUrl
            hash = $shaLower
        }
    }
    bin = @(
        'Install.cmd',
        'Uninstall.cmd',
        'Launch-Desktop.cmd',
        'runnermesh-package.exe'
    )
    notes = @(
        'Run `Install.cmd` to perform a transactional user-level installation into %LOCALAPPDATA%\RunnerMesh with automatic rollback support.',
        'Binaries are currently unsigned; Windows SmartScreen may prompt until code signing is enabled.'
    )
    checkver = 'github'
    autoupdate = [ordered]@{
        architecture = [ordered]@{
            '64bit' = [ordered]@{
                url = 'https://github.com/jerry-devlab/runnermesh/releases/download/v$version/runnermesh-desktop-$version-windows-x64-dist.zip'
                hash = [ordered]@{
                    url = '$url.sha256'
                }
            }
        }
    }
}
$scoopJson = (($scoopObj | ConvertTo-Json -Depth 6) -replace "`r`n", "`n") + "`n"

[IO.File]::WriteAllText((Join-Path $wingetDir 'JerryDevLab.RunnerMesh.yaml'), "$versionYaml`n", $utf8NoBom)
[IO.File]::WriteAllText((Join-Path $wingetDir 'JerryDevLab.RunnerMesh.installer.yaml'), "$installerYaml`n", $utf8NoBom)
[IO.File]::WriteAllText((Join-Path $wingetDir 'JerryDevLab.RunnerMesh.locale.en-US.yaml'), "$localeYaml`n", $utf8NoBom)
[IO.File]::WriteAllText((Join-Path $scoopDir 'runnermesh.json'), $scoopJson, $utf8NoBom)

Write-Host "GENERATED_WINGET_AND_SCOOP_MANIFESTS=PASS VERSION=$Version SHA256=$shaLower"
