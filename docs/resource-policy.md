# Resource policy

RunnerMesh normalizes policy **intent**, without claiming that Windows and Linux expose identical controls. This is semantic portability, not fake equivalence.

## Implemented Windows native backend (`v0.2-B`)

See [ADR 0007](adr/0007-windows-native-resource-control.md) for the complete architecture, safety invariants, and capability boundaries.

- **Scope**: Standard-user session `Runner.Worker.exe` process trees owned by the current interactive user (no permanent Administrator elevation required). Cross-identity Windows Service runners degrade explicitly to `OBSERVE_ONLY`.
- **Mechanisms**:
  - Windows Job Object containment (nested Job Objects supported on Windows 8+, **never** setting `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and never restarting active Workers).
  - Job Object CPU hard rate cap (`JobObjectCpuRateControlInformation`, configurable 5%–100% or unrestricted) verified via `QueryInformationJobObject`.
  - Process priority (`normal`, `below-normal`, `idle`) verified via `GetPriorityClass`.
  - EcoQoS (`ProcessPowerThrottling` / `EXECUTION_SPEED`) where supported on Windows 10 2004+ / Windows 11, verified via `GetProcessInformation`.
  - Process-tree memory working-set / peak monitoring with optional configurable soft budget warning (`memory_soft_budget_mib`). Hard memory commit limits are **disabled** on normal runner profiles so active CI builds are never abruptly OOM-killed.
- **Separation from admission**: Resource control and GitHub Actions `runnermesh-admit` admission are strictly independent dimensions. Throttling never grants new work and never substitutes for two-phase admission withdrawal.
- **Opt-in default**: `AgentConfig.resource_policy.enabled` defaults to `false` (observe-only) for fresh installs and legacy `agent.json` upgrades until the user explicitly enables resource control. When disabled, the controller restores only attributes it previously mutated (including degraded non-Job targets) and remains strictly read-only thereafter.
- **Target vs effective truth**: `AgentSnapshot` reports persisted `resource_policy`, dynamically probed `resource_capabilities`, active resolved profile, and per-runner kernel-verified `runner_resource_controls` with explicit machine `reason_code`s for `OBSERVE_ONLY`, `PARTIALLY_ENFORCED` (including live child Job-attachment or attribute failures), `UNSUPPORTED`, and `REFUSED`.

## Mode precedence & v0.3 Intelligent Auto profiles

1. `HardSafety` (`Unsafe`/`Unknown` always fails closed for admission and applies conservative resource throttling; cannot be bypassed by `ForceCi`).
2. `Zen` override (`zen` profile — admission withdrawn; naturally-finishing Worker receives Zen resource profile).
3. `Maintenance` (`maintenance` profile).
4. Explicit mode (`force-ci`, `idle`, `gaming`, `work`, with configurable battery override boundary for `force-ci`).
5. `Auto`:
   - **Legacy Auto Lite (default, `auto_policy.enhanced_enabled = false`)**: reuses normalized `ProbeSnapshot` and `HardSafetyState` (`steam-game` selects `gaming`, active/uncertain/hard-safety selects `work`, verified idle selects `idle`).
   - **v0.3 Enhanced Auto (opt-in, `auto_policy.enhanced_enabled = true`)**: evaluates normalized `WorkstationEvidence` (input idle, same-user foreground executable basename, Steam `RunningAppID`, user-defined exact non-Steam `AppRule`s, AC/battery power, session lock & sleep/resume freshness) with hysteresis/cooldown. Battery context selects the configurable `battery` resource profile (`30%` CPU cap, `below-normal` priority, `EcoQoS` enabled by default) when active work is running and `resource_policy.enabled = true`. `HighPerformance` app rules map to configurable `gaming` or `work` profile. Admission and resource control remain strictly decoupled.

## Future Linux backend (`v0.8`)

A future Linux backend may use cgroup v2, systemd scopes or slices, `nice`, and CPU, memory, I/O, or task controls. It will report its real platform capabilities rather than pretending Windows/Linux equivalence.
