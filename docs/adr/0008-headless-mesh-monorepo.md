# ADR 0008 — Headless Mesh Hub in the RunnerMesh monorepo

Status: **Accepted design; v0.4-A source implementation accepted at `0.4.0-rc.1`.** Read-only observation present; actual managed deployment and real multi-device enrollment pending. Remote management remains deferred.

## Context

The v0.2 local Agent, CLI, and Svelte/Tauri Desktop share policy and state
contracts. v0.3 enriches those contracts on one workstation before adding
network coordination. Token Monitor's upstream architecture is a useful
reference for unified source, separate execution roles, and headless server
deployment (see [upstream architecture](https://github.com/Javis603/token-monitor/blob/v0.110.0/docs/architecture.md)).
RunnerMesh additionally makes operational changes, so its authorization model
must not simply copy a shared telemetry secret.

## Decision

- Keep a single authoritative repository and protected main. The Agent, CLI,
  Desktop and future Hub are components of one product, with independent
  build artifacts, execution, deployment and update eligibility.
- Keep existing root Rust and Desktop layout. In v0.4 add a self-contained
  Rust Hub crate under `hub/` and extract only genuinely shared portable
  DTO/schema contracts to `crates/protocol/` (names illustrative until code
  inspection). No wholesale workspace or installer migration in v0.3.
- Hub is a headless HTTP service, initially Rust/Axum + SQLite for a small
  self-hosted fleet. It has no HTML UI, Web Console, browser frontend or
  embedded Tauri/Electron runtime. Normal service logs, health/version/doctor
  and CLI administration suffice. A future terminal view is optional.
- Existing Desktop is the sole graphical management client, with separate
  Local (IPC) and Mesh (Hub API) views. A management-only Desktop may work
  without a local Agent. CLI supports explicitly selected local or remote
  scope. A node-only install can omit the GUI. Hub-only deployment need not
  install any Windows component. Co-location is optional, not a v0.4 gate.
- Agents initiate authenticated outbound HTTPS connections (private network
  preferred); no inbound remote shell or new listening port on a node.
  REST JSON is sufficient; authenticated SSE can improve observer refresh
  later. Hub does not require an internet-facing entry point.
- Stable node identity is separate from display hostname, Agent session and
  Runner identity. Use per-node revocable credentials, distinct client
  read/manage permissions, scope-bound registration and explicit local remote
  control consent. Never send Runner credentials, raw secrets, full process
  lists, window titles, private file paths or input content to Hub.
- Hub coordinates desired intent and aggregates observed states; Agent Core
  remains sole executor and local safety authority. Missing Hub, stale
  snapshots or commands cannot enable admission. Never infer achieved state
  from requested state, count stale nodes as available capacity, or bypass
  existing fail-closed observation and exact ownership.
- v0.4-A is observation-first; only v0.4-B may add typed bounded command
  requests, expected revision, expiry, deduplication and actual execution
  receipts. Local constraints/opt-out prevail; a disconnected Agent continues
  safe local policy, with no replay of expired commands.
- Preserve GitHub Actions as the scheduler. No arbitrary shell, forced
  Worker termination, secret aggregation, service-account takeover, public
  metrics endpoint, deployment orchestrator or general-purpose monitoring
  service. Fleet orchestration is v0.5, not v0.4.

## Consequences

Use separate Node/Hub artifacts and versioned wire contracts; a graphical or
local-only change need not redeploy an unchanged compatible Hub. Common
protocol changes require both sides' compatibility tests. Maintain existing
Windows paired packaging; add a Linux headless Hub service bundle with
checksums, provenance, explicit persistent data and ownership boundaries,
rollback/migration contract and health endpoint. Integrate an external
deployment manager only in an authorized deployment transaction.

No production server, node enrollment, real workflow mutation, tag or release
is authorized by this ADR. The detailed sequence and acceptance gates are in
[the delivery plan](../../goals/RM-V03-V05-DELIVERY-PLAN.md).
