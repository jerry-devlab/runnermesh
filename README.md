# RunnerMesh

**Put spare Windows workstation capacity to work on GitHub Actions while keeping the person at the keyboard in control.**

English · [简体中文](README.zh-CN.md)

[Pre-release downloads](https://github.com/jerry-devlab/runnermesh/releases/tag/v0.2.0-rc.2) · [Quick start](#quick-start) · [Project roadmap](docs/roadmap.md) · [Execution ledger](goals/RM-V0_1-EXECUTION-STATUS.md) · [MIT License](LICENSE)

RunnerMesh manages when official GitHub Actions self-hosted runners on a Windows workstation can accept work. The local Windows Agent owns policy and admission decisions; the Desktop app, Tray, and CLI observe `AgentSnapshot` and send typed commands over a local Named Pipe. GitHub Actions continues to schedule jobs and store logs and artifacts.

## Current status (single consolidated `main`)

RunnerMesh has consolidated its Local Runner Manager (LRM) product line onto `main` as the single active development track. Standalone `v0.1` release pursuit is retired, while all v0.1 safety contracts (`runnermesh-admit`, two-phase withdrawal, non-destructive Worker preservation, immutable versioned installs) and historical H1 qualification evidence are preserved.

| Capability / Version | Status | Notes |
| --- | --- | --- |
| Core Agent, CLI, Named Pipe IPC, Activity Probes & Auto Lite | **Implemented & CI-tested** | Preserved v0.1 foundation with H1 live admission qualification evidence |
| Local Runner Manager (LRM) multi-runner discovery, registry, per-runner observation & managed admission (rc.5 foundation, rc.7 on `main`) | **Implemented & CI-tested** | Includes isolated mixed-identity observation, honest multi-runner drain, and Windows UTF-16LE credential compatibility; Owner-reported rc.7 scoped live enrollment, route, withdrawal and natural completion; global drain remains fail-closed when observation is incomplete |
| Paired Windows Desktop (Svelte + Tauri) & unified single-tray packaging (`0.3.0-rc.1` on `main`, `0.2.0-rc.7` live-tested baseline) | **Implemented & CI-tested** | Packaged with `runnermesh-package.exe` (`Install.cmd` / `Uninstall.cmd` / `Launch-Desktop.cmd`); isolated upgrade/rollback verified; Owner-reported rc.7 live activation, autostart and single tray/IPC passed (`0.3.0-rc.1` live activation pending Owner gate) |
| Public GitHub Pre-release (`v0.2.0-rc.2`) | **Published pre-release** | Historical LRM pre-release without Desktop UI; superseded in source by `0.3.0-rc.1` on `main` |
| Cross-controller Runner handoff (D1) | **Deferred** | Preserved on branch `feat/lrm-d1-runner-handoff` for future re-scoping; excluded from `0.2.0-rc.5`–`0.3.0-rc.1` |
| Windows native resource control (v0.2-B: Job Objects, CPU rate, priority, EcoQoS, memory monitoring — `0.2.0-rc.7` hardened, `Battery` profile added in `0.3.0-rc.1`) | **Implemented & isolated-measured** | Real CPU hard-cap measurement, mode switching, cap release, observe-only opt-in default, strictly read-only disabled state, honest child-failure degradation, child-tree inheritance, nested Job, PID-reuse refusal, Agent-restart survival, and Desktop Resource Policy UI verified in isolated tests; Owner-reported live Work 50% Job readback and natural completion; live Gaming readback and active-disable restoration capture remain **unproven** |
| Intelligent local policy (v0.3 — `0.3.0-rc.1` on `main`) | **Implemented & CI/isolated-tested** | Opt-in Enhanced Auto (defaulting to legacy Auto Lite), privacy-safe read-only signals (idle, same-user foreground basename, Steam `RunningAppID`, exact non-Steam app rules, AC/battery, session lock & sleep/resume freshness), deterministic hysteresis/cooldown, Desktop Auto Policy & dry-run page, non-blocking revision-aware admission sync, and sanitized `NodeSnapshot` v1 DTO. P1 pressure/GPU probes deferred; live workstation activation/dogfood pending Owner gate. [v0.3 Goal](goals/RM-V03-INTELLIGENT-LOCAL-POLICY-001.md) |
| Headless Mesh Hub + existing Desktop/CLI (v0.4-A/B), capacity coordination (v0.5) | **Planned** | Same repository; no Web Console. [Delivery plan](goals/RM-V03-V05-DELIVERY-PLAN.md) |

## Quick start

Use a Windows 10/11 x64 workstation in an ordinary standard-user session (no permanent elevation required) with one or more already-configured official GitHub Actions self-hosted runners.

- **From source (`main` / `0.3.0-rc.1` paired Desktop preview)**: see [`packaging/windows/README-FIRST-USE.md`](packaging/windows/README-FIRST-USE.md) for the paired Agent + Desktop + CLI package layout (`Install.cmd`, `Uninstall.cmd`, `Launch-Desktop.cmd`, WebView2 prerequisite, and rollback procedure).
- **Latest published GitHub pre-release (`v0.2.0-rc.2`, Agent + Tray + CLI only)**:

1. Download `runnermesh-0.2.0-rc.2-windows-x64.zip`, `runnermesh-package.exe`, and `SHA256SUMS` from the [v0.2.0-rc.2 pre-release page](https://github.com/jerry-devlab/runnermesh/releases/tag/v0.2.0-rc.2).
2. In PowerShell, verify `SHA256SUMS` for both files and run `& $helper verify $archive`:

```powershell
$zipName = 'runnermesh-0.2.0-rc.2-windows-x64.zip'
$helperName = 'runnermesh-package.exe'
$sums = Get-Content -LiteralPath '.\SHA256SUMS' -ErrorAction Stop
$hashes = @{}
foreach ($name in @($zipName, $helperName)) {
    $pattern = '^[0-9a-f]{64}\s+\*?' + [regex]::Escape($name) + '$'
    $entries = @($sums | Where-Object { $_ -match $pattern })
    if ($entries.Count -ne 1) { throw "Missing or ambiguous checksum for $name" }
    $hashes[$name] = ($entries[0] -split '\s+', 2)[0]
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $name -ErrorAction Stop).Hash
    if ($actual -ine $hashes[$name]) { throw "SHA-256 mismatch for $name" }
}
$archive = (Resolve-Path -LiteralPath $zipName).Path
$helper = (Resolve-Path -LiteralPath $helperName).Path
& $helper verify $archive
if ($LASTEXITCODE -ne 0) { throw 'Package verification failed' }
```

3. Install into `%LOCALAPPDATA%\RunnerMesh`, enable current-user login startup, and start the installed Agent. For an existing installation, review the [activation and recovery model](docs/windows-workstation.md#autostart-and-recovery) first.

```powershell
$root = Join-Path $env:LOCALAPPDATA 'RunnerMesh'
$stage = Join-Path $env:TEMP ('runnermesh-stage-' + [guid]::NewGuid().ToString('N'))
& $helper install $archive $hashes[$zipName] $stage $root
if ($LASTEXITCODE -ne 0) { throw 'Installation failed' }

& $helper autostart enable $root
if ($LASTEXITCODE -ne 0) { throw 'Autostart setup failed' }
Start-Process -FilePath (Join-Path $root 'bin\runnermesh-agent.exe')
```

4. Confirm the active build using the installed CLI:

```powershell
$cli = Join-Path $root 'versions\0.2.0-rc.2\runnermesh.exe'
& $cli status --json
```

Runner control requires separately configured, authorized runners. Never paste PAT values into RunnerMesh config or UI; managed admission stores only an opaque Windows Credential Manager target name. See the [Windows workstation guide](docs/windows-workstation.md) and [GitHub integration guide](docs/github-integration.md).

## How RunnerMesh works

- **Human first.** Foreground work has priority. Manual policy overrides automatic sensing, and Zen provides a human-exclusive override. When safety evidence is uncertain, admission refuses new CI work.
- **Graceful drain.** RunnerMesh withdraws new capacity while active work finishes naturally. `DRAINED` requires the selector to be absent and no exact bound Worker to be active. RunnerMesh never force-kills active `Runner.Worker` processes.
- **GitHub Actions native.** Jobs use ordinary workflows. GitHub owns queueing, assignment, the official runner protocol, logs, checks, and artifacts.
- **Local, scoped control.** One Agent controls each user profile, and each execution identity owns its active work root. Cross-identity Windows Service runners that cannot be safely mutated from a standard-user session fail closed or degrade to observation.

Jobs intended for RunnerMesh-managed capacity include the canonical reserved selector alongside normal self-hosted platform labels:

```yaml
runs-on:
  - self-hosted
  - Windows
  - X64
  - runnermesh-admit
```

RunnerMesh adds or removes `runnermesh-admit` only on its exact bound runner. See the [architecture](docs/architecture.md), [GitHub integration](docs/github-integration.md), and [threat model](docs/threat-model.md).

## Development and roadmap

The public [product roadmap](docs/roadmap.md) tracks upcoming milestones (with v0.3 Intelligent Local Policy `0.3.0-rc.1` source candidate on `main` and v0.4 Headless Mesh Hub planned next). The [execution ledger](goals/RM-V0_1-EXECUTION-STATUS.md) records historical v0.1 evidence and consolidated LRM qualification state.

```powershell
cargo check
cargo test
```

For the Windows Desktop frontend (`desktop/`):

```powershell
Set-Location desktop
npm ci
npm run build
```

GitHub-hosted CI validates public contributions. See [CONTRIBUTING.md](CONTRIBUTING.md) for the development workflow.

## License

RunnerMesh is available under the [MIT License](LICENSE).
