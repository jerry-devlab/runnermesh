# RunnerMesh v0.6–v1.0 Complete Delivery Plan & Development Checklist

- **Status**: **Proposed authoritative roadmap from `0.5.0-rc.1` through `v1.0.0`** (awaiting Owner audit before autonomous `/goal` execution)
- **Authoritative Baseline (`main`)**: `0a20cc6d5ce023906b9f59177cdac7803b1822fd` (`0.5.0-rc.1`, PR `#91`, post-merge `main` CI `51491547289` 6/6 PASS; Windows Node artifact `17731260221`, Linux x64 Hub artifact `17730180853`)
- **Governance Authorities**: [AGENTS.md](../AGENTS.md), [QUALITY_GATES.md](../dev_governance_files/QUALITY_GATES.md), [execution ledger](RM-V0_1-EXECUTION-STATUS.md), [public roadmap](../docs/roadmap.md)
- **Architecture Authorities**: [ADR 0004](../docs/adr/0004-g11r-admission-linearization.md), [ADR 0007](../docs/adr/0007-windows-native-resource-control.md), [ADR 0008](../docs/adr/0008-headless-mesh-monorepo.md), [ADR 0009](../docs/adr/0009-v05-dynamic-capacity-coordination.md), [ADR 0010](../docs/adr/0010-linux-headless-node-and-wsl2-architecture.md)

This plan succeeds [RM-V03-V05-DELIVERY-PLAN.md](RM-V03-V05-DELIVERY-PLAN.md) (whose v0.3, v0.4-A, v0.4-B, v0.4-GA hardening, and v0.5 source milestones are all accepted on `main`) and replaces the legacy v0.6–v1.0 placeholders in [RM-END-TO-END-DELIVERY-PLAN.md](RM-END-TO-END-DELIVERY-PLAN.md) with an executable, risk-bounded path to **`v1.0.0`**.

---

## 1. Strategic Architecture: Heterogeneous Personal + Cloud CI Mesh

RunnerMesh through `v1.0` converges on a single cohesive architecture:
- **One Monorepo, Independent Artifacts**:
  - `runnermesh-desktop-<ver>-windows-x64` (Windows Node: Agent + CLI + sole Desktop GUI)
  - `runnermesh-hub-<ver>-linux-<x64|arm64>` (Headless Hub: pure Rust/Axum + SQLite WAL, zero Web UI)
  - `runnermesh-node-<ver>-linux-<x64|arm64>` (**NEW in v0.6-A**: Headless Linux Node Agent + CLI supporting Cloud Linux Servers, WSL2, and Linux Workstations)
- **Always-On Cloud Baseline + Human-First Workstation Burst**:
  - Always-on Linux cloud servers provide 24x7 baseline CI capacity while protecting co-hosted server services via attribution-aware host pressure guards and cgroup v2 CPU/soft-memory bounds.
  - Interactive Windows workstations (and their coupled WSL2 Linux instances) burst high-performance capacity when idle on AC power and withdraw immediately (`< 2s`) when the human works, games, enables Zen, or switches to battery.
- **Unchanged Core Safety Invariants**:
  - GitHub Actions remains sole workflow scheduler (`runnermesh-admit` exact-runner admission + two-phase non-destructive withdrawal).
  - Active `Runner.Worker` processes are NEVER force-killed or OOM-hard-capped (`memory.max` / hard Windows memory limit remain prohibited on ordinary CI workers).
  - Local `HardSafety > Zen > Manual > Auto > CoordinationHint` precedence always wins.
  - Persistent cloud or personal hosts never automatically run untrusted public-fork PR code.

---

## 2. Master Delivery Sequence (v0.6 → v1.0)

| Phase | Executable Goal | Target Candidate | Scope Summary | Indicative Active Effort | Production Mutation |
| :--- | :--- | :--- | :--- | ---: | :--- |
| **Phase 1 (P0)** | [RM-V06A-LINUX-HEADLESS-NODE-001](RM-V06A-LINUX-HEADLESS-NODE-001.md) | `0.6.0-rc.1` | Desktop `supply_profile` UI completion + **Linux Headless Node Agent** (`linux-server` Cloud CI + standalone `linux-wsl2`): `rustls` TLS, UDS + `SO_PEERCRED`, protected file credential vault, `/proc` runner observer, `cgroup v2` + `nice` resource control, cloud co-location pressure guard, Linux x64 Node tarball + systemd/JIT-compatible packaging | 10–14 h (18 h cap) | `false` (source + CI + Linux sandbox) |
| **Phase 2 (P0)** | [RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001](RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001.md) | `0.6.0-rc.2` | **Windows ↔ WSL2 offline read-only `host-activity-hint.json` bridge**, Hub `environment` + `parent_node_id` shared-physical-host coordination & Desktop grouping, **P1 attribution-aware CPU/memory pressure** (Windows + Linux), **read-only GPU observation** (Windows DXGI/PDH / optional NVML), and optional Linux workstation desktop probes | 8–10 h (14 h cap) | `false` (source + CI + isolated tests) |
| **Phase 3 (P0)** | [RM-V07-DEMAND-ELASTICITY-AND-OPS-001](RM-V07-DEMAND-ELASTICITY-AND-OPS-001.md) | `0.7.0-rc.1` | **Lightweight queued-job demand signal** (read-only bounded warm-target elasticity, still keeping GitHub sole scheduler), **Quiet Hours / Off-Peak schedule weights**, authenticated redacted Hub Prometheus `/metrics`, **opt-in release-channel update checker & guided transactional upgrade entry** (never silent auto-update), and **Linux `aarch64` (ARM64)** cross-builds for Hub & Linux Node | 8–12 h (16 h cap) | `false` (source + CI + isolated tests) |
| **Phase 4 (P0)** | [RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001](RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001.md) | `1.0.0-rc.1` → `v1.0.0` | **Protocol/IPC/Config/SQLite v1 LTS contract freeze & backward-compatibility test suite**, complete bilingual operator/first-use/troubleshooting docs + actionable `doctor`, reproducible idle-overhead & resource-enforcement benchmark harness, comprehensive security/privacy audit, and Owner-gated live heterogeneous fleet acceptance & formal `v1.0.0` Release readiness | 6–10 h (14 h cap) | `false` for `1.0.0-rc.1` source; Owner-gated for live acceptance & `v1.0.0` Release |

*Total indicative active source-engineering budget across Phases 1–4: **32–46 hours** (excluding CI wall-clock wait, multi-device Owner dogfooding, and live cutover transactions).*

---

## 3. Autonomous `/goal` Execution Boundary vs. Owner Gates

When the Owner initiates an autonomous `/goal` train following audit approval of this plan, the implementer operates strictly under this split:

### Allowed Inside Autonomous `/goal` Source Train (`PRODUCTION_MUTATION=false`)
- Creating clean isolated worktrees and focused feature branches from verified healthy `main`.
- Implementing source code, tests, benchmarks, packaging, CI workflow updates (preserving frozen `.github/workflows/rc-candidate.yml`), and privacy-safe public docs/ledgers.
- Running local Windows/Linux/WSL isolated tests, `cargo fmt`, `cargo clippy -D warnings`, Desktop `svelte-check`/`vite build`, and `tools/quality/public_audit.py`.
- Invoking an independent non-author exact-head read-only reviewer for every phase PR before merge, fixing all findings, and obtaining exact-head `VERDICT=PASS`.
- Opening ONE settled PR per phase (`0.6.0-rc.1`, `0.6.0-rc.2`, `0.7.0-rc.1`, `1.0.0-rc.1`), merging via native branch protection after `CI Gate` 6/6 PASS and prior `main` CI health check, verifying post-merge `main` CI, and downloading/SHA-256-verifying exact `main` hosted artifacts into separate private artifact directories.
- Advancing sequentially from Phase 1 → Phase 2 → Phase 3 → Phase 4 (`1.0.0-rc.1` candidate ready) if each predecessor passes all gates cleanly within budget.

### Hard Stop Conditions Requiring Separate Explicit Owner Authorization
- Upgrading or restarting live production Hub servers or live workstation installations.
- Provisioning real cloud servers, modifying Nginx/TLS/DNS/systemd services, or mutating external deployment-manager (JIT/JIC) repositories.
- Enrolling additional real workstations or real cloud runners, touching real GitHub PATs/labels/workflows, or running live multi-node CI acceptance.
- Creating public GitHub Tags (`v0.6.0`, `v0.7.0`, `v1.0.0`) or publishing public GitHub Releases.
- Exceeding three materially distinct repair cycles on the same deterministic failure family, hitting a missing required independent review, or encountering an unresolved security/privacy contradiction.

---

## 4. Explicitly Deferred / Out-of-Scope Items (Do Not Block `v1.0.0`)

The following items are consciously excluded from the `v0.6–v1.0` critical path unless explicitly promoted by a future ADR:
- **D1 Cross-Controller Runner Handoff**: Preserved on historical branch `feat/lrm-d1-runner-handoff` (`src/runner_handoff.rs`); Windows external services remain truthfully `OBSERVE_ONLY` with `--allow-observe-only-external-services` safe-point support.
- **Headscale / Tailscale Private Overlay Automation**: Standard public/private HTTPS with strict TLS verification remains the default; overlay templates may be added as optional docs without altering Hub core.
- **Untrusted Public-Fork Ephemeral VM/Container Sandbox Execution**: Persistent nodes strictly serve trusted scopes; public PR CI stays GitHub-hosted.
- **macOS Node Agent & Alternative CI Backends (GitLab / Forgejo / Gitea)**: Architecture seams stay clean and portable, but `v1.0.0` targets GitHub Actions on Windows + Linux (Server & WSL2).
- **Windows MSIX / Code-Signing / Store Distribution**: Immutable versioned ZIP + helper transaction model remains authoritative through `v1.0.0`.
- **Web Console / Browser Dashboard**: Permanently rejected under [ADR 0008](../docs/adr/0008-headless-mesh-monorepo.md).

---

## 5. Per-Phase Gate & Receipt Standard

Every phase PR in this plan MUST satisfy [AGENTS.md](../AGENTS.md) and [QUALITY_GATES.md](../dev_governance_files/QUALITY_GATES.md):
1. `EXPECTED_HEAD == checked_out_head == evidence_head`.
2. Risk-selected local verification + hosted `CI Gate` (`windows-latest` + `ubuntu-latest` + `Fast Gate` + `Format`).
3. Independent non-author exact-head read-only security/concurrency/privacy review (`VERDICT=PASS`).
4. Post-merge `main` CI green + exact `main` hosted artifacts downloaded and SHA-256/provenance verified before starting the next phase merge.
5. Privacy-safe update to [RM-V0_1-EXECUTION-STATUS.md](RM-V0_1-EXECUTION-STATUS.md) and [docs/roadmap.md](../docs/roadmap.md) distinguishing `SOURCE_CI_PASS` from `LIVE_UNPROVEN`.
