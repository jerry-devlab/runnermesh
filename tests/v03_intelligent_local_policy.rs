//! Integration verification suite for v0.3 Intelligent Local Policy & Non-Blocking Admission (G01–G05).
//!
//! Strictly isolated (`PRODUCTION_MUTATION=false`):
//! - Uses temp directories, synthetic runner registries, fake delayed admission coordinators,
//!   and scoped local test IPC pipes.
//! - Never touches `%LOCALAPPDATA%\RunnerMesh`, live Runner A/B services/credentials/labels,
//!   or real Windows Startup entries.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use runnermesh::{
    AdmissionControlSnapshot, AdmissionDecision, AdmissionSelectorObservation, AdmissionSyncState,
    AgentCommand, AgentConfig, AgentCore, AgentObservation, AgentObserver, AgentReconciler,
    AgentResponse, AppMatchScope, AppRule, AppRuleCategory, AutoEngineMode, AutoPolicyConfig,
    AutoPolicySimulationInput, BackgroundAdmissionCoordinator, BatteryPolicyConfig,
    BuildProvenance, ConfigStore, CredentialReference, DesiredAdmissionState,
    EffectiveActivityContext, EnrollmentState, FileConfigStore, ForegroundAppEvidence,
    HardSafetyState, HighPerformanceTarget, MemoryConfigStore, MemoryRegistryStore,
    MultiRunnerAdmissionCoordinator, ObservationValidity, OpaqueIdentityReference,
    PowerContextSummary, PowerEvidence, PowerSourceState, PressureEvidence, ProbeHealth, ProbeId,
    ProbeRuntimeState, ProbeSnapshot, RegistrationScope, RegistryBackendBinding, RegistryStore,
    ResourceEnforcementState, ResourcePolicyProfileKey, RunnerRecord, RunnerRegistry,
    SessionContextSummary, SessionEvidence, SteamEvidence, UserInputEvidence, UserMode,
    WorkstationEvidence, WorkstationSessionState, ZenOverride, NODE_SNAPSHOT_SCHEMA_VERSION,
    WINDOWS_CREDENTIAL_MANAGER_PROVIDER, WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
};
#[cfg(windows)]
use runnermesh::{IpcClient, IpcEndpoint, IpcRequest, IpcResponseBody, IpcServer, ReasonCode};

struct DynamicObserver {
    obs: Arc<Mutex<AgentObservation>>,
}

impl AgentObserver for DynamicObserver {
    fn observe(&mut self) -> Result<AgentObservation, String> {
        Ok(self.obs.lock().unwrap().clone())
    }
}

struct NoopReconciler;
impl AgentReconciler for NoopReconciler {
    fn reconcile(
        &mut self,
        decision: &AdmissionDecision,
        _observation: &AgentObservation,
    ) -> Result<AdmissionControlSnapshot, String> {
        Ok(AdmissionControlSnapshot::not_configured(
            DesiredAdmissionState::from_decision(decision),
        ))
    }
}

fn test_build() -> BuildProvenance {
    BuildProvenance {
        version: "0.3.0-rc.1".to_owned(),
        commit: "a".repeat(40),
        channel: "rc".to_owned(),
        target: "x86_64-pc-windows-msvc".to_owned(),
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "runnermesh-v03-{label}-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fresh_idle_evidence(now_ms: u64, idle_seconds: u64) -> WorkstationEvidence {
    WorkstationEvidence {
        observed_at_ms: now_ms,
        user_input: UserInputEvidence {
            validity: ObservationValidity::Valid,
            idle_seconds: Some(idle_seconds),
            clock_wrap_or_rollback: false,
            observed_at_ms: now_ms,
            reason_code: None,
        },
        session: SessionEvidence {
            validity: ObservationValidity::Valid,
            state: WorkstationSessionState::Unlocked,
            resumed_at_ms: None,
            observed_at_ms: now_ms,
            reason_code: None,
        },
        foreground_app: ForegroundAppEvidence {
            validity: ObservationValidity::Valid,
            executable_name: None,
            same_user: Some(true),
            observed_at_ms: now_ms,
            reason_code: None,
        },
        steam: SteamEvidence {
            validity: ObservationValidity::Valid,
            app_active: Some(false),
            observed_at_ms: now_ms,
            reason_code: None,
        },
        same_user_running_exes: BTreeSet::new(),
        process_snapshot_validity: ObservationValidity::Valid,
        power: PowerEvidence {
            validity: ObservationValidity::Valid,
            source: PowerSourceState::Ac,
            battery_percent: Some(100),
            observed_at_ms: now_ms,
            reason_code: None,
        },
        pressure: PressureEvidence::default(),
    }
}

fn base_observation(evidence: WorkstationEvidence) -> AgentObservation {
    let mut obs = AgentObservation::unobserved();
    obs.hard_safety = HardSafetyState::Clear;
    obs.probes = vec![ProbeSnapshot {
        id: ProbeId::new("user-activity").unwrap(),
        enabled: true,
        health: ProbeHealth::Healthy,
        runtime_state: ProbeRuntimeState::Inactive,
        reason_code: None,
    }];
    obs.workstation_evidence = Some(evidence);
    obs
}

#[test]
fn rc7_config_migrates_cleanly_preserving_opt_in_and_observe_only_defaults() {
    let dir = temp_dir("rc7-migration");
    let config_path = dir.join("agent.json");

    // Authentic 0.2.0-rc.7 agent.json without `auto_policy` and without `resource_policy.battery`.
    let rc7_json = r#"{
  "schema_version": 1,
  "user_mode": "auto",
  "zen": "disabled",
  "probe_enabled": {
    "user-activity": true,
    "steam-game": true,
    "process-list": false
  },
  "ui_preferences": {
    "theme": "system",
    "language": "zh-CN",
    "menu_hints_enabled": true
  },
  "start_on_login": true,
  "auto_idle_threshold_seconds": 300,
  "update_checks_enabled": true,
  "resource_policy": {
    "enabled": false,
    "idle": { "cpu_max_percent": null, "priority_class": "normal", "eco_qos": false, "memory_soft_budget_mib": null },
    "force_ci": { "cpu_max_percent": null, "priority_class": "normal", "eco_qos": false, "memory_soft_budget_mib": null },
    "work": { "cpu_max_percent": 50, "priority_class": "below-normal", "eco_qos": false, "memory_soft_budget_mib": null },
    "gaming": { "cpu_max_percent": 20, "priority_class": "idle", "eco_qos": true, "memory_soft_budget_mib": null },
    "zen": { "cpu_max_percent": 25, "priority_class": "idle", "eco_qos": true, "memory_soft_budget_mib": null },
    "maintenance": { "cpu_max_percent": 30, "priority_class": "below-normal", "eco_qos": true, "memory_soft_budget_mib": null }
  }
}"#;
    std::fs::write(&config_path, rc7_json).unwrap();

    let store = FileConfigStore::new(&config_path);
    let loaded = store.load().unwrap().expect("rc.7 config must load");

    // Opt-in invariants: upgraded rc.7 config MUST stay on legacy Auto Lite & observe-only resources.
    assert!(!loaded.auto_policy.enhanced_enabled);
    assert!(!loaded.resource_policy.enabled);
    assert_eq!(loaded.resource_policy.battery.cpu_max_percent, Some(30));
    assert!(loaded.resource_policy.battery.eco_qos);
    assert_eq!(loaded.auto_idle_threshold_seconds, 300);

    // Loading into AgentCore must not overwrite disk until a user mutating command occurs.
    let obs = Arc::new(Mutex::new(base_observation(fresh_idle_evidence(
        100_000, 360,
    ))));
    let core = AgentCore::new(
        DynamicObserver { obs },
        NoopReconciler,
        FileConfigStore::new(&config_path),
        test_build(),
    )
    .unwrap();
    assert_eq!(
        core.snapshot().auto_policy_status.engine_mode,
        AutoEngineMode::AutoLite
    );
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), rc7_json);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_core_auto_policy_commands_persist_validate_and_simulate_without_mutation() {
    let dir = temp_dir("auto-policy-cmd");
    let config_path = dir.join("agent.json");
    let obs = Arc::new(Mutex::new(base_observation(fresh_idle_evidence(
        10_000, 360,
    ))));

    let mut core = AgentCore::new(
        DynamicObserver {
            obs: Arc::clone(&obs),
        },
        NoopReconciler,
        FileConfigStore::new(&config_path),
        test_build(),
    )
    .unwrap();

    // 1. Default stays on AutoLite.
    core.observe_decide_reconcile().unwrap();
    assert_eq!(
        core.snapshot().auto_policy_status.engine_mode,
        AutoEngineMode::AutoLite
    );

    // 2. Dry-run preview with unsaved EnhancedAuto + custom HighPerformance rule must NOT mutate live config.
    let mut draft = AutoPolicyConfig {
        enhanced_enabled: true,
        high_performance_maps_to: HighPerformanceTarget::Gaming,
        ..AutoPolicyConfig::default()
    };
    draft.app_rules.push(AppRule {
        id: "blender-render".to_owned(),
        executable_name: "blender.exe".to_owned(),
        category: AppRuleCategory::HighPerformance,
        match_scope: AppMatchScope::AnyRunning,
        enabled: true,
    });

    let sim_resp = core
        .handle_command(AgentCommand::SimulateAutoPolicy {
            input: AutoPolicySimulationInput {
                user_mode: UserMode::Auto,
                zen: ZenOverride::Disabled,
                hard_safety: HardSafetyState::Clear,
                idle_seconds: Some(600),
                foreground_executable: None,
                running_executables: vec!["blender.exe".to_owned()],
                steam_app_active: Some(false),
                power_source: PowerSourceState::Ac,
                battery_percent: Some(100),
                session_state: WorkstationSessionState::Unlocked,
                recently_resumed: false,
                evidence_stale: false,
                draft_auto_policy: Some(draft.clone()),
                simulated_unix_ms: None,
            },
        })
        .unwrap();
    let AgentResponse::AutoPolicySimulation(sim) = sim_resp else {
        panic!("expected AutoPolicySimulation");
    };
    assert!(sim.dry_run);
    assert!(!sim.admission.allow_new_work);
    assert_eq!(
        sim.status.effective_activity,
        EffectiveActivityContext::HighPerformance
    );
    assert_eq!(
        sim.active_resource_profile,
        ResourcePolicyProfileKey::Gaming
    );
    // Live config remains untouched (still AutoLite, not persisted).
    assert!(!core.config().auto_policy.enhanced_enabled);
    assert!(!config_path.exists());

    // 3. Apply valid EnhancedAuto config -> atomically persists to disk and updates live snapshot.
    let resp = core
        .handle_command(AgentCommand::SetAutoPolicy {
            policy: draft.clone(),
        })
        .unwrap();
    let AgentResponse::Accepted { snapshot } = resp else {
        panic!("expected Accepted");
    };
    assert!(snapshot.auto_policy.enhanced_enabled);
    assert_eq!(
        snapshot.auto_policy_status.engine_mode,
        AutoEngineMode::EnhancedAuto
    );
    assert!(snapshot.admission.allow_new_work);
    let saved_before_reject = std::fs::read_to_string(&config_path).unwrap();

    // 4. Invalid config (path traversal in executable_name) MUST reject and preserve disk + memory.
    let mut bad = draft.clone();
    bad.app_rules[0].executable_name = "..\\evil\\game.exe".to_owned();
    let resp = core
        .handle_command(AgentCommand::SetAutoPolicy { policy: bad })
        .unwrap();
    let AgentResponse::Rejected { reason_code } = resp else {
        panic!("expected Rejected for path separator in app rule");
    };
    assert_eq!(reason_code.as_str(), "auto-policy-rule-exe-invalid");
    assert_eq!(core.config().auto_policy, draft);
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        saved_before_reject
    );

    // 5. Battery evidence while EnhancedAuto is active blocks admission & resolves Battery resource profile.
    {
        let mut guard = obs.lock().unwrap();
        let mut ev = fresh_idle_evidence(15_000, 400);
        ev.power = PowerEvidence {
            validity: ObservationValidity::Valid,
            source: PowerSourceState::Battery,
            battery_percent: Some(55),
            observed_at_ms: 15_000,
            reason_code: None,
        };
        guard.workstation_evidence = Some(ev);
    }
    core.observe_decide_reconcile().unwrap();
    let snap = core.snapshot();
    assert!(!snap.admission.allow_new_work);
    assert_eq!(
        snap.auto_policy_status.power_context,
        PowerContextSummary::Battery
    );
    assert_eq!(
        snap.active_resource_profile,
        ResourcePolicyProfileKey::Battery
    );
    assert!(!snap.policy_history.is_empty());

    // 6. Reset defaults cleanly reverts to legacy AutoLite.
    let resp = core
        .handle_command(AgentCommand::ResetAutoPolicyDefaults)
        .unwrap();
    let AgentResponse::Accepted { snapshot } = resp else {
        panic!("expected Accepted on reset");
    };
    assert!(!snapshot.auto_policy.enhanced_enabled);
    assert_eq!(
        snapshot.auto_policy_status.engine_mode,
        AutoEngineMode::AutoLite
    );

    let _ = std::fs::remove_dir_all(&dir);
}

struct DelayedFakeCoordinator {
    advertise_gate: Arc<(Mutex<bool>, Condvar)>,
    advertise_started: Arc<(Mutex<bool>, Condvar)>,
    fail_transport: Arc<AtomicBool>,
    labels: Arc<Mutex<BTreeMap<u64, bool>>>,
    advertise_calls: Arc<AtomicUsize>,
    withdraw_calls: Arc<AtomicUsize>,
}

impl MultiRunnerAdmissionCoordinator for DelayedFakeCoordinator {
    fn observe_selector_detail(
        &self,
        _scope: &RegistrationScope,
        runner_id: u64,
    ) -> Result<AdmissionSelectorObservation, String> {
        if self.fail_transport.load(Ordering::SeqCst) {
            return Err("simulated-network-timeout".to_owned());
        }
        let present = self
            .labels
            .lock()
            .unwrap()
            .get(&runner_id)
            .copied()
            .unwrap_or(false);
        Ok(AdmissionSelectorObservation {
            present: Some(present),
            remote_busy: Some(false),
        })
    }

    fn advertise_selector(
        &self,
        _scope: &RegistrationScope,
        runner_id: u64,
    ) -> Result<bool, String> {
        self.advertise_calls.fetch_add(1, Ordering::SeqCst);
        {
            let (lock, cv) = &*self.advertise_started;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        {
            let (lock, cv) = &*self.advertise_gate;
            let mut released = lock.lock().unwrap();
            while !*released {
                let (g, _) = cv.wait_timeout(released, Duration::from_secs(5)).unwrap();
                released = g;
            }
        }
        if self.fail_transport.load(Ordering::SeqCst) {
            return Err("simulated-advertise-timeout".to_owned());
        }
        self.labels.lock().unwrap().insert(runner_id, true);
        Ok(true)
    }

    fn withdraw_selector(
        &self,
        _scope: &RegistrationScope,
        runner_id: u64,
    ) -> Result<(bool, Option<bool>), String> {
        self.withdraw_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_transport.load(Ordering::SeqCst) {
            return Err("simulated-withdraw-timeout".to_owned());
        }
        self.labels.lock().unwrap().insert(runner_id, false);
        Ok((true, Some(false)))
    }
}

#[test]
fn background_admission_coordinator_keeps_local_ipc_responsive_and_rejects_stale_advertise() {
    let advertise_gate = Arc::new((Mutex::new(false), Condvar::new()));
    let advertise_started = Arc::new((Mutex::new(false), Condvar::new()));
    let fail_transport = Arc::new(AtomicBool::new(false));
    let labels = Arc::new(Mutex::new(BTreeMap::new()));
    let advertise_calls = Arc::new(AtomicUsize::new(0));
    let withdraw_calls = Arc::new(AtomicUsize::new(0));

    let fake = DelayedFakeCoordinator {
        advertise_gate: Arc::clone(&advertise_gate),
        advertise_started: Arc::clone(&advertise_started),
        fail_transport: Arc::clone(&fail_transport),
        labels: Arc::clone(&labels),
        advertise_calls: Arc::clone(&advertise_calls),
        withdraw_calls: Arc::clone(&withdraw_calls),
    };
    let bg = Arc::new(BackgroundAdmissionCoordinator::spawn(fake));
    let scope = RegistrationScope::Repository {
        owner: "example-org".to_owned(),
        repository: "example-repo".to_owned(),
    };

    // 1. Trigger slow Advertise (rev 1) while holding the fake GitHub call blocked.
    let first_start = Instant::now();
    let _ = bg.advertise_selector(&scope, 42).unwrap();
    assert!(
        first_start.elapsed() < Duration::from_millis(100),
        "submitting advertise must be non-blocking"
    );

    // Wait until background thread is actively blocked inside the slow GitHub Advertise call.
    {
        let (lock, cv) = &*advertise_started;
        let mut started = lock.lock().unwrap();
        while !*started {
            let (g, _) = cv.wait_timeout(started, Duration::from_secs(2)).unwrap();
            started = g;
        }
    }

    // 2. While GitHub Advertise is stuck in flight, local Agent handling & Windows Named Pipe IPC stay fast (<100ms).
    let obs = Arc::new(Mutex::new(base_observation(fresh_idle_evidence(
        20_000, 360,
    ))));
    let core = Arc::new(Mutex::new(
        AgentCore::new(
            DynamicObserver { obs },
            NoopReconciler,
            MemoryConfigStore::default(),
            test_build(),
        )
        .unwrap(),
    ));
    #[cfg(windows)]
    {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let endpoint = IpcEndpoint::for_test_scope(format!("v03-nonblock-{nonce}"));
        let core_for_server = Arc::clone(&core);
        let server = IpcServer::bind(endpoint.clone()).unwrap();
        let stop_server = Arc::new(AtomicBool::new(false));
        let stop_for_thread = Arc::clone(&stop_server);
        let server_handle = std::thread::spawn(move || {
            while !stop_for_thread.load(Ordering::SeqCst) {
                let _ = server.serve_once(|command| {
                    let mut guard = core_for_server.lock().unwrap();
                    guard
                        .handle_command(command)
                        .map_err(|_| ReasonCode::new("agent-internal-error").unwrap())
                });
            }
        });

        let client = IpcClient::new(endpoint.clone(), Duration::from_secs(2));
        let ipc_start = Instant::now();
        let reply = client
            .call(IpcRequest::new(AgentCommand::GetSnapshot))
            .unwrap();
        assert!(
            ipc_start.elapsed() < Duration::from_millis(250),
            "local IPC must not stall while slow GitHub I/O runs"
        );
        assert!(matches!(reply.body, IpcResponseBody::Success(_)));

        stop_server.store(true, Ordering::SeqCst);
        let _ = client.call(IpcRequest::new(AgentCommand::GetSnapshot));
        let _ = server_handle.join();
    }
    #[cfg(not(windows))]
    {
        let local_start = Instant::now();
        let resp = core
            .lock()
            .unwrap()
            .handle_command(AgentCommand::GetSnapshot)
            .unwrap();
        assert!(local_start.elapsed() < Duration::from_millis(100));
        assert!(matches!(resp, AgentResponse::Snapshot(_)));
    }

    // 3. Submit a newer Withdraw (rev 2) BEFORE the slow Advertise (rev 1) returns.
    let _ = bg.withdraw_selector(&scope, 42).unwrap();
    let mid_statuses = bg.sync_statuses();
    assert_eq!(mid_statuses.len(), 1);
    assert_eq!(mid_statuses[0].sync_state, AdmissionSyncState::Pending);

    // Release slow Advertise -> stale rev 1 must NOT leave label advertised; rev 2 Withdraw runs immediately.
    {
        let (lock, cv) = &*advertise_gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    let final_status = loop {
        let statuses = bg.sync_statuses();
        if statuses.len() == 1
            && statuses[0].sync_state == AdmissionSyncState::Applied
            && statuses[0].applied_revision == statuses[0].desired_revision
        {
            break statuses[0].clone();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for newer Withdraw to supersede stale Advertise: {:?}",
            statuses
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(final_status.selector_present, Some(false));
    assert!(withdraw_calls.load(Ordering::SeqCst) >= 1);
    assert_eq!(labels.lock().unwrap().get(&42).copied(), Some(false));

    // 4. Transport failure must report FAILED honestly, never APPLIED.
    fail_transport.store(true, Ordering::SeqCst);
    let _ = bg.advertise_selector(&scope, 42).unwrap();
    let fail_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let statuses = bg.sync_statuses();
        if statuses[0].sync_state == AdmissionSyncState::Failed {
            assert_ne!(statuses[0].applied_revision, statuses[0].desired_revision);
            break;
        }
        assert!(
            Instant::now() < fail_deadline,
            "expected Failed sync state on transport error: {:?}",
            statuses
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn node_snapshot_ipc_command_and_mixed_identity_privacy_boundaries() {
    let mut registry = RunnerRegistry::default();
    let scope = RegistrationScope::Repository {
        owner: "example-org".to_owned(),
        repository: "example-repo".to_owned(),
    };
    let private_home_a = PathBuf::from(r"C:\runners\sample-a");
    let private_home_b = PathBuf::from(r"C:\runners\sample-b");
    let cred = CredentialReference::new(
        WINDOWS_CREDENTIAL_MANAGER_PROVIDER.to_owned(),
        "runnermesh-secret-cred-key".to_owned(),
    )
    .unwrap();

    // Runner A: external cross-identity Windows Service (MUST stay OBSERVE_ONLY, never mutated).
    registry.records.push(RunnerRecord {
        local_runner_key: "runner-a-svc".to_owned(),
        expected_runner_name: "SAMPLE-HOST-RUNNER-A".to_owned(),
        runner_id: 1001,
        registration_scope: scope.clone(),
        runner_home: private_home_a,
        work_root: PathBuf::from(r"C:\runners\work-a"),
        backend: RegistryBackendBinding::WindowsService {
            service_name: "sample-windows-service-a".to_owned(),
        },
        execution_identity_ref: OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "a".repeat(64),
        )
        .unwrap(),
        enrollment_state: EnrollmentState::Enrolled,
        desired_enabled: true,
        managed_admission: false,
        credential_ref: None,
    });

    // Runner B: same-user UserSession runner.
    registry.records.push(RunnerRecord {
        local_runner_key: "runner-b-user".to_owned(),
        expected_runner_name: "SAMPLE-HOST-RUNNER-B".to_owned(),
        runner_id: 1002,
        registration_scope: scope,
        runner_home: private_home_b,
        work_root: PathBuf::from(r"C:\runners\work-b"),
        backend: RegistryBackendBinding::UserSession,
        execution_identity_ref: OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "b".repeat(64),
        )
        .unwrap(),
        enrollment_state: EnrollmentState::Enrolled,
        desired_enabled: true,
        managed_admission: true,
        credential_ref: Some(cred),
    });

    let mut config = AgentConfig::default();
    config.auto_policy.enhanced_enabled = true;
    config.resource_policy.enabled = true;

    let registry_store = MemoryRegistryStore::default();
    registry_store.save(&registry).unwrap();

    let obs = Arc::new(Mutex::new(base_observation(fresh_idle_evidence(
        50_000, 10,
    ))));
    let mut core = AgentCore::with_registry_store(
        DynamicObserver { obs },
        NoopReconciler,
        MemoryConfigStore::new(config),
        test_build(),
        Box::new(registry_store),
    )
    .unwrap();

    core.observe_decide_reconcile().unwrap();
    let snap = core.snapshot();

    // Runner A (Windows Service) MUST remain ObserveOnly on Windows (Unsupported on non-Windows) without polluting Runner B.
    let runner_a_res = snap
        .runner_resource_controls
        .iter()
        .find(|r| r.local_runner_key == "runner-a-svc")
        .expect("runner A status present");
    #[cfg(windows)]
    assert_eq!(
        runner_a_res.effective_state,
        ResourceEnforcementState::ObserveOnly
    );
    #[cfg(not(windows))]
    assert_eq!(
        runner_a_res.effective_state,
        ResourceEnforcementState::Unsupported
    );
    let runner_b_res = snap
        .runner_resource_controls
        .iter()
        .find(|r| r.local_runner_key == "runner-b-user")
        .expect("runner B status present");
    #[cfg(windows)]
    assert_ne!(
        runner_b_res.effective_state,
        ResourceEnforcementState::ObserveOnly
    );
    #[cfg(not(windows))]
    assert_eq!(
        runner_b_res.effective_state,
        ResourceEnforcementState::Unsupported
    );

    // GetNodeSnapshot command returns versioned sanitized DTO with zero private host/path/credential leaks.
    let resp = core.handle_command(AgentCommand::GetNodeSnapshot).unwrap();
    let AgentResponse::NodeSnapshot(node) = resp else {
        panic!("expected NodeSnapshot");
    };
    assert_eq!(node.schema_version, NODE_SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(node.agent_version, "0.3.0-rc.1");
    assert_eq!(node.activity.engine_mode, AutoEngineMode::EnhancedAuto);
    assert_eq!(
        node.activity.session_context,
        SessionContextSummary::Unlocked
    );
    assert_eq!(node.runners.len(), 2);

    let encoded = serde_json::to_string(&node).unwrap();
    for forbidden in [
        "sample-a",
        "sample-b",
        "work-a",
        "work-b",
        "SAMPLE-HOST-RUNNER-A",
        "SAMPLE-HOST-RUNNER-B",
        "runnermesh-secret-cred-key",
        "sample-windows-service-a",
    ] {
        assert!(
            !encoded.contains(forbidden),
            "NodeSnapshot must not leak `{forbidden}`: {encoded}"
        );
    }

    // Disabling resource control master switch returns cleanly to DISABLED without killing any process.
    let mut disabled_res = core.config().resource_policy.clone();
    disabled_res.enabled = false;
    let resp = core
        .handle_command(AgentCommand::SetResourcePolicy {
            policy: disabled_res,
        })
        .unwrap();
    let AgentResponse::Accepted { snapshot } = resp else {
        panic!("expected Accepted when disabling resource control");
    };
    assert!(!snapshot.resource_policy.enabled);
    #[cfg(windows)]
    assert!(snapshot
        .runner_resource_controls
        .iter()
        .filter(|r| r.local_runner_key == "runner-b-user")
        .all(|r| r.effective_state == ResourceEnforcementState::Disabled));
    #[cfg(not(windows))]
    assert!(snapshot
        .runner_resource_controls
        .iter()
        .filter(|r| r.local_runner_key == "runner-b-user")
        .all(|r| matches!(
            r.effective_state,
            ResourceEnforcementState::Disabled | ResourceEnforcementState::Unsupported
        )));
    // Battery policy validation via SetAutoPolicy rejects out-of-range low_battery_threshold_percent.
    let bad_batt = AutoPolicyConfig {
        battery_policy: BatteryPolicyConfig {
            low_battery_threshold_percent: 2,
            ..BatteryPolicyConfig::default()
        },
        ..AutoPolicyConfig::default()
    };
    assert!(matches!(
        core.handle_command(AgentCommand::SetAutoPolicy { policy: bad_batt })
            .unwrap(),
        AgentResponse::Rejected { .. }
    ));
}

#[cfg(windows)]
#[test]
fn windows_read_only_workstation_observer_is_safe_and_basename_only() {
    use runnermesh::{WindowsWorkstationObserver, WorkstationEvidenceSource};

    let mut observer = WindowsWorkstationObserver::new();
    let ev = observer.collect();
    assert_eq!(ev.user_input.observed_at_ms, ev.observed_at_ms);
    // Workstation observer leaves pressure Unavailable so AgentCore enriches it with attributed Worker/GPU metrics.
    assert_eq!(ev.pressure.validity, ObservationValidity::Unavailable);
    assert_eq!(
        ev.pressure.reason_code.as_ref().map(|r| r.as_str()),
        Some("pressure-probe-unavailable")
    );
    // Foreground executable (if present) MUST be a bare basename without any path or title characters.
    if let Some(exe) = &ev.foreground_app.executable_name {
        assert!(!exe.contains('\\'));
        assert!(!exe.contains('/'));
        assert!(!exe.contains(':'));
        assert_eq!(ev.foreground_app.same_user, Some(true));
    }
    // Same-user running executables set contains basenames only.
    for exe in &ev.same_user_running_exes {
        assert!(!exe.contains('\\'));
        assert!(!exe.contains('/'));
        assert!(!exe.contains(':'));
    }
}

#[test]
fn enhanced_auto_drives_multi_runner_reconcile_on_battery_app_rule_and_lock() {
    use runnermesh::{DiscoveredLifecycle, PerRunnerDesired, PerRunnerObservation, PerRunnerPlan};

    let scope = RegistrationScope::Repository {
        owner: "example-org".to_owned(),
        repository: "example-repo".to_owned(),
    };
    let cred = CredentialReference::new(
        WINDOWS_CREDENTIAL_MANAGER_PROVIDER.to_owned(),
        "runnermesh-sample-cred-key".to_owned(),
    )
    .unwrap();
    let mut registry = RunnerRegistry::default();
    registry.records.push(RunnerRecord {
        local_runner_key: "runner-b-user".to_owned(),
        expected_runner_name: "SAMPLE-RUNNER-B".to_owned(),
        runner_id: 2002,
        registration_scope: scope,
        runner_home: PathBuf::from(r"C:\runners\sample-b"),
        work_root: PathBuf::from(r"C:\runners\work-b"),
        backend: RegistryBackendBinding::UserSession,
        execution_identity_ref: OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "b".repeat(64),
        )
        .unwrap(),
        enrollment_state: EnrollmentState::Enrolled,
        desired_enabled: true,
        managed_admission: true,
        credential_ref: Some(cred),
    });

    let mut config = AgentConfig::default();
    config.auto_policy.enhanced_enabled = true;
    config.auto_policy.protect_debounce_seconds = 0;
    config.auto_policy.app_rules.push(AppRule {
        id: "blender-rule".to_owned(),
        executable_name: "blender.exe".to_owned(),
        category: AppRuleCategory::HighPerformance,
        match_scope: AppMatchScope::AnyRunning,
        enabled: true,
    });

    let registry_store = MemoryRegistryStore::default();
    registry_store.save(&registry).unwrap();

    let obs = Arc::new(Mutex::new(base_observation(fresh_idle_evidence(
        100_000, 360,
    ))));
    let mut core = AgentCore::with_registry_store(
        DynamicObserver {
            obs: Arc::clone(&obs),
        },
        NoopReconciler,
        MemoryConfigStore::new(config),
        test_build(),
        Box::new(registry_store),
    )
    .unwrap();

    let runner_obs = vec![PerRunnerObservation {
        local_runner_key: "runner-b-user".to_owned(),
        ownership_verified: true,
        lifecycle: DiscoveredLifecycle::Listening,
        worker_present: false,
        selector_present: Some(true),
        selector_observation_unknown: false,
        remote_busy: Some(false),
        process_evidence_complete: true,
        legacy_generic_label_routing: false,
        same_scope_managed_collision: false,
        scm_state: None,
        listener_state: Some(DiscoveredLifecycle::Listening),
        reason_code: None,
    }];

    // 1. Verified Idle with AC power -> multi-runner reconcile desires Full.
    core.observe_decide_reconcile().unwrap();
    let report = core.reconcile_runners(&runner_obs);
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].desired, PerRunnerDesired::Full);

    // 2. Battery power while legacy probes still say Inactive -> Enhanced Auto MUST drive Drained + WithdrawSelector!
    {
        let mut ev = fresh_idle_evidence(105_000, 400);
        ev.power.source = PowerSourceState::Battery;
        ev.power.battery_percent = Some(60);
        obs.lock().unwrap().workstation_evidence = Some(ev);
    }
    core.observe_decide_reconcile().unwrap();
    let report = core.reconcile_runners(&runner_obs);
    assert_eq!(
        report.results[0].desired,
        PerRunnerDesired::Drained,
        "Enhanced Auto Battery denial MUST drive multi-runner reconciliation to Drained"
    );
    assert_eq!(report.results[0].plan, PerRunnerPlan::WithdrawSelector);

    // 3. Back on AC, but custom HighPerformance app rule running -> MUST drive Drained + WithdrawSelector!
    {
        let mut ev = fresh_idle_evidence(110_000, 420);
        ev.same_user_running_exes.insert("blender.exe".to_owned());
        obs.lock().unwrap().workstation_evidence = Some(ev);
    }
    core.observe_decide_reconcile().unwrap();
    let report = core.reconcile_runners(&runner_obs);
    assert_eq!(
        report.results[0].desired,
        PerRunnerDesired::Drained,
        "Enhanced Auto AppRule denial MUST drive multi-runner reconciliation to Drained"
    );
    assert_eq!(report.results[0].plan, PerRunnerPlan::WithdrawSelector);

    // 4. Screen locked with short idle (<300s) -> Lock != Idle -> MUST drive Drained + WithdrawSelector!
    {
        let mut ev = fresh_idle_evidence(115_000, 30);
        ev.session.state = WorkstationSessionState::Locked;
        obs.lock().unwrap().workstation_evidence = Some(ev);
    }
    core.observe_decide_reconcile().unwrap();
    let report = core.reconcile_runners(&runner_obs);
    assert_eq!(
        report.results[0].desired,
        PerRunnerDesired::Drained,
        "Enhanced Auto Lock!=Idle MUST drive multi-runner reconciliation to Drained"
    );
    assert_eq!(report.results[0].plan, PerRunnerPlan::WithdrawSelector);
}

#[test]
fn invalid_on_disk_auto_policy_fails_closed_and_drop_does_not_block_on_slow_io() {
    // 1. Tampered on-disk agent.json with invalid auto_policy MUST fail closed on load.
    let dir = temp_dir("tampered-config");
    let config_path = dir.join("agent.json");
    let mut cfg = AgentConfig::default();
    cfg.auto_policy.protect_debounce_seconds = 999; // out of 0..=60 range
    std::fs::write(&config_path, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();

    let load_err = FileConfigStore::new(&config_path)
        .load()
        .expect_err("tampered out-of-range auto_policy must fail closed on load");
    assert!(
        load_err
            .to_string()
            .contains("auto-policy-debounce-out-of-range"),
        "unexpected error: {load_err}"
    );
    let _ = std::fs::remove_dir_all(&dir);

    // 2. Dropping BackgroundAdmissionCoordinator while a slow GitHub HTTP call is blocked MUST NOT block caller.
    let advertise_gate = Arc::new((Mutex::new(false), Condvar::new()));
    let advertise_started = Arc::new((Mutex::new(false), Condvar::new()));
    let fake = DelayedFakeCoordinator {
        advertise_gate: Arc::clone(&advertise_gate),
        advertise_started: Arc::clone(&advertise_started),
        fail_transport: Arc::new(AtomicBool::new(false)),
        labels: Arc::new(Mutex::new(BTreeMap::new())),
        advertise_calls: Arc::new(AtomicUsize::new(0)),
        withdraw_calls: Arc::new(AtomicUsize::new(0)),
    };
    let bg = BackgroundAdmissionCoordinator::spawn(fake);
    let scope = RegistrationScope::Repository {
        owner: "example-org".to_owned(),
        repository: "example-repo".to_owned(),
    };
    let _ = bg.advertise_selector(&scope, 99).unwrap();

    // Wait until background thread is blocked inside slow HTTP call.
    {
        let (lock, cv) = &*advertise_started;
        let mut started = lock.lock().unwrap();
        while !*started {
            let (g, _) = cv.wait_timeout(started, Duration::from_secs(2)).unwrap();
            started = g;
        }
    }

    // Drop coordinator BEFORE releasing slow HTTP call -> must return immediately (<100ms)!
    let drop_start = Instant::now();
    drop(bg);
    assert!(
        drop_start.elapsed() < Duration::from_millis(100),
        "dropping BackgroundAdmissionCoordinator must not block on in-flight HTTP I/O"
    );

    // Release gate so detached background thread exits cleanly.
    let (lock, cv) = &*advertise_gate;
    *lock.lock().unwrap() = true;
    cv.notify_all();
}
