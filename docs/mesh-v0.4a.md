# RunnerMesh v0.4-A — Headless Mesh Observation Protocol & Threat Model

Status: **Implemented & CI / synthetic-sandbox verified (`0.4.0-rc.2` source candidate)**
Real production Hub deployment and multi-device enrollment remain **UNPROVEN** until separately authorized.

## 1. Architecture Summary (ADR 0008)

RunnerMesh `v0.4-A` introduces centralized, strictly **read-only** multi-node observation in the same monorepo without adding a Web Console or splitting repositories:

- `crates/protocol/` (`runnermesh-protocol`): portable, zero-Windows, zero-GUI versioned DTOs (`MESH_PROTOCOL_SCHEMA_VERSION = 1`), opaque identity derivation, Hub-clock presence calculation, fleet capacity summarization, and endpoint URL validation.
- `hub/` (`runnermesh-hub`): standalone Rust/Axum + SQLite pure headless server packaged for Linux x64 (`systemd` unit + example config + `doctor` + backup/restore docs). Zero HTML/JS/browser assets and zero Windows/Tauri dependencies.
- Root crate (`src/mesh_client.rs`, `src/mesh_connector.rs`, `src/node_snapshot.rs`, `src/cli.rs`): opt-in outbound-only Agent publisher (default `enabled = false`) and read-only `runnermesh mesh ...` CLI commands.
- Existing `desktop/` (Svelte + Tauri): adds a read-only **Mesh** navigation tab (CN/EN) plus a separate opt-in local Agent publish panel. The Mesh viewer works in **management-only mode** even when no local Agent is running on the workstation.

## 2. Scoped Identity & Privacy Boundary

Prior to `v0.4-A`, local admission sync entries carried only a numeric `runner_id`. Two runners enrolled from different GitHub registration scopes could share the same numeric ID.

- **Local fix**: `RunnerAdmissionSyncStatus` now carries an opaque `scope_fingerprint` and `local_runner_key`, and `NodeSnapshot` associates sync status strictly by exact `(scope_fingerprint, runner_id)` match.
- **Hub wire identity**:
  - `node_id`: stable random opaque identifier (`node-<16..48 hex/slug chars>`), never derived from Windows hostnames, usernames, SIDs, or MAC addresses.
  - `runner_key`: deterministic node-scoped opaque key (`rn-<24 hex>`) derived from `SHA-256("runnermesh-v04a-runner-key|" + node_salt + "|" + scope_fingerprint + "|" + runner_id)`. Two runners with identical numeric IDs across different scopes or different nodes never collide.
- **Strict exclusion list (never sent to Hub)**: GitHub org/repo names, PATs or credential material, Windows Credential Manager target names (`credential_ref`), OS usernames, hostnames, absolute filesystem paths, window titles, full process trees, or raw keystroke/activity histories.

## 3. Wire Protocol (`schema_version = 1`)

| Endpoint | Auth Scope | Purpose |
| --- | --- | --- |
| `GET /api/v1/health` | Unauthenticated | Minimal non-identifying liveness (`status`, `schema_version`, `hub_version`) |
| `POST /api/v1/nodes/register` | Single-use `rmb_` bootstrap token | Exchange expiring one-time bootstrap credential for a node-bound `rmn_` token and incremented `session_epoch` |
| `POST /api/v1/nodes/{node_id}/snapshot` | `rmn_` (`node-write`, bound to `{node_id}`) | Publish bounded sanitized `MeshNodeSnapshotUpload` with monotonic `(session_epoch, sequence)` |
| `GET /api/v1/nodes?limit=&offset=` | `rmv_` (`viewer-read`) | Paginated fleet summary and node views |
| `GET /api/v1/nodes/{node_id}` | `rmv_` (`viewer-read`) | Single node detail view |
| `GET /api/v1/nodes/{node_id}/history?limit=` | `rmv_` (`viewer-read`) | Bounded recent history points for one node |

Strictly **no** remote command, mode mutation, drain, upgrade, shell, or Runner registration endpoints exist in `v0.4-A`.

## 4. Security & Trust Boundaries

1. **Explicit local admin provisioning**: No open self-registration. Operators mint single-node, one-time, expiring `rmb_` bootstrap tokens and separate `rmv_` viewer tokens locally via `runnermesh-hub provision-node` / `provision-viewer`.
2. **Scoped least privilege & hash-only storage**:
   - `rmn_` (`node-write`) tokens are strictly bound to one `node_id` and rejected (`403`) on any other node path or any viewer endpoint.
   - `rmv_` (`viewer-read`) tokens can read `/api/v1/nodes*` only and are rejected (`403`) on write/registration endpoints.
   - The Hub stores only SHA-256 verification hashes and compares hashes in constant time (`subtle::ConstantTimeEq`). Raw tokens never hit SQLite, logs, URLs, or Desktop renderer state.
3. **Transport security**:
   - Off-loopback endpoints require `https://` validated against the OS TLS trust store (WinHTTP on Windows, never disabling certificate verification).
   - Plain `http://` is rejected unless the endpoint is explicitly loopback (`127.0.0.1`, `localhost`, `[::1]`) **and** `allow_insecure_loopback = true`.
   - Query-string tokens (`?token=`, `?access_token=`, `?bearer=`, `?auth=`) are rejected with HTTP `400`.
4. **Replay & stale-session defense**:
   - Each registration rotates `session_epoch` and atomically revokes prior `rmn_` credentials for that node.
   - Snapshot uploads with stale `session_epoch` or non-increasing `sequence` return `409 Conflict`.
5. **Hub-clock freshness & honest fleet capacity**:
   - `Online`, `Stale`, `Offline`, and `Unknown` presence are computed exclusively from Hub receipt timestamps, immune to skewed node clocks.
   - Only `Online` nodes with fresh evidence and observed `runnermesh-admit` capacity contribute positive available capacity. A workstation being online does not imply it is admitting CI work.
6. **Non-blocking Agent isolation**:
   - Outbound publishing runs in a single background thread outside `Mutex<AgentCore>` with a 1-slot coalescing buffer, exponential backoff + jitter, bounded timeouts, and non-blocking `Drop`. Hub outages or slow networks never stall local IPC, probes, admission, or resource control.
7. **Bounded resource & storage growth**:
   - Request bodies capped at 128 KiB, per-principal & pre-auth in-memory rate limiter, bounded page/history limits, `30s` heartbeat / `90s` stale / `300s` offline defaults, `60s` history sampling, `168h` (7d) age retention, and `12,000` max rows/node (covering 10,080 nominal 60s samples over 7 days plus ~1,920 change-event bursts; logical pruning does not imply physical DB shrink).
   - Both `get_node_history` reads and a bounded global startup/periodic retention sweep enforce expiration for idle/offline nodes while keeping last-known snapshots explicitly `STALE`/`OFFLINE`.
8. **First-use secure onboarding (`0.4.0-rc.2`)**:
   - Owned `runnermesh-mesh-*` Windows Generic Credential Store write/delete (never touches GitHub PATs or unrelated entries).
   - Native Windows OS secure prompt (`CredUIPromptForWindowsCredentialsW`) for Desktop and no-echo console / explicit `--*-stdin` for CLI (`runnermesh mesh init-identity|register|viewer-setup|enable|disable|delete-credential`); zero raw tokens ever enter WebView JS, argv, environment variables, URLs, or logs.
   - Registration verifies authenticated readback, leaves outbound publishing `enabled = false` until explicit opt-in, and fails closed with owned vault cleanup and Hub admin `revoke-node` guidance if local persistence fails after bootstrap consumption.
   - `runnermesh-hub` handles Unix `SIGTERM` gracefully with WAL `TRUNCATE` checkpoint, exposes strictly read-only `status` preflight distinct from `doctor`, and provides consistent online SQLite `backup`.

## 5. Qualification Boundary

- **Verified (`0.4.0-rc.2`)**: Protocol crate, standalone Linux Hub binary/packaging, Windows Node + Desktop + CLI, scoped duplicate-numeric-ID tests, auth/revocation/replay negative matrix, two-node synthetic loopback E2E, Hub restart recovery, non-blocking stalled-Hub resilience, and public privacy audit.
- **Unproven**: Live Linux server deployment, real multi-workstation enrollment, and `v0.4-B` remote management (not started).
