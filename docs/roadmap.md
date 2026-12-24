# RunnerMesh product roadmap — v0.1 through v1.0

> **Planning roadmap, not a claim that future features are implemented.** The Owner-approved [v0.3–v0.5 delivery plan](../goals/RM-V03-V05-DELIVERY-PLAN.md) and [next first-use and managed deployment closeout](../goals/RM-V04A-FIRST-USE-AND-DEPLOYMENT-001.md) govern the next development sequence. The [execution ledger](../goals/RM-V0_1-EXECUTION-STATUS.md) preserves accepted evidence; the [historical portfolio plan](../goals/RM-END-TO-END-DELIVERY-PLAN.md) remains a reference for later versions and historical work.

Planning update: **2026-12-20 (v0.4-A source accepted; first-use and managed deployment closeout next)**. Historical dual-track development has ended: `feat/lrm-productization` (`0.2.0-rc.5` baseline) has been consolidated onto `main` as the single product track. Standalone `v0.1.0` release publication is retired while preserving all v0.1 safety contracts (`runnermesh-admit`, two-phase withdrawal, non-destructive Worker handling, immutable versioned installs) and historical H1 qualification evidence. The detailed multi-runner design is [ADR 0005](adr/0005-local-multi-runner-lifecycle.md).

## Why these stages

RunnerMesh contributes workstation capacity to GitHub Actions while giving priority to the human owner. It does not replace GitHub's workflow scheduler, Runner protocol, CI logs, or artifacts. A workstation being online does not make it available for CI. The releases progress in four capability layers:

1. **Correct local control:** first one existing official Runner (v0.1), then independently enabled/stopped N local Runner instances (v0.2-A).
2. **Safe local resource coexistence:** Windows enforcement (v0.2-B), richer activity policy (v0.3).
3. **Distributed opted-in supply:** first Mesh (v0.4), dynamic capacity (v0.5), capability qualification (v0.6).
4. **Extended trust/platform/integration:** isolated execution (v0.7), Linux (v0.8), outbound broker/scale sets (v0.9), sustained v1.0 GA qualification.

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

## v0.5 — Dynamic capacity coordination (`0.5.0-rc.1` source candidate on `main`)

See [ADR 0009](adr/0009-v05-dynamic-capacity-coordination.md) and [v0.5 Coordination Protocol](mesh-v0.5.md). **Status: Implemented & CI/simulation/loopback-verified (`0.5.0-rc.1`); live multi-node coordination pilot remains UNPROVEN pending multi-device enrollment and separate Owner authorization.**

- [x] Versioned `MeshNodeSupplyProfile` declarations (opt-in `coordination_enabled = false` default, per-node runner budget, battery contribution opt-in, priority weight, bounded capability tags, and local monotonic lease readback) backwards-compatible with v0.4 nodes.
- [x] Pure deterministic `hub/src/coordinator.rs` evaluator with strict Hub-clock freshness exclusion (`STALE`/`OFFLINE`/`UNKNOWN`/revoked/Zen/manual/CPU-cap/battery/tags), active-worker preservation, per-node switch cooldown, global hourly command cap, and deterministic priority ranking.
- [x] Transactional SQLite `v2 -> v3` migration (`coordination_policy` + bounded `coordination_decisions` audit log), Hub REST API (`GET /status`, `PUT /policy`, `POST /evaluate` dry-run/live), bounded background reconciliation tick (no-op when disabled), `CoordinationHint` TTL lease with strict local `HardSafety > Zen > manual > Auto` precedence, plus Desktop Mesh coordination controls & `runnermesh mesh coordination` CLI.
- [ ] Live multi-node coordination pilot across multiple real workstations (requires separate Owner authorization).

## v0.6 — Machine qualification

- [ ] Repeatable host/platform/toolchain capability evidence with provenance and freshness.
- [ ] Declared workflow requirements mapped to supported Runner/node capabilities.
- [ ] Eligibility checks, invalidate-on-drift semantics and fail-closed unknown results.
- [ ] Synthetic multi-node matrix and scoped real host checks.

## v0.7 — Isolated or disposable execution

- [ ] Explicit trust model for untrusted workloads and a qualified supported isolation backend.
- [ ] Ephemeral identities/storage/network, reproducible cleanup and interruption recovery.
- [ ] Credential and host-escape threat review; independent focused security acceptance.
- [ ] Authorized isolated pilot; personal persistent hosts never automatically accept untrusted public-fork code.

## v0.8 — Linux backend

- [ ] systemd-based local lifecycle and work-root ownership appropriate to the execution identity.
- [ ] cgroup v2 and other supported native resource-policy capabilities; truthful platform differences.
- [ ] Shared typed policy/Agent interfaces, portable configuration/CLI and packaging/rollback.
- [ ] Linux trusted dogfood and Windows regression gates.

## v0.9 — Outbound broker and scale-set integration

- [ ] Authenticated outbound-only capacity/policy/capability/lifecycle control plane with scoped privileges.
- [ ] Node/session leases, reconnect/partition/replay handling, recovery and cost/capacity caps.
- [ ] Opt-in GitHub-native JIT/ephemeral registration and supported scale-set/ARC integration.
- [ ] Distinct separation of persistent personal-workstation vs ephemeral execution trust.
- [ ] Independent authorization/security review and bounded multi-node acceptance.

## v1.0 — Workstation-aware CI Mesh GA

- [ ] Versioned stable public CLI/config/IPC and migration/rollback contracts.
- [ ] Complete first-run/operator docs, actionable Doctor, i18n and accessible daily controls.
- [ ] Measured idle overhead, resource enforcement and foreground responsiveness with reproducible methodology.
- [ ] Representative Windows + Linux, multi-node + broker failover, real trusted workflow qualification.
- [ ] Independent trust/privacy/security review and release/provenance verification.
- [ ] Sustained fleet dogfood, no known release-blocking P0/P1 defects, Owner-approved `v1.0.0` publication.

**Definition of complete:** v1.0 meets the explicitly supported platform/feature matrix and the evidence above; it is not a claim of general-purpose scheduling, universal Windows/Linux feature parity, or arbitrary untrusted-workload safety.

## Engineering governance and estimates

Use [AGENTS.md](../AGENTS.md), [QUALITY_GATES](../dev_governance_files/QUALITY_GATES.md), and the [active delivery plan](../goals/RM-V03-V05-DELIVERY-PLAN.md). One active Implementer (including AGY when explicitly assigned) owns each branch; independent reviewers are read-only; no simultaneous two-writer edits. Real service, runner registration, label/secret, production install/autostart, and release actions require explicit prepared Owner gates. Risk-selected tests and one settled candidate hosted CI replace routine repeated full-suite audits.

Current indicative active estimates: v0.3 6–10 h (12 h cap), v0.4-A 6–10 h, v0.4-B 4–8 h; v0.5 re-estimated after daily use. The earlier portfolio estimates are historical, not an active budget. Estimates exclude elapsed dogfood and Owner waits and are not acceptance evidence.
