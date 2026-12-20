//! Isolated verification suite for v0.2-B Windows Native Resource Control (G05).
//!
//! Uses isolated child processes spawned from this test binary itself (zero mutation
//! to real RunnerMesh installations, Windows Services, or GitHub Runners) to measure
//! real Windows Job Object CPU hard caps, mode transitions, cap release/recovery,
//! child-tree inheritance, unrelated-process non-interference, nested Job Objects,
//! PID reuse defense, Agent restart survival without Worker termination, memory
//! monitoring + soft/isolated hard-limit contracts, and AgentCore admission independence.

use runnermesh::{
    AgentCommand, AgentConfig, AgentCore, AgentObservation, AgentObserver, AgentReconciler,
    AgentResponse, BuildProvenance, ConfigStore, FileConfigStore, HardSafetyState,
    MemoryConfigStore, NodeState, ProbeHealth, ProbeId, ProbeRuntimeState, ProbeSnapshot,
    ResourcePolicyConfig, ResourcePolicyProfileKey, UserMode, ZenOverride,
};

struct StaticObserver(AgentObservation);
impl AgentObserver for StaticObserver {
    fn observe(&mut self) -> Result<AgentObservation, String> {
        Ok(self.0.clone())
    }
}

struct NoopReconciler;
impl AgentReconciler for NoopReconciler {
    fn reconcile(
        &mut self,
        decision: &runnermesh::AdmissionDecision,
        _observation: &AgentObservation,
    ) -> Result<runnermesh::AdmissionControlSnapshot, String> {
        Ok(runnermesh::AdmissionControlSnapshot::not_configured(
            runnermesh::DesiredAdmissionState::from_decision(decision),
        ))
    }
}

fn test_build() -> BuildProvenance {
    BuildProvenance {
        version: "0.4.0-rc.2".to_owned(),
        commit: "0".repeat(40),
        channel: "test".to_owned(),
        target: "x86_64-pc-windows-msvc".to_owned(),
    }
}

#[test]
fn agent_core_resource_policy_commands_and_admission_independence() {
    let mut obs = AgentObservation::unobserved();
    obs.hard_safety = HardSafetyState::Clear;
    obs.probes = vec![ProbeSnapshot {
        id: ProbeId::new("user-activity").unwrap(),
        enabled: true,
        health: ProbeHealth::Healthy,
        runtime_state: ProbeRuntimeState::Inactive,
        reason_code: None,
    }];

    let mut core = AgentCore::new(
        StaticObserver(obs),
        NoopReconciler,
        MemoryConfigStore::default(),
        test_build(),
    )
    .unwrap();

    // Switch to Work mode: admission MUST remain denied even when CPU cap is configured.
    let resp = core
        .handle_command(AgentCommand::SetMode {
            mode: UserMode::Work,
        })
        .unwrap();
    let AgentResponse::Accepted { snapshot } = resp else {
        panic!("expected Accepted");
    };
    assert!(!snapshot.admission.allow_new_work);
    assert_eq!(snapshot.desired_node_state, NodeState::Drained);
    assert_eq!(
        snapshot.active_resource_profile,
        ResourcePolicyProfileKey::Work
    );

    // Custom valid resource policy persists and updates snapshot.
    let mut custom = ResourcePolicyConfig::default();
    custom.work.cpu_max_percent = Some(40);
    custom.work.eco_qos = true;
    custom.work.memory_soft_budget_mib = Some(2048);
    let resp = core
        .handle_command(AgentCommand::SetResourcePolicy {
            policy: custom.clone(),
        })
        .unwrap();
    let AgentResponse::Accepted { snapshot } = resp else {
        panic!("expected Accepted");
    };
    assert_eq!(snapshot.resource_policy, custom);
    // Admission independence: configuring 40% CPU cap in Work mode NEVER allows new work.
    assert!(!snapshot.admission.allow_new_work);
    assert_eq!(snapshot.desired_node_state, NodeState::Drained);

    // Invalid policy is rejected cleanly without mutating stored config.
    let mut bad = custom.clone();
    bad.gaming.cpu_max_percent = Some(2);
    let resp = core
        .handle_command(AgentCommand::SetResourcePolicy { policy: bad })
        .unwrap();
    let AgentResponse::Rejected { reason_code } = resp else {
        panic!("expected Rejected for out-of-range CPU percent");
    };
    assert_eq!(reason_code.as_str(), "resource-cpu-percent-out-of-range");
    assert_eq!(core.config().resource_policy, custom);

    // Reset defaults & reverify commands succeed cleanly.
    let resp = core
        .handle_command(AgentCommand::ResetResourcePolicyDefaults)
        .unwrap();
    let AgentResponse::Accepted { snapshot } = resp else {
        panic!("expected Accepted on reset");
    };
    assert_eq!(snapshot.resource_policy, ResourcePolicyConfig::default());

    let resp = core
        .handle_command(AgentCommand::ReverifyResourceControl)
        .unwrap();
    let AgentResponse::Accepted { snapshot } = resp else {
        panic!("expected Accepted on reverify");
    };
    assert_eq!(
        snapshot.resource_capabilities.memory_hard_limit_policy,
        "isolated-contract-only"
    );

    // Zen override selects Zen resource profile while keeping admission denied.
    let resp = core
        .handle_command(AgentCommand::SetZen {
            zen: ZenOverride::Enabled,
        })
        .unwrap();
    let AgentResponse::Accepted { snapshot } = resp else {
        panic!("expected Accepted on Zen");
    };
    assert_eq!(
        snapshot.active_resource_profile,
        ResourcePolicyProfileKey::Zen
    );
    assert!(!snapshot.admission.allow_new_work);
}

#[test]
fn legacy_agent_json_without_resource_policy_loads_cleanly() {
    let dir = std::env::temp_dir().join(format!(
        "runnermesh-legacy-cfg-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("agent.json");
    let legacy_json = r#"{
        "schema_version": 1,
        "user_mode": "auto",
        "zen": "disabled",
        "probe_enabled": {},
        "auto_idle_threshold_seconds": 300,
        "ui_preferences": {
            "theme": "system",
            "language": "system",
            "menu_hints_enabled": true
        },
        "start_on_login": false,
        "update_checks_enabled": true
    }"#;
    std::fs::write(&path, legacy_json).unwrap();
    let store = FileConfigStore::new(path);
    let loaded: AgentConfig = store.load().unwrap().expect("legacy config must load");
    assert!(
        !loaded.resource_policy.enabled,
        "legacy config upgrade must default to observe-only (enabled=false)"
    );
    assert_eq!(loaded.resource_policy, ResourcePolicyConfig::default());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Helper test entrypoint used by isolated Windows verification tests below.
/// No-op unless `RUNNERMESH_CPU_BURN_CHILD=1` is set in the child environment.
#[test]
fn isolated_cpu_burn_child_entrypoint() {
    if std::env::var("RUNNERMESH_CPU_BURN_CHILD").as_deref() != Ok("1") {
        return;
    }
    let threads: usize = std::env::var("RUNNERMESH_CPU_BURN_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2)
        });
    let spawn_grandchild = std::env::var("RUNNERMESH_SPAWN_GRANDCHILD").as_deref() == Ok("1");

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut grandchild = if spawn_grandchild {
        let exe = std::env::current_exe().expect("current_exe");
        let mut cmd = std::process::Command::new(exe);
        cmd.args([
            "--exact",
            "isolated_cpu_burn_child_entrypoint",
            "--nocapture",
        ])
        .env("RUNNERMESH_CPU_BURN_CHILD", "1")
        .env("RUNNERMESH_CPU_BURN_THREADS", threads.to_string())
        .env_remove("RUNNERMESH_SPAWN_GRANDCHILD")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
        cmd.spawn().ok()
    } else {
        None
    };

    // Wait for stdin EOF (parent drops pipe) or hard 30s safety cap so no child can ever orphan.
    let stop_stdin = std::sync::Arc::clone(&stop);
    std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = [0u8; 16];
        let mut stdin = std::io::stdin();
        while stdin.read(&mut buf).unwrap_or(0) > 0 {}
        stop_stdin.store(true, std::sync::atomic::Ordering::Relaxed);
    });

    let mut handles = Vec::with_capacity(threads);
    let started = std::time::Instant::now();
    for idx in 0..threads {
        let stop_flag = std::sync::Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            let mut acc: u64 = (idx as u64).wrapping_add(1);
            while !stop_flag.load(std::sync::atomic::Ordering::Relaxed)
                && started.elapsed() < std::time::Duration::from_secs(30)
            {
                for _ in 0..50_000 {
                    acc = acc
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                }
                std::hint::black_box(acc);
            }
        }));
    }

    for h in handles {
        let _ = h.join();
    }
    if let Some(mut gc) = grandchild.take() {
        drop(gc.stdin.take());
        let _ = gc.wait();
    }
}

#[cfg(windows)]
mod windows_isolated_verification {
    use super::*;
    use runnermesh::{
        ModeResourcePolicy, ResourceEnforcementState, ResourcePriorityClass,
        WindowsResourceController,
    };
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE},
        System::{
            JobObjects::{AssignProcessToJobObject, CreateJobObjectW},
            Threading::{
                GetExitCodeProcess, GetPriorityClass, GetProcessTimes, OpenProcess,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
            },
        },
    };

    static CPU_MEASUREMENT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct BurnChild {
        child: Child,
        pid: u32,
        creation_time_us: u64,
    }

    impl BurnChild {
        fn spawn(threads: usize, with_grandchild: bool) -> Self {
            let exe = std::env::current_exe().expect("current_exe");
            let mut cmd = Command::new(exe);
            cmd.args([
                "--exact",
                "isolated_cpu_burn_child_entrypoint",
                "--nocapture",
            ])
            .env("RUNNERMESH_CPU_BURN_CHILD", "1")
            .env("RUNNERMESH_CPU_BURN_THREADS", threads.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
            if with_grandchild {
                cmd.env("RUNNERMESH_SPAWN_GRANDCHILD", "1");
            } else {
                cmd.env_remove("RUNNERMESH_SPAWN_GRANDCHILD");
            }
            let child = cmd.spawn().expect("spawn isolated CPU burner child");
            let pid = child.id();
            let creation_time_us =
                query_creation_time_us(pid).expect("child creation time must be readable");
            // Give threads (and optional grandchild) a moment to start spinning.
            std::thread::sleep(Duration::from_millis(if with_grandchild {
                450
            } else {
                200
            }));
            Self {
                child,
                pid,
                creation_time_us,
            }
        }

        fn is_alive(&self) -> bool {
            let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, self.pid) };
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                return false;
            }
            let mut code = 0u32;
            let ok = unsafe { GetExitCodeProcess(raw, &mut code) };
            unsafe { CloseHandle(raw) };
            ok != 0 && code == STILL_ACTIVE as u32
        }

        fn stop_gracefully(mut self) {
            drop(self.child.stdin.take());
            let _ = self.child.wait();
        }
    }

    impl Drop for BurnChild {
        fn drop(&mut self) {
            drop(self.child.stdin.take());
            let _ = self.child.wait();
        }
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    fn query_creation_time_us(pid: u32) -> Option<u64> {
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok = unsafe { GetProcessTimes(raw, &mut creation, &mut exit, &mut kernel, &mut user) };
        unsafe { CloseHandle(raw) };
        if ok == 0 {
            return None;
        }
        let ticks = ((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64);
        const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
        ticks.checked_sub(EPOCH_DIFF_100NS).map(|v| v / 10)
    }

    fn query_cpu_time_us(pid: u32) -> u64 {
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            return 0;
        }
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok = unsafe { GetProcessTimes(raw, &mut creation, &mut exit, &mut kernel, &mut user) };
        unsafe { CloseHandle(raw) };
        if ok == 0 {
            return 0;
        }
        let k = ((kernel.dwHighDateTime as u64) << 32) | (kernel.dwLowDateTime as u64);
        let u = ((user.dwHighDateTime as u64) << 32) | (user.dwLowDateTime as u64);
        (k + u) / 10
    }

    /// Measures percentage of total host logical CPU capacity consumed by `pids` over `window`.
    fn measure_cpu_percent(pids: &[u32], window: Duration) -> f64 {
        let logical_cpus = std::thread::available_parallelism()
            .map(|n| n.get() as f64)
            .unwrap_or(1.0);
        let before: u64 = pids.iter().map(|&pid| query_cpu_time_us(pid)).sum();
        let t0 = Instant::now();
        std::thread::sleep(window);
        let elapsed_us = t0.elapsed().as_micros() as f64;
        let after: u64 = pids.iter().map(|&pid| query_cpu_time_us(pid)).sum();
        let delta_us = after.saturating_sub(before) as f64;
        if elapsed_us <= 0.0 {
            return 0.0;
        }
        (delta_us / (elapsed_us * logical_cpus)) * 100.0
    }

    #[test]
    fn measured_cpu_cap_mode_switching_and_release_recovery() {
        let _guard = CPU_MEASUREMENT_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        let worker = BurnChild::spawn(cpus, false);
        let mut controller = WindowsResourceController::new();
        let window = Duration::from_millis(1200);

        // Phase 1: Unrestricted baseline measurement
        let baseline_pct = measure_cpu_percent(&[worker.pid], window);

        // Phase 2: Work mode (50% CPU hard cap + BelowNormal priority)
        let work_policy = ModeResourcePolicy {
            cpu_max_percent: Some(50),
            priority_class: ResourcePriorityClass::BelowNormal,
            eco_qos: false,
            memory_soft_budget_mib: Some(4096),
        };
        let work_status = controller.reconcile_isolated_process_tree(
            "iso-worker",
            worker.pid,
            worker.creation_time_us,
            ResourcePolicyProfileKey::Work,
            &work_policy,
            true,
            now_ms(),
        );
        assert_eq!(
            work_status.effective_state,
            ResourceEnforcementState::Enforced
        );
        assert_eq!(work_status.effective_cpu_max_percent, Some(50));
        assert_eq!(
            work_status.effective_priority_class,
            Some(ResourcePriorityClass::BelowNormal)
        );
        assert_eq!(work_status.effective_eco_qos, Some(false));
        assert!(work_status.job_object_attached);
        assert!(work_status.memory_working_set_bytes.is_some_and(|b| b > 0));
        assert_eq!(work_status.memory_soft_budget_exceeded, Some(false));

        std::thread::sleep(Duration::from_millis(250));
        let work_pct = measure_cpu_percent(&[worker.pid], window);

        // Phase 3: Dynamic switch to Gaming mode (20% CPU hard cap + Idle + EcoQoS) on SAME process
        let gaming_policy = ModeResourcePolicy {
            cpu_max_percent: Some(20),
            priority_class: ResourcePriorityClass::Idle,
            eco_qos: true,
            memory_soft_budget_mib: Some(4096),
        };
        let gaming_status = controller.reconcile_isolated_process_tree(
            "iso-worker",
            worker.pid,
            worker.creation_time_us,
            ResourcePolicyProfileKey::Gaming,
            &gaming_policy,
            true,
            now_ms(),
        );
        assert_eq!(
            gaming_status.effective_state,
            ResourceEnforcementState::Enforced
        );
        assert_eq!(gaming_status.effective_cpu_max_percent, Some(20));
        assert_eq!(
            gaming_status.effective_priority_class,
            Some(ResourcePriorityClass::Idle)
        );
        assert_eq!(gaming_status.effective_eco_qos, Some(true));
        assert!(gaming_status.job_object_attached);

        std::thread::sleep(Duration::from_millis(250));
        let gaming_pct = measure_cpu_percent(&[worker.pid], window);

        // Phase 4: Release & restore to Idle (unrestricted)
        let idle_policy = ModeResourcePolicy::unrestricted();
        let idle_status = controller.reconcile_isolated_process_tree(
            "iso-worker",
            worker.pid,
            worker.creation_time_us,
            ResourcePolicyProfileKey::Idle,
            &idle_policy,
            true,
            now_ms(),
        );
        assert_eq!(
            idle_status.effective_state,
            ResourceEnforcementState::Unrestricted
        );
        assert_eq!(idle_status.effective_cpu_max_percent, None);
        assert_eq!(
            idle_status.effective_priority_class,
            Some(ResourcePriorityClass::Normal)
        );
        assert_eq!(idle_status.effective_eco_qos, Some(false));

        std::thread::sleep(Duration::from_millis(250));
        let restored_pct = measure_cpu_percent(&[worker.pid], window);

        println!(
            "MEASURED_CPU_PROFILE: baseline={baseline_pct:.1}% work_50={work_pct:.1}% gaming_20={gaming_pct:.1}% restored={restored_pct:.1}% cpus={cpus}"
        );

        assert!(
            worker.is_alive(),
            "worker must never be killed across mode switches"
        );
        assert!(
            baseline_pct > 25.0,
            "baseline CPU burner should consume substantial host CPU (>25%), got {baseline_pct:.1}%"
        );
        assert!(
            work_pct <= 65.0 && work_pct < baseline_pct * 0.90,
            "50% cap must throttle below baseline: baseline={baseline_pct:.1}% work={work_pct:.1}%"
        );
        assert!(
            gaming_pct <= 35.0 && gaming_pct < work_pct * 0.85,
            "20% cap must throttle below 50% cap: work={work_pct:.1}% gaming={gaming_pct:.1}%"
        );
        assert!(
            restored_pct > gaming_pct * 1.4 && restored_pct > 25.0,
            "releasing cap must restore throughput: gaming={gaming_pct:.1}% restored={restored_pct:.1}%"
        );

        worker.stop_gracefully();
    }

    #[test]
    fn child_tree_inheritance_and_unrelated_process_zero_interference() {
        let _guard = CPU_MEASUREMENT_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        let managed = BurnChild::spawn(cpus.min(4), true);
        let unrelated = BurnChild::spawn(2.min(cpus), false);

        // Record the unrelated process's baseline priority before throttling (hosted CI
        // runners may spawn test binaries at BELOW_NORMAL_PRIORITY_CLASS).
        let raw_unrelated_before =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, unrelated.pid) };
        assert!(!raw_unrelated_before.is_null() && raw_unrelated_before != INVALID_HANDLE_VALUE);
        let unrelated_prio_before = unsafe { GetPriorityClass(raw_unrelated_before) };
        unsafe { CloseHandle(raw_unrelated_before) };

        let mut controller = WindowsResourceController::new();
        let cap20 = ModeResourcePolicy {
            cpu_max_percent: Some(20),
            priority_class: ResourcePriorityClass::Idle,
            eco_qos: true,
            memory_soft_budget_mib: None,
        };
        let status = controller.reconcile_isolated_process_tree(
            "iso-tree",
            managed.pid,
            managed.creation_time_us,
            ResourcePolicyProfileKey::Gaming,
            &cap20,
            true,
            now_ms(),
        );
        assert_eq!(status.effective_state, ResourceEnforcementState::Enforced);
        assert!(status.job_object_attached);
        assert!(
            status.tracked_process_count >= 2,
            "root + grandchild must both be tracked in Job Object, got {}",
            status.tracked_process_count
        );

        // Verify unrelated process priority class was NOT altered (and not moved to Idle).
        let raw_unrelated =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, unrelated.pid) };
        assert!(!raw_unrelated.is_null() && raw_unrelated != INVALID_HANDLE_VALUE);
        let unrelated_prio = unsafe { GetPriorityClass(raw_unrelated) };
        unsafe { CloseHandle(raw_unrelated) };
        assert_eq!(
            unrelated_prio, unrelated_prio_before,
            "unrelated process priority must remain untouched"
        );
        assert_ne!(
            unrelated_prio,
            windows_sys::Win32::System::Threading::IDLE_PRIORITY_CLASS,
            "unrelated process must not inherit managed Idle priority"
        );

        // Verify unrelated process still consumes CPU freely while managed tree is capped.
        std::thread::sleep(Duration::from_millis(200));
        let unrelated_pct = measure_cpu_percent(&[unrelated.pid], Duration::from_millis(800));
        assert!(
            unrelated_pct > 8.0,
            "unrelated process must keep running unthrottled, got {unrelated_pct:.1}%"
        );

        managed.stop_gracefully();
        unrelated.stop_gracefully();
    }

    #[test]
    fn nested_job_object_pid_reuse_exit_cleanup_and_agent_restart_survival() {
        let _guard = CPU_MEASUREMENT_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let worker = BurnChild::spawn(2, false);

        // 1. Place child inside an existing outer Job Object (no breakaway flags) first.
        struct OuterJobGuard(HANDLE);
        impl Drop for OuterJobGuard {
            fn drop(&mut self) {
                if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                    unsafe { CloseHandle(self.0) };
                }
            }
        }
        let outer_job_raw: HANDLE = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        assert!(!outer_job_raw.is_null() && outer_job_raw != INVALID_HANDLE_VALUE);
        let outer_job = OuterJobGuard(outer_job_raw);
        let raw_proc = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, worker.pid) };
        assert!(!raw_proc.is_null() && raw_proc != INVALID_HANDLE_VALUE);
        let assigned_outer = unsafe { AssignProcessToJobObject(outer_job.0, raw_proc) };
        unsafe { CloseHandle(raw_proc) };
        assert_ne!(assigned_outer, 0, "assigning to outer job must succeed");

        // 2. PID reuse refusal: wrong creation_time_us must be REFUSED cleanly without mutation.
        let mut controller = WindowsResourceController::new();
        let cap30 = ModeResourcePolicy {
            cpu_max_percent: Some(30),
            priority_class: ResourcePriorityClass::BelowNormal,
            eco_qos: false,
            memory_soft_budget_mib: None,
        };
        let reuse_status = controller.reconcile_isolated_process_tree(
            "iso-nested",
            worker.pid,
            worker.creation_time_us.saturating_sub(123_456),
            ResourcePolicyProfileKey::Work,
            &cap30,
            true,
            now_ms(),
        );
        assert_eq!(
            reuse_status.effective_state,
            ResourceEnforcementState::Refused
        );
        assert_eq!(
            reuse_status.reason_code.as_ref().map(|r| r.as_str()),
            Some("resource-pid-reuse-detected")
        );
        assert!(!reuse_status.job_object_attached);

        // 3. Nested Job Object attachment with exact creation_time_us succeeds on Windows 8+.
        let nested_status = controller.reconcile_isolated_process_tree(
            "iso-nested",
            worker.pid,
            worker.creation_time_us,
            ResourcePolicyProfileKey::Work,
            &cap30,
            true,
            now_ms(),
        );
        assert_eq!(
            nested_status.effective_state,
            ResourceEnforcementState::Enforced
        );
        assert_eq!(nested_status.effective_cpu_max_percent, Some(30));
        assert!(nested_status.job_object_attached);

        // 4. Isolated memory hard-limit contract: unverified contract refused, verified succeeds.
        let refused_mem = controller.apply_isolated_memory_hard_limit(
            "iso-nested",
            runnermesh::IsolatedMemoryLimitContract {
                job_memory_limit_bytes: 512 * 1024 * 1024,
                isolated_test_tree_verified: false,
            },
        );
        assert!(refused_mem.is_err());
        let applied_mem = controller
            .apply_isolated_memory_hard_limit(
                "iso-nested",
                runnermesh::IsolatedMemoryLimitContract {
                    job_memory_limit_bytes: 512 * 1024 * 1024,
                    isolated_test_tree_verified: true,
                },
            )
            .expect("verified isolated memory hard limit contract must apply and read back");
        assert_eq!(applied_mem, 512 * 1024 * 1024);

        // 5. Simulate Agent restart: dropping controller MUST NOT kill the running Worker.
        drop(controller);
        std::thread::sleep(Duration::from_millis(150));
        assert!(
            worker.is_alive(),
            "dropping WindowsResourceController must never terminate the Worker"
        );

        // Fresh controller after Agent restart re-attaches cleanly to the same running Worker.
        let mut restarted = WindowsResourceController::new();
        let reattached = restarted.reconcile_isolated_process_tree(
            "iso-nested",
            worker.pid,
            worker.creation_time_us,
            ResourcePolicyProfileKey::Work,
            &cap30,
            true,
            now_ms(),
        );
        assert_eq!(
            reattached.effective_state,
            ResourceEnforcementState::Enforced
        );
        assert_eq!(reattached.effective_cpu_max_percent, Some(30));

        // 6. Natural Worker exit -> controller cleans up and reports IdleNoWorker.
        let pid = worker.pid;
        let ct = worker.creation_time_us;
        worker.stop_gracefully();
        let after_exit = restarted.reconcile_isolated_process_tree(
            "iso-nested",
            pid,
            ct,
            ResourcePolicyProfileKey::Work,
            &cap30,
            true,
            now_ms(),
        );
        assert_eq!(
            after_exit.effective_state,
            ResourceEnforcementState::IdleNoWorker
        );
        assert!(!after_exit.job_object_attached);
        drop(outer_job);
    }

    #[test]
    fn privileged_system_process_and_external_service_degrade_to_observe_only() {
        let mut controller = WindowsResourceController::new();
        let policy = ModeResourcePolicy {
            cpu_max_percent: Some(25),
            priority_class: ResourcePriorityClass::Idle,
            eco_qos: true,
            memory_soft_budget_mib: None,
        };

        // PID 4 (Windows System kernel process) cannot be opened with write rights by a standard user.
        let sys_status = controller.reconcile_isolated_process_tree(
            "iso-system-denied",
            4,
            1,
            ResourcePolicyProfileKey::Gaming,
            &policy,
            true,
            now_ms(),
        );
        assert!(
            matches!(
                sys_status.effective_state,
                ResourceEnforcementState::ObserveOnly | ResourceEnforcementState::Refused
            ),
            "inaccessible privileged process must degrade honestly, got {:?}",
            sys_status.effective_state
        );
        assert!(!sys_status.job_object_attached);

        // Enrolled external Windows Service runner degrades cleanly to ObserveOnly without touching SCM/processes.
        let identity = runnermesh::OpaqueIdentityReference::new(
            runnermesh::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "b".repeat(64),
        )
        .unwrap();
        let service_record = runnermesh::RunnerRecord {
            local_runner_key: "svc-runner-a".to_owned(),
            registration_scope: runnermesh::RegistrationScope::Repository {
                owner: "fixture-owner".to_owned(),
                repository: "fixture-repo".to_owned(),
            },
            runner_id: 21,
            expected_runner_name: "fixture-service-runner".to_owned(),
            runner_home: r"C:\fixture\service-runner".into(),
            work_root: r"C:\fixture\service-runner\_work".into(),
            execution_identity_ref: identity,
            backend: runnermesh::RegistryBackendBinding::WindowsService {
                service_name: "fixture-runner-service".to_owned(),
            },
            desired_enabled: true,
            enrollment_state: runnermesh::EnrollmentState::Enrolled,
            managed_admission: false,
            credential_ref: None,
        };
        let cfg = ResourcePolicyConfig {
            enabled: true,
            ..Default::default()
        };
        let resolved = runnermesh::resolve_resource_policy(
            &cfg,
            UserMode::Gaming,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
        );
        let statuses =
            controller.reconcile_enrolled_runners(&[service_record], &cfg, &resolved, now_ms());
        assert_eq!(statuses.len(), 1);
        assert_eq!(
            statuses[0].effective_state,
            ResourceEnforcementState::ObserveOnly
        );
        assert_eq!(
            statuses[0].reason_code.as_ref().map(|r| r.as_str()),
            Some("resource-external-service-observe-only")
        );
        assert!(!statuses[0].job_object_attached);
    }

    #[test]
    fn disabled_controller_stays_observe_only_and_restores_non_job_mutated_attributes_only() {
        use std::ffi::c_void;
        use windows_sys::Win32::System::Threading::{
            ProcessPowerThrottling, SetPriorityClass, SetProcessInformation,
            BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS,
            PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            PROCESS_POWER_THROTTLING_STATE, PROCESS_SET_INFORMATION,
        };

        fn set_external_priority_and_eco(pid: u32, raw_prio: u32, eco: bool) {
            let raw = unsafe {
                OpenProcess(
                    PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                )
            };
            assert!(!raw.is_null() && raw != INVALID_HANDLE_VALUE);
            assert_ne!(unsafe { SetPriorityClass(raw, raw_prio) }, 0);
            let state = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                StateMask: if eco {
                    PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                } else {
                    0
                },
            };
            assert_ne!(
                unsafe {
                    SetProcessInformation(
                        raw,
                        ProcessPowerThrottling,
                        (&state as *const PROCESS_POWER_THROTTLING_STATE).cast::<c_void>(),
                        std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                    )
                },
                0
            );
            unsafe { CloseHandle(raw) };
        }

        let worker = BurnChild::spawn(1, false);
        // Set pre-existing custom priority (BelowNormal) and EcoQoS (true) externally.
        set_external_priority_and_eco(worker.pid, BELOW_NORMAL_PRIORITY_CLASS, true);

        let mut controller = WindowsResourceController::new();
        let gaming_no_job = ModeResourcePolicy {
            cpu_max_percent: None, // No Job Object attached (degraded/priority+eco path)
            priority_class: ResourcePriorityClass::Idle,
            eco_qos: true,
            memory_soft_budget_mib: None,
        };

        // 1. Disabled from start: must stay strictly observe-only across repeated ticks and
        // NEVER overwrite pre-existing BelowNormal priority or EcoQoS=true.
        for tick in 0..2 {
            let disabled = controller.reconcile_isolated_process_tree(
                "iso-disabled-observe",
                worker.pid,
                worker.creation_time_us,
                ResourcePolicyProfileKey::Gaming,
                &gaming_no_job,
                false,
                now_ms() + tick * 100,
            );
            assert_eq!(disabled.effective_state, ResourceEnforcementState::Disabled);
            assert_eq!(
                disabled.reason_code.as_ref().map(|r| r.as_str()),
                Some("resource-control-disabled")
            );
            assert!(!disabled.job_object_attached);
            assert_eq!(
                disabled.effective_priority_class,
                Some(ResourcePriorityClass::BelowNormal),
                "disabled controller must not overwrite pre-existing priority"
            );
            assert_eq!(
                disabled.effective_eco_qos,
                Some(true),
                "disabled controller must not overwrite pre-existing EcoQoS"
            );
        }

        // 2. Enable controller on a non-Job policy (cpu_max_percent = None):
        // Controller mutates ONLY priority (BelowNormal -> Idle); EcoQoS already matches true.
        let enforced = controller.reconcile_isolated_process_tree(
            "iso-disabled-observe",
            worker.pid,
            worker.creation_time_us,
            ResourcePolicyProfileKey::Gaming,
            &gaming_no_job,
            true,
            now_ms() + 300,
        );
        assert_eq!(enforced.effective_state, ResourceEnforcementState::Enforced);
        assert!(
            !enforced.job_object_attached,
            "priority-only policy must exercise the non-Job degraded restore path"
        );
        assert_eq!(
            enforced.effective_priority_class,
            Some(ResourcePriorityClass::Idle)
        );
        assert_eq!(enforced.effective_eco_qos, Some(true));

        // 3. Disable controller: must restore controller-mutated priority back to BelowNormal
        // on the non-Job path, while preserving pre-existing EcoQoS=true untouched.
        let after_disable = controller.reconcile_isolated_process_tree(
            "iso-disabled-observe",
            worker.pid,
            worker.creation_time_us,
            ResourcePolicyProfileKey::Gaming,
            &gaming_no_job,
            false,
            now_ms() + 400,
        );
        assert_eq!(
            after_disable.effective_state,
            ResourceEnforcementState::Disabled
        );
        assert!(!after_disable.job_object_attached);
        assert_eq!(
            after_disable.effective_priority_class,
            Some(ResourcePriorityClass::BelowNormal),
            "non-Job mutated priority must restore to its pre-mutation original value"
        );
        assert_eq!(
            after_disable.effective_eco_qos,
            Some(true),
            "attribute never mutated by controller must remain untouched on disable"
        );

        // 4. External mutation while disabled must remain untouched on subsequent disabled ticks.
        set_external_priority_and_eco(worker.pid, IDLE_PRIORITY_CLASS, false);
        let observe_again = controller.reconcile_isolated_process_tree(
            "iso-disabled-observe",
            worker.pid,
            worker.creation_time_us,
            ResourcePolicyProfileKey::Gaming,
            &gaming_no_job,
            false,
            now_ms() + 500,
        );
        assert_eq!(
            observe_again.effective_state,
            ResourceEnforcementState::Disabled
        );
        assert_eq!(
            observe_again.effective_priority_class,
            Some(ResourcePriorityClass::Idle),
            "disabled controller must stop writing priority after one-time restore"
        );
        assert_eq!(
            observe_again.effective_eco_qos,
            Some(false),
            "disabled controller must stop writing EcoQoS after one-time restore"
        );

        worker.stop_gracefully();
    }
}
