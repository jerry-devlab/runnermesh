# Goal: `RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001` — Windows ↔ WSL2 Host Bridge, Shared-Host Coordination & P1 Pressure/GPU Perception

- **Authoritative Repo**: `https://github.com/jerry-devlab/runnermesh`
- **Starting Predecessor**: Accepted `main` after `RM-V06A-LINUX-HEADLESS-NODE-001` (`0.6.0-rc.1`) with green post-merge `main` CI
- **Target Candidate**: `0.6.0-rc.2`
- **Architecture Authority**: [ADR 0010](../docs/adr/0010-linux-headless-node-and-wsl2-architecture.md), [RM-V06-V10-DELIVERY-PLAN.md](RM-V06-V10-DELIVERY-PLAN.md)
- **Active Budget**: 8–10 h active engineering time (14 h hard cap; CI wait excluded)
- **Production Mutation Authority**: `PRODUCTION_MUTATION=false` (source, CI, and isolated synthetic/fixture sandboxes only)
- **Risk Vector**: `CODE_CHANGED, TRAY_PRESENTATION_CHANGED, PROBE_OR_POLICY_CHANGED, USER_PERSISTENT_CONFIG_CHANGED, SECURITY_PRIVACY_CHANGED`

## Allowed Subsystems & Files

- `crates/protocol/`, `hub/src/coordinator.rs`, `hub/tests/`
- `src/` (Windows host-activity-hint writer, WSL2 read-only hint bridge reader, attribution-aware CPU/memory pressure probes on Windows & Linux, read-only Windows GPU utilization probe, optional Linux workstation desktop probe)
- `desktop/` (parent-child WSL2 node grouping in Mesh panel, P1 pressure & read-only GPU indicators in Auto Policy / Dashboard, CN/EN)
- `packaging/`, `.github/workflows/ci.yml` (active version `0.6.0-rc.2`; never touch `rc-candidate.yml`), `tests/`, `docs/`, `goals/RM-V0_1-EXECUTION-STATUS.md`

## Detailed Development & Acceptance Checklist

### G00 — Protocol Shared-Physical-Host & Perception Extensions
- [ ] Add strictly backwards-compatible `#[serde(default)]` fields to `crates/protocol/src/lib.rs`:
  - `MeshHostSummary.parent_node_id: Option<String>` (validated opaque node ID when set; zero hostnames/paths).
  - `MeshHostSummary.gpu_utilization_percent: Option<u8>` (read-only observational telemetry only).
  - `MeshHostSummary.non_runner_cpu_percent: Option<u8>` (attribution-aware non-Runner host pressure).
- [ ] Validate bounds and serialization backward compatibility with `0.5.0-rc.1` and `0.6.0-rc.1` fixtures.

### G01 — Windows ↔ WSL2 Offline Read-Only Host Activity Bridge
- [ ] On Windows (`src/agent.rs` / `src/host_bridge.rs`):
  - Atomically write (temp-file + rename) a strictly non-secret `host-activity-hint.json` inside `%LOCALAPPDATA%\RunnerMesh\state\agent\` on every policy transition and heartbeat (default `ttl_secs = 30`).
  - Schema contains ONLY sanitized enums/timestamps: `schema_version`, `parent_node_id`, `effective_activity`, `power_context`, `user_mode`, `zen`, `allow_new_work`, `observed_at_unix_ms`, `ttl_secs` — **ZERO secrets, paths, window titles, or process names**.
- [ ] On Linux WSL2 (`src/linux_wsl_bridge.rs`):
  - Opt-in config `wsl_host_bridge: { enabled: bool (default false), hint_file_path: Option<PathBuf>, fail_closed_on_stale: bool (default true) }`.
  - Pure read-only file read with size cap (`<= 4 KiB`), schema validation, and strict TTL freshness check (`now - observed_at_unix_ms <= ttl_secs * 1000`, clock-regression safe).
  - When Windows host reports `WORK` / `GAMING` / `HIGH_PERFORMANCE` / `ZEN` / `LOW_BATTERY` / `allow_new_work == false`, WSL2 Agent immediately withdraws `runnermesh-admit` (`wsl-host-busy-protect`) and applies configured cgroup/nice throttle without killing active Workers.
  - When bridge is enabled and file is missing, unreadable, malformed, or stale past TTL, fail closed conservatively (`wsl-host-hint-stale`) rather than assuming idle.
- [ ] Deterministic unit + synthetic clock + corruption/staleness tests on both Windows and Linux.

### G02 — Hub Shared-Physical-Host Coordination & Desktop Grouping
- [ ] Update `hub/src/coordinator.rs`:
  - When a candidate node declares `parent_node_id = Some(pid)` and `pid` exists in the Hub fleet:
    - If parent is `STALE`/`OFFLINE`/revoked or its latest snapshot reports `zen == enabled`, `user_mode != auto`, `effective_activity != IDLE`, `power_context == LOW_BATTERY`, or `allow_new_work == false`, exclude the child WSL2 node from deficit fill (`parent-host-not-idle`) so Hub never nudges a WSL2 runner while the human is active on Windows.
    - Prevent double-counting sibling nodes sharing the same physical `parent_node_id` as independent redundancy if configured.
- [ ] Update Desktop Mesh UI (`desktop/src/MeshPanel.svelte`):
  - Visually indent/group WSL2 child nodes beneath their parent workstation card with clear `WSL2` badge, bridge freshness status, and independent per-node controls (CN/EN).

### G03 — P1 Attribution-Aware CPU/Memory Pressure & Read-Only GPU Observation
- [ ] **Attribution-Aware Pressure (`src/observability.rs` & `src/auto_policy.rs`)**:
  - Subtract owned Runner Worker process-tree CPU% and working-set/RSS from total host CPU%/memory so **RunnerMesh's own CI jobs NEVER trigger self-inflicted pressure oscillation**.
  - When attribution cannot be proved (e.g., external cross-identity service), preserve conservative/unattributed status truthfully instead of fabricating attribution.
- [ ] **Read-Only GPU Utilization Observation (`src/gpu_probe.rs`)**:
  - Windows read-only PDH/DXGI GPU engine utilization sampler (zero elevation, non-blocking, bounded timeout; explicit `Unavailable` when counters absent).
  - Optional Linux read-only `/sys/class/drm/card*/device/gpu_busy_percent` reader.
  - Feed read-only GPU pressure into Enhanced Auto (optional opt-in threshold, default `false` on migration) and `NodeSnapshot`/`MeshHostSummary`; **strictly ZERO GPU hard caps or driver hooks**.
- [ ] **Optional Linux Workstation Probes (`src/linux_workstation_probes.rs`)**:
  - Opt-in UPower/sysfs AC/battery reader (`/sys/class/power_supply/*/online`, `capacity`) and optional desktop session idle/lock probe (`loginctl`/X11/Wayland when available, cleanly `Unavailable` on headless servers).
- [ ] Fake-clock anti-oscillation tests proving self-CI load does NOT flap Auto policy while external 3D/ML/foreground load cleanly triggers protection and cooldown recovery.

### G04 — Independent Review, CI & `0.6.0-rc.2` Delivery
- [ ] Run full Rust fmt/tests/clippy (root, `crates/protocol`, `hub`, `desktop/src-tauri`), Desktop `svelte-check`/`vite build`, and `tools/quality/public_audit.py`.
- [ ] Independent non-author exact-head read-only review (`VERDICT=PASS`).
- [ ] Single PR -> 6/6 `CI Gate` PASS -> protected merge -> post-merge `main` CI 6/6 PASS -> download & SHA-256-verify exact `main` `0.6.0-rc.2` triple hosted artifacts.
- [ ] Update `docs/roadmap.md`, `goals/RM-V0_1-EXECUTION-STATUS.md`, and docs (`docs/mesh-v0.5.md` / `docs/linux-node.md`).

## Explicit Non-Goals
- No GPU hard-throttling or kernel driver hooks.
- No live Hub/workstation/cloud mutation (`PRODUCTION_MUTATION=false`).
- No demand-side GitHub workflow queue polling yet (deferred to `RM-V07`).

## Stop Conditions & Receipt
- Stop upon exact `main` `0.6.0-rc.2` verified artifacts or governance stop trigger.
- Emit standard `AGENTS.md §18` receipt with `NEXT_GOAL=RM-V07-DEMAND-ELASTICITY-AND-OPS-001`.
