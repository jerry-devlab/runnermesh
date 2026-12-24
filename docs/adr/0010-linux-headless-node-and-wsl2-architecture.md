# ADR 0010: Unified Headless Linux Node Agent (Cloud Server, WSL2, and Workstation)

- **Status**: Proposed for Owner audit (`RM-V06-V10-DELIVERY-PLAN`)
- **Preserves**: [ADR 0004](0004-g11r-admission-linearization.md), [ADR 0005](0005-local-multi-runner-lifecycle.md), [ADR 0007](0007-windows-native-resource-control.md), [ADR 0008](0008-headless-mesh-monorepo.md), and [ADR 0009](0009-v05-dynamic-capacity-coordination.md).

## Context

Through `0.5.0-rc.1`, RunnerMesh delivers:
- A Windows workstation Node (`runnermesh-agent`, `runnermesh`, `runnermesh-desktop`) with Named Pipe IPC, Windows Credential Manager storage, WinHTTP transport, Win32 Job Object CPU hard-capping, intelligent local activity policy, and Desktop Local/Mesh views.
- A standalone Linux x64 Headless Hub (`runnermesh-hub`) with SQLite WAL, bounded remote management (`v0.4-B`), and deterministic supply-side capacity coordination (`v0.5`).

Two high-value supply topologies remain unserved until Linux can run as a first-class **headless Node Agent**:
1. **Always-on Cloud / Dedicated Linux CI Servers (`linux-server`)**: Provide 24x7 baseline Linux CI capacity while protecting co-hosted server workloads (reverse proxies, databases, containers, or Hubs) from CPU starvation or OOM kills during CI builds.
2. **WSL2 Linux Instances on Interactive Windows Workstations (`linux-wsl2`)**: Allow Windows workstations to contribute Linux CI capacity inside WSL2 without sacrificing human-first responsiveness when the user works, games, or switches to battery power on the Windows host.

Most core domain modules in the root `runnermesh` crate (`AgentCore`, `policy`, `auto_policy`, `admission`, `async_admission`, `runner_reconcile`, `mesh_connector`, `mesh_client`, `node_snapshot`) already compile and pass unit tests on Linux (`ubuntu-latest`). The missing layer is a bounded set of six Linux OS runtime adapters plus a safe WSL2 host-presence bridge.

## Decision

### 1. One Monorepo, One Linux Headless Node Binary, Zero Linux GUI

- Keep the existing monorepo topology from [ADR 0008](0008-headless-mesh-monorepo.md).
- Build and package an independent Linux headless Node bundle (`runnermesh-node-<version>-linux-<arch>.tar.gz`) containing `runnermesh-agent`, `runnermesh` CLI, hardened `systemd` unit/slice templates, example config, `README-LINUX-NODE.md`, `SHA256SUMS`, and `provenance.json`.
- Linux Nodes are strictly headless (no GTK/Tauri/WebView/Web UI). Existing Windows **RunnerMesh Desktop** and cross-platform `runnermesh` CLI remain the sole management frontends via the Headless Hub.
- Keep packaging compatible with external native-file lifecycle managers (`native-files-v1`, non-root dedicated account, `self_update: forbidden`, `on-demand` updates, deterministic rollback).

### 2. Six Bounded Platform Runtime Adapters (No Core Engine Rewrite)

Rather than rewriting `AgentCore` or duplicating policy state machines, implement Linux counterparts behind the six OS boundaries currently gated under `#[cfg(windows)]`:

1. **Outbound HTTPS / TLS (`rustls` + native OS trust roots)**:
   - Implement a pure-Rust `rustls` TLS client for Unix targets powering both `MeshHttpClient` (Hub API) and `GithubRestAdmissionBackend` (GitHub REST `runnermesh-admit` label management).
   - Avoid dynamic OpenSSL ABI coupling so one Linux ELF runs cleanly across Ubuntu 22.04/24.04, Debian 12+, and WSL2 distros.
   - Preserve strict off-loopback HTTPS verification (no certificate bypass; explicit loopback-only test flag).

2. **Local IPC (`Unix Domain Socket` + `SO_PEERCRED`)**:
   - Reuse the exact length-framed JSON `IpcRequest` / `IpcResponse` wire protocol used by Windows Named Pipes.
   - Bind `$XDG_RUNTIME_DIR/runnermesh/agent.sock` (user session / WSL2) or `/run/runnermesh-agent/agent.sock` (systemd service) inside a `0700` owner-only directory with `0600` socket permissions.
   - Verify peer credentials via `SO_PEERCRED` (`peer.uid == geteuid()`), rejecting cross-UID clients fail-closed.

3. **Secret & Credential Custody (`ProtectedFileCredentialStore` + systemd `LoadCredential`)**:
   - Store GitHub PATs and Mesh credentials (`rmn_`, `rmv_`, `rmm_`) in a dedicated `0700` owner-only directory as `0600` files (or read-only `CREDENTIALS_DIRECTORY` via systemd `LoadCredential`).
   - Fail closed on symlinks, wrong UID ownership, or any group/other permission bits (`mode & 0o077 != 0`).
   - Preserve zero plaintext secrets in `agent.json`, argv, env vars, shell history, or logs; reuse identical `rmb_ -> rmn_` stdin/no-echo onboarding.

4. **Runner Discovery & `/proc` Process Tree Observation (`linux_runner_observer`)**:
   - Parse official GitHub Runner `.runner` metadata and inspect `/proc/<pid>/{stat,cmdline,cwd,status}` for exact `Runner.Listener` and `Runner.Worker` processes.
   - Match execution UID and owned work-root before claiming control authority; never weaken Git `safe.directory` or reuse active work roots across UIDs.
   - External or cross-UID systemd services degrade explicitly to `OBSERVE_ONLY` and keep global drain honest/fail-closed, preserving full parity with Windows mixed-identity safety.

5. **Native Resource Control (`cgroup v2` + `setpriority`)**:
   - Probe cgroup v2 mount and writable controller delegation (`cpu`, `memory`) for the owned runner scope/slice without requiring the Agent to run permanently as `root`.
   - Enforce `cpu.max` across the owned Worker cgroup (covering all descendants and immune to PID reuse), optional `nice` priority, and `memory.current` telemetry with optional `memory.high` soft throttling.
   - **Prohibited**: Never set `memory.max` hard OOM kill caps on ordinary CI Workers (preserving the ADR 0007 non-destructive build invariant).
   - When cgroup v2 delegation is absent (e.g., restricted WSL2 or unprivileged containers), degrade explicitly to `nice`-only or `OBSERVE_ONLY` with truthful machine reason codes (`cgroup-v2-unavailable`, `cgroup-delegation-missing`, `cross-uid-external-service`).

6. **Host Telemetry & Environment Profiles (`node_profile`)**:
   - Extend `HostMetricsSampler` on Linux with `/proc/stat` delta CPU utilization and `/proc/loadavg` alongside existing `/proc/meminfo`.
   - Support three explicit runtime profiles (`auto` detection + explicit config lock):
     - `linux-server`: Always-on cloud/dedicated server mode. Disables human desktop/Steam/battery probes; enforces **Co-location Host Pressure Guard** (attribution-aware non-Runner host CPU% and available memory floor) to withdraw `runnermesh-admit` before co-hosted server services suffer starvation, without killing active Workers.
     - `linux-wsl2`: Detected via `/proc/sys/kernel/osrelease` (`WSL2`) / environment signals. Supports both `systemd=true` and non-systemd WSL2 sessions, and optionally consumes the Windows Host Activity Bridge below.
     - `linux-workstation`: Future optional Linux desktop mode (X11/Wayland idle, foreground process, UPower battery).

### 3. Windows ↔ WSL2 Dual-Layer Presence Coupling

Inside WSL2, Linux cannot natively observe Windows keyboard/mouse activity, Steam games, or laptop battery state. To prevent WSL2 Linux CI builds from starving an interactive Windows workstation while keeping zero cross-OS privilege risk:

1. **Layer 1 — Local Offline Read-Only Activity Hint Bridge (`host-activity-hint.json`)**:
   - Windows `runnermesh-agent` atomically writes a small, strictly non-secret, TTL-bounded JSON status hint under its local state directory (`schema_version`, `effective_activity`, `power_context`, `user_mode`, `zen`, `allow_new_work`, `observed_at_unix_ms`, `ttl_secs`, `parent_node_id`).
   - WSL2 `runnermesh-agent` (when opt-in bridge path is configured) reads the file strictly read-only via the WSL mount (`/mnt/c/...`).
   - Zero secrets, zero open TCP ports, works fully offline with `< 2s` reaction time.
   - **Fail-closed freshness**: If the hint file is missing, unreadable, malformed, or older than `ttl_secs`, WSL2 treats host presence as `UNKNOWN` (pauses new admission conservatively rather than assuming idle).

2. **Layer 2 — Hub Shared-Physical-Host Awareness (`parent_node_id`)**:
   - Extend `MeshHostSummary` in `crates/protocol` with `#[serde(default)]` optional fields: `environment` (`windows-workstation` | `linux-server` | `linux-wsl2` | `linux-workstation`), `parent_node_id: Option<String>`, and `load_avg_1m_x100: Option<u32>`.
   - Extend `hub/src/coordinator.rs` so that when a node declares `parent_node_id` matching a known node whose latest fresh snapshot is non-idle (`WORK`, `GAMING`, `HIGH_PERFORMANCE`, `ZEN`, `LOW_BATTERY`) or offline/unknown when coupled, the coordinator skips emitting fill hints to the child WSL2 node and avoids double-counting physical host redundancy.
   - Desktop Mesh UI groups child WSL2 nodes visually under their parent workstation while preserving independent per-node status and controls.

### 4. Security & Trust Boundaries Preserved

- **GitHub Actions remains sole scheduler**: RunnerMesh never parses workflow queues directly to hijack job dispatch, never reimplements Runner protocol, and never terminates active Workers.
- **Public-fork PR safety**: Persistent cloud Linux servers and personal workstations MUST NOT execute arbitrary untrusted public-fork PR code by default; public PR CI remains GitHub-hosted unless an explicit isolated/disposable execution boundary is qualified separately.
- **Zero protocol breakage**: All `crates/protocol` additions are additive `#[serde(default)]`; existing `0.5.0-rc.1` Hubs and Windows Nodes interoperate cleanly during rolling upgrades.

## Consequences

- **Positive**: One clean Rust codebase powers Windows workstations, always-on cloud Linux CI servers, and host-coupled WSL2 Linux runners, all observable and coordinated from the single existing Desktop/CLI + Headless Hub.
- **Trade-offs**: Adds `rustls` (pure Rust TLS) to Unix builds and introduces Linux-specific OS adapter modules, increasing CI test surface on `ubuntu-latest` while keeping Windows builds untouched.
- **Deferred**: macOS Node Agent, D1 cross-controller handoff, Headscale/Tailscale overlay automation, and untrusted-fork ephemeral VM/container execution remain explicitly out of scope for `v0.6` and are tracked in [RM-V06-V10-DELIVERY-PLAN.md](../../goals/RM-V06-V10-DELIVERY-PLAN.md).
