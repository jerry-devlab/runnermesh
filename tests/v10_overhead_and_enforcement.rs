//! Stage 4 (`RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001`) Reproducible Overhead, IPC Latency,
//! and Resource-Control Enforcement Benchmark Harness (G02).
//!
//! Runs deterministically in isolated CI and local dev environments without touching any live
//! workstation service or runner installation:
//! 1. Idle `AgentCore` observe/decide/reconcile tick latency (500 iterations, p50/p95 in us).
//! 2. Local IPC (Windows Named Pipe / cross-platform command path) p50/p95 latency while a slow
//!    simulated 250ms GitHub REST admission sync runs on `BackgroundAdmissionCoordinator`.
//! 3. Platform resource-control capability & policy probe benchmark (Windows Job Object / Linux cgroup v2).

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use runnermesh::{
    AdmissionDecision, AdmissionSelectorObservation, AgentCommand, AgentConfig, AgentCore,
    AgentObservation, AgentObserver, AgentReconciler, BackgroundAdmissionCoordinator,
    BuildProvenance, DesiredAdmissionState, IpcClient, IpcEndpoint, IpcRequest, IpcResponseBody,
    IpcServer, MemoryConfigStore, MultiRunnerAdmissionCoordinator, ReasonCode, RegistrationScope,
    ResourcePolicyConfig, UserMode, WindowsResourceController,
};

struct SteadyObserver;
impl AgentObserver for SteadyObserver {
    fn observe(&mut self) -> Result<AgentObservation, String> {
        Ok(AgentObservation::unobserved())
    }
}

struct SteadyReconciler;
impl AgentReconciler for SteadyReconciler {
    fn reconcile(
        &mut self,
        decision: &AdmissionDecision,
        _observation: &AgentObservation,
    ) -> Result<runnermesh::AdmissionControlSnapshot, String> {
        Ok(runnermesh::AdmissionControlSnapshot::not_configured(
            DesiredAdmissionState::from_decision(decision),
        ))
    }
}

struct SlowAdmissionCoordinator {
    started: Arc<(Mutex<bool>, Condvar)>,
    release: Arc<(Mutex<bool>, Condvar)>,
}

impl MultiRunnerAdmissionCoordinator for SlowAdmissionCoordinator {
    fn observe_selector_detail(
        &self,
        _scope: &RegistrationScope,
        _runner_id: u64,
    ) -> Result<AdmissionSelectorObservation, String> {
        Ok(AdmissionSelectorObservation {
            present: Some(false),
            remote_busy: Some(false),
        })
    }

    fn advertise_selector(
        &self,
        _scope: &RegistrationScope,
        _runner_id: u64,
    ) -> Result<bool, String> {
        {
            let (lock, cv) = &*self.started;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        let (lock, cv) = &*self.release;
        let mut released = lock.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !*released && Instant::now() < deadline {
            let (g, _) = cv
                .wait_timeout(released, Duration::from_millis(50))
                .unwrap();
            released = g;
        }
        Ok(true)
    }

    fn withdraw_selector(
        &self,
        _scope: &RegistrationScope,
        _runner_id: u64,
    ) -> Result<(bool, Option<bool>), String> {
        Ok((true, Some(false)))
    }
}

fn percentile_us(sorted_us: &[u128], p: usize) -> u128 {
    if sorted_us.is_empty() {
        return 0;
    }
    let idx = ((sorted_us.len() - 1) * p) / 100;
    sorted_us[idx]
}

#[test]
fn benchmark_idle_agent_overhead_ipc_latency_under_slow_io_and_resource_capabilities() {
    // 1. Idle AgentCore reconcile tick latency benchmark (500 steady-state iterations).
    let core = Arc::new(Mutex::new(
        AgentCore::new(
            SteadyObserver,
            SteadyReconciler,
            MemoryConfigStore::new(AgentConfig::default()),
            BuildProvenance {
                version: "1.0.0-rc.1".to_owned(),
                commit: "0".repeat(40),
                channel: "rc".to_owned(),
                target: env!("RUNNERMESH_BUILD_TARGET").to_owned(),
            },
        )
        .expect("init AgentCore"),
    ));

    let mut tick_samples_us = Vec::with_capacity(500);
    for _ in 0..500 {
        let t0 = Instant::now();
        let _ = core
            .lock()
            .unwrap()
            .observe_decide_reconcile()
            .expect("idle tick");
        tick_samples_us.push(t0.elapsed().as_micros());
    }
    tick_samples_us.sort_unstable();
    let tick_p50_us = percentile_us(&tick_samples_us, 50);
    let tick_p95_us = percentile_us(&tick_samples_us, 95);
    eprintln!(
        "BENCH_IDLE_TICK_SAMPLES=500 BENCH_IDLE_TICK_P50_US={tick_p50_us} BENCH_IDLE_TICK_P95_US={tick_p95_us}"
    );
    assert!(
        tick_p95_us < 25_000,
        "idle tick p95 exceeded 25ms regression bound: {tick_p95_us}us"
    );

    // 2. Non-blocking local IPC latency while slow simulated GitHub REST call is blocked in background.
    let started = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let bg = BackgroundAdmissionCoordinator::spawn(SlowAdmissionCoordinator {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
    });
    let scope = RegistrationScope::Repository {
        owner: "bench-owner".to_owned(),
        repository: "bench-repo".to_owned(),
    };
    let _ = bg.advertise_selector(&scope, 1).expect("submit slow sync");
    {
        let (lock, cv) = &*started;
        let mut s = lock.lock().unwrap();
        while !*s {
            let (g, _) = cv.wait_timeout(s, Duration::from_secs(2)).unwrap();
            s = g;
        }
    }

    let mut ipc_samples_us = Vec::with_capacity(40);
    #[cfg(any(windows, unix))]
    {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let endpoint = IpcEndpoint::for_test_scope(format!("v10-bench-{nonce}"));
        let server = IpcServer::bind(endpoint.clone()).expect("bind local IPC");
        let core_srv = Arc::clone(&core);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            while !stop_srv.load(Ordering::SeqCst) {
                let _ = server.serve_once(|cmd| {
                    core_srv
                        .lock()
                        .unwrap()
                        .handle_command(cmd)
                        .map_err(|_| ReasonCode::new("agent-internal-error").unwrap())
                });
            }
        });
        let client = IpcClient::new(endpoint, Duration::from_secs(2));
        for i in 0..40 {
            let cmd = if i % 2 == 0 {
                AgentCommand::GetSnapshot
            } else {
                AgentCommand::SetMode {
                    mode: UserMode::Auto,
                }
            };
            let t0 = Instant::now();
            let reply = client.call(IpcRequest::new(cmd)).expect("IPC call");
            ipc_samples_us.push(t0.elapsed().as_micros());
            assert!(matches!(reply.body, IpcResponseBody::Success(_)));
        }
        stop.store(true, Ordering::SeqCst);
        let _ = client.call(IpcRequest::new(AgentCommand::GetSnapshot));
        let _ = handle.join();
    }
    #[cfg(not(any(windows, unix)))]
    {
        for _ in 0..40 {
            let t0 = Instant::now();
            let resp = core
                .lock()
                .unwrap()
                .handle_command(AgentCommand::GetSnapshot)
                .unwrap();
            ipc_samples_us.push(t0.elapsed().as_micros());
            assert!(matches!(resp, AgentResponse::Snapshot(_)));
        }
    }

    {
        let (lock, cv) = &*release;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    drop(bg);

    ipc_samples_us.sort_unstable();
    let ipc_p50_us = percentile_us(&ipc_samples_us, 50);
    let ipc_p95_us = percentile_us(&ipc_samples_us, 95);
    eprintln!(
        "BENCH_IPC_SLOW_IO_SAMPLES=40 BENCH_IPC_P50_US={ipc_p50_us} BENCH_IPC_P95_US={ipc_p95_us}"
    );
    assert!(
        ipc_p95_us < 100_000,
        "local IPC p95 blocked on slow background REST I/O: {ipc_p95_us}us"
    );

    // 3. Platform resource-control capability & policy probe benchmark.
    let cap_t0 = Instant::now();
    let mut controller = WindowsResourceController::new();
    let caps = controller.capabilities();
    let cap_us = cap_t0.elapsed().as_micros();
    let policy = ResourcePolicyConfig::default();
    assert!(policy.validate().is_ok());
    assert!(
        !caps.requires_elevation,
        "standard-user capability probe must never require elevation"
    );
    eprintln!(
        "BENCH_CAPABILITY_PROBE_US={cap_us} LOGICAL_CPUS={} WINDOWS={} JOB_CPU_RATE={:?} ECO_QOS={:?} CGROUP_V2_CPU_MAX={:?}",
        caps.logical_cpu_count,
        caps.platform_is_windows,
        caps.job_object_cpu_rate,
        caps.eco_qos,
        caps.cgroup_v2_cpu_max
    );
}
