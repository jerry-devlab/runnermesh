# Goal: `RM-V07-DEMAND-ELASTICITY-AND-OPS-001` — Demand-Aware Elasticity, Quiet Hours, Hub `/metrics`, Guided Updates & Linux ARM64

- **Authoritative Repo**: `https://github.com/jerry-devlab/runnermesh`
- **Starting Predecessor**: Accepted `main` after `RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001` (`0.6.0-rc.2`) with green post-merge `main` CI
- **Target Candidate**: `0.7.0-rc.1`
- **Architecture Authority**: [RM-V06-V10-DELIVERY-PLAN.md](RM-V06-V10-DELIVERY-PLAN.md), [ADR 0008](../docs/adr/0008-headless-mesh-monorepo.md), [ADR 0009](../docs/adr/0009-v05-dynamic-capacity-coordination.md), [ADR 0010](../docs/adr/0010-linux-headless-node-and-wsl2-architecture.md)
- **Active Budget**: 8–12 h active engineering time (16 h hard cap; CI wait excluded)
- **Production Mutation Authority**: `PRODUCTION_MUTATION=false` (source, CI, and isolated sandboxes only)
- **Risk Vector**: `CODE_CHANGED, PROBE_OR_POLICY_CHANGED, USER_PERSISTENT_CONFIG_CHANGED, INSTALL_ACTIVATION_CHANGED, SECURITY_PRIVACY_CHANGED`

## Allowed Subsystems & Files

- `crates/protocol/`, `hub/` (demand-hint API & coordinator elasticity, quiet-hours schedule weights, authenticated redacted `/metrics`, SQLite `v3 -> v4` migration if required)
- `src/` (opt-in release-channel metadata checker & guided upgrade verification seam, quiet-hours local schedule evaluation, CLI commands)
- `desktop/` (quiet-hours UI, demand-elasticity policy controls, guided "Check for Updates" panel showing verified SHA-256 & release notes without silent auto-install)
- `.github/workflows/ci.yml` (active version `0.7.0-rc.1` + Linux `aarch64-unknown-linux-gnu` cross-build for `runnermesh-hub` and `runnermesh-node`; never touch `rc-candidate.yml`)
- `packaging/`, `tests/`, `docs/`, `goals/RM-V0_1-EXECUTION-STATUS.md`

## Detailed Development & Acceptance Checklist

### G00 — Lightweight Demand-Aware Warm-Target Elasticity (GitHub Remains Sole Scheduler)
- [ ] Extend `CoordinationPolicy` with opt-in bounded demand elasticity (default `demand_elasticity_enabled = false`, backwards-compatible with v0.5/v0.6 fixed `target_warm_admitted_runners`):
  - `min_warm_admitted_runners: u32` (floor, e.g., `0` or `1` cloud server baseline)
  - `max_warm_admitted_runners: u32` (hard ceiling)
  - `demand_scale_up_cooldown_secs` / `demand_scale_down_cooldown_secs` (anti-flapping hysteresis)
- [ ] Add authenticated `manager-control` endpoint `POST /api/v1/coordination/demand-signal` accepting bounded, redacted queue-depth hints (`queued_jobs: u32`, `capability_tags: Vec<String>`, `ttl_secs`, `source_id`) — **zero workflow payloads, repo names, or GitHub PATs stored on Hub**.
- [ ] Pure deterministic coordinator math computes effective target `clamp(min_warm + fresh_queued_jobs, min_warm, max_warm)`, automatically expiring stale demand signals back to `min_warm` on Hub clock.
- [ ] Deterministic unit + loopback E2E tests covering surge wake-up, cooldown damping, stale signal expiry, and active-worker preservation.

### G01 — Quiet Hours / Off-Peak Schedule Weights
- [ ] Add optional local & Hub-aware schedule windows (`QuietHoursRule`: days of week, local/UTC HH:MM start/end, target mode/weight multiplier, default empty/disabled).
- [ ] Local Agent honors local quiet hours conservatively (e.g., daytime low priority or work-friendly profile; overnight elevated contribution weight) while preserving `HardSafety > Zen > Manual > Auto`.
- [ ] Desktop Auto Policy / Mesh Supply UI exposes clean CN/EN schedule editor with validation and dry-run preview.

### G02 — Authenticated Redacted Prometheus `/metrics` on Headless Hub
- [ ] Add `GET /api/v1/metrics` (Prometheus text exposition `0.0.4`) requiring `viewer-read` or `manager-control` Bearer token (NEVER unauthenticated public metrics).
- [ ] Export strictly sanitized operational gauges/counters (zero hostnames, paths, repo scopes, tokens, or numeric GitHub runner IDs):
  - `runnermesh_hub_nodes_total{presence,environment}`
  - `runnermesh_hub_runners_total{state}` (`admitted_idle`, `busy`, `unknown`)
  - `runnermesh_hub_coordination_warm_gap`, `runnermesh_hub_coordination_commands_emitted_total`, `runnermesh_hub_coordination_rate_limited_total`
  - `runnermesh_hub_sqlite_schema_version`, `runnermesh_hub_db_history_rows`, `runnermesh_hub_uptime_seconds`
- [ ] Negative auth (`401`) and zero-PII/zero-secret assertion tests in `hub/tests/e2e_loopback.rs`.

### G03 — Opt-In Release-Channel Update Checker & Guided Transactional Upgrade
- [ ] Implement read-only `src/update_check.rs`:
  - Fetches version/SHA-256/provenance metadata ONLY from explicitly configured HTTPS release channel (GitHub Releases API or owner-local HTTPS catalog; default `check_enabled = false`, zero background phone-home unless user opts in or clicks "Check for Updates").
  - Compares current running version/commit against published candidate, verifies provenance schema & SHA-256 format, and **NEVER silently downloads/overwrites binaries**.
- [ ] Wire `runnermesh update check` CLI and Desktop Settings "Check for Updates" card showing available version, exact SHA-256, and guided invocation of official `runnermesh-package.exe` (preserving active-job deferral and rollback slot guarantees).
- [ ] Isolated synthetic HTTP server tests for up-to-date, update-available, malformed manifest, TLS error, and offline fail-safe behavior.

### G04 — Linux `aarch64` (ARM64) Cross-Builds, Review & `0.7.0-rc.1` Delivery
- [ ] Extend `.github/workflows/ci.yml` to cross-compile, provenance-sign (SHA-256), and upload:
  - `runnermesh-hub-0.7.0-rc.1-linux-arm64.tar.gz`
  - `runnermesh-node-0.7.0-rc.1-linux-arm64.tar.gz`
  alongside existing `windows-x64` and `linux-x64` bundles (verified ELF architecture via `file`/`readelf` in CI).
- [ ] Run full local & hosted checks, obtain independent non-author exact-head review (`VERDICT=PASS`), pass 6/6 PR CI, merge via branch protection, verify post-merge `main` CI 6/6 PASS, and download/verify exact `main` `0.7.0-rc.1` artifacts.
- [ ] Update `docs/roadmap.md`, `goals/RM-V0_1-EXECUTION-STATUS.md`, and operator docs.

## Explicit Non-Goals
- No silent background auto-updater.
- No Hub-side GitHub PAT storage or direct Hub-to-GitHub workflow queue interception.
- No live server/workstation mutation (`PRODUCTION_MUTATION=false`).

## Stop Conditions & Receipt
- Stop upon exact `main` `0.7.0-rc.1` verified artifacts or governance stop trigger.
- Emit standard `AGENTS.md §18` receipt with `NEXT_GOAL=RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001`.
