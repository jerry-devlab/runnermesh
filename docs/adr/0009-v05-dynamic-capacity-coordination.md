# ADR 0009: v0.5 Dynamic Capacity Coordination (Bounded Supply-Side Hints)

- **Status**: Accepted for `0.5.0-rc.1` source implementation (`RM-V05-MESH-CAPACITY-ORCHESTRATION-001`)
- **Supersedes / Preserves**: Preserves [ADR 0004](0004-g11r-admission-linearization.md), [ADR 0007](0007-windows-native-resource-control.md), and [ADR 0008](0008-headless-mesh-monorepo.md).

## Context

With v0.4-A (pure headless Hub + sanitized multi-node observation) and v0.4-B (bounded opt-in remote management with `rmm_` scope, local consent, optimistic `expected_policy_revision`, and redacted receipts) verified on `main` and in live operation, fleets of multiple personal workstations need a conservative, automated way to maintain a desired warm pool of admitted idle capacity (`runnermesh-admit`) without forcing every idle workstation to advertise simultaneously or making operators toggle nodes manually.

## Decision

1. **GitHub Actions Remains Sole Job Scheduler**
   - RunnerMesh NEVER parses workflow queues, intercepts GitHub Runner protocol messages, migrates running jobs, or force-terminates active `Runner.Worker` processes.
   - Coordination acts strictly on **supply-side admission readiness** via bounded `CoordinationHint` leases routed through the existing v0.4-B outbound-only command & receipt channel.

2. **Strict Triple Opt-In & Local Sovereignty**
   - Hub coordination defaults to `enabled = false`.
   - Each node participates ONLY when ALL THREE local opt-ins are true:
     1. `mesh.enabled == true`
     2. `mesh.remote_control_enabled == true`
     3. `mesh.coordination_enabled == true` (default `false`, preserved across config upgrades)
   - Local precedence is non-negotiable:
     `HardSafety > Local Zen > Manual Mode (Work/Gaming/Idle/ForceCi/Maintenance) > Local Auto Protection > Coordination Hint`
   - A `CoordinationHint` can ONLY pause surplus admission when local `Auto` would otherwise allow new work, or clear an existing coordination pause lease. It can NEVER force `allow_new_work = true` against local protection, Zen, manual mode, or hard safety.

3. **Bounded Lease Expiry & Partition Safety**
   - Every `CoordinationHint` carries a bounded `lease_ttl_secs` (`60..=900s`, default `180s`).
   - Nodes track lease expiry on a monotonic local clock (`Instant`); if the Hub becomes unreachable or partitions, coordination pause leases expire automatically and return control to pure local `Auto` without stranding capacity.

4. **Pure Deterministic Hub Evaluator with Anti-Flap Controls**
   - `hub/src/coordinator.rs` is a pure deterministic function over Hub-clock fresh `ONLINE` nodes only (`STALE`, `OFFLINE`, `UNKNOWN`, revoked, unhealthy, Zen, manual-mode, battery-disallowed, CPU-over-cap, or missing-capability-tag nodes are explicitly excluded with machine reason codes).
   - Enforces per-node `min_switch_cooldown_secs` (`30..=3600s`), global `max_commands_per_hour` (`1..=120`), active-worker preservation (never trims a node with busy workers), and deterministic ranking `(priority_weight DESC, ac_power DESC, cpu_headroom DESC, node_id ASC)`.

5. **Backwards-Compatible Wire Schema & SQLite `v2 -> v3`**
   - New `MeshNodeSnapshotUpload.supply_profile` uses `#[serde(default)]` so existing v0.4-A/B nodes continue publishing seamlessly (treated honestly as `coordination_enabled = false`).
   - Transactional SQLite `v2 -> v3` migration adds `coordination_policy` and bounded `coordination_decisions` audit history while preserving all existing nodes, credentials, history, and remote commands.
   - Zero Web Console; Desktop Mesh remains the single GUI alongside `runnermesh mesh coordination` CLI.
