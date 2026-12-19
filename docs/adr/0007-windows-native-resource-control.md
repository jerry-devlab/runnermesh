# ADR 0007 — Windows Native Resource Control (`v0.2-B`)

- **Status**: Accepted (v0.2-B implementation on consolidated `main`)
- **Date**: 2026-12-19
- **Supersedes**: Read-only planning placeholder in `docs/resource-policy.md` (retains `src/resource_policy_probe.rs` read-only baseline compatibility)

---

## 1. Context

RunnerMesh already manages GitHub Actions admission (`runnermesh-admit` + two-phase withdrawal) and local multi-runner lifecycles without force-killing active `Runner.Worker` processes. However, when a user switches from `Idle` to `Work`, `Gaming`, `Zen`, or `Maintenance` while a CI build is already running, an unthrottled build tree (compilers, linkers, test runners) can compete aggressively with foreground interactivity until it finishes naturally.

`v0.2-B` introduces Windows native resource control integrated directly into the existing user-session Agent Core (`Observe -> Decide -> Reconcile`) without adding a separate daemon or requiring permanent Administrator elevation.

---

## 2. Core Architectural Decisions

### 2.1 Strict Independence from Admission Control
Resource throttling and GitHub Actions admission are **two orthogonal dimensions**:
- Configuring a CPU cap for `Work` or `Gaming` never flips `AdmissionDecision.allow_new_work` to `true`.
- Resource throttling never substitutes for removing `runnermesh-admit` during `Work`, `Gaming`, `Zen`, `Maintenance`, or `HardSafety` states.
- Resource control failures are isolated to `RunnerResourceControlStatus` and never break or abort Runner admission or lifecycle reconciliation.

### 2.2 Scope: Owned User-Session Worker Process Trees (No Permanent Elevation)
- **Primary target**: Ordinary standard-user session `Runner.Worker.exe` process trees whose executable path lies under the enrolled `runner_home\bin\Runner.Worker.exe`, whose token user matches the current interactive user (`user_matches_current == Some(true)`), and whose `creation_time_us` is verified monotonically against its parent `Runner.Listener.exe`.
- **External Windows Service Runners**: Service-backed runners executing under a distinct service identity (e.g. `NETWORK SERVICE` in Session 0) cannot be safely mutated from a standard-user session without UAC elevation. They degrade explicitly to `ResourceEnforcementState::ObserveOnly` (`reason_code: "resource-external-service-observe-only"`).
- **Zero forced restarts**: RunnerMesh never terminates or restarts an active `Runner.Worker` merely to attach a Job Object.

### 2.3 Win32 Mechanisms & Capability Boundaries

| Mechanism | Win32 API | Scope & Behavior | Safety / Degradation Rule |
|---|---|---|---|
| **Job Object Containment** | `CreateJobObjectW`, `AssignProcessToJobObject`, `IsProcessInJob` | Holds unnamed Job Object per active tracked Worker; child processes spawned by the Worker inherit membership automatically; already-running verified descendants are attached idempotently. | **NEVER** sets `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Closing/restarting the Agent never kills the Worker. On Windows 8+ (Build >= 9200), nested Job Objects succeed natively when a process is already in an outer Job. If `AssignProcessToJobObject` is denied (`ERROR_ACCESS_DENIED`), degrades cleanly to per-process priority/EcoQoS (`PartiallyEnforced`) or `ObserveOnly`. |
| **CPU Rate Hard Cap** | `SetInformationJobObject` / `QueryInformationJobObject` (`JobObjectCpuRateControlInformation`, `HARD_CAP`) | `CpuRate = percent * 100` (5%–99%); `ControlFlags = 0` releases cap cleanly back to unrestricted. Applies across the entire Worker + child build tree. | Verified by kernel readback (`QueryInformationJobObject`). In nested job hierarchies, Windows scales child rate relative to any parent job rate cap. |
| **Process Priority** | `SetPriorityClass` / `GetPriorityClass` | `Normal`, `BelowNormal`, `Idle` across root Worker and verified descendants. | Verified by kernel readback (`GetPriorityClass`); tracks only controller-mutated attributes so disable/release restores original values (including non-Job degraded targets) without touching unmutated processes. |
| **EcoQoS / Efficiency Mode** | `SetProcessInformation` / `GetProcessInformation` (`ProcessPowerThrottling`, `EXECUTION_SPEED`) | Supported on Windows 10 2004+ (Build >= 19041) and Windows 11; schedules background CI threads onto power-efficient cores / lower frequencies on hybrid CPUs. | Verified by kernel readback (`GetProcessInformation`); tracks only controller-mutated attributes so disable/release restores original state and stays strictly observe-only once disabled; degrades cleanly if unsupported. |
| **Memory Monitoring & Soft Budget** | `QueryInformationJobObject(JobObjectBasicProcessIdList)` + `K32GetProcessMemoryInfo` | Sums working set and peak working set across the tracked process tree; compares against optional `memory_soft_budget_mib` for over-budget feedback. | **No hard memory commit limit (`JOB_OBJECT_LIMIT_JOB_MEMORY`) on normal runner profiles** so active CI builds are never abruptly OOM-killed. Hard commit limits exist only behind an explicit `IsolatedMemoryLimitContract` for isolated test harnesses. |

### 2.4 PID Reuse & Process Tree Verification
- Every tracked binding stores `(root_pid, creation_time_us)`.
- Before any mutation, `OpenProcess` is immediately validated against `GetProcessTimes` exact `creation_time_us`; any mismatch drops the stale binding and reports `Refused` (`resource-pid-reuse-detected`).
- Descendant enumeration via ToolHelp BFS enforces `user_matches_current == Some(true)` and monotonic lifetime ordering (`child.creation_time_us >= parent.creation_time_us`), rejecting recycled PIDs as false children.
- Exited Workers are pruned automatically on reconcile, closing stale Job Object handles without leaking kernel handles.

### 2.5 Mode Precedence & Configurable Presets
Precedence for selecting the active `ResourcePolicyProfileKey`:
1. `ZenOverride::Enabled` -> `zen`
2. `UserMode::Maintenance` -> `maintenance`
3. Explicit mode: `force-ci`, `idle`, `gaming`, `work`
4. `UserMode::Auto` -> reuses normalized `ProbeSnapshot` and `HardSafetyState`:
   - `steam-game` Active -> `gaming`
   - `HardSafety != Clear`, or any other enabled probe Active/Unknown, or no enabled probes -> `work` (conservative)
   - `user-activity` Inactive and remaining probes Inactive/Unavailable -> `idle`

All mode profiles (`cpu_max_percent`, `priority_class`, `eco_qos`, `memory_soft_budget_mib`) are persisted in `AgentConfig.resource_policy` (with `#[serde(default)]` backward compatibility for existing `agent.json` files; `enabled` defaults to `false` so fresh installs and legacy config upgrades start in safe observe-only mode until the user explicitly opts in) and exposed through typed Named Pipe IPC commands (`set-resource-policy`, `reset-resource-policy-defaults`, `reverify-resource-control`). Starting preset values are configurable recommendations, never rigid non-tunable contracts.

### 2.6 Target Policy vs Actual Effective Policy
`AgentSnapshot` explicitly separates:
- `resource_policy` (persisted user intent per mode)
- `resource_capabilities` (probed host capabilities with harmless zero-process kernel self-check)
- `active_resource_profile` & `active_resource_reason_code` (resolved workstation target)
- `runner_resource_controls` (per-runner kernel-verified `effective_state`, `effective_cpu_max_percent`, `effective_priority_class`, `effective_eco_qos`, `job_object_attached`, `tracked_worker_pid`, `tracked_process_count`, memory working set / peak / soft budget exceeded, and machine `reason_code`). Whole-tree `Enforced` is reported only when root and live child/Job-member operations succeed; any live child Job-assignment or attribute write/readback failure degrades truthfully to `PartiallyEnforced` (`resource-child-job-assign-failed` / `resource-child-attribute-apply-failed`).

### 2.7 Agent Restart & Recovery
Because `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` is never set:
- Graceful Agent stop releases CPU caps, restores `Normal` priority and clears EcoQoS on verified alive processes, and closes Job handles without disturbing running Workers.
- Unexpected Agent termination closes the Job handles automatically without killing the Worker; on restart, the Agent re-discovers the still-running Worker by `(runner_home, pid, creation_time_us)` and cleanly re-binds a fresh Job Object.
