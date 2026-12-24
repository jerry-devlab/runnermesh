# Goal: `RM-V06A-LINUX-HEADLESS-NODE-001` — Linux Headless Node Agent (Cloud Server & Standalone WSL2) + Desktop Supply Profile UI

- **Authoritative Repo**: `https://github.com/jerry-devlab/runnermesh`
- **Starting Predecessor**: Protected `main` after merging the `RM-V06-V10-DELIVERY-PLAN` planning PR (baseline source `0.5.0-rc.1` = `0a20cc6d5ce023906b9f59177cdac7803b1822fd`)
- **Target Candidate**: `0.6.0-rc.1`
- **Architecture Authority**: [ADR 0010](../docs/adr/0010-linux-headless-node-and-wsl2-architecture.md), [RM-V06-V10-DELIVERY-PLAN.md](RM-V06-V10-DELIVERY-PLAN.md)
- **Active Budget**: 10–14 h active engineering time (18 h hard cap; CI wait excluded)
- **Production Mutation Authority**: `PRODUCTION_MUTATION=false` (source, CI, and isolated Linux/Windows sandboxes only)
- **Risk Vector**: `CODE_CHANGED, PROBE_OR_POLICY_CHANGED, RUNNER_CONTROL_CHANGED, USER_PERSISTENT_CONFIG_CHANGED, INSTALL_ACTIVATION_CHANGED, SECURITY_PRIVACY_CHANGED`

## Allowed Subsystems & Files

- `Cargo.toml`, `Cargo.lock`, `crates/protocol/`, `hub/` (additive `#[serde(default)]` host environment metadata only)
- `src/` (Unix/Linux transport, credential custody, UDS IPC, `/proc` runner observer, `cgroup v2` resource control, Linux host metrics & server co-location guard, Linux headless agent runtime, CLI support)
- `desktop/` (Mesh `supply_profile` editor UI + OS/environment badge, preserving CN/EN and zero raw tokens in renderer)
- `packaging/linux-node/` (new Linux headless Node systemd unit, slice, config example, `README-LINUX-NODE.md`)
- `packaging/windows/`, `packaging/linux-hub/`, `.github/workflows/ci.yml` (active version alignment + new `runnermesh-node-0.6.0-rc.1-linux-x64.tar.gz` build/smoke/artifact upload; **NEVER touch frozen `.github/workflows/rc-candidate.yml`**)
- `tests/`, `docs/`, `goals/RM-V0_1-EXECUTION-STATUS.md`, `README.md`, `README.zh-CN.md`

## Detailed Development & Acceptance Checklist

### G00 — Baseline Audit & Protocol Compatibility Seam
- [ ] Verify clean isolated worktree on `feat/v06a-linux-headless-node`, prior `main` CI green, and read-only host sanity.
- [ ] Add strictly backwards-compatible `#[serde(default)]` fields to `crates/protocol/src/lib.rs`:
  - `MeshHostSummary.environment: Option<String>` (`windows-workstation` | `linux-server` | `linux-wsl2` | `linux-workstation`)
  - `MeshHostSummary.load_avg_1m_x100: Option<u32>`
  - Linux cgroup v2 capability readback fields on `MeshResourceCapabilitiesSummary` (preserving all existing Windows fields).
- [ ] Add protocol compatibility tests proving a `0.5.0-rc.1` Hub decodes `0.6.0-rc.1` payloads and a `0.6.0-rc.1` Hub decodes `0.5.0-rc.1` payloads cleanly.

### G01 — Pure-Rust `rustls` HTTPS Transport & Protected Linux Credential Store
- [ ] Add `[target.'cfg(unix)'.dependencies]` pure-Rust `rustls` TLS client (native OS roots + strict TLS 1.2/1.3; zero OpenSSL ABI dependency; zero certificate bypass off-loopback).
- [ ] Wire Linux HTTPS transport into BOTH:
  - `src/mesh_client.rs` (outbound Hub API, preserving loopback-only insecure test exception and secret-free URL/header rules), and
  - `src/github_transport.rs` / `src/admission.rs` (GitHub REST `runnermesh-admit` exact-runner label readback/put/delete).
- [ ] Implement `src/linux_credential.rs` (`ProtectedFileCredentialStore` + systemd `CREDENTIALS_DIRECTORY` / `LoadCredential` read support):
  - Enforces `0700` directory and `0600` regular file owned by current UID, rejecting symlinks, wrong UID, or `mode & 0o077 != 0` fail-closed.
  - Supports `runnermesh mesh init-identity`, `register --bootstrap-stdin`, `viewer-setup --token-stdin`, `manager-setup --token-stdin`, `delete-credential`, and GitHub PAT key storage on Linux with zero raw tokens in argv, env, config JSON, or logs.
- [ ] Unit & negative tests: symlink refusal, `0644` refusal, missing file `CredentialUnavailable`, raw-token-in-key refusal, roundtrip read/write/delete in isolated temp dir.

### G02 — Unix Domain Socket IPC (`SO_PEERCRED`) & Headless Linux Agent Runtime
- [ ] Implement Unix Domain Socket transport in `src/ipc.rs`:
  - Default socket path: `$XDG_RUNTIME_DIR/runnermesh/agent.sock` (fallback `$HOME/.local/state/runnermesh/agent.sock`) or explicit `--socket` / `/run/runnermesh-agent/agent.sock` for systemd services.
  - Enforces `0700` parent directory, `0600` socket mode, stale-socket safe cleanup (only after proving no active peer listener), and `SO_PEERCRED` check (`peer.uid == geteuid()`).
  - Reuses exact length-framed JSON `IpcRequest`/`IpcResponse` contract with `runnermesh` CLI (`status`, `mode`, `zen`, `doctor`, `runners`, `mesh`).
- [ ] Implement `src/linux_agent_runtime.rs` and wire `src/bin/runnermesh-agent.rs` for `#[cfg(target_os = "linux")]`:
  - Single-instance `flock` lock file per config/data root.
  - Clean `SIGINT`/`SIGTERM` graceful shutdown (flushing state, detaching connector without blocking, removing owned socket).
  - Zero GUI/tray dependencies; non-blocking background admission sync + Mesh connector loops.
- [ ] Extend `src/host_metrics.rs` on Linux with `/proc/stat` delta CPU utilization (`0..=100`) and `/proc/loadavg` (`load_avg_1m_x100`), with deterministic wrap/overflow tests.

### G03 — Linux `/proc` Runner Discovery, Observer & `cgroup v2` Resource Control
- [ ] Implement `src/linux_runner_observer.rs`:
  - Discovers official Linux GitHub Runners via `.runner` metadata + `/proc/<pid>/{cmdline,cwd,status,stat}`.
  - Verifies exact execution UID and owned work-root; identifies `Runner.Listener` (listening/stopped) and `Runner.Worker` (busy vs absent) with zero destructive signaling.
  - Cross-UID / inaccessible `actions.runner.*.service` units degrade honestly to `OBSERVE_ONLY` and preserve fail-closed global drain semantics.
- [ ] Implement `src/linux_resource_control.rs`:
  - Probes cgroup v2 mount (`/sys/fs/cgroup/cgroup.controllers`) and delegated writable sub-cgroup for the current UID/slice.
  - Applies `cpu.max` (`<quota_us> 100000`) to owned Worker cgroup, optional `setpriority(nice)`, and reads `memory.current` + optional `memory.high` soft throttling.
  - **Hard invariant**: NEVER write `memory.max` hard OOM caps on ordinary CI Workers; never force-kill Workers; restore only controller-modified attributes when disabled.
  - Explicit truthful degradation (`cgroup-v2-unavailable`, `cgroup-delegation-missing`, `cross-uid-external-service`) when cgroup delegation is unavailable (e.g., restricted WSL2).
- [ ] Isolated Linux tests proving: synthetic Worker child process tree CPU throttling under delegated cgroup v2 or explicit `OBSERVE_ONLY` fallback, PID-reuse safety, and zero interference with unrelated processes.

### G04 — Server Co-Location Pressure Guard, WSL2 Detection & Desktop Supply Profile UI
- [ ] Add `NodeProfile` (`auto` | `linux-server` | `linux-wsl2` | `linux-workstation`) and `ServerGuardConfig` (default enabled for `linux-server`, opt-in thresholds: `max_non_runner_cpu_percent`, `min_available_memory_mib`, `protect_debounce_secs`, `recover_cooldown_secs`):
  - Auto-detect WSL2 via `/proc/sys/kernel/osrelease` (`microsoft-standard-WSL2`) and systemd via `/run/systemd/system`.
  - In `linux-server` mode, disable human desktop/Steam/battery probes and enforce host co-location pressure protection (withdraws `runnermesh-admit` when non-Runner host load or low free memory threatens co-hosted services; preserves active Workers).
  - In standalone `linux-wsl2` mode (prior to v0.6-B Windows bridge), truthfully report `environment = "linux-wsl2"` and honor local mode/Zen/resource limits and Hub coordination opt-in.
- [ ] Complete Desktop Mesh **Supply Profile Editor UI** (`desktop/src/MeshPanel.svelte`, `desktop/src/mesh.ts`, `desktop/src-tauri/`):
  - Editable local `priority_weight`, `max_admitted_runners`, `battery_contribution_allowed`, `capability_tags` (validated before IPC save, CN/EN labels) + environment badge (`Windows` / `Linux Server` / `WSL2`) in Mesh node cards.

### G05 — Independent Linux x64 Node Packaging, CI, Review & Candidate Delivery
- [ ] Add `packaging/linux-node/` (`runnermesh-node.service`, `runnermesh-runners.slice`, `config.example.json`, `README-LINUX-NODE.md` covering Cloud Server systemd/JIT-compatible install + WSL2 systemd & non-systemd setup + public-fork security boundary).
- [ ] Extend `.github/workflows/ci.yml` (`ubuntu-latest`) to:
  - Run full Linux Node unit + UDS IPC + protected-vault + `/proc` observer + loopback Hub E2E tests and `clippy -D warnings`.
  - Build, smoke-test (`runnermesh-agent --version`, `runnermesh --version`, UDS loopback smoke), package, checksum, and upload `runnermesh-node-0.6.0-rc.1-linux-x64.tar.gz` + `SHA256SUMS` + `provenance.json`.
- [ ] Align active versions to `0.6.0-rc.1` (leaving `.github/workflows/rc-candidate.yml` untouched).
- [ ] Obtain independent non-author exact-head read-only security/concurrency/privacy review (`VERDICT=PASS`), pass 6/6 PR CI, merge via branch protection, verify post-merge `main` CI 6/6 PASS, and download/SHA-256-verify all 3 exact `main` hosted artifacts (Windows Node, Linux Hub, Linux Node).
- [ ] Update `docs/roadmap.md`, `goals/RM-V0_1-EXECUTION-STATUS.md`, `README.md`, `README.zh-CN.md`.

## Explicit Non-Goals
- No Windows ↔ WSL2 hint file bridge yet (deferred to `RM-V06B`).
- No Linux GUI or Web Console.
- No live cloud server or live workstation mutation (`PRODUCTION_MUTATION=false`).
- No public GitHub Tag or Release.

## Stop Conditions & Receipt
- Stop after exact `main` `0.6.0-rc.1` triple artifacts (Windows Node, Linux Hub, Linux Node) are verified, or immediately on 3 failed distinct repair cycles, missing independent review, or hard budget exhaustion.
- Emit standard `AGENTS.md §18` receipt with `NEXT_GOAL=RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001`.
