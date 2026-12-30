# RunnerMesh

**Put spare Windows workstation capacity to work on GitHub Actions while keeping the person at the keyboard in control.**

English · [简体中文](README.zh-CN.md)

[Releases (`v1.2.1`)](https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1) · [Quick start](#quick-start) · [v1.0 Operator Guide](docs/v1.0-operator-guide.md) · [v1.0 Contracts](docs/v1.0-contracts.md) · [v1.0 Benchmarks](docs/v1.0-benchmarks.md) · [Changelog](CHANGELOG.md) · [Roadmap](docs/roadmap.md) · [Execution ledger](goals/RM-V0_1-EXECUTION-STATUS.md) · [MIT License](LICENSE)

RunnerMesh manages when official GitHub Actions self-hosted runners on a Windows workstation can accept work. The local Windows Agent owns policy and admission decisions; the Desktop app, Tray, and CLI observe `AgentSnapshot` and send typed commands over a local Named Pipe. GitHub Actions continues to schedule jobs and store logs and artifacts.

## Current status (single consolidated `main`)

RunnerMesh has consolidated its Local Runner Manager (LRM) product line onto `main` as the single active development track. Standalone `v0.1` release pursuit is retired, while all v0.1 safety contracts (`runnermesh-admit`, two-phase withdrawal, non-destructive Worker preservation, immutable versioned installs) and historical H1 qualification evidence are preserved.

| Capability / Version | Status | Notes |
| --- | --- | --- |
| Core Agent, CLI, Named Pipe IPC, Activity Probes & Auto Lite | **Implemented & CI-tested** | Preserved v0.1 foundation with H1 live admission qualification evidence |
| Local Runner Manager (LRM) multi-runner discovery, registry, per-runner observation & managed admission (rc.5 foundation, rc.7 on `main`) | **Implemented & CI-tested** | Includes isolated mixed-identity observation, honest multi-runner drain, and Windows UTF-16LE credential compatibility; Owner-reported rc.7 scoped live enrollment, route, withdrawal and natural completion; global drain remains fail-closed when observation is incomplete |
| Paired Windows Desktop (Svelte + Tauri) & unified single-tray packaging (`0.4.0-rc.4` on `main`, `0.4.0-rc.3` single-workstation live-verified) | **Implemented & CI-tested** | Packaged with `runnermesh-package.exe` (`Install.cmd` / `Uninstall.cmd` / `Launch-Desktop.cmd`); isolated upgrade/rollback verified; Owner-reported single-workstation live activation, autostart, single tray/IPC, and `0.4.0-rc.3` Hub enrollment passed; `0.4.0-rc.4` adds IPC retry resilience, opt-in `--allow-observe-only-external-services` upgrade safe-point, and read-only host CPU/memory telemetry |
| Public GitHub Pre-release (`v0.2.0-rc.2`) | **Published pre-release** | Historical LRM pre-release without Desktop UI; superseded in source by `0.4.0-rc.4` on `main` |
| Cross-controller Runner handoff (D1) | **Deferred** | Preserved on branch `feat/lrm-d1-runner-handoff` for future re-scoping; excluded from `0.2.0-rc.5`–`0.4.0-rc.4` |
| Windows native resource control (v0.2-B: Job Objects, CPU rate, priority, EcoQoS, memory monitoring — `0.2.0-rc.7` hardened, `Battery` profile added in `0.3.0-rc.1`) | **Implemented & isolated-measured** | Real CPU hard-cap measurement, mode switching, cap release, observe-only opt-in default, strictly read-only disabled state, honest child-failure degradation, child-tree inheritance, nested Job, PID-reuse refusal, Agent-restart survival, and Desktop Resource Policy UI verified in isolated tests; Owner-reported live Work 50% Job readback and natural completion; live Gaming readback and active-disable restoration capture remain **unproven** |
| Intelligent local policy (v0.3 — `0.3.0-rc.1` accepted on `main`) | **Implemented & CI/isolated-tested** | Opt-in Enhanced Auto (defaulting to legacy Auto Lite), privacy-safe read-only signals (idle, same-user foreground basename, Steam `RunningAppID`, exact non-Steam app rules, AC/battery, session lock & sleep/resume freshness), deterministic hysteresis/cooldown, Desktop Auto Policy & dry-run page, non-blocking revision-aware admission sync, and sanitized `NodeSnapshot` v1 DTO. P1 pressure/GPU probes deferred; bounded live activation safely deferred at preflight (`DEFERRED_SAFE_PRECONDITION`). [v0.3 Goal](goals/RM-V03-INTELLIGENT-LOCAL-POLICY-001.md) |
| Headless Mesh Observation & First-Use Onboarding (v0.4-A — `0.4.0-rc.2` accepted on `main`) | **Implemented & CI/sandbox-verified** | Same monorepo, separate Windows Node + Linux x64 headless Hub (`runnermesh-hub`) artifacts, portable `crates/protocol`, scoped opaque runner IDs, single-node expiring bootstrap + separated hashed `rmn_`/`rmv_` tokens, owned Windows Generic Credential Store onboarding & native OS secure prompt (zero tokens in WebView/argv/env), opt-in non-blocking Agent connector (`enabled=false` default), SQLite 7d/12000-row bounded history with offline-node expiration, Hub `SIGTERM` + online `backup` + read-only `status`, read-only Desktop Mesh view (works without local Agent) & `runnermesh mesh` CLI. [v0.4-A Protocol & Threat Model](docs/mesh-v0.4a.md) · [Linux Hub Guide](packaging/linux-hub/README-HUB.md) |
| Bounded Opt-In Mesh Remote Management (v0.4-B — `0.4.0-rc.3` accepted on `main`, `0.4.0-rc.4` GA hardening candidate) | **Implemented, CI & single-workstation live-verified** | Separated `rmm_` manager-control scope (`provision-manager`), explicit per-node local `remote_control_enabled` opt-in (default `false`), outbound-only command polling + redacted receipts, bounded allowlist (`set-mode`, `set-zen`, `set-resource-control`, `suspend-admission`, `request-natural-drain`), TTL/idempotency/optimistic `expected_policy_revision`, local `HardSafety > Zen > manual` precedence, non-destructive drain (never kills active Workers), transactional SQLite `v1 -> v2` migration, and Desktop/CLI manager controls & audit trail. Owner-reported live managed Linux Hub upgrade (`0.4.0-rc.2 -> 0.4.0-rc.3`) and single-workstation live remote-control safety loop (6/6) passed; multi-device enrollment remains pending. [v0.4-B Protocol & Safety Contract](docs/mesh-v0.4b.md) |
| Dynamic capacity coordination (v0.5 — `0.5.0-rc.1` accepted on `main`) | **Implemented, CI & single-host live-upgraded** | Opt-in `MeshNodeSupplyProfile` (`coordination_enabled=false` default), pure deterministic Hub coordinator (Hub-clock freshness, cooldown, hourly rate cap, active-worker preservation, priority ranking), SQLite `v2 -> v3` migration, `/api/v1/coordination/{status,policy,evaluate}` API, monotonic TTL `CoordinationHint` lease with strict `HardSafety > Zen > manual > Auto` precedence, Desktop Mesh coordination panel & `runnermesh mesh coordination` CLI. Owner-reported single-workstation + managed Linux Hub live `0.5.0-rc.1` upgrade & HTTPS readback passed; live multi-node pilot remains **unproven**. [ADR 0009](docs/adr/0009-v05-dynamic-capacity-coordination.md) · [v0.5 Protocol](docs/mesh-v0.5.md) |
| Linux Headless Node & Desktop Supply Profile UI (v0.6-A — `0.6.0-rc.1` on `main`) | **Implemented & CI/isolated-tested (`SOURCE_CI_PASS`)** | Pure-Rust `rustls` Unix HTTPS (Hub API + GitHub REST `runnermesh-admit`, zero OpenSSL ABI), `0700`/`0600` + systemd `LoadCredential` vault, UDS + `SO_PEERCRED` IPC, headless Linux `runnermesh-agent` (`/proc/stat` + `/proc/loadavg`, `/proc` runner observer, delegated `cgroup v2` `cpu.max`/`memory.high`/`nice` without `memory.max`), `linux-server` co-location guard, Desktop Mesh `supply_profile` editor + OS badges, and `runnermesh-node-0.6.0-rc.1-linux-x64.tar.gz`. Real cloud Linux & WSL2 deployments remain `LIVE_UNPROVEN`. [ADR 0010](docs/adr/0010-linux-headless-node-and-wsl2-architecture.md) · [Linux Node Guide](packaging/linux-node/README-LINUX-NODE.md) |
| Windows ↔ WSL2 Host Bridge & P1 Attribution/GPU Perception (v0.6-B — `0.6.0-rc.2` on `main`) | **Implemented & CI/isolated-tested (`SOURCE_CI_PASS`)** | Windows atomic zero-secret TTL `host-activity-hint.json` bridge + WSL2 opt-in read-only fail-closed consumer, Hub `parent_node_id` shared-physical-host coordination & Desktop parent-child WSL2 grouping, P1 attribution-aware CPU/memory pressure (preventing self-CI oscillation), read-only Windows PDH / Linux DRM GPU observation (zero GPU hard caps), and optional Linux workstation power/session probes. Live WSL2 & GPU deployments remain `LIVE_UNPROVEN`. [v0.6-B Goal](goals/RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001.md) |
| Demand Elasticity, Quiet Hours, Hub `/metrics`, Guided Updates & ARM64 (v0.7 — `0.7.0-rc.1` on `main`) | **Implemented & CI/isolated-tested (`SOURCE_CI_PASS`)** | Opt-in bounded demand-aware warm-target elasticity (`min_warm`..`max_warm`, cooldown hysteresis, redacted `POST /api/v1/coordination/demand-signal`, SQLite `v3 -> v4`), Quiet Hours / Off-Peak schedule weights (local & Hub + Desktop editor/dry-run), authenticated redacted Prometheus `GET /api/v1/metrics`, opt-in read-only release-channel update checker & guided transactional upgrade (`runnermesh update check` + Desktop Settings card; never silent auto-update), and Linux `aarch64` (ARM64) cross-built Hub + Node bundles. Real ARM64 & multi-device demand elasticity remain `LIVE_UNPROVEN`. [v0.7 Goal](goals/RM-V07-DEMAND-ELASTICITY-AND-OPS-001.md) |
| `v1.0` General Availability (`v1.0.0` stable on `main`) | **Published GA (Windows Workstation + Managed Linux Hub live-verified; Linux Node/WSL2 `SOURCE_CI_PASS`)** | Frozen v1 LTS contracts ([`docs/v1.0-contracts.md`](docs/v1.0-contracts.md)) + golden `0.2.0-rc.7 → 1.0` config and SQLite `v1 → v4` migration & online-backup matrices, actionable Windows/Linux/Hub `doctor` remediation hints, bilingual operator/troubleshooting manual ([`docs/v1.0-operator-guide.md`](docs/v1.0-operator-guide.md)) & [`CHANGELOG.md`](CHANGELOG.md), reproducible idle/IPC/enforcement benchmarks ([`docs/v1.0-benchmarks.md`](docs/v1.0-benchmarks.md)), independent end-to-end security/privacy audit (`PASS`), Owner-authorized live Windows workstation + managed Linux x64 Hub upgrade/HTTPS/`/metrics` verification (`PASS`), and full 5-target `v1.0.0` stable hosted bundles (Windows x64 Desktop, Linux x64/ARM64 Hub, Linux x64/ARM64 Node). Live Cloud Linux Node (`linux-server`) and WSL2 (`linux-wsl2`) field deployments remain `LIVE_UNPROVEN` (deferred). [v1.0 Goal](goals/RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001.md) |
| `v1.1` Supply Budget, `workflow audit`, OSS Templates & Monitoring (`1.1.0` on `main`) | **Implemented & CI-verified (`SOURCE_CI_PASS`)** | Opt-in local daily CI minutes budget & continuous-busy thermal cooldown (`runnermesh budget` + Desktop Auto Policy UI), offline GitHub Actions static security & PR-flood scanner (`runnermesh workflow audit`), official [`templates/workflows/`](templates/workflows/) (OSS dual-track CI & zero-PAT demand-signal bridge), [`monitoring/`](monitoring/) Grafana/Prometheus pack, and [`packaging/channel/stable.json`](packaging/channel/stable.json). |
| `v1.2` User-Session Onboarding, macOS Apple Silicon Node & WinGet/Scoop (`v1.2.1` published 6-platform Release) | **Published 6-Platform Release (`v1.2.1` on GitHub Releases)** | Read-only User-Session Runner Guided Onboarding (`runnermesh runners onboarding` + Desktop Runners guide), verified **macOS Apple Silicon (`aarch64-apple-darwin`)** headless Node (`macos-workstation`, `LOCAL_PEERCRED` UDS, read-only `vm_stat` w/ 2s cache / `pmset` / `ps`, POSIX `nice`, [`packaging/macos-node/`](packaging/macos-node/), native `macos-latest` CI 6-artifact matrix), and [`packaging/winget/`](packaging/winget/) + [`packaging/scoop/runnermesh.json`](packaging/scoop/runnermesh.json) stamped to verified `v1.2.1` SHA-256 (honest unsigned SmartScreen notice). macOS live field activation remains `LIVE_UNPROVEN`. |
| `v1.3` `workflow init`, Standard-User Runner Setup & Local/Fleet Insights (`1.3.0` on `main`, live Hub & Windows workstation verified) | **Implemented, CI & single-host live-verified** | Offline `runnermesh workflow init` (dual-track OSS CI & zero-PAT demand-bridge scaffolding passing `workflow audit` cleanly) + `workflow audit --fix-hint` YAML patch snippets, standard-user zero-UAC `runnermesh runners setup` & Desktop reversible directory scaffold (dry-run default, optional SHA-256-verified `.zip` extraction, refuses existing `.runner`/symlinks/junctions/system dirs), local `runnermesh insights` + Desktop Overview card, and authenticated redacted Hub `GET /api/v1/insights` (24h/7d capacity & coordination rollups) + `runnermesh mesh insights` + Desktop Mesh Insights card. |
| `v1.4` 7-Day Budget Ledger, Desktop Workflow Studio, Hub Redacted Webhooks & Release Automation (`1.4.0` on `main`, live Hub & Windows workstation verified) | **Implemented, CI & single-host live-verified** | Atomic 7-day persisted local contribution ledger (`budget-ledger.json` surviving Agent restarts), bilingual Desktop Workflow Security & Templates page + inline zero-dependency SVG trend charts + budget/cooldown alert banners, opt-in Hub redacted outbound Webhook alerts (`NODE_OFFLINE`/`WARM_DEFICIT`/`COMMAND_FAILED` with SSRF/HTTPS/cooldown/HMAC-SHA256 guards and `/api/v1/alerts/{status,test}`), plus `Fast Gate` single-source version sync check, CycloneDX 1.5 SBOM generator, and manual 6-platform `release-assemble.yml` workflow. |
| `v1.5` Holographic Motion UI, GSAP Choreography & Quick-Switch Tray (`1.5.1` on `main`) | **Implemented & CI-verified (`SOURCE_CI_PASS`; `1.5.0` live-verified)** | Layered 60fps HiDPI `<canvas>` 3D topographic point-cloud + entangled strands + rotating scanner (`0%` CPU when hidden / reduced-motion), `gsap` 4-stage projection timelines & scramble decoding, inverted selection sweep bars, press-and-hold confirmation triggers, opt-in procedural Web Audio SFX, 7-section grouped navigation + progressive drawers with plain, self-explanatory RunnerMesh domain labels (`v1.5.1`), radial ring gauges, and 1-click Tray mode/Zen controls with a 4× supersampled anti-aliased tray icon. |
| `v1.6` Runner topology | **Implemented** | Explore local runners and read-only Hub reports, search across nodes, and trace individual paths. The overview pauses polling and animations when hidden or minimized. |

## Quick start

Use a Windows 10/11 x64 workstation in an ordinary standard-user session (no permanent administrator elevation required), or deploy the Linux x64/ARM64 Headless Hub and Headless Node bundles.

### Option 1: Guided install with an AI Agent (Recommended)

Copy and paste the prompt below into your local coding agent (`Antigravity`, `Claude Code`, `Codex`, `Cursor`, etc.). It enforces full cryptographic verification (`SHA256SUMS` + `*.provenance.json`), zero plaintext secrets, standard-user execution, and post-install `doctor` checks.

#### Windows 10/11 x64 Workstation (Agent + Desktop + CLI)

```text
Please install or upgrade RunnerMesh v1.2.1 on this Windows x64 workstation in my standard user account (do NOT request administrator/UAC elevation):

1. Preflight (read-only):
   - Check whether any `Runner.Worker` process is currently running. If an active Runner job is running, STOP and tell me instead of killing any Worker.
   - Do NOT modify any existing official GitHub Actions Runner registration, service, or work directory.
2. Download & cryptographically verify from the official GitHub Release:
   - Source: https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1
   - Download `runnermesh-desktop-1.2.1-windows-x64-dist.zip`, `SHA256SUMS`, and `runnermesh-1.2.1-windows-x64.provenance.json` into a temporary folder.
   - Verify the exact SHA-256 of `runnermesh-desktop-1.2.1-windows-x64-dist.zip` against `SHA256SUMS` and confirm `provenance.version == "1.2.1"` and `provenance.channel == "stable"`. Abort immediately on any mismatch.
3. Install / upgrade cleanly:
   - Extract `runnermesh-desktop-1.2.1-windows-x64-dist.zip` into a temporary directory.
   - If an older RunnerMesh Desktop/Agent is running, close Desktop gracefully and stop Agent via `runnermesh-package.exe stop-after-drain "%LOCALAPPDATA%\RunnerMesh"` (or `--allow-observe-only-external-services` only if no `Runner.Worker` is active). Never force-kill `Runner.Listener` or `Runner.Worker`.
   - Run `Install.cmd` as a standard user (it re-verifies internal `SHA256SUMS`, checks WebView2 Runtime, activates `%LOCALAPPDATA%\RunnerMesh\versions\1.2.1`, preserves older rollback slots, and enables single-tray mode).
4. Start & verify:
   - Start `%LOCALAPPDATA%\RunnerMesh\bin\runnermesh-agent.exe` and `%LOCALAPPDATA%\RunnerMesh\bin\runnermesh-desktop.exe --start-in-tray`.
   - Run `"%LOCALAPPDATA%\RunnerMesh\versions\1.2.1\runnermesh.exe" version`, `status`, and `doctor` and report the summary.
5. Security boundary:
   - NEVER ask me to paste a raw GitHub PAT or Mesh Hub token into chat, CLI arguments, or config files. If I later want to connect a Mesh Hub or managed admission, guide me to use the native OS credential prompt or `--bootstrap-stdin` / `--token-stdin`.
```

<details>
<summary><strong>Linux x64 / ARM64 Headless Hub prompt</strong> (click to expand)</summary>

```text
Please install or upgrade RunnerMesh Headless Hub v1.2.1 on this Linux host (detect `uname -m` for `linux-x64` or `linux-arm64`):

1. Download `runnermesh-hub-1.2.1-<arch>.tar.gz`, `SHA256SUMS`, and `runnermesh-hub-1.2.1-<arch>.provenance.json` from https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1.
2. Verify `sha256sum` against `SHA256SUMS` and confirm `version == "1.2.1"` and `channel == "stable"`. Abort on mismatch.
3. If upgrading an existing Hub, run `runnermesh-hub backup --config <config> --output <backup.db> --json` and keep a copy of the previous binary first.
4. Keep `runnermesh-hub` bound strictly to loopback (`127.0.0.1`) behind an externally managed HTTPS reverse proxy; follow `packaging/linux-hub/README-HUB.md` for systemd setup.
5. Run `runnermesh-hub doctor --config <config> --json`, confirm `GET /api/v1/health` returns `200`, and confirm unauthenticated `GET /api/v1/metrics` returns `401`.
6. Never print or persist raw admin/bootstrap/node/viewer/manager tokens in logs or chat.
```

</details>

<details>
<summary><strong>Linux x64 / ARM64 Headless Node or WSL2 prompt</strong> (click to expand)</summary>

```text
Please install RunnerMesh Headless Linux Node v1.2.1 on this Linux host or WSL2 instance (detect `uname -m` for `linux-x64` or `linux-arm64`):

1. Download `runnermesh-node-1.2.1-<arch>.tar.gz`, `SHA256SUMS`, and `runnermesh-node-1.2.1-<arch>.provenance.json` from https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1.
2. Verify `sha256sum` against `SHA256SUMS` and confirm `version == "1.2.1"` and `channel == "stable"`. Abort on mismatch.
3. Follow `packaging/linux-node/README-LINUX-NODE.md`: use a non-root user, keep credential vault permissions `0700`/`0600` (or systemd `LoadCredential`), delegate `Delegate=cpu memory`, and NEVER set `MemoryMax` or kill active `Runner.Worker` processes.
4. For WSL2 opt-in host bridge, point `wsl_host_bridge.hint_file_path` to `/mnt/c/Users/<user>/AppData/Local/RunnerMesh/state/agent/host-activity-hint.json`.
5. Run `runnermesh doctor` and `runnermesh status --json`. Never ask for raw PATs or Hub tokens in chat or CLI arguments (use `--bootstrap-stdin`).
```

</details>

<details>
<summary><strong>macOS Apple Silicon (ARM64) Headless Node prompt</strong> (click to expand)</summary>

```text
Please install RunnerMesh Headless macOS Node v1.2.1 on this Apple Silicon (`arm64`) Mac in my normal user account (do NOT use `sudo`):

1. Verify `uname -m == arm64`. Download `runnermesh-node-1.2.1-macos-arm64.tar.gz`, `SHA256SUMS`, and `runnermesh-node-1.2.1-macos-arm64.provenance.json` from https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1.
2. Verify `shasum -a 256` against `SHA256SUMS` and confirm `provenance.version == "1.2.1"` and `provenance.channel == "stable"`. Abort immediately on mismatch.
3. Follow `packaging/macos-node/README-MACOS-NODE.md`: extract into a user-owned directory, keep credential vault permissions `0700`/`0600`, optionally configure LaunchAgent (`com.runnermesh.agent.plist`), and never kill active `Runner.Worker` processes.
4. Start `runnermesh-agent --node-profile macos-workstation`, run `runnermesh doctor` and `runnermesh status --json`, and report the summary. Never ask for raw PATs or Hub tokens in chat or CLI arguments.
```

</details>

### Option 2: Manual verified install (`v1.2.1`)

1. Download `runnermesh-desktop-1.2.1-windows-x64-dist.zip` and `SHA256SUMS` from the [v1.2.1 Release page](https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1).
2. In PowerShell, verify the distribution archive SHA-256, extract, and run `Install.cmd` as a standard user:

```powershell
$dist = 'runnermesh-desktop-1.2.1-windows-x64-dist.zip'
$line = (Get-Content -LiteralPath '.\SHA256SUMS' -ErrorAction Stop) | Where-Object { $_ -match ('^[0-9a-f]{64}\s+\*?' + [regex]::Escape($dist) + '$') }
if ($line.Count -ne 1) { throw "Missing or ambiguous checksum for $dist" }
$expected = ($line -split '\s+', 2)[0]
$actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $dist -ErrorAction Stop).Hash
if ($actual -ine $expected) { throw "SHA-256 mismatch for $dist" }

Expand-Archive -LiteralPath $dist -DestinationPath '.\runnermesh-1.2.1' -Force
& '.\runnermesh-1.2.1\Install.cmd'
```

3. Start the installed Agent and Desktop, then verify health with the installed CLI:

```powershell
$root = Join-Path $env:LOCALAPPDATA 'RunnerMesh'
Start-Process -FilePath (Join-Path $root 'bin\runnermesh-agent.exe') -WindowStyle Hidden
Start-Process -FilePath (Join-Path $root 'bin\runnermesh-desktop.exe') -ArgumentList '--start-in-tray'

$cli = Join-Path $root 'versions\1.2.1\runnermesh.exe'
& $cli doctor
& $cli status --json
```

For Linux Headless Hub, Linux Headless Node, WSL2 bridge, and full operational procedures, see the [v1.0 Operator Guide](docs/v1.0-operator-guide.md), [`packaging/windows/README-FIRST-USE.md`](packaging/windows/README-FIRST-USE.md), [`packaging/linux-hub/README-HUB.md`](packaging/linux-hub/README-HUB.md), and [`packaging/linux-node/README-LINUX-NODE.md`](packaging/linux-node/README-LINUX-NODE.md).

Runner control requires separately configured, authorized runners. Never paste PAT values into RunnerMesh config or UI; managed admission stores only an opaque OS credential target name. See the [Windows workstation guide](docs/windows-workstation.md) and [GitHub integration guide](docs/github-integration.md).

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

The public [product roadmap](docs/roadmap.md) tracks completed milestones through `v1.0.0` GA (with Cloud Linux Node & WSL2 live deployments deferred to a subsequent rollout window). The [execution ledger](goals/RM-V0_1-EXECUTION-STATUS.md) records historical v0.1 evidence and consolidated LRM/Mesh qualification state.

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
