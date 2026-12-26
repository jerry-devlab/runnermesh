//! Linux native `cgroup v2` + `setpriority` resource control (ADR 0010 / v0.6-A G03).
//!
//! Hard safety invariants:
//! - NEVER writes `memory.max` hard OOM caps on ordinary CI Workers (prevents destructive OOM kills).
//! - NEVER sends SIGTERM/SIGKILL to active `Runner.Worker` processes.
//! - Enforces `cpu.max` (`<quota_us> 100000`) across the owned Worker sub-cgroup, optional
//!   `setpriority(nice)`, and reads `memory.current` + optional `memory.high` soft throttling.
//! - Restores ONLY attributes modified by this controller (`cpu.max -> max 100000`,
//!   `memory.high -> max`, `nice -> original`) when disabled or unrestricted.
//! - Degrades explicitly and truthfully (`cgroup-v2-unavailable`, `cgroup-delegation-missing`,
//!   `cross-uid-external-service`) when cgroup v2 delegation is absent (e.g. restricted WSL2).

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use crate::{
    CapabilitySupport, ModeResourcePolicy, ReasonCode, ResourceControlCapabilities,
    ResourceEnforcementState, ResourcePolicyProfileKey, ResourcePriorityClass,
    RunnerResourceControlStatus,
};

/// Standard cgroup v2 CPU period in microseconds (100 ms).
pub const CGROUP_CPU_PERIOD_US: u64 = 100_000;
/// Minimum CPU quota floor in microseconds (10 ms = 10% of one core) to avoid starvation deadlock.
pub const MIN_CGROUP_CPU_QUOTA_US: u64 = 10_000;

/// Computes the cgroup v2 `cpu.max` quota string (`"<quota_us> 100000"`) for a host-wide
/// `cpu_max_percent` (`1..=100`) and `logical_cpu_count`.
pub fn format_cgroup_cpu_max(cpu_max_percent: u8, logical_cpu_count: u32) -> String {
    let pct = u64::from(cpu_max_percent.clamp(1, 100));
    let cpus = u64::from(logical_cpu_count.max(1));
    let quota = (CGROUP_CPU_PERIOD_US
        .saturating_mul(cpus)
        .saturating_mul(pct)
        / 100)
        .max(MIN_CGROUP_CPU_QUOTA_US);
    format!("{quota} {CGROUP_CPU_PERIOD_US}")
}

/// Parses cgroup v2 `cpu.max` content back into an effective host-wide percentage (`None` if `"max"`).
pub fn parse_cgroup_cpu_max_percent(content: &str, logical_cpu_count: u32) -> Option<u8> {
    let mut parts = content.split_whitespace();
    let quota_str = parts.next()?;
    if quota_str == "max" {
        return None;
    }
    let quota: u64 = quota_str.parse().ok()?;
    let period: u64 = parts
        .next()
        .and_then(|p| p.parse().ok())
        .unwrap_or(CGROUP_CPU_PERIOD_US);
    if period == 0 {
        return None;
    }
    let cpus = u64::from(logical_cpu_count.max(1));
    let denom = u128::from(period).saturating_mul(u128::from(cpus));
    let pct = (u128::from(quota).saturating_mul(100) + denom / 2) / denom;
    Some(pct.clamp(1, 100) as u8)
}

/// Parses `/proc/self/cgroup` unified hierarchy line (`0::<rel_path>`) into relative cgroup path.
pub fn parse_proc_self_cgroup_v2_path(content: &str) -> Option<String> {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("0::") {
            let trimmed = rest.trim();
            return Some(trimmed.trim_start_matches('/').to_owned());
        }
    }
    None
}

/// Maps RunnerMesh priority class to Linux `nice` value (`0`, `10`, `19`).
pub const fn priority_class_to_nice(class: ResourcePriorityClass) -> i32 {
    match class {
        ResourcePriorityClass::Normal => 0,
        ResourcePriorityClass::BelowNormal => 10,
        ResourcePriorityClass::Idle => 19,
    }
}

/// Probed Linux cgroup v2 capabilities on a given root + delegated sub-path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinuxCgroupProbe {
    pub cgroup_v2_mounted: bool,
    pub delegated_dir: Option<PathBuf>,
    pub cpu_controller_delegated: bool,
    pub memory_controller_delegated: bool,
    pub reason_code: Option<ReasonCode>,
}

/// Probes cgroup v2 availability and controller delegation under `cgroup_root` + `self_rel_path`.
pub fn probe_linux_cgroup_v2(cgroup_root: &Path, self_rel_path: Option<&str>) -> LinuxCgroupProbe {
    let root_controllers = cgroup_root.join("cgroup.controllers");
    if !root_controllers.is_file() {
        return LinuxCgroupProbe {
            cgroup_v2_mounted: false,
            delegated_dir: None,
            cpu_controller_delegated: false,
            memory_controller_delegated: false,
            reason_code: Some(static_reason("cgroup-v2-unavailable")),
        };
    }

    let Some(rel) = self_rel_path else {
        return LinuxCgroupProbe {
            cgroup_v2_mounted: true,
            delegated_dir: None,
            cpu_controller_delegated: false,
            memory_controller_delegated: false,
            reason_code: Some(static_reason("cgroup-delegation-missing")),
        };
    };

    let candidate_dir = if rel.is_empty() {
        cgroup_root.to_path_buf()
    } else {
        cgroup_root.join(rel)
    };
    let controllers_text =
        fs::read_to_string(candidate_dir.join("cgroup.controllers")).unwrap_or_default();
    let has_cpu = controllers_text.split_whitespace().any(|c| c == "cpu");
    let has_mem = controllers_text.split_whitespace().any(|c| c == "memory");

    // Check writable delegation by confirming we can open `cgroup.procs` for writing (or dir writable).
    let writable_procs = fs::OpenOptions::new()
        .write(true)
        .open(candidate_dir.join("cgroup.procs"))
        .is_ok();

    if !writable_procs || (!has_cpu && !has_mem) {
        return LinuxCgroupProbe {
            cgroup_v2_mounted: true,
            delegated_dir: None,
            cpu_controller_delegated: false,
            memory_controller_delegated: false,
            reason_code: Some(static_reason("cgroup-delegation-missing")),
        };
    }

    LinuxCgroupProbe {
        cgroup_v2_mounted: true,
        delegated_dir: Some(candidate_dir),
        cpu_controller_delegated: has_cpu,
        memory_controller_delegated: has_mem,
        reason_code: None,
    }
}

/// Probes live Linux host `ResourceControlCapabilities` (zero mutation).
pub fn probe_linux_resource_capabilities(logical_cpu_count: u32) -> ResourceControlCapabilities {
    let self_rel = fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|c| parse_proc_self_cgroup_v2_path(&c));
    let cg = probe_linux_cgroup_v2(Path::new("/sys/fs/cgroup"), self_rel.as_deref());
    capabilities_from_cgroup_probe(logical_cpu_count, &cg)
}

/// Converts a `LinuxCgroupProbe` into the portable `ResourceControlCapabilities` struct.
pub fn capabilities_from_cgroup_probe(
    logical_cpu_count: u32,
    cg: &LinuxCgroupProbe,
) -> ResourceControlCapabilities {
    let cgroup_v2_cpu_max = if cg.cpu_controller_delegated {
        CapabilitySupport::Supported
    } else if cg.cgroup_v2_mounted {
        CapabilitySupport::Degraded
    } else {
        CapabilitySupport::Unsupported
    };
    let cgroup_v2_memory_high = if cg.memory_controller_delegated {
        CapabilitySupport::Supported
    } else if cg.cgroup_v2_mounted {
        CapabilitySupport::Degraded
    } else {
        CapabilitySupport::Unsupported
    };
    let cgroup_v2_memory_current = if cg.cgroup_v2_mounted {
        CapabilitySupport::Supported
    } else {
        CapabilitySupport::Unsupported
    };
    let cgroup_v2_delegation = if cg.delegated_dir.is_some() {
        CapabilitySupport::Supported
    } else if cg.cgroup_v2_mounted {
        CapabilitySupport::Degraded
    } else {
        CapabilitySupport::Unsupported
    };
    let mut notes = Vec::new();
    if let Some(ref reason) = cg.reason_code {
        notes.push(format!("linux cgroup v2: {}", reason.as_str()));
    } else {
        notes.push(
            "linux cgroup v2 delegated cpu/memory available (memory.max prohibited)".to_owned(),
        );
    }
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
        notes,
        cgroup_v2_cpu_max: Some(cgroup_v2_cpu_max),
        cgroup_v2_memory_current: Some(cgroup_v2_memory_current),
        cgroup_v2_memory_high: Some(cgroup_v2_memory_high),
        cgroup_v2_delegation: Some(cgroup_v2_delegation),
    }
}

/// Verified Worker target supplied to `LinuxResourceController`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinuxWorkerTarget {
    pub local_runner_key: String,
    pub backend_kind: String,
    pub worker_pid: Option<u32>,
    pub worker_start_ticks: Option<u64>,
    pub worker_vm_rss_bytes: Option<u64>,
    pub descendant_pids: Vec<(u32, u64)>,
    pub tracked_process_count: u32,
    pub cross_uid_external: bool,
}

#[derive(Clone, Debug)]
struct TrackedLinuxMutation {
    worker_pid: u32,
    worker_start_ticks: u64,
    sub_cgroup_dir: Option<PathBuf>,
    cpu_max_modified: bool,
    memory_high_modified: bool,
    original_nice: Option<i32>,
}

/// Stateful Linux `cgroup v2` + `setpriority` controller.
/// Supports injecting a synthetic cgroup root directory for deterministic isolated tests.
pub struct LinuxResourceController {
    logical_cpu_count: u32,
    cgroup_root: PathBuf,
    self_rel_path: Option<String>,
    apply_os_nice: bool,
    mutations: BTreeMap<String, TrackedLinuxMutation>,
}

impl LinuxResourceController {
    pub fn new_live() -> Self {
        let logical_cpu_count = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1);
        let self_rel_path = fs::read_to_string("/proc/self/cgroup")
            .ok()
            .and_then(|c| parse_proc_self_cgroup_v2_path(&c));
        Self {
            logical_cpu_count,
            cgroup_root: PathBuf::from("/sys/fs/cgroup"),
            self_rel_path,
            apply_os_nice: cfg!(any(target_os = "linux", target_os = "macos")),
            mutations: BTreeMap::new(),
        }
    }

    /// Constructs a controller rooted at an isolated synthetic cgroupfs directory (for tests).
    pub fn with_synthetic_cgroup_root(
        logical_cpu_count: u32,
        cgroup_root: PathBuf,
        self_rel_path: Option<String>,
        apply_os_nice: bool,
    ) -> Self {
        Self {
            logical_cpu_count: logical_cpu_count.max(1),
            cgroup_root,
            self_rel_path,
            apply_os_nice,
            mutations: BTreeMap::new(),
        }
    }

    pub fn probe_capabilities(&self) -> ResourceControlCapabilities {
        let probe = probe_linux_cgroup_v2(&self.cgroup_root, self.self_rel_path.as_deref());
        capabilities_from_cgroup_probe(self.logical_cpu_count, &probe)
    }

    /// Reconciles one runner's resource controls cleanly and non-destructively.
    pub fn reconcile_runner(
        &mut self,
        enabled: bool,
        target_profile: ResourcePolicyProfileKey,
        target_policy: &ModeResourcePolicy,
        target: &LinuxWorkerTarget,
        now_unix_ms: u64,
    ) -> RunnerResourceControlStatus {
        let key = &target.local_runner_key;

        if target.cross_uid_external {
            return RunnerResourceControlStatus {
                local_runner_key: key.clone(),
                backend_kind: target.backend_kind.clone(),
                target_profile,
                target_policy: target_policy.clone(),
                effective_state: ResourceEnforcementState::ObserveOnly,
                effective_cpu_max_percent: None,
                effective_priority_class: None,
                effective_eco_qos: None,
                job_object_attached: false,
                tracked_worker_pid: target.worker_pid,
                tracked_process_count: target.tracked_process_count,
                memory_working_set_bytes: target.worker_vm_rss_bytes,
                memory_peak_working_set_bytes: None,
                memory_soft_budget_mib: target_policy.memory_soft_budget_mib,
                memory_soft_budget_exceeded: compute_soft_exceeded(
                    target.worker_vm_rss_bytes,
                    target_policy.memory_soft_budget_mib,
                ),
                reason_code: Some(static_reason("cross-uid-external-service")),
                last_verified_unix_ms: now_unix_ms,
            };
        }

        let (Some(worker_pid), Some(start_ticks)) = (target.worker_pid, target.worker_start_ticks)
        else {
            // Worker exited cleanly: reset cgroup files to max so no stale limits leak to future Workers,
            // without touching any reused PIDs via setpriority.
            if let Some(prev) = self.mutations.remove(key) {
                reset_sub_cgroup_limits(&prev);
            }
            return RunnerResourceControlStatus {
                local_runner_key: key.clone(),
                backend_kind: target.backend_kind.clone(),
                target_profile,
                target_policy: target_policy.clone(),
                effective_state: if enabled {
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
                memory_soft_budget_mib: target_policy.memory_soft_budget_mib,
                memory_soft_budget_exceeded: None,
                reason_code: None,
                last_verified_unix_ms: now_unix_ms,
            };
        };

        // PID-reuse safety: if a tracked entry refers to a different (pid, start_ticks),
        // reset cgroup files to max and drop stale mutation record without touching the reused PID.
        if let Some(prev) = self.mutations.get(key) {
            if prev.worker_pid != worker_pid || prev.worker_start_ticks != start_ticks {
                if let Some(stale) = self.mutations.remove(key) {
                    reset_sub_cgroup_limits(&stale);
                }
            }
        }

        if !enabled || target_policy.is_unrestricted() {
            self.restore_runner_if_modified(key, worker_pid, start_ticks);
            let mem_bytes = target.worker_vm_rss_bytes;
            return RunnerResourceControlStatus {
                local_runner_key: key.clone(),
                backend_kind: target.backend_kind.clone(),
                target_profile,
                target_policy: target_policy.clone(),
                effective_state: if !enabled {
                    ResourceEnforcementState::Disabled
                } else {
                    ResourceEnforcementState::Unrestricted
                },
                effective_cpu_max_percent: None,
                effective_priority_class: Some(ResourcePriorityClass::Normal),
                effective_eco_qos: None,
                job_object_attached: false,
                tracked_worker_pid: Some(worker_pid),
                tracked_process_count: target.tracked_process_count.max(1),
                memory_working_set_bytes: mem_bytes,
                memory_peak_working_set_bytes: None,
                memory_soft_budget_mib: target_policy.memory_soft_budget_mib,
                memory_soft_budget_exceeded: compute_soft_exceeded(
                    mem_bytes,
                    target_policy.memory_soft_budget_mib,
                ),
                reason_code: None,
                last_verified_unix_ms: now_unix_ms,
            };
        }

        let probe = probe_linux_cgroup_v2(&self.cgroup_root, self.self_rel_path.as_deref());
        let mut effective_cpu_pct = None;
        let mut cgroup_attached = false;
        let mut memory_bytes = target.worker_vm_rss_bytes;
        let mut sub_dir_used: Option<PathBuf> = None;
        let mut cpu_modified = false;
        let mut mem_high_modified = false;

        if let Some(ref delegated_dir) = probe.delegated_dir {
            // Satisfy Linux cgroup v2 no-internal-processes rule on real kernels:
            // move agent PID to a sibling leaf and enable `+cpu +memory` in subtree_control if present.
            ensure_delegated_subtree_control(
                delegated_dir,
                probe.cpu_controller_delegated,
                probe.memory_controller_delegated,
            );
            let safe_name = sanitize_cgroup_leaf_name(key);
            let worker_cg = delegated_dir.join(format!("runnermesh-worker-{safe_name}"));
            if fs::create_dir_all(&worker_cg).is_ok() {
                // Attach verified Worker PID (and verified same-UID descendants) to sub-cgroup.
                if fs::write(worker_cg.join("cgroup.procs"), format!("{worker_pid}\n")).is_ok() {
                    for &(desc_pid, desc_ticks) in &target.descendant_pids {
                        if verify_pid_start_ticks_matches(desc_pid, desc_ticks) {
                            let _ =
                                fs::write(worker_cg.join("cgroup.procs"), format!("{desc_pid}\n"));
                        }
                    }
                    cgroup_attached = true;
                    sub_dir_used = Some(worker_cg.clone());

                    // Apply cpu.max if requested and cpu controller delegated; always clear stale cap if omitted.
                    if probe.cpu_controller_delegated {
                        if let Some(cap) = target_policy.normalized_cpu_cap() {
                            let val = format_cgroup_cpu_max(cap, self.logical_cpu_count);
                            if fs::write(worker_cg.join("cpu.max"), format!("{val}\n")).is_ok() {
                                cpu_modified = true;
                                effective_cpu_pct = fs::read_to_string(worker_cg.join("cpu.max"))
                                    .ok()
                                    .and_then(|s| {
                                        parse_cgroup_cpu_max_percent(&s, self.logical_cpu_count)
                                    });
                            }
                        } else if worker_cg.join("cpu.max").exists() {
                            let _ = fs::write(
                                worker_cg.join("cpu.max"),
                                format!("max {CGROUP_CPU_PERIOD_US}\n"),
                            );
                        }
                    }

                    // Optional soft memory.high throttling — NEVER write memory.max!
                    if probe.memory_controller_delegated {
                        if let Some(soft_mib) = target_policy.memory_soft_budget_mib {
                            let bytes = soft_mib.saturating_mul(1024 * 1024);
                            if fs::write(worker_cg.join("memory.high"), format!("{bytes}\n"))
                                .is_ok()
                            {
                                mem_high_modified = true;
                            }
                        } else if worker_cg.join("memory.high").exists() {
                            let _ = fs::write(worker_cg.join("memory.high"), "max\n");
                        }

                        if let Ok(cur_str) = fs::read_to_string(worker_cg.join("memory.current")) {
                            if let Ok(parsed) = cur_str.trim().parse::<u64>() {
                                memory_bytes = Some(parsed);
                            }
                        }
                    }
                }
            }
        }

        // Apply nice priority via setpriority on Linux when enabled.
        let desired_nice = priority_class_to_nice(target_policy.priority_class);
        let mut effective_priority = None;
        let mut recorded_orig_nice = self.mutations.get(key).and_then(|m| m.original_nice);

        if self.apply_os_nice && verify_pid_start_ticks_matches(worker_pid, start_ticks) {
            if let Some(applied_class) =
                apply_linux_nice(worker_pid, desired_nice, &mut recorded_orig_nice)
            {
                effective_priority = Some(applied_class);
            }
        }

        if cpu_modified || mem_high_modified || recorded_orig_nice.is_some() {
            let entry = self
                .mutations
                .entry(key.clone())
                .or_insert_with(|| TrackedLinuxMutation {
                    worker_pid,
                    worker_start_ticks: start_ticks,
                    sub_cgroup_dir: sub_dir_used.clone(),
                    cpu_max_modified: false,
                    memory_high_modified: false,
                    original_nice: None,
                });
            if sub_dir_used.is_some() {
                entry.sub_cgroup_dir = sub_dir_used;
            }
            entry.cpu_max_modified |= cpu_modified;
            entry.memory_high_modified |= mem_high_modified;
            if entry.original_nice.is_none() {
                entry.original_nice = recorded_orig_nice;
            }
        }

        let cpu_wanted = target_policy.normalized_cpu_cap().is_some();
        let cpu_satisfied = !cpu_wanted || effective_cpu_pct.is_some();
        let prio_wanted = target_policy.priority_class != ResourcePriorityClass::Normal;
        let prio_satisfied =
            !prio_wanted || effective_priority == Some(target_policy.priority_class);

        let macos_live_default =
            cfg!(target_os = "macos") && self.cgroup_root == Path::new("/sys/fs/cgroup");
        let fallback_reason = if macos_live_default {
            static_reason("macos-cpu-quota-unsupported")
        } else {
            probe
                .reason_code
                .clone()
                .unwrap_or_else(|| static_reason("cgroup-delegation-missing"))
        };

        let (effective_state, reason_code) = if cpu_satisfied && prio_satisfied {
            (ResourceEnforcementState::Enforced, None)
        } else if effective_cpu_pct.is_some() || effective_priority.is_some() {
            (
                ResourceEnforcementState::PartiallyEnforced,
                Some(fallback_reason),
            )
        } else {
            (
                ResourceEnforcementState::ObserveOnly,
                if macos_live_default {
                    Some(static_reason("macos-cpu-quota-unsupported"))
                } else {
                    probe
                        .reason_code
                        .or_else(|| Some(static_reason("cgroup-v2-unavailable")))
                },
            )
        };

        RunnerResourceControlStatus {
            local_runner_key: key.clone(),
            backend_kind: target.backend_kind.clone(),
            target_profile,
            target_policy: target_policy.clone(),
            effective_state,
            effective_cpu_max_percent: effective_cpu_pct,
            effective_priority_class: effective_priority,
            effective_eco_qos: None,
            job_object_attached: cgroup_attached,
            tracked_worker_pid: Some(worker_pid),
            tracked_process_count: target.tracked_process_count.max(1),
            memory_working_set_bytes: memory_bytes,
            memory_peak_working_set_bytes: None,
            memory_soft_budget_mib: target_policy.memory_soft_budget_mib,
            memory_soft_budget_exceeded: compute_soft_exceeded(
                memory_bytes,
                target_policy.memory_soft_budget_mib,
            ),
            reason_code,
            last_verified_unix_ms: now_unix_ms,
        }
    }

    fn restore_runner_if_modified(&mut self, key: &str, worker_pid: u32, start_ticks: u64) {
        let Some(tracked) = self.mutations.remove(key) else {
            return;
        };
        if tracked.worker_pid != worker_pid || tracked.worker_start_ticks != start_ticks {
            return;
        }
        if let Some(ref cg_dir) = tracked.sub_cgroup_dir {
            if tracked.cpu_max_modified {
                let _ = fs::write(
                    cg_dir.join("cpu.max"),
                    format!("max {CGROUP_CPU_PERIOD_US}\n"),
                );
            }
            if tracked.memory_high_modified {
                let _ = fs::write(cg_dir.join("memory.high"), "max\n");
            }
        }
        if self.apply_os_nice && verify_pid_start_ticks_matches(worker_pid, start_ticks) {
            if let Some(orig_nice) = tracked.original_nice {
                restore_linux_nice(worker_pid, orig_nice);
            }
        }
    }

    /// Restores all controller-modified cgroup and nice attributes cleanly on graceful Agent shutdown.
    pub fn restore_all_on_shutdown(&mut self) {
        let entries: Vec<_> = std::mem::take(&mut self.mutations).into_values().collect();
        for tracked in entries {
            reset_sub_cgroup_limits(&tracked);
            if self.apply_os_nice
                && verify_pid_start_ticks_matches(tracked.worker_pid, tracked.worker_start_ticks)
            {
                if let Some(orig_nice) = tracked.original_nice {
                    restore_linux_nice(tracked.worker_pid, orig_nice);
                }
            }
        }
    }
}

fn reset_sub_cgroup_limits(tracked: &TrackedLinuxMutation) {
    if let Some(ref cg_dir) = tracked.sub_cgroup_dir {
        if tracked.cpu_max_modified {
            let _ = fs::write(
                cg_dir.join("cpu.max"),
                format!("max {CGROUP_CPU_PERIOD_US}\n"),
            );
        }
        if tracked.memory_high_modified {
            let _ = fs::write(cg_dir.join("memory.high"), "max\n");
        }
    }
}

fn ensure_delegated_subtree_control(delegated_dir: &Path, has_cpu: bool, has_mem: bool) {
    let subtree_path = delegated_dir.join("cgroup.subtree_control");
    if !subtree_path.exists() {
        return;
    }
    let current = fs::read_to_string(&subtree_path).unwrap_or_default();
    let need_cpu = has_cpu && !current.split_whitespace().any(|c| c == "cpu");
    let need_mem = has_mem && !current.split_whitespace().any(|c| c == "memory");
    if !need_cpu && !need_mem {
        return;
    }
    // Move self into a dedicated leaf cgroup before enabling subtree_control (cgroup v2 no-internal-processes rule).
    let agent_leaf = delegated_dir.join("runnermesh-agent-leaf");
    if fs::create_dir_all(&agent_leaf).is_ok() {
        let _ = fs::write(
            agent_leaf.join("cgroup.procs"),
            format!("{}\n", std::process::id()),
        );
    }
    let mut tokens = Vec::new();
    if need_cpu {
        tokens.push("+cpu");
    }
    if need_mem {
        tokens.push("+memory");
    }
    if !tokens.is_empty() {
        let _ = fs::write(&subtree_path, format!("{}\n", tokens.join(" ")));
    }
}

fn verify_pid_start_ticks_matches(pid: u32, expected_start_ticks: u64) -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        crate::linux_runner_observer::parse_proc_stat_start_ticks(&stat)
            == Some(expected_start_ticks)
    }
    #[cfg(target_os = "macos")]
    {
        let Ok(output) = std::process::Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "lstart="])
            .output()
        else {
            return false;
        };
        if !output.status.success() {
            return false;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let trimmed = text.trim();
        !trimmed.is_empty()
            && crate::linux_runner_observer::hash_macos_lstart(trimmed) == expected_start_ticks
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (pid, expected_start_ticks);
        true
    }
}

fn sanitize_cgroup_leaf_name(key: &str) -> String {
    let cleaned: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    if cleaned.is_empty() {
        "runner".to_owned()
    } else {
        cleaned
    }
}

fn compute_soft_exceeded(mem_bytes: Option<u64>, soft_mib: Option<u64>) -> Option<bool> {
    let bytes = mem_bytes?;
    let budget = soft_mib?;
    Some(bytes > budget.saturating_mul(1024 * 1024))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn unix_errno_ptr() -> *mut libc::c_int {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::__errno_location()
    }
    #[cfg(target_os = "macos")]
    unsafe {
        libc::__error()
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn apply_linux_nice(
    pid: u32,
    desired_nice: i32,
    recorded_orig: &mut Option<i32>,
) -> Option<ResourcePriorityClass> {
    let current = unsafe {
        *unix_errno_ptr() = 0;
        let val = libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t);
        if val == -1 && *unix_errno_ptr() != 0 {
            return None;
        }
        val
    };
    if recorded_orig.is_none() && current != desired_nice {
        *recorded_orig = Some(current);
    }
    if current != desired_nice {
        let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, desired_nice) };
        if rc != 0 {
            return None;
        }
    }
    let readback = unsafe {
        *unix_errno_ptr() = 0;
        let val = libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t);
        if val == -1 && *unix_errno_ptr() != 0 {
            return None;
        }
        val
    };
    Some(if readback >= 15 {
        ResourcePriorityClass::Idle
    } else if readback >= 5 {
        ResourcePriorityClass::BelowNormal
    } else {
        ResourcePriorityClass::Normal
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn restore_linux_nice(pid: u32, orig_nice: i32) {
    unsafe {
        let _ = libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, orig_nice);
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn apply_linux_nice(
    _pid: u32,
    _desired_nice: i32,
    _recorded_orig: &mut Option<i32>,
) -> Option<ResourcePriorityClass> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn restore_linux_nice(_pid: u32, _orig_nice: i32) {}

fn static_reason(code: &'static str) -> ReasonCode {
    ReasonCode::new(code).expect("static linux resource control reason must be valid")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cgroup_cpu_max_math_and_proc_cgroup_parser_roundtrip() {
        // 8 logical CPUs @ 50% => 400000 100000
        assert_eq!(format_cgroup_cpu_max(50, 8), "400000 100000");
        assert_eq!(parse_cgroup_cpu_max_percent("400000 100000\n", 8), Some(50));
        assert_eq!(parse_cgroup_cpu_max_percent("max 100000\n", 8), None);
        assert_eq!(
            parse_proc_self_cgroup_v2_path("0::/system.slice/runnermesh-node.service\n"),
            Some("system.slice/runnermesh-node.service".to_owned())
        );
    }

    #[test]
    fn synthetic_delegated_cgroup_v2_enforces_cpu_max_memory_high_never_memory_max_and_restores() {
        let root = std::env::temp_dir().join(format!(
            "runnermesh-cgroup-v2-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let delegated = root.join("system.slice/runnermesh-node.service");
        fs::create_dir_all(&delegated).unwrap();
        fs::write(root.join("cgroup.controllers"), "cpu memory pids\n").unwrap();
        fs::write(delegated.join("cgroup.controllers"), "cpu memory\n").unwrap();
        fs::write(delegated.join("cgroup.procs"), "").unwrap();

        let mut controller = LinuxResourceController::with_synthetic_cgroup_root(
            8,
            root.clone(),
            Some("system.slice/runnermesh-node.service".to_owned()),
            false,
        );
        let caps = controller.probe_capabilities();
        assert_eq!(caps.cgroup_v2_cpu_max, Some(CapabilitySupport::Supported));
        assert_eq!(
            caps.cgroup_v2_memory_high,
            Some(CapabilitySupport::Supported)
        );
        assert_eq!(
            caps.cgroup_v2_delegation,
            Some(CapabilitySupport::Supported)
        );
        assert_eq!(caps.memory_hard_limit_policy, "isolated-contract-only");

        let policy = ModeResourcePolicy {
            cpu_max_percent: Some(50),
            priority_class: ResourcePriorityClass::Normal,
            eco_qos: false,
            memory_soft_budget_mib: Some(2048),
        };
        let target = LinuxWorkerTarget {
            local_runner_key: "runner-linux-1".to_owned(),
            backend_kind: "user-session".to_owned(),
            worker_pid: Some(4242),
            worker_start_ticks: Some(99999),
            worker_vm_rss_bytes: Some(512 * 1024 * 1024),
            descendant_pids: Vec::new(),
            tracked_process_count: 2,
            cross_uid_external: false,
        };

        let status = controller.reconcile_runner(
            true,
            ResourcePolicyProfileKey::Work,
            &policy,
            &target,
            1_000,
        );
        assert_eq!(status.effective_state, ResourceEnforcementState::Enforced);
        assert_eq!(status.effective_cpu_max_percent, Some(50));
        assert!(status.job_object_attached);

        let worker_cg = delegated.join("runnermesh-worker-runner-linux-1");
        assert_eq!(
            fs::read_to_string(worker_cg.join("cpu.max"))
                .unwrap()
                .trim(),
            "400000 100000"
        );
        assert_eq!(
            fs::read_to_string(worker_cg.join("memory.high"))
                .unwrap()
                .trim(),
            (2048u64 * 1024 * 1024).to_string()
        );
        // HARD INVARIANT: memory.max must NEVER exist!
        assert!(!worker_cg.join("memory.max").exists());

        // Disable restores cpu.max and memory.high cleanly to "max".
        let disabled = controller.reconcile_runner(
            false,
            ResourcePolicyProfileKey::Work,
            &policy,
            &target,
            2_000,
        );
        assert_eq!(disabled.effective_state, ResourceEnforcementState::Disabled);
        assert_eq!(
            fs::read_to_string(worker_cg.join("cpu.max"))
                .unwrap()
                .trim(),
            "max 100000"
        );
        assert_eq!(
            fs::read_to_string(worker_cg.join("memory.high"))
                .unwrap()
                .trim(),
            "max"
        );

        // Cross-UID external runner degrades truthfully to OBSERVE_ONLY.
        let mut cross_target = target.clone();
        cross_target.cross_uid_external = true;
        let cross = controller.reconcile_runner(
            true,
            ResourcePolicyProfileKey::Work,
            &policy,
            &cross_target,
            3_000,
        );
        assert_eq!(cross.effective_state, ResourceEnforcementState::ObserveOnly);
        assert_eq!(
            cross.reason_code.as_ref().map(ReasonCode::as_str),
            Some("cross-uid-external-service")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unavailable_cgroup_degrades_truthfully_to_observe_only() {
        let missing = std::env::temp_dir().join("runnermesh-nonexistent-cgroup-v2-root");
        let mut controller = LinuxResourceController::with_synthetic_cgroup_root(
            4,
            missing,
            Some("user.slice".to_owned()),
            false,
        );
        let policy = ModeResourcePolicy {
            cpu_max_percent: Some(50),
            priority_class: ResourcePriorityClass::BelowNormal,
            eco_qos: false,
            memory_soft_budget_mib: None,
        };
        let target = LinuxWorkerTarget {
            local_runner_key: "runner-wsl".to_owned(),
            backend_kind: "user-session".to_owned(),
            worker_pid: Some(555),
            worker_start_ticks: Some(12345),
            worker_vm_rss_bytes: Some(128 * 1024 * 1024),
            descendant_pids: Vec::new(),
            tracked_process_count: 1,
            cross_uid_external: false,
        };
        let status = controller.reconcile_runner(
            true,
            ResourcePolicyProfileKey::Work,
            &policy,
            &target,
            1_000,
        );
        assert_eq!(
            status.effective_state,
            ResourceEnforcementState::ObserveOnly
        );
        assert_eq!(
            status.reason_code.as_ref().map(ReasonCode::as_str),
            Some("cgroup-v2-unavailable")
        );
    }
}
