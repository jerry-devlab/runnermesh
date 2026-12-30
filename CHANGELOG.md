# Changelog

All notable milestones of RunnerMesh are documented here. Qualification states explicitly distinguish `SOURCE_CI_PASS` (source, CI, and isolated verification) from Owner-authorized live workstation/Hub verification.

---

## `v1.6.0` — Runner topology and background efficiency

- The Windows overview now shows local Agent data and read-only Hub reports. Search nodes and runners, trace connections, and page through larger fleets without losing access to local controls.
- Runner activity and admission labels are displayed separately. Stale, revoked, or mismatched reports cannot establish a live connection.
- Path highlights run on selection or replay. The desktop checks native window visibility and minimization to pause overview refreshes and animations in the background.

## `v1.5.1` — Clear Domain Terminology Restoration with Preserved Holographic Motion (`SOURCE_CI_PASS`)

- **Plain, Self-Explanatory Domain Terminology Across Desktop & Tray (`desktop/src/App.svelte`, `TitleBar.svelte`, `Overview.svelte`, `Tray.svelte`, `WorkflowPanel.svelte`, `MeshPanel.svelte`, `AutoPolicyPanel.svelte`, `ResourcePolicyPanel.svelte`)**: Restored straightforward, immediately understandable RunnerMesh domain labels (e.g., `概览` / `本机 Runner` / `网格观测` / `自动策略` / `资源策略` / `工作流安全` / `连接与设置`, plain Agent/Zen/mode status descriptions, and localized Chinese quick-mode Tray buttons `自动 / 工作 / 游戏 / Zen 静默`) in place of opaque game-lore metaphors, while preserving 100% of the `v1.5.0` animations (`ChiralField.svelte` 60fps canvas, `gsap` choreography & scramble decoding, inverted sweep bars, press-and-hold `HoldButton`, procedural Web Audio SFX, radial ring gauges, and 4×4 supersampled tray icon).

## `v1.5.0` — Cuff-Link Volumetric Hologram Desktop & Tray Overhaul (`SOURCE_CI_PASS`, single-workstation + Hub live-upgraded)

- **Diegetic 60fps Chiral Hologram Field & Odradek Scanner (`desktop/src/ChiralField.svelte`)**: Replaced flat SaaS cards with a layered Volumetric Hologram projection featuring a 3D perspective topographic chiral point-cloud terrain, multi-filament entangled sinusoidal Chiral Strands with travelling radial-gradient photon packets reactive to live Agent state (`normal` ice-cyan, `busy` porter-gold, `cooling`/`draining` amber shelter, `severed` Zen/offline), and an articulated 5-flap counter-rotating mechanical Odradek scanner with shockwave pulses — pausing `requestAnimationFrame` automatically when `document.hidden` (`0.0%` background CPU) or `prefers-reduced-motion: reduce`.
- **GSAP Timeline Choreography, Inverted Sweep Bars & Hold-to-Engage Triggers (`desktop/src/cuffMotion.ts`, `HoldButton.svelte`, `cuffAudio.ts`)**: Added `gsap` 4-stage holographic materialization timelines (laser hairline shoot, optical shutter lock-in, panel glide, vertical hanging chiral strands), alphanumeric scramble telemetry decoding, Death Stranding solid-fill inverted selection sweep bars, angled press-and-hold Bridges charge triggers (with full keyboard `Enter`/`Space` accessibility), and an opt-in zero-asset Web Audio API procedural Cuff-Link UI synthesizer.
- **Streamlined 7-Sector Tactical Architecture, Progressive Drawers & Strict CSP Cleanliness (`desktop/src/App.svelte`, `TitleBar.svelte`, `Overview.svelte`, `MeshPanel.svelte`, `AutoPolicyPanel.svelte`)**: Consolidated 10 flat tabs into 7 grouped Bridges sectors (`SEC.A // TACTICAL` & `SEC.B // PROTOCOL`) with instant sub-tabs and collapsible configuration/protocol drawers (cutting permanent screen prose by >65%), added an interactive Overview Chiral Strand SVG topology & radial quota/load ring gauges, restored the Bridges Rangefinder TitleBar with live Zen/SFX controls, and eliminated 100% of static inline `style="..."` attributes for strict `style-src 'self'` CSP compliance.
- **Cuff-Link Wrist Tray Terminal & 4× Supersampled Anti-Aliased Tray Icon (`desktop/src/Tray.svelte`, `desktop/src-tauri/src/tray.rs`)**: Upgraded the Windows tray popup with direct 1-click `AUTO / WORK / GAME / ZEN` Cuff-Link controls and replaced the blocky raster tray icon with a 4×4 supersampled anti-aliased segmented Cuff-Link ring + hanging strand icon.

## `v1.4.0` — Persistent 7-Day Budget Ledger, Desktop Workflow Security Studio, Hub Redacted Webhook Alerts & Release Automation (`SOURCE_CI_PASS`, single-workstation + Hub live-upgraded)

- **Persistent 7-Day Local Contribution & Protection Ledger (`src/budget_ledger.rs`, `src/budget_guard.rs`, `src/agent.rs`)**: Persists integer `day_key` CI minutes and protection/cooldown/exhaustion counters atomically (`budget-ledger.json`, refusing symlinks and Windows NTFS junctions, `0600` on Unix) so Agent restarts preserve today's cumulative budget usage and enrich `LocalInsightsSummary` (`total_7d_ci_secs` & `daily_history`).
- **Desktop Workflow Security Studio & Lightweight Inline SVG Trend Charts (`desktop/src/WorkflowPanel.svelte`, `Overview.svelte`, `MeshPanel.svelte`)**: Added a dedicated bilingual Desktop page for offline `workflow audit --fix-hint` scanning and `workflow init` template scaffolding (refusing writes in sandbox mode), inline zero-dependency SVG 7-day CI contribution bars and 24h/7d fleet ratio bars, plus non-destructive budget exhaustion / thermal cooldown alert banners.
- **Hub Opt-In Redacted Outbound Webhook Alerts (`hub/src/webhook.rs`, `GET /api/v1/alerts/status`, `POST /api/v1/alerts/test`, `runnermesh mesh alerts`)**: Added disabled-by-default outbound webhook alerts (`NODE_OFFLINE`, `WARM_DEFICIT`, `COMMAND_FAILED`, `TEST`) with strict HTTPS off-loopback & cloud-metadata/link-local SSRF blocking (static and post-DNS), per-event cooldown deduplication, optional `0600`-file HMAC-SHA256 signing (`X-RunnerMesh-Signature-256`), and strictly redacted zero-PII payloads.
- **Single-Source Version Gate, CycloneDX 1.5 SBOM & Manual 6-Platform Release Assembler (`tools/quality/version_sync_check.py`, `tools/release/generate_sbom.py`, `.github/workflows/release-assemble.yml`)**: Wired `version_sync_check.py` into `Fast Gate`, added deterministic stdlib CycloneDX 1.5 SBOM generation across Rust + npm lockfiles, and added a manual `workflow_dispatch` 6-platform release assembler (creating optional Draft Releases only).

## `v1.3.0` — `workflow init`, Standard-User Runner Setup Scaffold & Local/Fleet Insights (`SOURCE_CI_PASS`, single-workstation + Hub live-upgraded)

- **Offline Workflow Scaffolding & Concrete Audit Patch Hints (`src/workflow_audit.rs`, `runnermesh workflow init`, `runnermesh workflow audit --fix-hint`)**: Added `workflow init [--preset oss-dual-track|demand-bridge|all] [--output-dir <dir>] [--force] [--json]` generating zero-finding OSS dual-track CI and zero-PAT demand-signal bridge workflows (refusing symlinks and preserving existing files by default), plus concrete YAML `fix_hint` patch snippets for `RM-WF-001..005`.
- **Standard-User Runner Directory Preflight & Reversible Setup Scaffold (`src/runner_setup.rs`, `runnermesh runners setup`, Desktop Runners UI)**: Added zero-UAC, zero-service-mutation, zero-PAT preflight & directory scaffolder (dry-run by default; `--apply` creates isolated `_work/`, reversible `SETUP-INSTRUCTIONS.txt`, and non-elevated user-session launcher script; optional `--runner-archive` requires exact 64-hex `--expected-sha256` with zip-slip/symlink refusal; refuses existing `.runner`/`.credentials`, symlinks, and OS system directories).
- **Local & Fleet Capacity Insights (`src/insights.rs`, `runnermesh insights`, Hub `GET /api/v1/insights`, `runnermesh mesh insights`, Desktop Overview & Mesh UI)**: Added privacy-safe local daily CI budget/protection insights (`AgentCommand::GetLocalInsights`) and authenticated redacted Hub 24h/7d capacity & coordination rollups (`viewer-read` / `manager-control` Bearer auth, zero hostnames/node IDs/paths/secrets, zero schema migration).
- **Published `v1.2.1` 6-Platform Catalog & Package Manager Sync**: Stamped exact verified `v1.2.1` SHA-256s into `packaging/channel/stable.json` (all 6 platforms including `aarch64-apple-darwin`), `packaging/winget/`, `packaging/scoop/runnermesh.json`, and updated `README.md` / `README.zh-CN.md` AI Agent install prompts (adding macOS Apple Silicon).

## `v1.2.1` — Full 6-Platform Official Release (`macos-workstation` Protocol Allowlist, `vm_stat` Cache & GitHub Release)

- **macOS Apple Silicon Mesh Protocol, Hub `/metrics` & Tick Latency Completion**: Added `"macos-workstation"` to `MeshHostSummary::validate()` in `crates/protocol` and `sanitize_environment_label()` in `hub/src/db.rs`, added 2-second caching to macOS `/usr/bin/vm_stat` sampling in `src/host_metrics.rs`, and published official 6-platform GitHub Release `v1.2.1` (`2c5b791b`, 16 verified assets including `runnermesh-node-1.2.1-macos-arm64.tar.gz`).

## `v1.2.0` — User-Session Runner Onboarding, macOS Apple Silicon Node & Package Manager Manifests (`SOURCE_CI_PASS`)

- **Clean User-Session Runner Guided Onboarding & Preflight (`src/runner_onboarding.rs`, `runnermesh runners onboarding`, Desktop Runners UI)**: Strictly read-only preflight analyzer classifying `READY_USER_SESSION` / `NEEDS_USER_SESSION_RUNNER` / `EXTERNAL_SERVICE_OBSERVE_ONLY` / `MIXED_OBSERVE_ONLY_AND_MANAGED` and generating OS-tailored, reversible, zero-PAT setup steps for adding standard user-session runners without touching existing Windows Services.
- **macOS Apple Silicon (`aarch64-apple-darwin`) Headless Node (`macos-workstation`, `packaging/macos-node/`, `macos-latest` CI)**: Enabled headless `runnermesh-agent` + `runnermesh` CLI on macOS ARM64 with `getpeereid()` UDS auth, pure-Rust `rustls` HTTPS (zero OpenSSL linkage), `0700`/`0600` credential store, read-only `getloadavg`/`sysctl`/`vm_stat`/`pmset`/`ps` observers, non-destructive POSIX `nice`/`setpriority` coexistence (honestly reporting OS hard CPU quotas as `UNSUPPORTED`), LaunchAgent plist template, and a native `macos-latest` CI build/smoke/packaging job (`runnermesh-node-1.2.0-macos-arm64.tar.gz` + `SHA256SUMS` + provenance).
- **WinGet & Scoop Package Manager Distribution (`packaging/winget/`, `packaging/scoop/runnermesh.json`)**: Added WinGet 1.6.0 manifests, Scoop bucket manifest (stamped with verified published `v1.0.0` SHA-256 and honest unsigned SmartScreen notice), and `generate-winget.ps1` release manifest generator.

## `v1.1.0` — Supply Budget & Thermal Cooldown, Offline `workflow audit`, Official Templates & Monitoring Pack (`SOURCE_CI_PASS`)

- **Opt-In Local Supply Budget & Thermal Cooldown (`src/budget_guard.rs`, Desktop Auto Policy UI & `runnermesh budget`)**: Added deterministic daily CI minutes budget (`daily_ci_minutes_budget`) and continuous busy thermal cooldown (`max_continuous_busy_minutes` + `cooldown_minutes`) with local calendar-day rollover. Withdraws `runnermesh-admit` non-destructively (never kills active Workers) and preserves strict `HardSafety > Zen > Manual (ForceCI) > Auto` precedence.
- **Offline GitHub Actions Workflow Security & Flood Auditor (`src/workflow_audit.rs`, `runnermesh workflow audit`)**: Pure read-only static YAML scanner detecting `pull_request_target` self-hosted RCE (`RM-WF-001`), unguarded `pull_request` routing to `self-hosted`/`runnermesh-admit` (`RM-WF-002`), missing `concurrency.cancel-in-progress` (`RM-WF-003`), missing `timeout-minutes` (`RM-WF-004`), and missing `paths-ignore` (`RM-WF-005`).
- **Official OSS Dual-Track & Demand-Signal Templates**: Added `templates/workflows/oss-dual-track-ci.yml` and `templates/workflows/demand-signal-bridge.yml` (zero PAT on Hub, passing `workflow audit` cleanly).
- **Monitoring & Stable Release Channel Pack**: Added `monitoring/grafana-dashboard.json`, `monitoring/prometheus-alerts.yml`, and `packaging/channel/stable.json` validated against `src/update_check.rs`.

## `v1.0.0` — General Availability (Windows Workstation + Managed Linux Hub Live-Qualified)

Promotes the verified `1.0.0-rc.1` baseline (`99286e82181eb0139133747bad7587e5146b7a6d`, PR #96, main CI `51663366119`) to official stable release `v1.0.0` (`channel=stable`) following Owner-authorized live qualification:

- **Live Managed Linux Hub Qualification (`PASS`)**: Upgraded live managed Linux x64 Headless Hub (`0.5.0-rc.1 → 1.0.0-rc.1`) with verified online SQLite backup, lossless `v3 -> v4` migration (`integrity_check=ok`, zero history/credential loss), live HTTPS `/api/v1/health`, `/api/v1/version`, `/api/v1/coordination/status`, strict `401` on unauthenticated `GET /api/v1/metrics`, and authenticated redacted Prometheus scrape (`200`, zero PII/secrets).
- **Live Windows Workstation Qualification (`PASS`)**: Upgraded live Windows x64 workstation (`0.5.0-rc.1 → 1.0.0-rc.1`) via standard-user `Install.cmd` with `SHA256SUMS` + WebView2 verification, preserved `0.5.0-rc.1` rollback slot, live actionable `doctor` remediation hints, live zero-secret atomic `host-activity-hint.json` emission, live HTTPS Mesh telemetry roundtrip with upgraded Hub, and zero disruption to existing Runner Listener/Workers.
- **Explicit Scope Boundary (Deferred)**: Live Cloud Linux Node (`linux-server`) and Windows ↔ WSL2 (`linux-wsl2`) field deployments remain `SOURCE_CI_PASS` / `LIVE_UNPROVEN` (intentionally deferred by Owner until a subsequent Linux rollout window).
- **Full 5-Target Stable Hosted Distribution Matrix**: Windows x64 Desktop paired bundle, Linux x64 & ARM64 Headless Hub, and Linux x64 & ARM64 Headless Node bundles built and provenance-verified (`channel=stable`) from exact `main`.

## `1.0.0-rc.1` — v1.0 GA Readiness & Contract Freeze (`SOURCE_CI_PASS`, promoted to `v1.0.0`)

- **Public v1.0 LTS Contract Freeze (`docs/v1.0-contracts.md`)**: Froze CLI subcommands/flags/exit codes, Local IPC (`IPC_PROTOCOL_VERSION = 2`, legacy read-only `1`), Mesh Protocol v1 (`MESH_PROTOCOL_SCHEMA_VERSION = 1`), persistent config migration (`0.2.0-rc.7` → `1.0`), and Hub SQLite migration (`v1 → v4`).
- **Golden Compatibility & Migration Test Suites**: Added `tests/v10_contract_freeze.rs` and `hub/tests/v10_migration_matrix.rs` verifying lossless migration across all historical config and SQLite schema versions plus verified online backup/restore roundtrips.
- **Actionable `doctor` Diagnostics**: Extended `DoctorCheck` (`remediation_hint`) and `HubDoctorReport` (`remediation_hints`) so every `WARN`/`FAIL`/`UNKNOWN` check emits both a stable reason code and concrete privacy-safe remediation guidance across Windows, Linux, and Hub.
- **Reproducible Overhead & Enforcement Benchmark Harness**: Added `tests/v10_overhead_and_enforcement.rs` and `docs/v1.0-benchmarks.md` measuring idle Agent tick overhead, local IPC/command responsiveness under slow simulated GitHub REST I/O, and platform resource-control capabilities.
- **Complete Bilingual Documentation**: Added `docs/v1.0-operator-guide.md`, `CHANGELOG.md`, and synchronized `README.md` / `README.zh-CN.md` with an honest platform support matrix.
- **Full 5-Artifact Hosted Matrix**: Windows x64 Desktop paired bundle, Linux x64 & ARM64 Headless Hub, and Linux x64 & ARM64 Headless Node bundles built and provenance-verified from exact `main`.

## `0.7.0-rc.1` — Demand Elasticity, Quiet Hours, Hub `/metrics`, Guided Updates & Linux ARM64 (`SOURCE_CI_PASS`)

- **Demand-Aware Warm-Target Elasticity**: Added opt-in `CoordinationPolicy` bounds (`min_warm_admitted_runners..max_warm_admitted_runners`, scale-up/down cooldown hysteresis), authenticated `POST /api/v1/coordination/demand-signal` (`manager-control` scope, zero GitHub PATs or workflow payloads on Hub), transactional SQLite `v3 -> v4` migration, automatic Hub-clock TTL expiry, and Desktop Mesh controls.
- **Quiet Hours / Off-Peak Schedule Weights**: Added `QuietHoursRule` (days of week, overnight wrap-around, UTC or fixed offset, weight multiplier, optional conservative Work profile) across local `AutoPolicyConfig`, Hub `CoordinationPolicy`, and Desktop Auto Policy editor + dry-run preview while preserving `HardSafety > Zen > Manual > Auto`.
- **Authenticated Redacted Hub Prometheus `/metrics`**: Added `GET /api/v1/metrics` (`viewer-read` / `manager-control` Bearer auth required, strictly allowlisted labels, zero PII/secrets).
- **Opt-In Release-Channel Update Checker**: Added read-only `src/update_check.rs` (default disabled, strict HTTPS off-loopback, zero redirects/credentials, strict SemVer 2.0.0 + 64-hex SHA-256 + archive safety validation), `runnermesh update check` CLI, and Desktop Settings guided upgrade card invoking `runnermesh-package.exe verify / install / activate`.
- **Linux ARM64 (`aarch64`) Cross-Builds**: Added `runnermesh-hub-*-linux-arm64.tar.gz` and `runnermesh-node-*-linux-arm64.tar.gz` CI builds with ELF AArch64 and zero-OpenSSL verification.

## `0.6.0-rc.2` — Windows ↔ WSL2 Host Bridge & P1 Attribution/GPU Perception (`SOURCE_CI_PASS`)

- **Windows ↔ WSL2 Read-Only Activity Bridge**: Added atomic zero-secret TTL `host-activity-hint.json` writer on Windows and opt-in fail-closed read-only consumer in WSL2 (`src/host_bridge.rs`, `src/linux_wsl_bridge.rs`).
- **Hub Shared-Physical-Host Coordination**: Added `parent_node_id`, `gpu_utilization_percent`, and `non_runner_cpu_percent` additive protocol fields; Hub skips/pauses admitted-idle WSL2 children on busy/offline/Zen parent hosts and Desktop groups parent-child nodes.
- **P1 Attribution-Aware Pressure & Read-Only GPU Observation**: Subtracted owned Runner Worker CPU/memory load on Windows & Linux to prevent self-CI oscillation; added read-only Windows PDH and Linux DRM GPU utilization sampling (strictly zero GPU hard caps) plus optional Linux workstation power/session probes.

## `0.6.0-rc.1` — Headless Linux Node & Desktop Supply Profile UI (`SOURCE_CI_PASS`)

- **Pure-Rust `rustls` Unix HTTPS**: Powered both `MeshHttpClient` and `GithubRestAdmissionBackend` on Unix with zero OpenSSL ABI linkage.
- **Headless Linux Node Agent (`runnermesh-agent` + `runnermesh`)**: Added `0700`/`0600` + systemd `LoadCredential` credential vault, Unix Domain Socket IPC with `SO_PEERCRED`, `flock` single-instance lock, `/proc` runner observer, delegated `cgroup v2` (`cpu.max`, `memory.current`, optional `memory.high`, `nice`; strictly zero `memory.max`), `linux-server` co-location guard, and `runnermesh-node-*-linux-x64.tar.gz` packaging.
- **Desktop Mesh Supply Profile Editor**: Added bilingual `priority_weight`, `max_admitted_runners`, `battery_contribution_allowed`, `capability_tags`, and OS/environment badge UI.

## `0.5.0-rc.1` — Dynamic Capacity Coordination (Accepted on `main`; single-host + Hub live-upgraded)

- Added opt-in `MeshNodeSupplyProfile`, deterministic Hub fleet coordinator (`hub/src/coordinator.rs`), SQLite `v2 -> v3` migration, `/api/v1/coordination/{status,policy,evaluate}` API, monotonic TTL `CoordinationHint` leases honoring `HardSafety > Zen > Manual > Auto`, and Desktop/CLI coordination controls.

## `0.4.0-rc.1` – `0.4.0-rc.4` — Headless Mesh Observation, Bounded Remote Control & GA Hardening (Accepted on `main`; single-workstation + Hub live-verified)

- Introduced monorepo portable `crates/protocol/` and standalone headless Linux `runnermesh-hub` (Axum + SQLite WAL, zero Web UI), separated hashed `rmb_`/`rmn_`/`rmv_`/`rmm_` auth scopes, native Windows OS secure credential prompt onboarding, bounded allowlisted remote commands with optimistic revision & redacted receipts, online SQLite `backup` & read-only `status`, transient IPC retry, and host CPU/memory telemetry.

## `0.3.0-rc.1` — Intelligent Local Policy (Accepted on `main`)

- Added opt-in Enhanced Auto (`IntelligentAutoEngine`), read-only workstation signals (idle, same-user foreground basename, Steam `RunningAppID`, exact non-Steam app rules, AC/battery, session lock/resume freshness), Desktop Auto Policy & dry-run simulator, non-blocking background GitHub admission sync, and sanitized `NodeSnapshot` v1 DTO.

## `0.2.0-rc.2` – `0.2.0-rc.7` — Local Runner Manager, Paired Windows Desktop & Native Windows Resource Control (Accepted on `main`; `v0.2.0-rc.2` published pre-release)

- Consolidated single-track `main` preserving all v0.1 safety contracts (`runnermesh-admit`, two-phase withdrawal, non-destructive Worker preservation, immutable versioned installs).
- Added multi-runner discovery/registry/enrollment, paired Svelte + Tauri Windows Desktop with unified single-tray ownership, and Windows Job Object CPU hard caps, process priority, EcoQoS, and soft working-set memory monitoring.
