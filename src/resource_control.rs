//! Windows native resource control for owned user-session Runner process trees (v0.2-B).
//!
//! Architecture & safety invariants:
//! - Resource policy and GitHub Actions admission (`runnermesh-admit`) are strictly
//!   independent dimensions. Throttling never grants admission and never replaces
//!   two-phase admission withdrawal.
//! - Ordinary standard-user execution only; never requires UAC or permanent elevation.
//! - Cross-identity Windows Service runners degrade explicitly to `ObserveOnly`.
//! - Never sets `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and never terminates or restarts
//!   an active `Runner.Worker` process to attach a Job Object.
//! - Every process handle is verified against expected `creation_time_us` to defeat
//!   PID reuse before mutating any kernel resource property.
//! - Production runner profiles never apply hard memory commit limits that could OOM-kill
//!   active CI builds; memory uses working-set monitoring and soft budget feedback.
//!   Hard memory commit limits exist only behind an explicit isolated test contract.
//! - Effective policy is read back from the Windows kernel (`QueryInformationJobObject`,
//!   `GetPriorityClass`, `GetProcessInformation`) rather than mirroring target config.

use std::collections::BTreeMap;
#[cfg(any(windows, test))]
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{
    HardSafetyState, ProbeRuntimeState, ProbeSnapshot, ReasonCode, RegistryBackendBinding,
    RunnerRecord, UserMode, ZenOverride,
};

/// Minimum configurable CPU hard cap percentage (5% = CpuRate 500).
pub const MIN_CPU_MAX_PERCENT: u8 = 5;
/// Maximum configurable CPU hard cap percentage (100% = unrestricted).
pub const MAX_CPU_MAX_PERCENT: u8 = 100;
/// Minimum configurable soft memory budget in MiB.
pub const MIN_MEMORY_SOFT_BUDGET_MIB: u64 = 64;

/// Target Windows process priority class (non-localized machine vocabulary).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResourcePriorityClass {
    #[default]
    Normal,
    BelowNormal,
    Idle,
}

/// Stable policy profile selector corresponding to Workstation modes & overrides.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum ResourcePolicyProfileKey {
    #[default]
    Idle,
    ForceCi,
    Work,
    Gaming,
    Zen,
    Maintenance,
    Battery,
}

/// Configurable per-mode resource coexistence policy.
///
/// Hard memory commit limits are deliberately omitted from normal runner profiles
/// so active CI builds cannot be abruptly OOM-terminated to protect foreground UX.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModeResourcePolicy {
    /// Optional CPU hard cap percentage (`5..=100`; `None` or `Some(100)` means no cap).
    pub cpu_max_percent: Option<u8>,
    /// Target Windows process priority class.
    pub priority_class: ResourcePriorityClass,
    /// Enable Windows EcoQoS (`PROCESS_POWER_THROTTLING_EXECUTION_SPEED`) when supported.
    pub eco_qos: bool,
    /// Optional soft memory working-set budget in MiB (monitoring & over-budget feedback only).
    pub memory_soft_budget_mib: Option<u64>,
}

impl ModeResourcePolicy {
    pub fn unrestricted() -> Self {
        Self {
            cpu_max_percent: None,
            priority_class: ResourcePriorityClass::Normal,
            eco_qos: false,
            memory_soft_budget_mib: None,
        }
    }

    pub fn is_unrestricted(&self) -> bool {
        let no_cpu_cap = self
            .cpu_max_percent
            .is_none_or(|pct| pct >= MAX_CPU_MAX_PERCENT);
        no_cpu_cap && self.priority_class == ResourcePriorityClass::Normal && !self.eco_qos
    }

    pub fn normalized_cpu_cap(&self) -> Option<u8> {
        self.cpu_max_percent
            .filter(|&pct| pct < MAX_CPU_MAX_PERCENT)
    }

    pub fn validate(&self) -> Result<(), ReasonCode> {
        if let Some(pct) = self.cpu_max_percent {
            if !(MIN_CPU_MAX_PERCENT..=MAX_CPU_MAX_PERCENT).contains(&pct) {
                return Err(static_reason("resource-cpu-percent-out-of-range"));
            }
        }
        if let Some(mib) = self.memory_soft_budget_mib {
            if mib < MIN_MEMORY_SOFT_BUDGET_MIB {
                return Err(static_reason("resource-memory-budget-too-small"));
            }
        }
        Ok(())
    }
}

/// Persistent user configuration for Windows native resource coexistence.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResourcePolicyConfig {
    /// Master enable switch for applying native resource controls to eligible user-session Workers.
    pub enabled: bool,
    pub idle: ModeResourcePolicy,
    pub force_ci: ModeResourcePolicy,
    pub work: ModeResourcePolicy,
    pub gaming: ModeResourcePolicy,
    pub zen: ModeResourcePolicy,
    pub maintenance: ModeResourcePolicy,
    #[serde(default = "default_battery_resource_policy")]
    pub battery: ModeResourcePolicy,
}

fn default_battery_resource_policy() -> ModeResourcePolicy {
    ModeResourcePolicy {
        cpu_max_percent: Some(30),
        priority_class: ResourcePriorityClass::BelowNormal,
        eco_qos: true,
        memory_soft_budget_mib: None,
    }
}

impl Default for ResourcePolicyConfig {
    fn default() -> Self {
        Self {
            // Default to observe-only on fresh installs and legacy config upgrades;
            // active Windows resource throttling requires explicit user opt-in.
            enabled: false,
            idle: ModeResourcePolicy::unrestricted(),
            force_ci: ModeResourcePolicy::unrestricted(),
            // Recommended foreground-friendly configurable starting presets (never rigid contracts;
            // user-configurable through CLI/Desktop/agent.json).
            work: ModeResourcePolicy {
                cpu_max_percent: Some(50),
                priority_class: ResourcePriorityClass::BelowNormal,
                eco_qos: false,
                memory_soft_budget_mib: None,
            },
            gaming: ModeResourcePolicy {
                cpu_max_percent: Some(20),
                priority_class: ResourcePriorityClass::Idle,
                eco_qos: true,
                memory_soft_budget_mib: None,
            },
            zen: ModeResourcePolicy {
                cpu_max_percent: Some(25),
                priority_class: ResourcePriorityClass::Idle,
                eco_qos: true,
                memory_soft_budget_mib: None,
            },
            maintenance: ModeResourcePolicy {
                cpu_max_percent: Some(30),
                priority_class: ResourcePriorityClass::BelowNormal,
                eco_qos: true,
                memory_soft_budget_mib: None,
            },
            battery: default_battery_resource_policy(),
        }
    }
}

impl ResourcePolicyConfig {
    pub fn profile(&self, key: ResourcePolicyProfileKey) -> &ModeResourcePolicy {
        match key {
            ResourcePolicyProfileKey::Idle => &self.idle,
            ResourcePolicyProfileKey::ForceCi => &self.force_ci,
            ResourcePolicyProfileKey::Work => &self.work,
            ResourcePolicyProfileKey::Gaming => &self.gaming,
            ResourcePolicyProfileKey::Zen => &self.zen,
            ResourcePolicyProfileKey::Maintenance => &self.maintenance,
            ResourcePolicyProfileKey::Battery => &self.battery,
        }
    }

    pub fn validate(&self) -> Result<(), ReasonCode> {
        self.idle.validate()?;
        self.force_ci.validate()?;
        self.work.validate()?;
        self.gaming.validate()?;
        self.zen.validate()?;
        self.maintenance.validate()?;
        self.battery.validate()?;
        Ok(())
    }
}

/// Host support disposition for one native resource control dimension.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CapabilitySupport {
    Supported,
    Unsupported,
    Degraded,
    #[default]
    Unknown,
}

/// Probed host capabilities for Windows native resource control.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceControlCapabilities {
    pub platform_is_windows: bool,
    pub windows_build: u32,
    pub logical_cpu_count: u32,
    pub job_object_cpu_rate: CapabilitySupport,
    pub nested_job_objects: CapabilitySupport,
    pub process_priority: CapabilitySupport,
    pub eco_qos: CapabilitySupport,
    pub memory_monitoring: CapabilitySupport,
    /// Stable token describing memory hard limit contract (`isolated-contract-only`).
    pub memory_hard_limit_policy: String,
    /// Standard-user session control does not require UAC elevation.
    pub requires_elevation: bool,
    pub notes: Vec<String>,
    /// Linux cgroup v2 `cpu.max` readback (`None` on Windows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_v2_cpu_max: Option<CapabilitySupport>,
    /// Linux cgroup v2 `memory.current` readback (`None` on Windows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_v2_memory_current: Option<CapabilitySupport>,
    /// Linux cgroup v2 `memory.high` soft-throttle readback (`None` on Windows; never `memory.max`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_v2_memory_high: Option<CapabilitySupport>,
    /// Linux cgroup v2 writable delegation status (`None` on Windows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_v2_delegation: Option<CapabilitySupport>,
}

/// Actual runtime enforcement disposition for one runner (never conflated with target intent).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ResourceEnforcementState {
    Disabled,
    IdleNoWorker,
    Unrestricted,
    Enforced,
    PartiallyEnforced,
    ObserveOnly,
    Unsupported,
    Refused,
}

/// Per-runner target vs kernel-verified effective resource control state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerResourceControlStatus {
    pub local_runner_key: String,
    pub backend_kind: String,
    pub target_profile: ResourcePolicyProfileKey,
    pub target_policy: ModeResourcePolicy,
    pub effective_state: ResourceEnforcementState,
    /// Kernel-verified CPU hard cap read back via `QueryInformationJobObject` (`None` = uncapped).
    pub effective_cpu_max_percent: Option<u8>,
    /// Kernel-verified priority class read back via `GetPriorityClass`.
    pub effective_priority_class: Option<ResourcePriorityClass>,
    /// Kernel-verified EcoQoS state read back via `GetProcessInformation(ProcessPowerThrottling)`.
    pub effective_eco_qos: Option<bool>,
    pub job_object_attached: bool,
    pub tracked_worker_pid: Option<u32>,
    pub tracked_process_count: u32,
    pub memory_working_set_bytes: Option<u64>,
    pub memory_peak_working_set_bytes: Option<u64>,
    pub memory_soft_budget_mib: Option<u64>,
    pub memory_soft_budget_exceeded: Option<bool>,
    pub reason_code: Option<ReasonCode>,
    pub last_verified_unix_ms: u64,
}

/// Deterministic resolved target policy selected by workstation mode, Zen, hard safety, and probes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedResourceTarget {
    pub profile: ResourcePolicyProfileKey,
    pub policy: ModeResourcePolicy,
    pub reason_code: ReasonCode,
}

/// Resolves the active resource profile using the frozen RunnerMesh precedence order:
/// Zen > Maintenance > explicit mode (`ForceCi` / `Idle` / `Gaming` / `Work`) > conservative `Auto`.
///
/// Strictly independent from admission control: this function NEVER grants new work
/// and NEVER replaces `runnermesh-admit` withdrawal.
pub fn resolve_resource_policy(
    config: &ResourcePolicyConfig,
    user_mode: UserMode,
    zen: ZenOverride,
    hard_safety: HardSafetyState,
    probes: &[ProbeSnapshot],
) -> ResolvedResourceTarget {
    if hard_safety == HardSafetyState::Unsafe {
        return ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Work,
            policy: config.work.clone(),
            reason_code: static_reason("resource-hard-safety-unsafe"),
        };
    }

    if zen == ZenOverride::Enabled {
        return ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Zen,
            policy: config.zen.clone(),
            reason_code: static_reason("resource-zen-override"),
        };
    }

    match user_mode {
        UserMode::Maintenance => ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Maintenance,
            policy: config.maintenance.clone(),
            reason_code: static_reason("resource-manual-maintenance"),
        },
        UserMode::ForceCi => ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::ForceCi,
            policy: config.force_ci.clone(),
            reason_code: static_reason("resource-manual-force-ci"),
        },
        UserMode::Idle => ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Idle,
            policy: config.idle.clone(),
            reason_code: static_reason("resource-manual-idle"),
        },
        UserMode::Gaming => ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Gaming,
            policy: config.gaming.clone(),
            reason_code: static_reason("resource-manual-gaming"),
        },
        UserMode::Work => ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Work,
            policy: config.work.clone(),
            reason_code: static_reason("resource-manual-work"),
        },
        UserMode::Auto => resolve_auto_resource_policy(config, hard_safety, probes),
    }
}

fn resolve_auto_resource_policy(
    config: &ResourcePolicyConfig,
    hard_safety: HardSafetyState,
    probes: &[ProbeSnapshot],
) -> ResolvedResourceTarget {
    let enabled: Vec<&ProbeSnapshot> = probes.iter().filter(|probe| probe.enabled).collect();
    if enabled.is_empty() {
        return ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Work,
            policy: config.work.clone(),
            reason_code: static_reason("resource-auto-no-enabled-probes"),
        };
    }
    if enabled.iter().any(|probe| {
        probe.id.as_str() == "steam-game" && probe.runtime_state == ProbeRuntimeState::Active
    }) {
        return ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Gaming,
            policy: config.gaming.clone(),
            reason_code: static_reason("resource-auto-gaming-active"),
        };
    }
    if hard_safety != HardSafetyState::Clear {
        return ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Work,
            policy: config.work.clone(),
            reason_code: static_reason("resource-auto-hard-safety"),
        };
    }
    if enabled
        .iter()
        .any(|probe| probe.runtime_state == ProbeRuntimeState::Active)
    {
        return ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Work,
            policy: config.work.clone(),
            reason_code: static_reason("resource-auto-activity-active"),
        };
    }
    if enabled
        .iter()
        .any(|probe| probe.runtime_state == ProbeRuntimeState::Unknown)
    {
        return ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Work,
            policy: config.work.clone(),
            reason_code: static_reason("resource-auto-probe-unknown"),
        };
    }
    let idle_evidence = enabled.iter().any(|probe| {
        probe.id.as_str() == "user-activity" && probe.runtime_state == ProbeRuntimeState::Inactive
    });
    let remaining_permits = enabled.iter().all(|probe| {
        matches!(
            probe.runtime_state,
            ProbeRuntimeState::Inactive | ProbeRuntimeState::Unavailable
        )
    });
    if idle_evidence && remaining_permits {
        ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Idle,
            policy: config.idle.clone(),
            reason_code: static_reason("resource-auto-idle"),
        }
    } else {
        ResolvedResourceTarget {
            profile: ResourcePolicyProfileKey::Work,
            policy: config.work.clone(),
            reason_code: static_reason("resource-auto-awaiting-idle"),
        }
    }
}

/// Explicit opt-in contract required to exercise a hard Job Object memory commit limit
/// on an isolated test process tree (NEVER used for production GitHub Runners).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IsolatedMemoryLimitContract {
    pub job_memory_limit_bytes: usize,
    pub isolated_test_tree_verified: bool,
}

/// Probes real host resource-control capabilities without mutating any Runner or external process.
pub fn probe_resource_control_capabilities() -> ResourceControlCapabilities {
    let logical_cpu_count = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(0);

    #[cfg(windows)]
    {
        windows_impl::probe_capabilities(logical_cpu_count)
    }
    #[cfg(target_os = "linux")]
    {
        crate::linux_resource_control::probe_linux_resource_capabilities(logical_cpu_count)
    }
    #[cfg(target_os = "macos")]
    {
        ResourceControlCapabilities {
            platform_is_windows: false,
            windows_build: 0,
            logical_cpu_count,
            job_object_cpu_rate: CapabilitySupport::Unsupported,
            nested_job_objects: CapabilitySupport::Unsupported,
            process_priority: CapabilitySupport::Supported,
            eco_qos: CapabilitySupport::Unsupported,
            memory_monitoring: CapabilitySupport::Supported,
            memory_hard_limit_policy: "isolated-contract-only".to_owned(),
            requires_elevation: false,
            notes: vec![
                "macOS workstation: non-destructive POSIX nice/setpriority and RSS monitoring supported; OS-level hard CPU quota unavailable".to_owned(),
            ],
            cgroup_v2_cpu_max: None,
            cgroup_v2_memory_current: None,
            cgroup_v2_memory_high: None,
            cgroup_v2_delegation: None,
        }
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        ResourceControlCapabilities {
            platform_is_windows: false,
            windows_build: 0,
            logical_cpu_count,
            job_object_cpu_rate: CapabilitySupport::Unsupported,
            nested_job_objects: CapabilitySupport::Unsupported,
            process_priority: CapabilitySupport::Unsupported,
            eco_qos: CapabilitySupport::Unsupported,
            memory_monitoring: CapabilitySupport::Unsupported,
            memory_hard_limit_policy: "isolated-contract-only".to_owned(),
            requires_elevation: false,
            notes: vec![
                "non-windows/non-linux host: native resource controls unavailable".to_owned(),
            ],
            cgroup_v2_cpu_max: None,
            cgroup_v2_memory_current: None,
            cgroup_v2_memory_high: None,
            cgroup_v2_delegation: None,
        }
    }
}

/// Stateful in-process Windows native resource controller owned by `AgentCore`.
///
/// Holds live Job Object handles (without `KILL_ON_JOB_CLOSE`) keyed by runner/target
/// so mode transitions update limits dynamically without restarting active Workers.
#[derive(Default)]
pub struct WindowsResourceController {
    capabilities: Option<ResourceControlCapabilities>,
    last_statuses: BTreeMap<String, RunnerResourceControlStatus>,
    #[cfg(windows)]
    bindings: BTreeMap<String, windows_impl::TrackedJobBinding>,
    #[cfg(windows)]
    mutations: BTreeMap<String, windows_impl::TrackedMutationState>,
}

impl WindowsResourceController {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns cached host capabilities, probing once lazily.
    pub fn capabilities(&mut self) -> ResourceControlCapabilities {
        if let Some(cap) = &self.capabilities {
            return cap.clone();
        }
        let cap = probe_resource_control_capabilities();
        self.capabilities = Some(cap.clone());
        cap
    }

    /// Forces a fresh host capability probe.
    pub fn reverify_capabilities(&mut self) -> ResourceControlCapabilities {
        let cap = probe_resource_control_capabilities();
        self.capabilities = Some(cap.clone());
        cap
    }

    /// Returns the last verified per-runner resource control statuses in deterministic order.
    pub fn statuses(&self) -> Vec<RunnerResourceControlStatus> {
        self.last_statuses.values().cloned().collect()
    }

    /// Reconciles resource policies for all active enrolled runners without ever failing
    /// the surrounding Agent lifecycle loop.
    pub fn reconcile_enrolled_runners(
        &mut self,
        records: &[RunnerRecord],
        config: &ResourcePolicyConfig,
        resolved: &ResolvedResourceTarget,
        now_unix_ms: u64,
    ) -> Vec<RunnerResourceControlStatus> {
        let active_keys: std::collections::BTreeSet<&str> = records
            .iter()
            .filter(|record| record.is_active_enrollment())
            .map(|record| record.local_runner_key.as_str())
            .collect();

        // Release bindings for runners that were forgotten or removed.
        let stale_keys: Vec<String> = self
            .last_statuses
            .keys()
            .filter(|key| !active_keys.contains(key.as_str()))
            .cloned()
            .collect();
        for key in stale_keys {
            self.release_target(&key);
            self.last_statuses.remove(&key);
        }

        if active_keys.is_empty() {
            return Vec::new();
        }

        #[cfg(windows)]
        let process_snapshot = crate::process_snapshot::executable_images().ok();

        let mut results = Vec::new();
        for record in records.iter().filter(|r| r.is_active_enrollment()) {
            let status = self.reconcile_one_runner(
                record,
                config,
                resolved,
                now_unix_ms,
                #[cfg(windows)]
                process_snapshot.as_deref(),
            );
            self.last_statuses
                .insert(record.local_runner_key.clone(), status.clone());
            results.push(status);
        }
        results
    }

    fn reconcile_one_runner(
        &mut self,
        record: &RunnerRecord,
        config: &ResourcePolicyConfig,
        resolved: &ResolvedResourceTarget,
        now_unix_ms: u64,
        #[cfg(windows)] process_snapshot: Option<&[crate::ProcessImage]>,
    ) -> RunnerResourceControlStatus {
        let backend_kind = match &record.backend {
            RegistryBackendBinding::WindowsService { .. } => "windows-service".to_owned(),
            RegistryBackendBinding::UserSession => "user-session".to_owned(),
        };

        #[cfg(not(windows))]
        {
            let _ = (config, &record.runner_home);
            RunnerResourceControlStatus {
                local_runner_key: record.local_runner_key.clone(),
                backend_kind,
                target_profile: resolved.profile,
                target_policy: resolved.policy.clone(),
                effective_state: ResourceEnforcementState::Unsupported,
                effective_cpu_max_percent: None,
                effective_priority_class: None,
                effective_eco_qos: None,
                job_object_attached: false,
                tracked_worker_pid: None,
                tracked_process_count: 0,
                memory_working_set_bytes: None,
                memory_peak_working_set_bytes: None,
                memory_soft_budget_mib: resolved.policy.memory_soft_budget_mib,
                memory_soft_budget_exceeded: None,
                reason_code: Some(static_reason("resource-non-windows-platform")),
                last_verified_unix_ms: now_unix_ms,
            }
        }

        #[cfg(windows)]
        {
            // External Windows Service runners run under a service account (e.g. NETWORK SERVICE)
            // in Session 0. Never request elevation or open write handles on foreign services.
            if matches!(
                record.backend,
                RegistryBackendBinding::WindowsService { .. }
            ) {
                self.release_target(&record.local_runner_key);
                return RunnerResourceControlStatus {
                    local_runner_key: record.local_runner_key.clone(),
                    backend_kind,
                    target_profile: resolved.profile,
                    target_policy: resolved.policy.clone(),
                    effective_state: ResourceEnforcementState::ObserveOnly,
                    effective_cpu_max_percent: None,
                    effective_priority_class: None,
                    effective_eco_qos: None,
                    job_object_attached: false,
                    tracked_worker_pid: None,
                    tracked_process_count: 0,
                    memory_working_set_bytes: None,
                    memory_peak_working_set_bytes: None,
                    memory_soft_budget_mib: resolved.policy.memory_soft_budget_mib,
                    memory_soft_budget_exceeded: None,
                    reason_code: Some(static_reason("resource-external-service-observe-only")),
                    last_verified_unix_ms: now_unix_ms,
                };
            }

            let Some(images) = process_snapshot else {
                return RunnerResourceControlStatus {
                    local_runner_key: record.local_runner_key.clone(),
                    backend_kind,
                    target_profile: resolved.profile,
                    target_policy: resolved.policy.clone(),
                    effective_state: ResourceEnforcementState::ObserveOnly,
                    effective_cpu_max_percent: None,
                    effective_priority_class: None,
                    effective_eco_qos: None,
                    job_object_attached: self.bindings.contains_key(&record.local_runner_key),
                    tracked_worker_pid: self
                        .bindings
                        .get(&record.local_runner_key)
                        .map(|b| b.root_pid),
                    tracked_process_count: 0,
                    memory_working_set_bytes: None,
                    memory_peak_working_set_bytes: None,
                    memory_soft_budget_mib: resolved.policy.memory_soft_budget_mib,
                    memory_soft_budget_exceeded: None,
                    reason_code: Some(static_reason("resource-process-snapshot-unavailable")),
                    last_verified_unix_ms: now_unix_ms,
                };
            };

            let Some((worker_pid, worker_creation_us)) =
                find_verified_owned_worker_for_home(&record.runner_home, images)
            else {
                // No active owned Worker right now — clean up any exited tracked Job handle.
                self.release_target(&record.local_runner_key);
                return RunnerResourceControlStatus {
                    local_runner_key: record.local_runner_key.clone(),
                    backend_kind,
                    target_profile: resolved.profile,
                    target_policy: resolved.policy.clone(),
                    effective_state: if config.enabled {
                        ResourceEnforcementState::IdleNoWorker
                    } else {
                        ResourceEnforcementState::Disabled
                    },
                    effective_cpu_max_percent: None,
                    effective_priority_class: None,
                    effective_eco_qos: None,
                    job_object_attached: false,
                    tracked_worker_pid: None,
                    tracked_process_count: 0,
                    memory_working_set_bytes: None,
                    memory_peak_working_set_bytes: None,
                    memory_soft_budget_mib: resolved.policy.memory_soft_budget_mib,
                    memory_soft_budget_exceeded: None,
                    reason_code: Some(static_reason(if config.enabled {
                        "resource-no-active-worker"
                    } else {
                        "resource-control-disabled"
                    })),
                    last_verified_unix_ms: now_unix_ms,
                };
            };

            let descendants = collect_verified_descendants(worker_pid, worker_creation_us, images);
            self.reconcile_process_tree_internal(
                &record.local_runner_key,
                &backend_kind,
                worker_pid,
                worker_creation_us,
                &descendants,
                resolved.profile,
                &resolved.policy,
                config.enabled,
                now_unix_ms,
            )
        }
    }

    /// Reconciles an explicitly identified owned process tree by `(root_pid, expected_creation_time_us)`.
    ///
    /// Used both by isolated verification harnesses and unit/integration tests so they execute
    /// the exact same Win32 Job Object / CPU rate / priority / EcoQoS / readback codepath.
    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub fn reconcile_isolated_process_tree(
        &mut self,
        target_key: &str,
        root_pid: u32,
        expected_creation_time_us: u64,
        profile: ResourcePolicyProfileKey,
        policy: &ModeResourcePolicy,
        controller_enabled: bool,
        now_unix_ms: u64,
    ) -> RunnerResourceControlStatus {
        let descendants = crate::process_snapshot::executable_images()
            .map(|images| {
                collect_verified_descendants(root_pid, expected_creation_time_us, &images)
            })
            .unwrap_or_default();
        let status = self.reconcile_process_tree_internal(
            target_key,
            "user-session",
            root_pid,
            expected_creation_time_us,
            &descendants,
            profile,
            policy,
            controller_enabled,
            now_unix_ms,
        );
        self.last_statuses
            .insert(target_key.to_owned(), status.clone());
        status
    }

    /// Explicitly applies a hard Job Object memory commit limit ONLY under an isolated
    /// test contract. Never called by normal production runner policies.
    #[cfg(windows)]
    pub fn apply_isolated_memory_hard_limit(
        &mut self,
        target_key: &str,
        contract: IsolatedMemoryLimitContract,
    ) -> Result<usize, ReasonCode> {
        if !contract.isolated_test_tree_verified
            || contract.job_memory_limit_bytes < 4 * 1024 * 1024
        {
            return Err(static_reason("resource-memory-hard-limit-contract-refused"));
        }
        let Some(binding) = self.bindings.get(target_key) else {
            return Err(static_reason("resource-target-not-job-attached"));
        };
        windows_impl::set_and_verify_job_memory_limit(
            binding.job.raw(),
            contract.job_memory_limit_bytes,
        )
    }

    /// Releases resource limits on one tracked target, restoring only attributes mutated
    /// by this controller (including degraded non-Job targets) and closing any Job handle
    /// without terminating any running process.
    pub fn release_target(&mut self, target_key: &str) {
        #[cfg(windows)]
        {
            let binding = self.bindings.remove(target_key);
            let mutation = self.mutations.remove(target_key);
            if let Some(binding) = binding {
                windows_impl::release_job_binding_cleanly(&binding);
            }
            if let Some(mutation) = mutation {
                windows_impl::restore_mutated_processes_cleanly(&mutation);
            }
        }
        #[cfg(not(windows))]
        let _ = target_key;
    }

    /// Releases all tracked Job Object handles and controller-mutated attributes cleanly
    /// without terminating any process.
    pub fn release_all(&mut self) {
        #[cfg(windows)]
        {
            let mut keys: std::collections::BTreeSet<String> =
                self.bindings.keys().cloned().collect();
            keys.extend(self.mutations.keys().cloned());
            for key in keys {
                self.release_target(&key);
            }
        }
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    fn reconcile_process_tree_internal(
        &mut self,
        target_key: &str,
        backend_kind: &str,
        root_pid: u32,
        expected_creation_time_us: u64,
        descendants: &[(u32, u64)],
        profile: ResourcePolicyProfileKey,
        policy: &ModeResourcePolicy,
        controller_enabled: bool,
        now_unix_ms: u64,
    ) -> RunnerResourceControlStatus {
        // Drop stale binding / mutation records if root PID or creation time changed
        // (e.g. Worker exited & restarted or PID reused).
        let stale_binding = self.bindings.get(target_key).is_some_and(|existing| {
            existing.root_pid != root_pid
                || existing.creation_time_us != expected_creation_time_us
                || !windows_impl::is_process_still_same_and_alive(
                    existing.root_pid,
                    existing.creation_time_us,
                )
        });
        let stale_mutation = self.mutations.get(target_key).is_some_and(|existing| {
            existing.root_pid != root_pid
                || existing.root_creation_time_us != expected_creation_time_us
                || !windows_impl::is_process_still_same_and_alive(
                    existing.root_pid,
                    existing.root_creation_time_us,
                )
        });
        if stale_binding || stale_mutation {
            self.release_target(target_key);
        }

        // When the master controller toggle is disabled:
        // 1) Release any prior Job Object or controller-mutated attributes (including degraded
        //    non-Job targets) once, restoring ONLY attributes this controller previously changed.
        // 2) Remain strictly read-only thereafter — never request write rights or write priority/EcoQoS.
        if !controller_enabled {
            self.release_target(target_key);
            let read_handle =
                match windows_impl::open_verified_read_only(root_pid, expected_creation_time_us) {
                    Ok(handle) => Some(handle),
                    Err(windows_impl::OpenProcessFailure::PidReuse) => {
                        return RunnerResourceControlStatus {
                            local_runner_key: target_key.to_owned(),
                            backend_kind: backend_kind.to_owned(),
                            target_profile: profile,
                            target_policy: policy.clone(),
                            effective_state: ResourceEnforcementState::Refused,
                            effective_cpu_max_percent: None,
                            effective_priority_class: None,
                            effective_eco_qos: None,
                            job_object_attached: false,
                            tracked_worker_pid: Some(root_pid),
                            tracked_process_count: 0,
                            memory_working_set_bytes: None,
                            memory_peak_working_set_bytes: None,
                            memory_soft_budget_mib: policy.memory_soft_budget_mib,
                            memory_soft_budget_exceeded: None,
                            reason_code: Some(static_reason("resource-pid-reuse-detected")),
                            last_verified_unix_ms: now_unix_ms,
                        };
                    }
                    Err(windows_impl::OpenProcessFailure::Exited) => {
                        return RunnerResourceControlStatus {
                            local_runner_key: target_key.to_owned(),
                            backend_kind: backend_kind.to_owned(),
                            target_profile: profile,
                            target_policy: policy.clone(),
                            effective_state: ResourceEnforcementState::IdleNoWorker,
                            effective_cpu_max_percent: None,
                            effective_priority_class: None,
                            effective_eco_qos: None,
                            job_object_attached: false,
                            tracked_worker_pid: None,
                            tracked_process_count: 0,
                            memory_working_set_bytes: None,
                            memory_peak_working_set_bytes: None,
                            memory_soft_budget_mib: policy.memory_soft_budget_mib,
                            memory_soft_budget_exceeded: None,
                            reason_code: Some(static_reason("resource-worker-exited")),
                            last_verified_unix_ms: now_unix_ms,
                        };
                    }
                    Err(windows_impl::OpenProcessFailure::AccessDenied) => None,
                };
            let mut pids = Vec::with_capacity(1 + descendants.len());
            pids.push(root_pid);
            pids.extend(descendants.iter().map(|(pid, _)| *pid));
            let (mem_ws, mem_peak) = windows_impl::sum_tree_memory_bytes(&pids);
            return RunnerResourceControlStatus {
                local_runner_key: target_key.to_owned(),
                backend_kind: backend_kind.to_owned(),
                target_profile: profile,
                target_policy: policy.clone(),
                effective_state: ResourceEnforcementState::Disabled,
                effective_cpu_max_percent: None,
                effective_priority_class: read_handle
                    .as_ref()
                    .and_then(|h| windows_impl::query_priority_class(h.raw())),
                effective_eco_qos: read_handle
                    .as_ref()
                    .and_then(|h| windows_impl::query_eco_qos(h.raw())),
                job_object_attached: false,
                tracked_worker_pid: Some(root_pid),
                tracked_process_count: pids.len() as u32,
                memory_working_set_bytes: mem_ws,
                memory_peak_working_set_bytes: mem_peak,
                memory_soft_budget_mib: policy.memory_soft_budget_mib,
                memory_soft_budget_exceeded: match (mem_ws, policy.memory_soft_budget_mib) {
                    (Some(bytes), Some(mib)) => Some(bytes > mib.saturating_mul(1024 * 1024)),
                    _ => None,
                },
                reason_code: Some(static_reason("resource-control-disabled")),
                last_verified_unix_ms: now_unix_ms,
            };
        }

        let effective_target = policy.clone();

        // Open root process and strictly verify creation_time_us to prevent PID-reuse races.
        let opened = match windows_impl::open_verified_process(root_pid, expected_creation_time_us)
        {
            Ok(opened) => opened,
            Err(windows_impl::OpenProcessFailure::PidReuse) => {
                self.release_target(target_key);
                return RunnerResourceControlStatus {
                    local_runner_key: target_key.to_owned(),
                    backend_kind: backend_kind.to_owned(),
                    target_profile: profile,
                    target_policy: policy.clone(),
                    effective_state: ResourceEnforcementState::Refused,
                    effective_cpu_max_percent: None,
                    effective_priority_class: None,
                    effective_eco_qos: None,
                    job_object_attached: false,
                    tracked_worker_pid: Some(root_pid),
                    tracked_process_count: 0,
                    memory_working_set_bytes: None,
                    memory_peak_working_set_bytes: None,
                    memory_soft_budget_mib: policy.memory_soft_budget_mib,
                    memory_soft_budget_exceeded: None,
                    reason_code: Some(static_reason("resource-pid-reuse-detected")),
                    last_verified_unix_ms: now_unix_ms,
                };
            }
            Err(windows_impl::OpenProcessFailure::Exited) => {
                self.release_target(target_key);
                return RunnerResourceControlStatus {
                    local_runner_key: target_key.to_owned(),
                    backend_kind: backend_kind.to_owned(),
                    target_profile: profile,
                    target_policy: policy.clone(),
                    effective_state: ResourceEnforcementState::IdleNoWorker,
                    effective_cpu_max_percent: None,
                    effective_priority_class: None,
                    effective_eco_qos: None,
                    job_object_attached: false,
                    tracked_worker_pid: None,
                    tracked_process_count: 0,
                    memory_working_set_bytes: None,
                    memory_peak_working_set_bytes: None,
                    memory_soft_budget_mib: policy.memory_soft_budget_mib,
                    memory_soft_budget_exceeded: None,
                    reason_code: Some(static_reason("resource-worker-exited")),
                    last_verified_unix_ms: now_unix_ms,
                };
            }
            Err(windows_impl::OpenProcessFailure::AccessDenied) => {
                return RunnerResourceControlStatus {
                    local_runner_key: target_key.to_owned(),
                    backend_kind: backend_kind.to_owned(),
                    target_profile: profile,
                    target_policy: policy.clone(),
                    effective_state: ResourceEnforcementState::ObserveOnly,
                    effective_cpu_max_percent: None,
                    effective_priority_class: None,
                    effective_eco_qos: None,
                    job_object_attached: false,
                    tracked_worker_pid: Some(root_pid),
                    tracked_process_count: 1,
                    memory_working_set_bytes: None,
                    memory_peak_working_set_bytes: None,
                    memory_soft_budget_mib: policy.memory_soft_budget_mib,
                    memory_soft_budget_exceeded: None,
                    reason_code: Some(static_reason("resource-access-denied-observe-only")),
                    last_verified_unix_ms: now_unix_ms,
                };
            }
        };

        // Attach or reuse Job Object if we have job-assignment rights and either want a CPU cap
        // or already hold a Job binding that needs updating/clearing.
        let mut job_assign_denied = false;
        let mut child_job_assign_failed = false;
        let mut cpu_rate_failed = false;
        let wants_cpu_cap = effective_target.normalized_cpu_cap().is_some();

        if opened.can_assign_job {
            if !self.bindings.contains_key(target_key) && wants_cpu_cap {
                match windows_impl::create_and_assign_job(opened.handle.raw()) {
                    Ok(job) => {
                        self.bindings.insert(
                            target_key.to_owned(),
                            windows_impl::TrackedJobBinding {
                                root_pid,
                                creation_time_us: expected_creation_time_us,
                                job,
                            },
                        );
                    }
                    Err(windows_impl::JobAssignError::AccessDenied)
                    | Err(windows_impl::JobAssignError::Failed) => {
                        job_assign_denied = true;
                    }
                }
            }
            // Also attach any verified already-running descendants into the Job Object (idempotent).
            // Never ignore live child attachment failures when a CPU cap is active.
            if let Some(binding) = self.bindings.get(target_key) {
                for &(child_pid, child_ct) in descendants {
                    match windows_impl::open_verified_process(child_pid, child_ct) {
                        Ok(child_open) => {
                            if child_open.can_assign_job {
                                if windows_impl::assign_process_if_not_in_job(
                                    binding.job.raw(),
                                    child_open.handle.raw(),
                                )
                                .is_err()
                                    && windows_impl::is_process_still_same_and_alive(
                                        child_pid, child_ct,
                                    )
                                {
                                    child_job_assign_failed = true;
                                }
                            } else if !windows_impl::is_process_in_job(
                                child_open.handle.raw(),
                                binding.job.raw(),
                            ) {
                                child_job_assign_failed = true;
                            }
                        }
                        Err(windows_impl::OpenProcessFailure::AccessDenied) => {
                            child_job_assign_failed = true;
                        }
                        Err(windows_impl::OpenProcessFailure::Exited)
                        | Err(windows_impl::OpenProcessFailure::PidReuse) => {}
                    }
                }
            }
        } else if wants_cpu_cap {
            job_assign_denied = true;
        }

        // Apply CPU hard cap (or clear it back to unrestricted) and read back from kernel.
        let effective_cpu_max_percent = if let Some(binding) = self.bindings.get(target_key) {
            if windows_impl::apply_cpu_rate_cap(
                binding.job.raw(),
                effective_target.normalized_cpu_cap(),
            )
            .is_err()
            {
                cpu_rate_failed = true;
            }
            windows_impl::query_cpu_rate_cap(binding.job.raw())
                .ok()
                .flatten()
        } else {
            None
        };

        // Apply priority class & EcoQoS to root, verified ToolHelp descendants, and any
        // orphaned Job-member grandchildren (verified via IsProcessInJob), tracking only
        // attributes this controller actually mutates so degraded/non-Job paths restore cleanly.
        let mut mutation_state = self.mutations.remove(target_key).unwrap_or_else(|| {
            windows_impl::TrackedMutationState {
                root_pid,
                root_creation_time_us: expected_creation_time_us,
                processes: BTreeMap::new(),
            }
        });

        let root_attr = windows_impl::apply_and_verify_process_attributes(
            root_pid,
            expected_creation_time_us,
            opened.handle.raw(),
            opened.can_set_info,
            effective_target.priority_class,
            effective_target.eco_qos,
            &mut mutation_state.processes,
        );
        let priority_failed = !root_attr.priority_ok;
        let eco_qos_failed = !root_attr.eco_ok;
        let mut child_attribute_failed = false;

        let mut applied_pids = std::collections::HashSet::new();
        applied_pids.insert(root_pid);
        for &(child_pid, child_ct) in descendants {
            if applied_pids.insert(child_pid) {
                match windows_impl::open_verified_process(child_pid, child_ct) {
                    Ok(child_open) => {
                        let outcome = windows_impl::apply_and_verify_process_attributes(
                            child_pid,
                            child_ct,
                            child_open.handle.raw(),
                            child_open.can_set_info,
                            effective_target.priority_class,
                            effective_target.eco_qos,
                            &mut mutation_state.processes,
                        );
                        if (!outcome.priority_ok || !outcome.eco_ok)
                            && windows_impl::is_process_still_same_and_alive(child_pid, child_ct)
                        {
                            child_attribute_failed = true;
                        }
                    }
                    Err(windows_impl::OpenProcessFailure::AccessDenied) => {
                        if !effective_target.is_unrestricted()
                            || mutation_state.processes.contains_key(&child_pid)
                        {
                            child_attribute_failed = true;
                        }
                    }
                    Err(windows_impl::OpenProcessFailure::Exited)
                    | Err(windows_impl::OpenProcessFailure::PidReuse) => {}
                }
            }
        }
        if let Some(binding) = self.bindings.get(target_key) {
            match windows_impl::query_job_process_ids(binding.job.raw()) {
                Ok(job_pids) => {
                    for job_pid in job_pids {
                        if applied_pids.insert(job_pid) {
                            match windows_impl::apply_priority_and_eco_to_job_member(
                                binding.job.raw(),
                                job_pid,
                                effective_target.priority_class,
                                effective_target.eco_qos,
                                &mut mutation_state.processes,
                            ) {
                                windows_impl::JobMemberApplyOutcome::Applied
                                | windows_impl::JobMemberApplyOutcome::NotInJobOrExited => {}
                                windows_impl::JobMemberApplyOutcome::Failed => {
                                    child_attribute_failed = true;
                                }
                            }
                        }
                    }
                }
                Err(()) => {
                    child_attribute_failed = true;
                }
            }
        }

        if !mutation_state.processes.is_empty() {
            self.mutations.insert(target_key.to_owned(), mutation_state);
        }

        let effective_priority_class = windows_impl::query_priority_class(opened.handle.raw());
        let effective_eco_qos = windows_impl::query_eco_qos(opened.handle.raw());

        // Collect memory metrics across Job PIDs (or root + verified descendants).
        let job_attached = self.bindings.contains_key(target_key);
        let tracked_pids: Vec<u32> = if let Some(binding) = self.bindings.get(target_key) {
            let mut pids = windows_impl::query_job_process_ids(binding.job.raw())
                .unwrap_or_else(|_| vec![root_pid]);
            if !pids.contains(&root_pid) {
                pids.push(root_pid);
            }
            pids
        } else {
            let mut pids = Vec::with_capacity(1 + descendants.len());
            pids.push(root_pid);
            pids.extend(descendants.iter().map(|(pid, _)| *pid));
            pids
        };
        let (memory_working_set_bytes, memory_peak_working_set_bytes) =
            windows_impl::sum_tree_memory_bytes(&tracked_pids);
        let memory_soft_budget_exceeded =
            match (memory_working_set_bytes, policy.memory_soft_budget_mib) {
                (Some(bytes), Some(budget_mib)) => {
                    Some(bytes > budget_mib.saturating_mul(1024 * 1024))
                }
                _ => None,
            };

        let cpu_ok = match effective_target.normalized_cpu_cap() {
            Some(expected) => {
                !job_assign_denied
                    && !cpu_rate_failed
                    && effective_cpu_max_percent == Some(expected)
            }
            None => !cpu_rate_failed && effective_cpu_max_percent.is_none(),
        };
        let priority_ok =
            !priority_failed && effective_priority_class == Some(effective_target.priority_class);
        let eco_ok = if effective_target.eco_qos {
            !eco_qos_failed && effective_eco_qos == Some(true)
        } else {
            !eco_qos_failed && effective_eco_qos != Some(true)
        };

        // Determine truthful effective state & reason code from kernel readback across the tree.
        let (effective_state, reason_code) =
            classify_enforcement_outcome(EnforcementOutcomeInputs {
                unrestricted_target: effective_target.is_unrestricted(),
                root_can_set_info: opened.can_set_info,
                root_can_assign_job: opened.can_assign_job,
                job_assign_denied,
                cpu_rate_failed,
                cpu_ok,
                priority_ok,
                eco_ok,
                eco_qos_failed,
                child_job_assign_failed: wants_cpu_cap && child_job_assign_failed,
                child_attribute_failed,
                memory_soft_budget_exceeded,
                target_priority_non_normal: effective_target.priority_class
                    != ResourcePriorityClass::Normal,
                target_eco_qos: effective_target.eco_qos,
            });

        RunnerResourceControlStatus {
            local_runner_key: target_key.to_owned(),
            backend_kind: backend_kind.to_owned(),
            target_profile: profile,
            target_policy: policy.clone(),
            effective_state,
            effective_cpu_max_percent,
            effective_priority_class,
            effective_eco_qos,
            job_object_attached: job_attached,
            tracked_worker_pid: Some(root_pid),
            tracked_process_count: tracked_pids.len() as u32,
            memory_working_set_bytes,
            memory_peak_working_set_bytes,
            memory_soft_budget_mib: policy.memory_soft_budget_mib,
            memory_soft_budget_exceeded,
            reason_code: Some(reason_code),
            last_verified_unix_ms: now_unix_ms,
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct EnforcementOutcomeInputs {
    unrestricted_target: bool,
    root_can_set_info: bool,
    root_can_assign_job: bool,
    job_assign_denied: bool,
    cpu_rate_failed: bool,
    cpu_ok: bool,
    priority_ok: bool,
    eco_ok: bool,
    eco_qos_failed: bool,
    child_job_assign_failed: bool,
    child_attribute_failed: bool,
    memory_soft_budget_exceeded: Option<bool>,
    target_priority_non_normal: bool,
    target_eco_qos: bool,
}

#[cfg(any(windows, test))]
fn classify_enforcement_outcome(
    inputs: EnforcementOutcomeInputs,
) -> (ResourceEnforcementState, ReasonCode) {
    if inputs.unrestricted_target {
        if inputs.cpu_ok && inputs.priority_ok && inputs.eco_ok && !inputs.child_attribute_failed {
            return (
                ResourceEnforcementState::Unrestricted,
                static_reason("resource-policy-unrestricted"),
            );
        }
        if inputs.child_attribute_failed {
            return (
                ResourceEnforcementState::PartiallyEnforced,
                static_reason("resource-child-attribute-apply-failed"),
            );
        }
        return (
            ResourceEnforcementState::PartiallyEnforced,
            static_reason("resource-partial-enforcement"),
        );
    }

    if inputs.cpu_ok
        && inputs.priority_ok
        && inputs.eco_ok
        && !inputs.child_job_assign_failed
        && !inputs.child_attribute_failed
    {
        let reason = if inputs.memory_soft_budget_exceeded == Some(true) {
            "resource-enforced-memory-budget-exceeded"
        } else {
            "resource-policy-enforced"
        };
        return (ResourceEnforcementState::Enforced, static_reason(reason));
    }

    if !inputs.root_can_set_info && !inputs.root_can_assign_job {
        return (
            ResourceEnforcementState::ObserveOnly,
            static_reason("resource-access-denied-observe-only"),
        );
    }

    if inputs.job_assign_denied {
        let any_enforced = (inputs.target_priority_non_normal && inputs.priority_ok)
            || (inputs.target_eco_qos && inputs.eco_ok);
        return (
            if any_enforced {
                ResourceEnforcementState::PartiallyEnforced
            } else {
                ResourceEnforcementState::ObserveOnly
            },
            static_reason("resource-job-object-assign-denied"),
        );
    }

    if inputs.cpu_rate_failed {
        return (
            ResourceEnforcementState::PartiallyEnforced,
            static_reason("resource-cpu-rate-apply-failed"),
        );
    }

    if inputs.child_job_assign_failed {
        return (
            ResourceEnforcementState::PartiallyEnforced,
            static_reason("resource-child-job-assign-failed"),
        );
    }

    if inputs.eco_qos_failed {
        return (
            ResourceEnforcementState::PartiallyEnforced,
            static_reason("resource-eco-qos-unsupported-or-denied"),
        );
    }

    if inputs.child_attribute_failed {
        return (
            ResourceEnforcementState::PartiallyEnforced,
            static_reason("resource-child-attribute-apply-failed"),
        );
    }

    (
        ResourceEnforcementState::PartiallyEnforced,
        static_reason("resource-partial-enforcement"),
    )
}

impl Drop for WindowsResourceController {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// Finds the exact owned `Runner.Worker.exe` under `runner_home` using verified path,
/// current-user SID match, and creation-time ordering against `Runner.Listener.exe`.
#[cfg(any(windows, test))]
pub(crate) fn find_verified_owned_worker_for_home(
    runner_home: &Path,
    images: &[crate::ProcessImage],
) -> Option<(u32, u64)> {
    let home_norm = normalize_windows_path(runner_home);
    if home_norm.is_empty() {
        return None;
    }
    let expected_listener = format!("{home_norm}\\bin\\runner.listener.exe");
    let expected_worker = format!("{home_norm}\\bin\\runner.worker.exe");

    let mut listener_cts: BTreeMap<u32, u64> = BTreeMap::new();
    for image in images {
        if !image
            .executable_name
            .eq_ignore_ascii_case("Runner.Listener.exe")
        {
            continue;
        }
        if image.user_matches_current != Some(true) {
            continue;
        }
        let Some(path) = &image.executable_path else {
            continue;
        };
        if normalize_windows_path(path) == expected_listener {
            if let Some(ct) = image.creation_time_us {
                listener_cts.insert(image.process_id, ct);
            }
        }
    }

    let mut matched: Vec<(u32, u64)> = Vec::new();
    for image in images {
        if !image
            .executable_name
            .eq_ignore_ascii_case("Runner.Worker.exe")
        {
            continue;
        }
        if image.user_matches_current != Some(true) {
            continue;
        }
        let (Some(path), Some(ct)) = (&image.executable_path, image.creation_time_us) else {
            continue;
        };
        if normalize_windows_path(path) != expected_worker {
            continue;
        }
        // If parent is a known Listener for this home, enforce monotonic creation-time ordering.
        if let Some(ppid) = image.parent_process_id {
            if let Some(&listener_ct) = listener_cts.get(&ppid) {
                if ct < listener_ct {
                    continue;
                }
            }
        }
        matched.push((image.process_id, ct));
    }

    // Official GitHub Actions runner spawns at most one Worker per Listener; pick deterministic
    // verified worker only when unambiguous (len == 1).
    if matched.len() == 1 {
        Some(matched[0])
    } else {
        None
    }
}

/// Collects verified same-user descendant `(pid, creation_time_us)` pairs rooted at
/// `(root_pid, root_creation_time_us)`, enforcing monotonic creation-time ordering to
/// reject PID-reuse false parentage.
#[cfg(any(windows, test))]
pub(crate) fn collect_verified_descendants(
    root_pid: u32,
    root_creation_time_us: u64,
    images: &[crate::ProcessImage],
) -> Vec<(u32, u64)> {
    use std::collections::{HashSet, VecDeque};

    let mut visited = HashSet::new();
    visited.insert(root_pid);
    let mut queue = VecDeque::new();
    queue.push_back((root_pid, root_creation_time_us));
    let mut descendants = Vec::new();

    while let Some((parent_pid, parent_ct)) = queue.pop_front() {
        for image in images {
            if image.parent_process_id != Some(parent_pid) {
                continue;
            }
            if image.user_matches_current != Some(true) {
                continue;
            }
            let Some(child_ct) = image.creation_time_us else {
                continue;
            };
            // Reject PID-reuse inversion: a true child cannot predate its parent.
            if child_ct < parent_ct {
                continue;
            }
            if visited.insert(image.process_id) {
                descendants.push((image.process_id, child_ct));
                queue.push_back((image.process_id, child_ct));
            }
        }
    }
    descendants
}

#[cfg(any(windows, test))]
fn normalize_windows_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let stripped = raw.strip_prefix("\\\\?\\").unwrap_or(&raw);
    stripped.trim_end_matches('\\').to_ascii_lowercase()
}

fn static_reason(value: &'static str) -> ReasonCode {
    ReasonCode::new(value).expect("static resource control reason code must be valid kebab-case")
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::ffi::c_void;
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_MORE_DATA, FILETIME, HANDLE,
            INVALID_HANDLE_VALUE, STILL_ACTIVE,
        },
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
                JobObjectBasicProcessIdList, JobObjectCpuRateControlInformation,
                JobObjectExtendedLimitInformation, QueryInformationJobObject,
                SetInformationJobObject, JOBOBJECT_BASIC_PROCESS_ID_LIST,
                JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
                JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_JOB_MEMORY,
            },
            LibraryLoader::{GetModuleHandleA, GetProcAddress},
            Threading::{
                GetExitCodeProcess, GetPriorityClass, GetProcessInformation, GetProcessTimes,
                OpenProcess, ProcessPowerThrottling, SetPriorityClass, SetProcessInformation,
                BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
                PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
            },
        },
    };

    pub(super) struct OwnedHandle(HANDLE);

    // SAFETY: Win32 process and Job Object handles are kernel object handles safe to move/close across threads.
    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}

    impl OwnedHandle {
        pub(super) fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub(super) struct TrackedJobBinding {
        pub(super) root_pid: u32,
        pub(super) creation_time_us: u64,
        pub(super) job: OwnedHandle,
    }

    #[derive(Clone, Copy, Debug)]
    pub(super) struct MutatedProcessAttributes {
        pub(super) creation_time_us: u64,
        pub(super) original_priority_raw: Option<u32>,
        pub(super) original_eco_qos: Option<bool>,
    }

    #[derive(Clone, Debug)]
    pub(super) struct TrackedMutationState {
        pub(super) root_pid: u32,
        pub(super) root_creation_time_us: u64,
        pub(super) processes: BTreeMap<u32, MutatedProcessAttributes>,
    }

    pub(super) struct ProcessAttributeApplyOutcome {
        pub(super) priority_ok: bool,
        pub(super) eco_ok: bool,
    }

    pub(super) enum JobMemberApplyOutcome {
        Applied,
        NotInJobOrExited,
        Failed,
    }

    pub(super) struct OpenedProcess {
        pub(super) handle: OwnedHandle,
        pub(super) can_assign_job: bool,
        pub(super) can_set_info: bool,
    }

    pub(super) enum OpenProcessFailure {
        AccessDenied,
        Exited,
        PidReuse,
    }

    pub(super) enum JobAssignError {
        AccessDenied,
        Failed,
    }

    pub(super) fn query_process_creation_time_us(handle: HANDLE) -> Option<u64> {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok =
            unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
        if ok == 0 {
            return None;
        }
        let ticks_100ns =
            ((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64);
        const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
        ticks_100ns.checked_sub(EPOCH_DIFF_100NS).map(|v| v / 10)
    }

    pub(super) fn is_process_still_same_and_alive(pid: u32, expected_ct_us: u64) -> bool {
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            return false;
        }
        let handle = OwnedHandle(raw);
        let mut exit_code = 0u32;
        if unsafe { GetExitCodeProcess(handle.raw(), &mut exit_code) } == 0
            || exit_code != STILL_ACTIVE as u32
        {
            return false;
        }
        query_process_creation_time_us(handle.raw()) == Some(expected_ct_us)
    }

    pub(super) fn open_verified_read_only(
        pid: u32,
        expected_ct_us: u64,
    ) -> Result<OwnedHandle, OpenProcessFailure> {
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            let err = unsafe { GetLastError() };
            return Err(if err == ERROR_ACCESS_DENIED {
                OpenProcessFailure::AccessDenied
            } else {
                OpenProcessFailure::Exited
            });
        }
        let handle = OwnedHandle(raw);
        let mut exit_code = 0u32;
        if unsafe { GetExitCodeProcess(handle.raw(), &mut exit_code) } == 0
            || exit_code != STILL_ACTIVE as u32
        {
            return Err(OpenProcessFailure::Exited);
        }
        match query_process_creation_time_us(handle.raw()) {
            Some(actual_ct) if actual_ct == expected_ct_us => Ok(handle),
            _ => Err(OpenProcessFailure::PidReuse),
        }
    }

    fn open_verified_for_restore(pid: u32, expected_ct_us: u64) -> Option<OwnedHandle> {
        let raw = unsafe {
            OpenProcess(
                PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            return None;
        }
        let handle = OwnedHandle(raw);
        let mut exit_code = 0u32;
        if unsafe { GetExitCodeProcess(handle.raw(), &mut exit_code) } == 0
            || exit_code != STILL_ACTIVE as u32
        {
            return None;
        }
        if query_process_creation_time_us(handle.raw()) == Some(expected_ct_us) {
            Some(handle)
        } else {
            None
        }
    }

    pub(super) fn open_verified_process(
        pid: u32,
        expected_ct_us: u64,
    ) -> Result<OpenedProcess, OpenProcessFailure> {
        // Note: Microsoft requires PROCESS_SET_QUOTA | PROCESS_TERMINATE for AssignProcessToJobObject,
        // even though RunnerMesh NEVER calls TerminateProcess on active Workers.
        let full_rights = PROCESS_SET_QUOTA
            | PROCESS_TERMINATE
            | PROCESS_SET_INFORMATION
            | PROCESS_QUERY_LIMITED_INFORMATION;
        let info_rights = PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION;

        let (handle, can_assign_job, can_set_info) = {
            let raw = unsafe { OpenProcess(full_rights, 0, pid) };
            if !raw.is_null() && raw != INVALID_HANDLE_VALUE {
                (OwnedHandle(raw), true, true)
            } else {
                let err = unsafe { GetLastError() };
                if err == ERROR_ACCESS_DENIED {
                    let raw_info = unsafe { OpenProcess(info_rights, 0, pid) };
                    if !raw_info.is_null() && raw_info != INVALID_HANDLE_VALUE {
                        (OwnedHandle(raw_info), false, true)
                    } else {
                        let raw_q =
                            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                        if !raw_q.is_null() && raw_q != INVALID_HANDLE_VALUE {
                            (OwnedHandle(raw_q), false, false)
                        } else {
                            return Err(OpenProcessFailure::AccessDenied);
                        }
                    }
                } else {
                    return Err(OpenProcessFailure::Exited);
                }
            }
        };

        let mut exit_code = 0u32;
        if unsafe { GetExitCodeProcess(handle.raw(), &mut exit_code) } == 0
            || exit_code != STILL_ACTIVE as u32
        {
            return Err(OpenProcessFailure::Exited);
        }

        match query_process_creation_time_us(handle.raw()) {
            Some(actual_ct) if actual_ct == expected_ct_us => Ok(OpenedProcess {
                handle,
                can_assign_job,
                can_set_info,
            }),
            _ => Err(OpenProcessFailure::PidReuse),
        }
    }

    pub(super) fn create_and_assign_job(process: HANDLE) -> Result<OwnedHandle, JobAssignError> {
        let raw_job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw_job.is_null() || raw_job == INVALID_HANDLE_VALUE {
            return Err(JobAssignError::Failed);
        }
        let job = OwnedHandle(raw_job);
        // CRITICAL INVARIANT: Do NOT set JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.
        let ok = unsafe { AssignProcessToJobObject(job.raw(), process) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(if err == ERROR_ACCESS_DENIED {
                JobAssignError::AccessDenied
            } else {
                JobAssignError::Failed
            });
        }
        Ok(job)
    }

    pub(super) fn is_process_in_job(process: HANDLE, job: HANDLE) -> bool {
        let mut already_in = 0i32;
        unsafe { IsProcessInJob(process, job, &mut already_in) != 0 && already_in != 0 }
    }

    pub(super) fn assign_process_if_not_in_job(
        job: HANDLE,
        process: HANDLE,
    ) -> Result<(), JobAssignError> {
        if is_process_in_job(process, job) {
            return Ok(());
        }
        if unsafe { AssignProcessToJobObject(job, process) } == 0 {
            let err = unsafe { GetLastError() };
            return Err(if err == ERROR_ACCESS_DENIED {
                JobAssignError::AccessDenied
            } else {
                JobAssignError::Failed
            });
        }
        Ok(())
    }

    pub(super) fn apply_cpu_rate_cap(job: HANDLE, cpu_max_percent: Option<u8>) -> Result<(), ()> {
        let info = match cpu_max_percent {
            Some(pct) if (MIN_CPU_MAX_PERCENT..MAX_CPU_MAX_PERCENT).contains(&pct) => {
                JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
                    ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE
                        | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                    Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 {
                        CpuRate: u32::from(pct) * 100,
                    },
                }
            }
            _ => JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
                ControlFlags: 0,
                Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 { CpuRate: 0 },
            },
        };
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectCpuRateControlInformation,
                (&info as *const JOBOBJECT_CPU_RATE_CONTROL_INFORMATION).cast::<c_void>(),
                std::mem::size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
            )
        };
        if ok != 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub(super) fn query_cpu_rate_cap(job: HANDLE) -> Result<Option<u8>, ()> {
        let mut info: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION = unsafe { std::mem::zeroed() };
        let mut returned = 0u32;
        let ok = unsafe {
            QueryInformationJobObject(
                job,
                JobObjectCpuRateControlInformation,
                (&mut info as *mut JOBOBJECT_CPU_RATE_CONTROL_INFORMATION).cast::<c_void>(),
                std::mem::size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
                &mut returned,
            )
        };
        if ok == 0 {
            return Err(());
        }
        let enabled = (info.ControlFlags & JOB_OBJECT_CPU_RATE_CONTROL_ENABLE) != 0;
        let hard_cap = (info.ControlFlags & JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP) != 0;
        if enabled && hard_cap {
            let rate = unsafe { info.Anonymous.CpuRate };
            Ok(Some((rate / 100).clamp(1, 100) as u8))
        } else {
            Ok(None)
        }
    }

    pub(super) fn set_and_verify_job_memory_limit(
        job: HANDLE,
        limit_bytes: usize,
    ) -> Result<usize, ReasonCode> {
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_JOB_MEMORY;
        info.JobMemoryLimit = limit_bytes;
        let ok = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(static_reason("resource-memory-hard-limit-apply-failed"));
        }
        let mut readback: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        let mut returned = 0u32;
        let qok = unsafe {
            QueryInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&mut readback as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                &mut returned,
            )
        };
        if qok == 0
            || (readback.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_JOB_MEMORY) == 0
        {
            return Err(static_reason("resource-memory-hard-limit-readback-failed"));
        }
        Ok(readback.JobMemoryLimit)
    }

    pub(super) fn apply_priority_class_raw(process: HANDLE, raw_class: u32) -> Result<(), ()> {
        if unsafe { SetPriorityClass(process, raw_class) } != 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub(super) fn apply_priority_class(
        process: HANDLE,
        class: ResourcePriorityClass,
    ) -> Result<(), ()> {
        let raw_class = match class {
            ResourcePriorityClass::Normal => NORMAL_PRIORITY_CLASS,
            ResourcePriorityClass::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            ResourcePriorityClass::Idle => IDLE_PRIORITY_CLASS,
        };
        apply_priority_class_raw(process, raw_class)
    }

    fn decode_priority_class(raw: u32) -> Option<ResourcePriorityClass> {
        match raw {
            NORMAL_PRIORITY_CLASS => Some(ResourcePriorityClass::Normal),
            BELOW_NORMAL_PRIORITY_CLASS => Some(ResourcePriorityClass::BelowNormal),
            IDLE_PRIORITY_CLASS => Some(ResourcePriorityClass::Idle),
            _ => None,
        }
    }

    pub(super) fn query_priority_class_raw(process: HANDLE) -> u32 {
        unsafe { GetPriorityClass(process) }
    }

    pub(super) fn query_priority_class(process: HANDLE) -> Option<ResourcePriorityClass> {
        decode_priority_class(query_priority_class_raw(process))
    }

    pub(super) fn apply_eco_qos(process: HANDLE, enable: bool) -> Result<(), ()> {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: if enable {
                PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            } else {
                0
            },
        };
        let ok = unsafe {
            SetProcessInformation(
                process,
                ProcessPowerThrottling,
                (&state as *const PROCESS_POWER_THROTTLING_STATE).cast::<c_void>(),
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        };
        if ok != 0 {
            Ok(())
        } else {
            Err(())
        }
    }

    pub(super) fn query_eco_qos(process: HANDLE) -> Option<bool> {
        let mut state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: 0,
            StateMask: 0,
        };
        let ok = unsafe {
            GetProcessInformation(
                process,
                ProcessPowerThrottling,
                (&mut state as *mut PROCESS_POWER_THROTTLING_STATE).cast::<c_void>(),
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        Some(
            (state.ControlMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) != 0
                && (state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED) != 0,
        )
    }

    pub(super) fn apply_and_verify_process_attributes(
        pid: u32,
        creation_time_us: u64,
        process: HANDLE,
        can_set_info: bool,
        target_priority: ResourcePriorityClass,
        target_eco_qos: bool,
        mutated: &mut BTreeMap<u32, MutatedProcessAttributes>,
    ) -> ProcessAttributeApplyOutcome {
        let prior_prio_raw = query_priority_class_raw(process);
        let prior_prio_class = decode_priority_class(prior_prio_raw);
        let mut recorded_prio: Option<u32> = None;

        let priority_ok = if prior_prio_class == Some(target_priority) {
            true
        } else if !can_set_info {
            false
        } else if apply_priority_class(process, target_priority).is_ok() {
            if prior_prio_raw != 0 {
                recorded_prio = Some(prior_prio_raw);
            }
            query_priority_class(process) == Some(target_priority)
        } else {
            false
        };

        let prior_eco = query_eco_qos(process);
        let mut recorded_eco: Option<bool> = None;
        let needs_eco_write = if target_eco_qos {
            prior_eco != Some(true)
        } else {
            prior_eco == Some(true)
        };
        let eco_ok = if !needs_eco_write {
            if target_eco_qos {
                prior_eco == Some(true)
            } else {
                prior_eco != Some(true)
            }
        } else if !can_set_info {
            false
        } else if apply_eco_qos(process, target_eco_qos).is_ok() {
            recorded_eco = Some(prior_eco.unwrap_or(false));
            let after_eco = query_eco_qos(process);
            if target_eco_qos {
                after_eco == Some(true)
            } else {
                after_eco != Some(true)
            }
        } else {
            false
        };

        if recorded_prio.is_some() || recorded_eco.is_some() {
            let entry = mutated
                .entry(pid)
                .and_modify(|existing| {
                    if existing.creation_time_us != creation_time_us {
                        *existing = MutatedProcessAttributes {
                            creation_time_us,
                            original_priority_raw: None,
                            original_eco_qos: None,
                        };
                    }
                })
                .or_insert(MutatedProcessAttributes {
                    creation_time_us,
                    original_priority_raw: None,
                    original_eco_qos: None,
                });
            if let Some(orig) = recorded_prio {
                entry.original_priority_raw.get_or_insert(orig);
            }
            if let Some(orig) = recorded_eco {
                entry.original_eco_qos.get_or_insert(orig);
            }
        }

        ProcessAttributeApplyOutcome {
            priority_ok,
            eco_ok,
        }
    }

    pub(super) fn apply_priority_and_eco_to_job_member(
        job: HANDLE,
        pid: u32,
        priority: ResourcePriorityClass,
        eco_qos: bool,
        mutated: &mut BTreeMap<u32, MutatedProcessAttributes>,
    ) -> JobMemberApplyOutcome {
        let (handle, can_set_info) = {
            let raw = unsafe {
                OpenProcess(
                    PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                )
            };
            if !raw.is_null() && raw != INVALID_HANDLE_VALUE {
                (OwnedHandle(raw), true)
            } else {
                let err = unsafe { GetLastError() };
                if err == ERROR_ACCESS_DENIED {
                    let raw_q = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                    if !raw_q.is_null() && raw_q != INVALID_HANDLE_VALUE {
                        (OwnedHandle(raw_q), false)
                    } else {
                        return JobMemberApplyOutcome::Failed;
                    }
                } else {
                    return JobMemberApplyOutcome::NotInJobOrExited;
                }
            }
        };

        let mut exit_code = 0u32;
        if unsafe { GetExitCodeProcess(handle.raw(), &mut exit_code) } == 0
            || exit_code != STILL_ACTIVE as u32
        {
            return JobMemberApplyOutcome::NotInJobOrExited;
        }
        if !is_process_in_job(handle.raw(), job) {
            return JobMemberApplyOutcome::NotInJobOrExited;
        }
        let Some(ct_us) = query_process_creation_time_us(handle.raw()) else {
            return JobMemberApplyOutcome::Failed;
        };
        let outcome = apply_and_verify_process_attributes(
            pid,
            ct_us,
            handle.raw(),
            can_set_info,
            priority,
            eco_qos,
            mutated,
        );
        if outcome.priority_ok && outcome.eco_ok {
            JobMemberApplyOutcome::Applied
        } else if !is_process_still_same_and_alive(pid, ct_us) {
            JobMemberApplyOutcome::NotInJobOrExited
        } else {
            JobMemberApplyOutcome::Failed
        }
    }

    pub(super) fn query_job_process_ids(job: HANDLE) -> Result<Vec<u32>, ()> {
        const INITIAL_PIDS: usize = 256;
        const MAX_CAP_PIDS: usize = 4096;
        let header_size = std::mem::size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
        let mut capacity = INITIAL_PIDS;

        loop {
            let total_bytes = header_size + capacity * std::mem::size_of::<usize>();
            let mut buf = vec![0usize; total_bytes.div_ceil(std::mem::size_of::<usize>())];
            let mut returned = 0u32;
            let ok = unsafe {
                QueryInformationJobObject(
                    job,
                    JobObjectBasicProcessIdList,
                    buf.as_mut_ptr().cast::<c_void>(),
                    (buf.len() * std::mem::size_of::<usize>()) as u32,
                    &mut returned,
                )
            };
            // Keep raw pointer provenance across the full `buf` allocation (never borrow `&T`).
            let header_ptr = buf.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
            if ok == 0 {
                let err = unsafe { GetLastError() };
                let assigned = unsafe { (*header_ptr).NumberOfAssignedProcesses as usize };
                if err == ERROR_MORE_DATA && assigned > capacity && capacity < MAX_CAP_PIDS {
                    capacity = assigned.saturating_add(16).min(MAX_CAP_PIDS);
                    continue;
                }
                return Err(());
            }
            let count = unsafe { (*header_ptr).NumberOfProcessIdsInList as usize }.min(capacity);
            let list_ptr =
                unsafe { std::ptr::addr_of!((*header_ptr).ProcessIdList) } as *const usize;
            let mut pids = Vec::with_capacity(count);
            for i in 0..count {
                let pid = unsafe { *list_ptr.add(i) } as u32;
                if pid != 0 {
                    pids.push(pid);
                }
            }
            return Ok(pids);
        }
    }

    pub(super) fn sum_tree_memory_bytes(pids: &[u32]) -> (Option<u64>, Option<u64>) {
        #[repr(C)]
        struct ProcessMemoryCounters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }
        type GetProcessMemoryInfoFn =
            unsafe extern "system" fn(HANDLE, *mut ProcessMemoryCounters, u32) -> i32;

        let kernel32 = unsafe { GetModuleHandleA(c"kernel32.dll".as_ptr().cast()) };
        if kernel32.is_null() {
            return (None, None);
        }
        let Some(proc_addr) =
            (unsafe { GetProcAddress(kernel32, c"K32GetProcessMemoryInfo".as_ptr().cast()) })
        else {
            return (None, None);
        };
        let func: GetProcessMemoryInfoFn = unsafe { std::mem::transmute(proc_addr) };

        let mut total_ws = 0u64;
        let mut total_peak = 0u64;
        let mut any_ok = false;
        for &pid in pids {
            let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                continue;
            }
            let handle = OwnedHandle(raw);
            let mut counters: ProcessMemoryCounters = unsafe { std::mem::zeroed() };
            counters.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
            if unsafe { func(handle.raw(), &mut counters, counters.cb) } != 0 {
                total_ws = total_ws.saturating_add(counters.working_set_size as u64);
                total_peak = total_peak.saturating_add(counters.peak_working_set_size as u64);
                any_ok = true;
            }
        }
        if any_ok {
            (Some(total_ws), Some(total_peak))
        } else {
            (None, None)
        }
    }

    pub(super) fn release_job_binding_cleanly(binding: &TrackedJobBinding) {
        // Clear CPU cap before closing Job handle. Never terminates any process.
        let _ = apply_cpu_rate_cap(binding.job.raw(), None);
    }

    pub(super) fn restore_mutated_processes_cleanly(mutation: &TrackedMutationState) {
        // Restore ONLY attributes that this controller previously mutated, strictly verified
        // against creation_time_us to prevent PID-reuse interference.
        for (&pid, attrs) in &mutation.processes {
            let Some(handle) = open_verified_for_restore(pid, attrs.creation_time_us) else {
                continue;
            };
            if let Some(orig_prio_raw) = attrs.original_priority_raw {
                let _ = apply_priority_class_raw(handle.raw(), orig_prio_raw);
            }
            if let Some(orig_eco) = attrs.original_eco_qos {
                let _ = apply_eco_qos(handle.raw(), orig_eco);
            }
        }
    }

    fn probe_os_build() -> (u32, u32, u32) {
        #[repr(C)]
        struct OsVersionInfoExW {
            dw_os_version_info_size: u32,
            dw_major_version: u32,
            dw_minor_version: u32,
            dw_build_number: u32,
            dw_platform_id: u32,
            sz_csd_version: [u16; 128],
            w_service_pack_major: u16,
            w_service_pack_minor: u16,
            w_suite_mask: u16,
            w_product_type: u8,
            w_reserved: u8,
        }
        type RtlGetVersionFn = unsafe extern "system" fn(*mut OsVersionInfoExW) -> i32;
        unsafe {
            let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
            if !ntdll.is_null() {
                if let Some(proc) = GetProcAddress(ntdll, c"RtlGetVersion".as_ptr().cast()) {
                    let f: RtlGetVersionFn = std::mem::transmute(proc);
                    let mut info: OsVersionInfoExW = std::mem::zeroed();
                    info.dw_os_version_info_size = std::mem::size_of::<OsVersionInfoExW>() as u32;
                    if f(&mut info) == 0 {
                        return (
                            info.dw_major_version,
                            info.dw_minor_version,
                            info.dw_build_number,
                        );
                    }
                }
            }
        }
        (0, 0, 0)
    }

    pub(super) fn probe_capabilities(logical_cpu_count: u32) -> ResourceControlCapabilities {
        let (major, minor, build) = probe_os_build();
        let nested_ok = major > 6 || (major == 6 && minor >= 2) || build >= 9200;
        let eco_ok = build >= 19041 || major >= 11;

        // Harmless zero-target-process self-test of Job Object CPU rate control + readback.
        let job_cpu_rate = {
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                CapabilitySupport::Unsupported
            } else {
                let job = OwnedHandle(raw);
                let set_ok = apply_cpu_rate_cap(job.raw(), Some(50)).is_ok();
                let readback = query_cpu_rate_cap(job.raw()).ok().flatten();
                let clear_ok = apply_cpu_rate_cap(job.raw(), None).is_ok();
                if set_ok && readback == Some(50) && clear_ok {
                    CapabilitySupport::Supported
                } else {
                    CapabilitySupport::Degraded
                }
            }
        };

        let memory_monitoring = if crate::query_process_working_set(std::process::id()).is_some() {
            CapabilitySupport::Supported
        } else {
            CapabilitySupport::Unsupported
        };

        ResourceControlCapabilities {
            platform_is_windows: true,
            windows_build: build,
            logical_cpu_count,
            job_object_cpu_rate: job_cpu_rate,
            nested_job_objects: if nested_ok {
                CapabilitySupport::Supported
            } else {
                CapabilitySupport::Unsupported
            },
            process_priority: CapabilitySupport::Supported,
            eco_qos: if eco_ok {
                CapabilitySupport::Supported
            } else {
                CapabilitySupport::Unsupported
            },
            memory_monitoring,
            memory_hard_limit_policy: "isolated-contract-only".to_owned(),
            requires_elevation: false,
            notes: vec![
                format!("windows_build={build}"),
                format!("logical_cpus={logical_cpu_count}"),
                "ordinary user-session Runner trees supported without UAC elevation".to_owned(),
                "cross-identity Windows Service runners degrade to observe-only".to_owned(),
                "memory hard commit limits are disabled on normal runner profiles to protect active CI builds".to_owned(),
            ],
            cgroup_v2_cpu_max: None,
            cgroup_v2_memory_current: None,
            cgroup_v2_memory_high: None,
            cgroup_v2_delegation: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProbeHealth, ProbeId};

    fn probe(id: &str, enabled: bool, state: ProbeRuntimeState) -> ProbeSnapshot {
        ProbeSnapshot {
            id: ProbeId::new(id).unwrap(),
            enabled,
            health: ProbeHealth::Healthy,
            runtime_state: state,
            reason_code: None,
        }
    }

    #[test]
    fn resource_policy_precedence_and_auto_matrix() {
        let cfg = ResourcePolicyConfig::default();

        // Hard safety Unsafe outranks even ForceCi and Zen
        let r = resolve_resource_policy(
            &cfg,
            UserMode::ForceCi,
            ZenOverride::Disabled,
            HardSafetyState::Unsafe,
            &[],
        );
        assert_eq!(r.profile, ResourcePolicyProfileKey::Work);
        assert_eq!(r.reason_code.as_str(), "resource-hard-safety-unsafe");

        // Zen outranks everything else including ForceCi
        let r = resolve_resource_policy(
            &cfg,
            UserMode::ForceCi,
            ZenOverride::Enabled,
            HardSafetyState::Clear,
            &[],
        );
        assert_eq!(r.profile, ResourcePolicyProfileKey::Zen);
        assert_eq!(r.policy, cfg.zen);

        // Maintenance when Zen disabled
        let r = resolve_resource_policy(
            &cfg,
            UserMode::Maintenance,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
        );
        assert_eq!(r.profile, ResourcePolicyProfileKey::Maintenance);

        // Idle & ForceCi default to unrestricted
        for mode in [UserMode::Idle, UserMode::ForceCi] {
            let r = resolve_resource_policy(
                &cfg,
                mode,
                ZenOverride::Disabled,
                HardSafetyState::Clear,
                &[probe("steam-game", true, ProbeRuntimeState::Active)],
            );
            assert!(r.policy.is_unrestricted());
        }

        // Work & Gaming manual modes
        let r = resolve_resource_policy(
            &cfg,
            UserMode::Work,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[probe("user-activity", true, ProbeRuntimeState::Inactive)],
        );
        assert_eq!(r.profile, ResourcePolicyProfileKey::Work);

        let r = resolve_resource_policy(
            &cfg,
            UserMode::Gaming,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[probe("user-activity", true, ProbeRuntimeState::Inactive)],
        );
        assert_eq!(r.profile, ResourcePolicyProfileKey::Gaming);

        // Auto + steam-game active -> Gaming
        let r = resolve_resource_policy(
            &cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[
                probe("user-activity", true, ProbeRuntimeState::Active),
                probe("steam-game", true, ProbeRuntimeState::Active),
            ],
        );
        assert_eq!(r.profile, ResourcePolicyProfileKey::Gaming);

        // Auto + user-activity active -> Work
        let r = resolve_resource_policy(
            &cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[
                probe("user-activity", true, ProbeRuntimeState::Active),
                probe("steam-game", true, ProbeRuntimeState::Inactive),
            ],
        );
        assert_eq!(r.profile, ResourcePolicyProfileKey::Work);

        // Auto + idle -> Idle (unrestricted)
        let r = resolve_resource_policy(
            &cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[
                probe("user-activity", true, ProbeRuntimeState::Inactive),
                probe("steam-game", true, ProbeRuntimeState::Unavailable),
            ],
        );
        assert_eq!(r.profile, ResourcePolicyProfileKey::Idle);
        assert!(r.policy.is_unrestricted());

        // Auto + unknown probe -> conservative Work
        let r = resolve_resource_policy(
            &cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[probe("user-activity", true, ProbeRuntimeState::Unknown)],
        );
        assert_eq!(r.profile, ResourcePolicyProfileKey::Work);
    }

    #[test]
    fn config_validation_rejects_out_of_range_cpu_and_tiny_memory_budget() {
        let mut cfg = ResourcePolicyConfig::default();
        assert!(cfg.validate().is_ok());
        cfg.work.cpu_max_percent = Some(4);
        assert_eq!(
            cfg.validate().unwrap_err().as_str(),
            "resource-cpu-percent-out-of-range"
        );
        cfg.work.cpu_max_percent = Some(101);
        assert_eq!(
            cfg.validate().unwrap_err().as_str(),
            "resource-cpu-percent-out-of-range"
        );
        cfg.work.cpu_max_percent = Some(50);
        cfg.work.memory_soft_budget_mib = Some(32);
        assert_eq!(
            cfg.validate().unwrap_err().as_str(),
            "resource-memory-budget-too-small"
        );
    }

    #[test]
    fn descendant_collection_rejects_pid_reuse_inversion_and_foreign_users() {
        let images = vec![
            crate::ProcessImage {
                process_id: 100,
                executable_name: "Runner.Worker.exe".to_owned(),
                executable_path: Some(r"C:\runners\b\bin\Runner.Worker.exe".into()),
                user_matches_current: Some(true),
                user_sid: None,
                parent_process_id: Some(50),
                creation_time_us: Some(1_000_000),
            },
            // Legitimate child
            crate::ProcessImage {
                process_id: 200,
                executable_name: "pwsh.exe".to_owned(),
                executable_path: Some(r"C:\Program Files\PowerShell\7\pwsh.exe".into()),
                user_matches_current: Some(true),
                user_sid: None,
                parent_process_id: Some(100),
                creation_time_us: Some(1_000_500),
            },
            // Legitimate grandchild
            crate::ProcessImage {
                process_id: 300,
                executable_name: "rustc.exe".to_owned(),
                executable_path: Some(r"C:\rust\rustc.exe".into()),
                user_matches_current: Some(true),
                user_sid: None,
                parent_process_id: Some(200),
                creation_time_us: Some(1_000_900),
            },
            // PID-reuse inversion: predates parent
            crate::ProcessImage {
                process_id: 400,
                executable_name: "unrelated.exe".to_owned(),
                executable_path: Some(r"C:\app\unrelated.exe".into()),
                user_matches_current: Some(true),
                user_sid: None,
                parent_process_id: Some(100),
                creation_time_us: Some(900_000),
            },
            // Foreign user child
            crate::ProcessImage {
                process_id: 500,
                executable_name: "foreign.exe".to_owned(),
                executable_path: None,
                user_matches_current: Some(false),
                user_sid: None,
                parent_process_id: Some(100),
                creation_time_us: Some(1_001_000),
            },
        ];
        let desc = collect_verified_descendants(100, 1_000_000, &images);
        assert_eq!(desc, vec![(200, 1_000_500), (300, 1_000_900)]);
    }

    #[test]
    fn worker_finder_requires_exact_home_bin_path_and_rejects_work_tree_spoofing() {
        let home = Path::new(r"C:\runners\b");
        let images = vec![
            crate::ProcessImage {
                process_id: 50,
                executable_name: "Runner.Listener.exe".to_owned(),
                executable_path: Some(r"C:\runners\b\bin\Runner.Listener.exe".into()),
                user_matches_current: Some(true),
                user_sid: None,
                parent_process_id: Some(10),
                creation_time_us: Some(1_000_000),
            },
            crate::ProcessImage {
                process_id: 100,
                executable_name: "Runner.Worker.exe".to_owned(),
                executable_path: Some(r"C:\runners\b\bin\Runner.Worker.exe".into()),
                user_matches_current: Some(true),
                user_sid: None,
                parent_process_id: Some(50),
                creation_time_us: Some(1_000_500),
            },
            // Spoofed/test binary nested under _work\...\bin\Runner.Worker.exe must be ignored
            crate::ProcessImage {
                process_id: 200,
                executable_name: "Runner.Worker.exe".to_owned(),
                executable_path: Some(
                    r"C:\runners\b\_work\repo\target\bin\Runner.Worker.exe".into(),
                ),
                user_matches_current: Some(true),
                user_sid: None,
                parent_process_id: Some(100),
                creation_time_us: Some(1_000_900),
            },
        ];
        assert_eq!(
            find_verified_owned_worker_for_home(home, &images),
            Some((100, 1_000_500))
        );
    }

    #[test]
    fn default_config_is_observe_only_until_user_opts_in() {
        let cfg = ResourcePolicyConfig::default();
        assert!(
            !cfg.enabled,
            "fresh and legacy-upgraded configs must default to observe-only (enabled=false)"
        );
    }

    #[test]
    fn classify_enforcement_outcome_never_reports_enforced_when_child_fails() {
        let base_ok = EnforcementOutcomeInputs {
            unrestricted_target: false,
            root_can_set_info: true,
            root_can_assign_job: true,
            job_assign_denied: false,
            cpu_rate_failed: false,
            cpu_ok: true,
            priority_ok: true,
            eco_ok: true,
            eco_qos_failed: false,
            child_job_assign_failed: false,
            child_attribute_failed: false,
            memory_soft_budget_exceeded: Some(false),
            target_priority_non_normal: true,
            target_eco_qos: true,
        };
        let (state, reason) = classify_enforcement_outcome(base_ok);
        assert_eq!(state, ResourceEnforcementState::Enforced);
        assert_eq!(reason.as_str(), "resource-policy-enforced");

        // Child Job Object attach failure must degrade whole-tree state even if root readback is OK.
        let (state, reason) = classify_enforcement_outcome(EnforcementOutcomeInputs {
            child_job_assign_failed: true,
            ..base_ok
        });
        assert_eq!(state, ResourceEnforcementState::PartiallyEnforced);
        assert_eq!(reason.as_str(), "resource-child-job-assign-failed");

        // Child priority/EcoQoS apply failure must degrade whole-tree state even if root readback is OK.
        let (state, reason) = classify_enforcement_outcome(EnforcementOutcomeInputs {
            child_attribute_failed: true,
            ..base_ok
        });
        assert_eq!(state, ResourceEnforcementState::PartiallyEnforced);
        assert_eq!(reason.as_str(), "resource-child-attribute-apply-failed");

        // Unrestricted target with child restore failure must not report Unrestricted.
        let (state, reason) = classify_enforcement_outcome(EnforcementOutcomeInputs {
            unrestricted_target: true,
            child_attribute_failed: true,
            ..base_ok
        });
        assert_eq!(state, ResourceEnforcementState::PartiallyEnforced);
        assert_eq!(reason.as_str(), "resource-child-attribute-apply-failed");
    }

    #[cfg(windows)]
    #[test]
    fn inaccessible_descendant_prevents_false_whole_tree_enforced_report() {
        // Spawn a harmless isolated child owned by the current user, and inject PID 4
        // (Windows System kernel process) as a descendant to exercise live Win32 child
        // job-assign and attribute failure reporting without mocking kernel calls.
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/C", "ping -n 30 127.0.0.1 >nul"])
            .spawn()
            .expect("spawn harmless sleep child");
        let root_pid = child.id();
        // Query actual creation_time_us for root and (if readable) PID 4.
        let root_ct = {
            let raw = unsafe {
                windows_sys::Win32::System::Threading::OpenProcess(
                    windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    root_pid,
                )
            };
            assert!(!raw.is_null());
            let ct = windows_impl::query_process_creation_time_us(raw).expect("root ct");
            unsafe { windows_sys::Win32::Foundation::CloseHandle(raw) };
            ct
        };
        let sys_ct = {
            let raw = unsafe {
                windows_sys::Win32::System::Threading::OpenProcess(
                    windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    4,
                )
            };
            if raw.is_null() {
                1
            } else {
                let ct = windows_impl::query_process_creation_time_us(raw).unwrap_or(1);
                unsafe { windows_sys::Win32::Foundation::CloseHandle(raw) };
                ct
            }
        };

        let mut controller = WindowsResourceController::new();
        let cap_policy = ModeResourcePolicy {
            cpu_max_percent: Some(50),
            priority_class: ResourcePriorityClass::BelowNormal,
            eco_qos: false,
            memory_soft_budget_mib: None,
        };
        let status_cap = controller.reconcile_process_tree_internal(
            "unit-child-fail-cap",
            "user-session",
            root_pid,
            root_ct,
            &[(4, sys_ct)],
            ResourcePolicyProfileKey::Work,
            &cap_policy,
            true,
            1_700_000_000_000,
        );
        assert_eq!(
            status_cap.effective_state,
            ResourceEnforcementState::PartiallyEnforced,
            "child Job Object attachment failure must never report ENFORCED"
        );
        assert_eq!(
            status_cap.reason_code.as_ref().map(|r| r.as_str()),
            Some("resource-child-job-assign-failed")
        );
        controller.release_target("unit-child-fail-cap");

        let prio_only_policy = ModeResourcePolicy {
            cpu_max_percent: None,
            priority_class: ResourcePriorityClass::Idle,
            eco_qos: true,
            memory_soft_budget_mib: None,
        };
        let status_attr = controller.reconcile_process_tree_internal(
            "unit-child-fail-attr",
            "user-session",
            root_pid,
            root_ct,
            &[(4, sys_ct)],
            ResourcePolicyProfileKey::Gaming,
            &prio_only_policy,
            true,
            1_700_000_000_100,
        );
        assert_eq!(
            status_attr.effective_state,
            ResourceEnforcementState::PartiallyEnforced,
            "child attribute apply failure must never report ENFORCED"
        );
        assert_eq!(
            status_attr.reason_code.as_ref().map(|r| r.as_str()),
            Some("resource-child-attribute-apply-failed")
        );
        assert!(!status_attr.job_object_attached);

        controller.release_all();
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn capability_probe_succeeds_without_elevation() {
        let cap = probe_resource_control_capabilities();
        assert!(!cap.requires_elevation);
        assert_eq!(cap.memory_hard_limit_policy, "isolated-contract-only");
        #[cfg(windows)]
        {
            assert!(cap.platform_is_windows);
            assert!(cap.windows_build >= 9200);
            assert_eq!(cap.job_object_cpu_rate, CapabilitySupport::Supported);
            assert_eq!(cap.nested_job_objects, CapabilitySupport::Supported);
            assert_eq!(cap.process_priority, CapabilitySupport::Supported);
            assert_eq!(cap.memory_monitoring, CapabilitySupport::Supported);
        }
    }
}
