# RunnerMesh v0.4-B — Bounded Opt-In Mesh Remote Management

Status: **Implemented in `0.4.0-rc.3` (source, unit, and loopback E2E verified)**

## Design principles

1. **Local workstation authority always wins.**
   - Every node keeps `mesh.remote_control_enabled = false` by default (including after upgrades or fresh node registration).
   - Local `HardSafetyState::Unsafe` always blocks remote `force-ci` / admission enablement (`local-hard-safety-precedence`).
   - Local `ZenOverride::Enabled` always blocks remote `set-mode` changes (`local-zen-precedence`).
   - Active `Runner.Worker` processes are **never** force-killed; `suspend-admission` and `request-natural-drain` switch the node non-destructively to `maintenance` mode so selectors are withdrawn while running jobs complete naturally.
2. **Strict credential & scope separation.**
   - `rmb_` (`bootstrap`): single-node, one-time, expiring enrollment token.
   - `rmn_` (`node-write`): node-bound outbound snapshot upload, pending-command polling, and receipt submission for `{node_id}` ONLY.
   - `rmv_` (`viewer-read`): strictly read-only fleet observation and command-audit inspection. Cannot queue remote commands (`403`).
   - `rmm_` (`manager-control`): provisioned locally by the Hub administrator (`runnermesh-hub provision-manager`), stored separately in Windows Generic Credential Store (`runnermesh-mesh-manager`), imported via native OS CredUI or CLI no-echo stdin — never passed in argv, env, URLs, or WebView JS.
3. **Outbound-only node architecture (zero inbound node listeners).**
   - Nodes never open an inbound HTTP/TCP port. The existing background outbound `BackgroundMeshConnector` polls `GET /api/v1/nodes/{id}/commands/pending` only when `mesh.enabled && mesh.remote_control_enabled`, buffers commands off `Mutex<AgentCore>`, lets `AgentCore::observe_decide_reconcile()` evaluate and apply them under local safety rules, submits redacted receipts to `POST /api/v1/nodes/{id}/receipts`, and uploads an urgent refreshed snapshot reflecting observed state.
4. **Bounded allowlist, TTL, idempotency, and optimistic concurrency.**
   - Allowed command kinds (`MeshRemoteCommandKind`):
     - `set-mode` (`auto | work | gaming | idle | maintenance | force-ci`)
     - `set-zen` (`enabled: bool`)
     - `set-resource-control` (`enabled: bool`)
     - `suspend-admission` (`reason_code`)
     - `request-natural-drain`
   - Forbidden: arbitrary shell execution, credential/PAT transfer, runner registration mutation, or forced worker termination.
   - Every command carries a server-assigned opaque `cmd-*` ID, bounded TTL (`15–3600s`, default `120s`), optional `idempotency_key`, optional `expected_policy_revision`, and bounded per-node queue (`MAX_PENDING_COMMANDS_PER_NODE = 16`).
   - Hub enforces consent fail-closed (`403 hub-node-remote-control-not-consented`) if the target node's latest snapshot reports `remote_control_enabled != true`.
   - Agent enforces consent, exact `target_node_id`, bounded 128-entry command deduplication, expiry, `expected_policy_revision`, and local safety precedence independently.

## HTTP API additions (`schema_version = 1`)

- `POST /api/v1/nodes/{id}/commands` (`manager-control` only): validate & enqueue a bounded command; returns `MeshRemoteCommandRecord` (`200` / idempotent replay).
- `GET /api/v1/nodes/{id}/commands` (`viewer-read` or `manager-control`): bounded command & redacted receipt audit log (`limit <= 200`).
- `GET /api/v1/nodes/{id}/commands/pending` (`node-write` for `{id}` only): expire overdue commands and return pending commands for the node.
- `POST /api/v1/nodes/{id}/receipts` (`node-write` for `{id}` only): record terminal redacted execution receipt (`APPLIED | REJECTED | EXPIRED | FAILED`) with observed policy revision, mode, and admission status.

## SQLite schema migration (`v1 -> v2`)

`runnermesh-hub` automatically migrates existing `0.4.0-rc.2` (`schema_version = 1`) SQLite databases in a single transaction to `schema_version = 2`:
- Preserves all existing nodes, snapshots, history, bootstrap tokens, and active `rmn_`/`rmv_` credentials while widening `credentials.scope` to include `'manager-control'`.
- Adds the `remote_commands` table and bounded indexes.
- Take an online backup with `runnermesh-hub backup --output <path>` before upgrading so rollback to `0.4.0-rc.2` remains clean and verified.

## CLI & Desktop entry points

- Hub admin: `runnermesh-hub provision-manager --config <hub.json> --label <label> --ttl-secs <secs>`
- Node local opt-in: `runnermesh mesh remote-control enable|disable` (or checkbox in Desktop Mesh -> Local Agent Publish settings)
- Operator manager setup: `runnermesh mesh manager-setup --hub-url <https-url> [--token-stdin]` (or Desktop "Import Manager Token (rmm_)" OS CredUI prompt)
- Dispatch command: `runnermesh mesh command <node_id> <set-mode <mode>|set-zen <on|off>|set-resource-control <on|off>|suspend-admission|drain> [--ttl 120] [--expected-revision <n>]`
- Audit receipts: `runnermesh mesh commands <node_id> [--limit 25]`
