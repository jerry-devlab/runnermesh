# RunnerMesh product roadmap — v0.1 through v1.0

> **Planning roadmap, not a claim that future features are implemented.** The active [v0.6–v1.0 delivery plan](../goals/RM-V06-V10-DELIVERY-PLAN.md) and [ADR 0010 (Linux Headless Node & WSL2)](adr/0010-linux-headless-node-and-wsl2-architecture.md) govern the remaining development sequence through `v1.0.0`. The [execution ledger](../goals/RM-V0_1-EXECUTION-STATUS.md) preserves accepted evidence; the [v0.3–v0.5 delivery plan](../goals/RM-V03-V05-DELIVERY-PLAN.md) and [historical portfolio plan](../goals/RM-END-TO-END-DELIVERY-PLAN.md) remain historical references.

Planning update: **2026-12-26 (`v1.0.0` General Availability promoted from verified `1.0.0-rc.1` following Owner-authorized live Windows Workstation + Managed Linux Hub qualification; Cloud Linux Node & WSL2 live rollout deferred)**. Historical dual-track development has ended: `main` is the single product track. Standalone `v0.1.0` release publication is retired while preserving all v0.1 safety contracts (`runnermesh-admit`, two-phase withdrawal, non-destructive Worker handling, immutable versioned installs) and historical H1 qualification evidence. The detailed multi-runner design is [ADR 0005](adr/0005-local-multi-runner-lifecycle.md).

## Why these stages

RunnerMesh contributes workstation capacity to GitHub Actions while giving priority to the human owner. It does not replace GitHub's workflow scheduler, Runner protocol, CI logs, or artifacts. A workstation being online does not make it available for CI. The releases progress in four capability layers:

1. **Correct local control:** first one existing official Runner (v0.1), then independently enabled/stopped N local Runner instances (v0.2-A).
2. **Safe local resource coexistence:** Windows enforcement (v0.2-B), richer activity policy (v0.3).
3. **Distributed opted-in supply:** first Mesh (v0.4), dynamic capacity coordination (v0.5).
4. **Heterogeneous cloud/WSL2 supply & v1.0 GA:** headless Linux Cloud Server & WSL2 Node (v0.6-A), Windows ↔ WSL2 bridge & P1 attribution/GPU perception (v0.6-B), demand-aware elasticity / quiet hours / `/metrics` / ARM64 / guided updates (v0.7), contract freeze & sustained v1.0 GA qualification (v1.0).

Never use the word `FULL`, `DRAINED`, `THROTTLED`, or `Stopped` as a substitute for the exact achieved evidence specified by the active version. Managed admission requires a qualified exact GitHub selector; generic-label jobs are outside the v0.1 label-withdrawal guarantee.

## P0 and v0.1 — Single Windows workstation foundation (Retired as standalone release)

**Status: SUPERSEDED as a standalone release; contracts and evidence preserved on `main`.**

Accepted source includes the Agent Core, Named Pipe IPC, CLI, native Tray and CN/EN/theme preferences, probes and Auto Lite, exact-runner observation, dynamic native-label admission and two-phase withdrawal, H1 real qualification, and G12-G15 autostart/immutable-install/update/rollback/packaging foundations. The original G11 design was superseded by ADR 0004; the exact reserved selector is `runnermesh-admit`.

Standalone `v0.1.0` publication and the historical 160h dual-track train are retired. All v0.1 safety invariants remain authoritative on consolidated `main`.

## v0.2 — Local Runner Manager + Windows resource policy

### v0.2-A — Local Runner Manager & Windows Desktop (`0.2.0-rc.5` consolidated on `main`)

**Status: Implemented & CI-verified (rc.5 foundation, rc.7 consolidated candidate).** Owner-supplied rc.7 receipt reports successful scoped user-session Runner enrollment, managed label routing and withdrawal, natural completion and restoration; this is not a complete global drain or fleet qualification.

A single workstation may contain multiple registered official GitHub self-hosted runners. LRM gives the owner per-Runner enrollment, read-only discovery, isolated per-runner observation, managed admission configuration (`configure-admission` with opaque Windows Credential Manager key names and UTF-16LE compatibility), honest multi-runner drain, paired Svelte/Tauri Windows Desktop + single-tray packaging, and immutable upgrade/rollback.

- [x] Exact read-only inventory and explicit enrollment for service-backed and owned user-session runners; no opportunistic adoption of foreign instances.
- [x] Versioned local registry and per-runner desired/observed/achieved state preserving v0.1 safety contracts.
- [x] Paired Windows Desktop + CLI controls, CN/EN localization, and unified single-tray ownership.
- [x] Isolated per-runner mixed-identity observation and Windows UTF-16LE credential compatibility (`0.2.0-rc.5`, PR #79).
- [x] Immutable versioned packaging, safe activation deferral, and rollback verification (`0.2.0-rc.2` -> `0.2.0-rc.5` isolated tests).
- [x] Successor `0.2.0-rc.7` live activation and scoped user-session Runner admission/routing/withdrawal/natural completion, as reported by the Owner. No claim of universal live qualification.
- [ ] **Deferred (D1)**: Reversible cross-controller Runner handoff (preserved on branch `feat/lrm-d1-runner-handoff` / `src/runner_handoff.rs` for future re-scoping against `main`).

Qualification note: `v0.2.0-rc.2` remains the latest public GitHub pre-release. `0.2.0-rc.4` underwent live workstation testing that surfaced mixed-identity observation and UTF-16LE credential defects fixed in `0.2.0-rc.5`. `0.2.0-rc.5` passed hosted CI and isolated upgrade/rollback verification; that candidate was superseded by rc.7. The subsequent rc.7 live evidence is scoped as above; an inaccessible external service can still hold global drain Unknown.

### v0.2-B — Native Windows resource coexistence (`0.2.0-rc.7` hardened on `main`; supersedes `0.2.0-rc.6` candidate)

See [ADR 0007](adr/0007-windows-native-resource-control.md) and [resource-policy.md](resource-policy.md).

- [x] Exact owned Worker process-tree binding, PID-reuse verification, and Windows Job Object capability probing without elevation.
- [x] Configurable per-mode CPU hard-cap (Job Objects), process priority, EcoQoS where supported, and working-set memory monitoring with soft budget feedback (zero hard-memory OOM kills on active CI builds).
- [x] Agent restart survival (no `KILL_ON_JOB_CLOSE`), explicit `OBSERVE_ONLY` degradation for external Windows Service runners, Desktop Resource Policy UI over Named Pipe IPC, and isolated CPU-workload measurement proof.
- [x] Owner-reported scoped live `rc.4 -> rc.7` activation, single tray/IPC, restored autostart, default observe-only, actual Work 50% Job cap and natural completion after admission withdrawal. Gaming live kernel readback and active-Worker removal/restoration not captured in that single window; isolated tests support those mechanisms but live capture remains UNPROVEN. No repeat merely to complete the historical receipt.

`THROTTLED` receives an enforced meaning only when a backend actually proves it. v0.2-A/B are completed as a source-development stage with documented live limits; future real cutover or publication requires a fresh Owner gate. The rc.7 source baseline is accepted (PR #82, main `2b1e3d62d88b09cad70cd717f363df5c5de333d0`, hosted CI 50498803322). No new qualification or release occurred in this planning update.

## v0.3 — Intelligent local policy (`0.3.0-rc.1` source candidate on `main`)

Target `0.3.0-rc.1`; [executable Goal](../goals/RM-V03-INTELLIGENT-LOCAL-POLICY-001.md). **Status: P0 implemented & CI/isolated-tested; P1 pressure/GPU deferred; live workstation activation/dogfood remains unproven; one bounded [Owner-authorized activation decision](../goals/RM-V03-LIVE-ACTIVATION-001.md), safe deferral permitted.**

- [x] Normalize foreground same-user basename, user activity/idle with wrap safety, Steam `RunningAppID` / exact non-Steam custom app rules, AC/battery power, session lock/resume freshness, and explicit uncertainty (`Unknown`/`Unavailable`/`Stale`/`Disabled`). P1 attribution-aware CPU/memory pressure and read-only GPU observation explicitly deferred (`pressure-probe-deferred-p1`).
- [x] Deterministic stateful `IntelligentAutoEngine` with fast protection debounce, verified sustained idle admission, game-exit cooldown, resume re-verify window, and explicit HardSafety > Zen > manual > Auto precedence.
- [x] Keep desired/observed admission separate from resource targets/kernel readback; opt-in Enhanced Auto (`enhanced_enabled: false` default) and opt-in resource control (`enabled: false` default) with `Battery` resource profile (`30%` BelowNormal + EcoQoS) and seamless `0.2.0-rc.7` config migration.
- [x] Desktop Auto Policy page (CN/EN), dry-run simulation without live mutation, bounded redacted 100-event history, draft retention on rejection, and non-blocking revision-aware background GitHub admission coordinator keeping local IPC responsive during slow REST I/O.
- [x] Typed sanitized local `NodeSnapshot` schema v1 DTO seam, regression/isolated proof, and exact-head verified `0.3.0-rc.1` candidate; zero Hub networking or live deployment under this source Goal.

## v0.4 — First Mesh, pure headless Hub

Accepted architecture: [ADR 0008](adr/0008-headless-mesh-monorepo.md) and [v0.4-A Protocol & Threat Model](mesh-v0.4a.md).
Same repository, separate Node/Hub artifacts, shared portable protocol, a
single GUI in existing Desktop (Local/Mesh views). No Web Console.

### v0.4-A — Mesh observation (`0.4.0-rc.1` source candidate on `main`)

[Executable Goal](../goals/RM-V04A-MESH-OBSERVATION-001.md). **Status: Implemented & CI/synthetic-sandbox verified (`0.4.0-rc.1`); real Hub server deployment and live multi-device enrollment remain UNPROVEN pending separate Owner authorization.**

- [x] Fixed scoped `(scope_fingerprint, runner_id)` sync association in local `NodeSnapshot`/Desktop and introduced stable opaque `node_id` and node-scoped `rn-*` runner keys with strict privacy filtering.
- [x] Standalone headless Rust/Axum + SQLite `runnermesh-hub` (`hub/`) and portable `crates/protocol/` with explicit single-node expiring `rmb_` bootstrap provisioning, separated hashed `rmn_`/`rmv_` credentials, monotonic `(session_epoch, sequence)` replay defense, Hub-clock presence (`Online`/`Stale`/`Offline`/`Unknown`), and bounded history retention.
- [x] Opt-in non-blocking Agent outbound publisher (`mesh.enabled = false` default), strict TLS off-loopback, read-only Desktop Mesh view (working in management-only mode without a local Agent), and read-only `runnermesh mesh` CLI.
- [x] Independent Linux x64 headless Hub package (`runnermesh-hub`, hardened `systemd` unit, example config, `doctor`, SQLite backup/restore & deployment-manager contract) alongside paired Windows Node `0.4.0-rc.1`, plus synthetic multi-node loopback E2E verification.
- [ ] Real Hub server deployment and live multi-device enrollment (unproven; requires separate Owner deployment authorization).

### v0.4-A closeout — first use and managed deployment (`0.4.0-rc.2` source candidate)

[Executable Goal Train](../goals/RM-V04A-FIRST-USE-AND-DEPLOYMENT-001.md); [external lifecycle contract](../goals/RM-V04A-HUB-LIFECYCLE-HANDOFF.md). **Status: First-use onboarding, bounded offline retention, read-only `status`, online `backup`, and `SIGTERM` lifecycle hardening implemented in `0.4.0-rc.2`; real managed Hub deployment, live multi-device enrollment, and Owner Desktop acceptance remain UNPROVEN pending separate Owner admission.**

- [x] Supported first-use onboarding (`runnermesh mesh init-identity` / `register` / `viewer-setup` and Desktop native Windows OS credential prompt via `CredUIPromptForWindowsCredentialsW` writing owned `runnermesh-mesh-*` keys into Windows Generic Credential Store; zero raw tokens in WebView JS, argv, env, or logs; fail-closed post-consume cleanup; `mesh.enabled = false` default).
- [x] Aligned `30s` / `90s` / `300s` heartbeat/stale/offline and `7d` / `12,000`-row bounded retention with global offline-node expiration preserving explicit `STALE`/`OFFLINE` last-known summaries.
- [x] Linux headless Hub `SIGTERM` graceful stop with WAL checkpoint, strictly read-only `runnermesh-hub status`, and SQLite Online Backup API `runnermesh-hub backup --output <path>` with integrity verification.
- [ ] Real external deployment-manager Hub deployment, live multi-device enrollment, and Owner hands-on Desktop Mesh experience (unproven; requires explicit Owner admission; Headscale deferred). No Web UI, remote commands, or public Release.

### v0.4-B — Mesh remote management & GA hardening (`0.4.0-rc.3` accepted, `0.4.0-rc.4` hardening candidate)

See [v0.4-B Protocol & Safety Contract](mesh-v0.4b.md). **Status: Implemented, CI/loopback-verified, and single-workstation live-verified (`0.4.0-rc.3`, PR #89); `0.4.0-rc.4` adds IPC contention resilience, opt-in `--allow-observe-only-external-services` upgrade safe-point, and read-only host CPU/memory telemetry. Multi-device fleet enrollment and formal `v0.4.0` public Release remain pending separate Owner authorization.**

- [x] Per-node and separated `rmm_` manager authority (`provision-manager`), explicit local consent (`remote_control_enabled = false` default), bounded allowlisted commands with opaque ID, TTL, idempotency, optimistic `expected_policy_revision`, and redacted execution receipts; zero arbitrary shell, secrets, or forced Worker kills.
- [x] Outbound-only Agent command polling + unified Desktop/CLI remote mode, Zen, resource-control, and non-destructive admission-suspension/natural-drain controls with observed outcome audit trail; local `HardSafety > Zen > manual` precedence always wins.
- [x] Transactional SQLite `v1 -> v2` migration preserving existing viewer/node credentials, negative auth/consent/expiry/revision/idempotency/concurrency tests, and independent exact-head read-only security review.
- [x] Owner-reported managed Linux headless Hub install (`0.4.0-rc.2`), in-place upgrade (`0.4.0-rc.3`), single Windows workstation activation + Hub enrollment, and 6/6 live v0.4-B remote-control safety loop (consent-off `403`, viewer-scope rejection, optimistic `set-mode`, `local-zen-precedence` refusal, non-destructive `request-natural-drain`, audit trail & token revocation).
- [x] `0.4.0-rc.4` GA hardening: bounded transient IPC connect retry & 5s CLI timeout, opt-in `--allow-observe-only-external-services` graceful upgrade exit (preserving strict default fail-closed semantics), read-only Win32/Linux host CPU/memory telemetry in `NodeSnapshot`/`MeshHostSummary`, and Desktop viewer/manager role badge.
- [ ] Multi-device fleet enrollment and formal `v0.4.0` public Release (pending Owner authorization).

## v0.5 — Dynamic capacity coordination (`0.5.0-rc.1` accepted on `main`)

See [ADR 0009](adr/0009-v05-dynamic-capacity-coordination.md) and [v0.5 Coordination Protocol](mesh-v0.5.md). **Status: Implemented, CI/simulation/loopback-verified, and single-workstation + managed Hub live-upgraded (`0.5.0-rc.1`, PR #91, `main` `0a20cc6d5ce023906b9f59177cdac7803b1822fd`); live multi-node coordination pilot remains UNPROVEN pending multi-device enrollment and separate Owner authorization.**

- [x] Versioned `MeshNodeSupplyProfile` declarations (opt-in `coordination_enabled = false` default, per-node runner budget, battery contribution opt-in, priority weight, bounded capability tags, and local monotonic lease readback) backwards-compatible with v0.4 nodes.
- [x] Pure deterministic `hub/src/coordinator.rs` evaluator with strict Hub-clock freshness exclusion (`STALE`/`OFFLINE`/`UNKNOWN`/revoked/Zen/manual/CPU-cap/low-battery/battery/tags), active-worker preservation, weighted in-flight overshoot prevention, per-node switch cooldown, global hourly command cap, and deterministic priority ranking.
- [x] Transactional SQLite `v2 -> v3` migration (`coordination_policy` + bounded `coordination_decisions` audit log), Hub REST API (`GET /status`, `PUT /policy`, `POST /evaluate` dry-run/live), bounded background reconciliation tick (no-op when disabled), `CoordinationHint` TTL lease with strict local `HardSafety > Zen > manual > Auto` precedence (including Auto Lite `WithdrawSelector`), plus Desktop Mesh coordination controls & `runnermesh mesh coordination` CLI.
- [x] Owner-reported live managed Linux Hub upgrade (`0.4.0-rc.3 -> 0.5.0-rc.1`, lossless `v2 -> v3` migration) and single Windows workstation live upgrade (`0.5.0-rc.1`) confirming real host CPU/memory telemetry, `supply_profile`, and HTTPS `/api/v1/coordination/status` readback.
- [ ] Live multi-node coordination pilot across multiple real hosts (deferred until Owner schedules multi-device enrollment).

## v0.6 — Linux Headless Node (Cloud Server + WSL2) & Deep Perception

Accepted architecture proposal: [ADR 0010](adr/0010-linux-headless-node-and-wsl2-architecture.md) and [v0.6–v1.0 Delivery Plan](../goals/RM-V06-V10-DELIVERY-PLAN.md).

### v0.6-A — Linux Headless Node Agent & Desktop Supply Profile UI (`0.6.0-rc.1` source candidate)

Executable Goal: [RM-V06A-LINUX-HEADLESS-NODE-001](../goals/RM-V06A-LINUX-HEADLESS-NODE-001.md). **Status: Implemented & CI/isolated-tested (`SOURCE_CI_PASS`); real cloud Linux server and live WSL2 deployment remain `LIVE_UNPROVEN` pending separate Owner admission.**

- [x] Pure-Rust `rustls` HTTPS transport on Unix powering both Hub API and GitHub REST `runnermesh-admit` admission (zero OpenSSL ABI drift).
- [x] Protected `0700`/`0600` file credential store (+ systemd `LoadCredential`) and Unix Domain Socket IPC with `SO_PEERCRED` same-UID verification.
- [x] Headless Linux `runnermesh-agent` runtime (`SIGINT`/`SIGTERM`, `flock`, `/proc/stat` + `/proc/loadavg` metrics), `/proc` + `.runner` Runner observer, and delegated `cgroup v2` (`cpu.max`, `memory.current`, optional `memory.high` soft pressure, `nice`; strictly NO `memory.max` OOM hard-kill).
- [x] Cloud server (`linux-server`) co-location pressure guard protecting co-hosted services + standalone `linux-wsl2` auto-detection + Desktop Mesh `supply_profile` editor UI.
- [x] Independent `runnermesh-node-0.6.0-rc.1-linux-x64.tar.gz` package with systemd/JIT-compatible templates, SHA-256 provenance, and Ubuntu CI smoke verification.

### v0.6-B — Windows ↔ WSL2 Host Bridge & P1 Attribution/GPU Perception (`0.6.0-rc.2` source candidate)

Executable Goal: [RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001](../goals/RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001.md). **Status: Implemented & CI/isolated-tested (`SOURCE_CI_PASS`); real Windows ↔ WSL2 host/guest and live GPU/Linux workstation deployment remain `LIVE_UNPROVEN` pending separate Owner admission.**

- [x] Offline read-only Windows ↔ WSL2 `host-activity-hint.json` TTL bridge (zero secrets, zero open ports, fail-closed on staleness) so WSL2 pauses & throttles when Windows enters Work/Gaming/Zen/Battery.
- [x] Hub `parent_node_id` + `environment` shared-physical-host coordination awareness and Desktop parent-child WSL2 grouping.
- [x] P1 attribution-aware CPU/memory pressure (subtracting Runner Worker load on Windows & Linux to prevent self-CI oscillation) and read-only GPU utilization observation (strictly zero GPU hard caps).
- [x] Optional Linux workstation desktop probes (sysfs battery + session lock/idle where available, cleanly `Unavailable` on headless servers).

## v0.7 — Demand Elasticity, Quiet Hours, Hub `/metrics`, Guided Updates & ARM64 (`0.7.0-rc.1` source candidate)

Executable Goal: [RM-V07-DEMAND-ELASTICITY-AND-OPS-001](../goals/RM-V07-DEMAND-ELASTICITY-AND-OPS-001.md). **Status: Implemented & CI/isolated-tested (`SOURCE_CI_PASS`); real ARM64 deployment, live Prometheus scrape, and multi-device demand elasticity remain `LIVE_UNPROVEN` pending separate Owner admission.**

- [x] Opt-in bounded demand-aware warm-target elasticity (`min_warm`..`max_warm`, scale-up/scale-down cooldown hysteresis, redacted `POST /api/v1/coordination/demand-signal`, SQLite `v3 -> v4` migration & TTL expiry; GitHub remains sole scheduler).
- [x] Quiet Hours / Off-Peak schedule weights (`QuietHoursRule` overnight-wrap & UTC/offset evaluator for local Auto Policy & Hub coordination, Desktop editor + dry-run preview preserving `HardSafety > Zen > Manual > Auto`).
- [x] Authenticated, strictly redacted Hub Prometheus `GET /api/v1/metrics` endpoint (`viewer-read`/`manager-control` Bearer auth required; zero paths/hostnames/aliases/secrets/runner IDs).
- [x] Opt-in read-only release-channel update checker (`src/update_check.rs`, `runnermesh update check`, Desktop Settings card) verifying SHA-256 & provenance and guiding official transactional upgrades (never silent auto-update).
- [x] Linux `aarch64` (ARM64) cross-built Hub (`runnermesh-hub-0.7.0-rc.1-linux-arm64.tar.gz`) and Linux Node (`runnermesh-node-0.7.0-rc.1-linux-arm64.tar.gz`) artifacts with ELF architecture & zero-OpenSSL verification in CI.

## v1.0 — Workstation + Cloud CI Mesh GA (`v1.0.0` stable release)

Executable Goal: [RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001](../goals/RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001.md). **Status: `v1.0.0` stable promoted from verified `1.0.0-rc.1` (`99286e82181eb0139133747bad7587e5146b7a6d`, PR #96, main CI `51663366119`) after Owner-authorized live Windows Workstation + Managed Linux x64 Hub qualification (`PASS`); Cloud Linux Node (`linux-server`) & WSL2 (`linux-wsl2`) live deployments intentionally deferred (`LIVE_UNPROVEN`).**

- [x] Versioned stable public CLI/config/IPC/Mesh/SQLite v1 LTS contracts ([`docs/v1.0-contracts.md`](v1.0-contracts.md)) with golden `0.2.0-rc.7 -> 1.0` config and Hub SQLite `v1 -> v4` migration & online-backup restore matrices (`tests/v10_contract_freeze.rs`, `hub/tests/v10_migration_matrix.rs`).
- [x] Complete bilingual operator/first-run/troubleshooting manual ([`docs/v1.0-operator-guide.md`](v1.0-operator-guide.md)), actionable Windows/Linux/Hub `doctor` remediation hints, and [`CHANGELOG.md`](../CHANGELOG.md).
- [x] Reproducible idle overhead, IPC latency under slow REST I/O, and Windows Job / Linux cgroup v2 enforcement benchmark suite & report ([`docs/v1.0-benchmarks.md`](v1.0-benchmarks.md), `tests/v10_overhead_and_enforcement.rs`).
- [x] Independent end-to-end trust/privacy/security audit (`PASS`, 0 findings) and full 5-target hosted bundles (Windows x64 Desktop, Linux x64/ARM64 Hub, Linux x64/ARM64 Node).
- [x] Owner-authorized live Managed Linux x64 Hub upgrade (`0.5.0-rc.1 -> 1.0.0-rc.1`, online SQLite backup + lossless `v3 -> v4` migration + `401` unauth `/metrics` + live HTTPS `200` redacted `/metrics`), live Windows x64 Workstation upgrade (`Install.cmd` activation, preserved `0.5.0-rc.1` rollback slot, live actionable `doctor` hints, live zero-secret `host-activity-hint.json`), and formal `v1.0.0` Tag/Release publication.
- [ ] Deferred: Live Cloud Linux Node (`linux-server`) and Windows ↔ WSL2 (`linux-wsl2`) field deployments (deferred by Owner to a subsequent rollout window).

**Definition of complete:** v1.0 meets the explicitly supported platform/feature matrix (Windows x64 Workstation + Linux x64/ARM64 Cloud Server & WSL2 + Linux Headless Hub for GitHub Actions) and the evidence above.

## v1.1 & v1.2 — Friction Reduction, OSS CI Safety & macOS Apple Silicon Node (`SOURCE_CI_PASS`)

- [x] **v1.1.0**: Opt-in local Supply Budget & Thermal Cooldown (`src/budget_guard.rs`, `runnermesh budget`, Desktop UI), offline GitHub Actions static security & PR-flood auditor (`runnermesh workflow audit`), official dual-track OSS CI & demand-signal bridge workflow templates (`templates/workflows/`), Grafana/Prometheus monitoring pack (`monitoring/`), and verified release catalog (`packaging/channel/stable.json`).
- [x] **v1.2.0 / v1.2.1**: Read-only User-Session Runner Guided Onboarding (`src/runner_onboarding.rs`, `runnermesh runners onboarding`, Desktop guide), verified macOS Apple Silicon (`aarch64-apple-darwin`) headless Node (`macos-workstation`, 2s `vm_stat` cache, `packaging/macos-node/`, native `macos-latest` CI 6-artifact matrix), published 6-platform GitHub Release `v1.2.1`, and WinGet / Scoop manifests (`packaging/winget/`, `packaging/scoop/`).
- [x] **v1.3.0**: Offline `runnermesh workflow init` & `workflow audit --fix-hint`, standard-user zero-UAC `runnermesh runners setup` & Desktop reversible directory scaffold, local `runnermesh insights`, and authenticated redacted Hub `GET /api/v1/insights` (24h/7d capacity & coordination rollups) + Desktop cards (Owner-reported single-workstation + managed Hub live upgrade `PASS`).
- [x] **v1.4.0**: Atomic 7-day persisted local contribution ledger (`budget-ledger.json`), Desktop Workflow Security & Templates page + inline SVG trend charts + budget/cooldown banners, opt-in Hub redacted outbound Webhook alerts (`GET /api/v1/alerts/status`, `POST /api/v1/alerts/test`, SSRF/HTTPS/cooldown/HMAC-SHA256), `Fast Gate` single-source version-sync check, CycloneDX 1.5 SBOM generator, and manual 6-platform `release-assemble.yml` (Owner-reported single-workstation + managed Hub live upgrade `PASS`).
- [x] **v1.5.0 / v1.5.1**: Holographic Motion Desktop & Tray UI (`ChiralField.svelte` 3D point-cloud & entangled strands + rotating scanner, `gsap` 4-stage projection choreography & scramble decoder, inverted sweep bars, press-and-hold triggers, opt-in Web Audio procedural SFX, 7-section grouped navigation + progressive drawers with plain domain terminology restored in `v1.5.1`, strict zero-inline-style CSP cleanliness, radial quota/load ring gauges, and 1-click Tray mode/Zen controls + 4× supersampled anti-aliased tray icon).
- [x] **v1.6.0** — Local and Hub runner topology with bounded navigation and native window visibility checks.
- [ ] Explicitly deferred beyond `v1.5`: multi-device live coordination pilot, Cloud Linux Node & WSL2 live field rollout, D1 cross-controller handoff, Headscale/Tailscale overlay automation, untrusted public-fork ephemeral VM/container execution, macOS Desktop GUI / Apple notarization, Windows EV code signing, Web Console, and non-GitHub CI backends.

## Engineering governance and estimates

Use [AGENTS.md](../AGENTS.md), [QUALITY_GATES](../dev_governance_files/QUALITY_GATES.md), and the [active v0.6–v1.0 delivery plan](../goals/RM-V06-V10-DELIVERY-PLAN.md). One active Implementer owns each branch; independent reviewers are read-only; no simultaneous two-writer edits. Real service, runner registration, label/secret, production install/autostart, cloud server provisioning, and public release actions require explicit prepared Owner gates. Risk-selected tests and one settled candidate hosted CI replace routine repeated full-suite audits.

Current indicative active source-engineering estimates: v0.6-A 10–14 h (18 h cap), v0.6-B 8–10 h (14 h cap), v0.7 8–12 h (16 h cap), v1.0 freeze & readiness 6–10 h (14 h cap). Estimates exclude CI wall-clock wait, multi-device dogfooding, and Owner authorization gates.
