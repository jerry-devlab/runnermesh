# Goal: `RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001` — v1.0 Contract Freeze, Benchmarks, Security Audit & Release Readiness

- **Authoritative Repo**: `https://github.com/jerry-devlab/runnermesh`
- **Starting Predecessor**: Accepted `main` after `RM-V07-DEMAND-ELASTICITY-AND-OPS-001` (`0.7.0-rc.1`) with green post-merge `main` CI
- **Target Candidate**: `1.0.0-rc.1` (source GA candidate) → Owner-gated formal `v1.0.0` public Release
- **Architecture Authority**: [RM-V06-V10-DELIVERY-PLAN.md](RM-V06-V10-DELIVERY-PLAN.md), [AGENTS.md](../AGENTS.md)
- **Active Budget**: 6–10 h active engineering time (14 h hard cap; CI wait & Owner live dogfood excluded)
- **Production Mutation Authority**:
  - `PRODUCTION_MUTATION=false` for `1.0.0-rc.1` source freeze, test matrix, benchmark harness, docs, audit, and hosted artifacts.
  - Explicit fresh **Owner Gate** required for live heterogeneous fleet qualification and cutting the public `v1.0.0` GitHub Tag / Release.
- **Risk Vector**: `CODE_CHANGED, USER_PERSISTENT_CONFIG_CHANGED, INSTALL_ACTIVATION_CHANGED, SECURITY_PRIVACY_CHANGED, RELEASE_BOUNDARY`

## Allowed Subsystems & Files

- `crates/protocol/`, `hub/`, `src/`, `desktop/`, `tests/` (contract-freeze regression fixtures, migration compatibility matrices, doctor polish, reproducible overhead benchmark harness, zero new major features)
- `docs/`, `packaging/`, `README.md`, `README.zh-CN.md`, `CHANGELOG.md` (new `v1.0.0` changelog & migration guide), `goals/RM-V0_1-EXECUTION-STATUS.md`
- `.github/workflows/ci.yml` (active version `1.0.0-rc.1`; preserve frozen `.github/workflows/rc-candidate.yml`)

## Detailed Development & Acceptance Checklist

### G00 — Public Contract Freeze & Backward-Compatibility Matrix
- [ ] Freeze and document v1 LTS stability guarantees in `docs/v1.0-contracts.md`:
  - `runnermesh` CLI subcommands, flags, exit codes, and `--json` schemas.
  - Local IPC (`IPC_PROTOCOL_VERSION`) over Windows Named Pipe & Linux Unix Domain Socket.
  - `Mesh Protocol v1` (`crates/protocol`) JSON wire schemas (`snapshot`, `commands`, `receipts`, `coordination`, `metrics`).
  - Persistent `agent.json`, `runners-registry.json`, `mesh-viewer.json` config migration tests (`0.2.0-rc.7` → `0.3` → `0.4` → `0.5` → `0.6` → `0.7` → `1.0`).
  - Hub SQLite lossless upgrade migration chain (`v1 → v2 → v3 → latest`) + verified online backup & isolated restore roundtrip.
- [ ] Add golden-fixture compatibility test suite (`tests/v10_contract_freeze.rs` + `hub/tests/v10_migration_matrix.rs`) locking every serialized wire/config/DB contract against accidental breaking changes.

### G01 — Actionable `doctor`, Diagnostics & Complete Bilingual Documentation
- [ ] Audit `runnermesh doctor` (Windows + Linux) and `runnermesh-hub doctor` to ensure every `WARN` / `FAIL` / `UNKNOWN` check outputs a stable machine reason code and concrete safe remediation hint (zero secret leakage).
- [ ] Produce complete, synchronized English & Chinese operator documentation:
  - `README.md` & `README.zh-CN.md` (clear v1.0 architecture overview, supported platform matrix, security boundaries, quickstart links).
  - `docs/v1.0-operator-guide.md` (Windows Workstation install/upgrade/rollback, Linux Cloud Server systemd/JIT deployment, WSL2 host-coupled setup, PEK/self-hosted Hub backup/restore/monitoring, troubleshooting).
  - `CHANGELOG.md` summarizing verified milestones from `0.2.0` through `1.0.0-rc.1`.
  - Honest platform/feature support matrix explicitly listing deferred items (`D1`, `Headscale`, `macOS`, `MSIX`, untrusted public-fork isolation).

### G02 — Reproducible Overhead & Enforcement Benchmark Harness
- [ ] Add automated, reproducible benchmark/measurement tests (`tests/v10_overhead_and_enforcement.rs` or `tools/bench/`):
  - Idle Agent CPU & resident memory overhead sampling (Windows & Linux).
  - IPC latency (p50/p95) under concurrent CLI + Desktop polling + slow simulated GitHub REST I/O.
  - Windows Job Object & Linux cgroup v2 CPU cap accuracy vs unrestricted baseline + clean restoration after disable.
- [ ] Record reproducible methodology and isolated CI/local measurements in `docs/v1.0-benchmarks.md` (clearly distinguishing isolated synthetic measurements from live workstation dogfood).

### G03 — End-to-End Security, Privacy & Release-Boundary Audit
- [ ] Execute a dedicated independent non-author exact-head security & privacy audit covering:
  - Secret custody & redaction across Windows Credential Manager, Linux `0600` vault / `LoadCredential`, Hub SQLite, `/metrics`, CLI argv/env, Desktop WebView IPC, and WSL2 `host-activity-hint.json`.
  - AuthN/AuthZ boundaries (`rmb_`, `rmn_`, `rmv_`, `rmm_`, `SO_PEERCRED`, Named Pipe DACL, off-loopback TLS).
  - Non-destructive Worker invariants & fail-closed admission/drain semantics across all platforms.
  - Public repository hygiene (`tools/quality/public_audit.py` + manual inspection: zero private hostnames, domains, IPs, paths, or IDs).
- [ ] Resolve all `HIGH`/`MEDIUM` findings to zero known release-blocking P0/P1 defects and obtain exact-head `VERDICT=PASS`.

### G04 — `1.0.0-rc.1` Protected Merge, Exact Artifacts & Owner Release Gate
- [ ] Pass 6/6 PR CI (`windows-latest` + `ubuntu-latest` + `Fast Gate` + `Format` + `CI Gate`), merge cleanly into protected `main`, verify post-merge `main` CI 6/6 PASS.
- [ ] Download and SHA-256/provenance-verify ALL exact `main` `1.0.0-rc.1` hosted artifacts:
  - Windows x64 Node + Desktop paired bundle
  - Linux x64 & ARM64 Headless Hub bundles
  - Linux x64 & ARM64 Headless Node bundles
- [ ] **STOP BEFORE LIVE CUTOVER OR PUBLIC RELEASE** and present the Owner `v1.0.0` Acceptance & Release Packet covering:
  1. Authorized live upgrade of production Hub + Windows workstations + Linux Cloud Server + optional WSL2 node to `1.0.0-rc.1`.
  2. Representative multi-node trusted workflow qualification (Windows + Linux label routing, human-first preemption, cloud co-location protection, demand elasticity, clean rollback test).
  3. Owner sign-off to cut public GitHub Tag `v1.0.0` and publish the official GitHub Release.

## Explicit Non-Goals
- No unreviewed last-minute feature additions during `1.0.0-rc.1` freeze.
- No automatic creation of public GitHub Tags or Releases without explicit Owner authorization.

## Stop Conditions & Receipt
- Stop at `1.0.0-rc.1` candidate ready & verified (all artifacts SHA-256 verified, independent security audit `PASS`, zero P0/P1 blockers), awaiting Owner live qualification & `v1.0.0` release gate.
- Emit standard `AGENTS.md §18` receipt with `NEXT_GOAL=OWNER_V10_LIVE_QUALIFICATION_AND_RELEASE_GATE`.
