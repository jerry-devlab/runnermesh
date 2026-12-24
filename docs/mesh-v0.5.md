# RunnerMesh v0.5 Dynamic Capacity Coordination Protocol & Safety Contract

This document specifies the wire contracts, coordinator invariants, and operational APIs introduced by `RM-V05-MESH-CAPACITY-ORCHESTRATION-001` (`0.5.0-rc.1`). See [ADR 0009](adr/0009-v05-dynamic-capacity-coordination.md).

## 1. Supply Profile (`MeshNodeSupplyProfile`)

Published optionally inside `MeshNodeSnapshotUpload.supply_profile` (`#[serde(default)]`):

- `coordination_enabled: bool` (default `false`) — explicit node-local participation opt-in.
- `max_admitted_runners: u8` (`0..=16`, default `1`) — per-node contribution budget cap.
- `battery_contribution_allowed: bool` (default `false`) — whether coordinator may select this node while on battery power.
- `priority_weight: u16` (`1..=1000`, default `100`) — higher-weight nodes are preferred when filling warm capacity and kept longest when trimming surplus.
- `capability_tags: Vec<String>` (max 8 tags, lowercase `[a-z0-9][a-z0-9_-]{0,31}`, zero paths/secrets) — non-sensitive user-declared workstation capability tags (e.g. `windows`, `msvc`, `gpu`).
- `active_coordination_lease: Option<MeshCoordinationLeaseView>` — truthful local readback of any active coordination lease (`admit_preferred`, `remaining_secs`, `reason_code`).

## 2. Coordination Hint Command (`MeshRemoteCommandKind::CoordinationHint`)

Reuses the existing v0.4-B outbound-only polling and receipt channel:

```json
{
  "action": "coordination-hint",
  "admit_preferred": false,
  "lease_ttl_secs": 180,
  "reason_code": "coord-trim-surplus-warm"
}
```

- **Local Agent Enforcement**:
  - `coordination_enabled == false` → `REJECTED` (`coordination-disabled-locally`).
  - `HardSafety` active → `REJECTED` (`local-hard-safety-precedence`).
  - Local `Zen` enabled → `REJECTED` (`local-zen-precedence`).
  - Manual mode (`user_mode != auto`) → `REJECTED` (`local-manual-mode-precedence`).
  - Otherwise → `APPLIED` (`coordination-surplus-paused` when `admit_preferred == false`, or `coordination-admit-resumed` when `admit_preferred == true`), setting or clearing a monotonic local lease that expires automatically after `lease_ttl_secs`.
  - When `admit_preferred == false` and local `Auto` allows work, local admission withdraws via normal two-phase withdrawal (`coordination-surplus-paused`) without signaling or terminating active `Runner.Worker` processes.
  - When `admit_preferred == true`, any coordination pause lease is cleared; local Auto protection still prevails if the user is active, gaming, or on low battery.

## 3. Hub Coordination API

| Method & Route | Required Scope | Purpose |
| :--- | :--- | :--- |
| `GET /api/v1/coordination/status` | `viewer-read` or `manager-control` | Returns persisted `CoordinationPolicy`, live dry-run `CoordinationEvaluationSummary`, and recent redacted `CoordinationDecisionRecord` audit entries. |
| `PUT /api/v1/coordination/policy` | `manager-control` (`rmm_`) | Validates and persists `CoordinationPolicy` (`enabled` defaults `false`). |
| `POST /api/v1/coordination/evaluate` | `manager-control` (`rmm_`) | Evaluates fleet supply; `dry_run: true` simulates without DB writes or command dispatch; `dry_run: false` reconciles and queues bounded `CoordinationHint` commands only when `policy.enabled == true`. |

## 4. SQLite `v2 -> v3` Migration

- `coordination_policy` (singleton row `id = 1`, storing `policy_json` and `updated_at_ms`; default `CoordinationPolicy` sets `enabled = false`, `target_warm_admitted_runners = 1`, `min_switch_cooldown_secs = 120`, `lease_ttl_secs = 180`, `max_commands_per_hour = 24`, `prefer_ac_power = true`, `max_host_cpu_percent = 80`, `required_capability_tags = []`).
- `coordination_decisions` (bounded audit ring, max 500 rows, storing redacted `decision_id`, `evaluated_at_ms`, `actor_token_id`, `dry_run`, `target_warm`, `eligible_nodes`, `admitted_idle`, `busy_runners`, `planned_count`, `emitted_count`, `rate_limited`, `summary_reason`).
- Zero data loss for existing v1/v2 `nodes`, `credentials`, `bootstrap_tokens`, `node_history`, and `remote_commands`.
