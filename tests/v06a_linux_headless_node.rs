//! Integration tests for RM-V06A-LINUX-HEADLESS-NODE-001 (0.6.0-rc.1).

use std::sync::Arc;

use runnermesh::{
    build_mesh_snapshot_upload,
    linux_resource_control::{LinuxResourceController, LinuxWorkerTarget},
    node_profile::{
        classify_linux_environment, NodeProfile, ServerCoLocationGuard, ServerGuardConfig,
        ENV_LINUX_SERVER, ENV_LINUX_WSL2,
    },
    runnermesh_protocol::MeshNodeSnapshotUpload,
    AdmissionControlSnapshot, AdmissionDecision, AgentCommand, AgentConfig, AgentCore,
    AgentObservation, AgentObserver, AgentReconciler, BuildProvenance, DesiredAdmissionState,
    HardSafetyState, MemoryConfigStore, ModeResourcePolicy, NodeState, ResourceEnforcementState,
    ResourcePolicyProfileKey, ResourcePriorityClass, RunnerPhase, SyntheticMeshTokenSource,
    UserMode, ZenOverride,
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
        decision: &AdmissionDecision,
        observation: &AgentObservation,
    ) -> Result<AdmissionControlSnapshot, String> {
        Ok(observation
            .admission_control
            .clone()
            .with_desired(DesiredAdmissionState::from_decision(decision)))
    }
}

fn test_build() -> BuildProvenance {
    BuildProvenance {
        version: "0.6.0-rc.1".to_owned(),
        commit: "a".repeat(40),
        channel: "rc".to_owned(),
        target: "x86_64-unknown-linux-gnu".to_owned(),
    }
}

#[test]
fn linux_server_profile_admits_baseline_and_honors_zen_and_manual_modes() {
    let cfg = AgentConfig {
        node_profile: NodeProfile::LinuxServer,
        ..AgentConfig::default()
    };
    let store = MemoryConfigStore::new(cfg);

    let mut obs = AgentObservation::unobserved();
    obs.hard_safety = HardSafetyState::Clear;
    obs.runner_phase = RunnerPhase::Listening;

    let mut core = AgentCore::new(StaticObserver(obs), NoopReconciler, store, test_build())
        .unwrap()
        .with_mesh_token_source(Arc::new(SyntheticMeshTokenSource::new(format!(
            "rmn_{}",
            "a".repeat(64)
        ))));

    let snap = core.observe_decide_reconcile().unwrap();
    assert_eq!(snap.host_environment.as_deref(), Some(ENV_LINUX_SERVER));
    assert!(snap.admission.allow_new_work);
    assert_eq!(snap.desired_node_state, NodeState::Full);
    assert_eq!(
        snap.admission.reason_code.as_str(),
        "linux-server-baseline-admit"
    );

    // Zen override MUST still preempt linux-server baseline admission.
    let _ = core
        .handle_command(AgentCommand::SetZen {
            zen: ZenOverride::Enabled,
        })
        .unwrap();
    let zen_snap = core.observe_decide_reconcile().unwrap();
    assert!(!zen_snap.admission.allow_new_work);
    assert_eq!(zen_snap.desired_node_state, NodeState::Offline);

    // Disable Zen and switch to manual Maintenance -> still withdrawn.
    let _ = core
        .handle_command(AgentCommand::SetZen {
            zen: ZenOverride::Disabled,
        })
        .unwrap();
    let _ = core
        .handle_command(AgentCommand::SetMode {
            mode: UserMode::Maintenance,
        })
        .unwrap();
    let maint_snap = core.observe_decide_reconcile().unwrap();
    assert!(!maint_snap.admission.allow_new_work);

    // Explicit Enhanced Auto protection rules are NEVER overridden by linux-server baseline.
    let mut enhanced_cfg = AgentConfig {
        node_profile: NodeProfile::LinuxServer,
        ..AgentConfig::default()
    };
    enhanced_cfg.auto_policy.enhanced_enabled = true;
    let mut enhanced_obs = AgentObservation::unobserved();
    enhanced_obs.hard_safety = HardSafetyState::Clear;
    enhanced_obs.runner_phase = RunnerPhase::Listening;
    enhanced_obs.workstation_evidence = Some(runnermesh::WorkstationEvidence {
        power: runnermesh::PowerEvidence {
            validity: runnermesh::ObservationValidity::Valid,
            source: runnermesh::PowerSourceState::Battery,
            battery_percent: Some(30),
            observed_at_ms: 1_000,
            reason_code: None,
        },
        ..runnermesh::WorkstationEvidence::unavailable(1_000)
    });
    let mut enhanced_core = AgentCore::new(
        StaticObserver(enhanced_obs),
        NoopReconciler,
        MemoryConfigStore::new(enhanced_cfg),
        test_build(),
    )
    .unwrap();
    let enhanced_snap = enhanced_core.observe_decide_reconcile().unwrap();
    assert!(
        !enhanced_snap.admission.allow_new_work,
        "Enhanced Auto protection must not be overridden by linux-server baseline"
    );

    // Upload snapshot preserves environment and validates cleanly.
    let upload = build_mesh_snapshot_upload(
        &snap,
        &[],
        &[],
        "node-0600000000000001",
        "salt-v06a-test",
        Some("cloud-linux-01".to_owned()),
        1,
        1,
        1_700_000_000_000,
    );
    assert!(upload.validate().is_ok());
    assert_eq!(upload.host.environment.as_deref(), Some(ENV_LINUX_SERVER));

    // Roundtrip compat copy strips v0.6 fields for strict 0.5.0-rc.1 Hub compatibility.
    let compat = upload.without_v06_extensions();
    let compat_json = serde_json::to_string(&compat).unwrap();
    assert!(!compat_json.contains("\"environment\""));
    assert!(!compat_json.contains("\"load_avg_1m_x100\""));
    assert!(!compat_json.contains("\"cgroup_v2_"));
    let decoded: MeshNodeSnapshotUpload = serde_json::from_str(&compat_json).unwrap();
    assert!(decoded.validate().is_ok());
}

#[test]
fn server_guard_and_wsl2_detection_preserve_invariants() {
    let wsl = classify_linux_environment(
        NodeProfile::Auto,
        Some("5.15.153.1-microsoft-standard-WSL2"),
        false,
        false,
        false,
    );
    assert_eq!(wsl.environment, ENV_LINUX_WSL2);
    assert!(wsl.is_wsl2);
    assert!(!wsl.has_systemd);

    let cfg = ServerGuardConfig::default();
    let mut guard = ServerCoLocationGuard::new();
    // WSL2 does NOT auto-enable server_guard unless explicitly opted in.
    let wsl_res = guard.evaluate(&cfg, ENV_LINUX_WSL2, Some(99), Some(128), 1_000);
    assert!(!wsl_res.active);
    assert!(!wsl_res.protecting);

    // On linux-server: sustained low memory withdraws admission cleanly.
    let _ = guard.evaluate(&cfg, ENV_LINUX_SERVER, Some(25), Some(512), 10_000);
    let triggered = guard.evaluate(&cfg, ENV_LINUX_SERVER, Some(25), Some(512), 20_000);
    assert!(triggered.protecting);
}

#[test]
fn linux_node_example_config_parses_as_valid_agent_config() {
    let raw = include_str!("../packaging/linux-node/config.example.json");
    let cfg: AgentConfig = serde_json::from_str(raw).expect("config.example.json must parse");
    assert_eq!(cfg.node_profile, NodeProfile::LinuxServer);
    assert!(!cfg.mesh.enabled);
    assert!(!cfg.resource_policy.enabled);
    assert!(cfg.server_guard.validate().is_ok());
    assert!(cfg.mesh.validate().is_ok());
}

#[test]
fn linux_resource_controller_never_creates_memory_max_and_handles_pid_reuse() {
    let root = std::env::temp_dir().join(format!(
        "runnermesh-v06a-cg-int-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let delegated = root.join("user.slice/runnermesh-node.service");
    std::fs::create_dir_all(&delegated).unwrap();
    std::fs::write(root.join("cgroup.controllers"), "cpu memory\n").unwrap();
    std::fs::write(delegated.join("cgroup.controllers"), "cpu memory\n").unwrap();
    std::fs::write(delegated.join("cgroup.procs"), "").unwrap();

    let mut ctrl = LinuxResourceController::with_synthetic_cgroup_root(
        4,
        root.clone(),
        Some("user.slice/runnermesh-node.service".to_owned()),
        false,
    );
    let pol = ModeResourcePolicy {
        cpu_max_percent: Some(50),
        priority_class: ResourcePriorityClass::Normal,
        eco_qos: false,
        memory_soft_budget_mib: Some(1024),
    };
    let target = LinuxWorkerTarget {
        local_runner_key: "r1".to_owned(),
        backend_kind: "user-session".to_owned(),
        worker_pid: Some(777),
        worker_start_ticks: Some(100),
        descendant_pids: Vec::new(),
        worker_vm_rss_bytes: Some(256 * 1024 * 1024),
        tracked_process_count: 1,
        cross_uid_external: false,
    };
    let st = ctrl.reconcile_runner(true, ResourcePolicyProfileKey::Work, &pol, &target, 1_000);
    assert_eq!(st.effective_state, ResourceEnforcementState::Enforced);
    assert_eq!(st.effective_cpu_max_percent, Some(50));
    let leaf = delegated.join("runnermesh-worker-r1");
    assert!(!leaf.join("memory.max").exists());
    assert!(std::fs::read_to_string(leaf.join("cpu.max"))
        .unwrap()
        .starts_with("200000 "));

    // PID reuse (same PID, new start_ticks): disable must reset cgroup cpu.max/memory.high
    // back to "max" without migrating or renicing the unrelated new PID.
    let reused = LinuxWorkerTarget {
        worker_start_ticks: Some(999),
        ..target
    };
    let st2 = ctrl.reconcile_runner(false, ResourcePolicyProfileKey::Work, &pol, &reused, 2_000);
    assert_eq!(st2.effective_state, ResourceEnforcementState::Disabled);
    assert_eq!(
        std::fs::read_to_string(leaf.join("cpu.max"))
            .unwrap()
            .trim(),
        "max 100000"
    );
    assert_eq!(
        std::fs::read_to_string(leaf.join("memory.high"))
            .unwrap()
            .trim(),
        "max"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn unix_uds_ipc_roundtrip_enforces_same_uid_permissions_and_single_instance_lock() {
    use runnermesh::{
        AgentResponse, IpcClient, IpcEndpoint, IpcRequest, IpcResponseBody, IpcServer,
        IpcTransportError,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    let tmp_root = if cfg!(target_os = "macos") {
        std::path::PathBuf::from("/private/tmp")
    } else {
        std::env::temp_dir()
    };
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
        % 1_000_000_000;
    let base = tmp_root.join(format!("rm-v06a-{}-{nonce}", std::process::id()));
    let sock = base.join("run").join("agent.sock");
    let ep = IpcEndpoint::for_unix_socket_path(sock.clone());

    let server = IpcServer::bind(ep.clone()).expect("bind UDS server");
    let dir_mode = std::fs::metadata(sock.parent().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    let sock_mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700);
    assert_eq!(sock_mode, 0o600);

    // Duplicate bind on same endpoint MUST fail with InstanceAlreadyRunning.
    assert!(matches!(
        IpcServer::bind(ep.clone()),
        Err(IpcTransportError::InstanceAlreadyRunning)
    ));

    let store = MemoryConfigStore::new(AgentConfig::default());
    let mut core = AgentCore::new(
        StaticObserver(AgentObservation::unobserved()),
        NoopReconciler,
        store,
        test_build(),
    )
    .expect("construct AgentCore");
    let snap = core.observe_decide_reconcile().expect("initial snapshot");

    let handle = std::thread::spawn(move || {
        server
            .serve_once(|cmd| {
                assert_eq!(cmd, AgentCommand::GetSnapshot);
                Ok(AgentResponse::Snapshot(snap.clone()))
            })
            .expect("serve_once");
        drop(server);
    });

    let client = IpcClient::new(ep, Duration::from_secs(3));
    let resp = client
        .call(IpcRequest::new(AgentCommand::GetSnapshot))
        .expect("UDS IPC call");
    match resp.body {
        IpcResponseBody::Success(boxed) => match *boxed {
            AgentResponse::Snapshot(s) => assert_eq!(s.build.version, "0.6.0-rc.1"),
            other => panic!("unexpected response: {other:?}"),
        },
        other => panic!("unexpected body: {other:?}"),
    }
    handle.join().unwrap();
    // Owned socket is cleaned up on Drop.
    assert!(!sock.exists());

    // Binding over a pre-existing regular file MUST fail without deleting the file.
    let regular = base.join("run").join("precious.txt");
    std::fs::write(&regular, b"do-not-delete").unwrap();
    let reg_ep = IpcEndpoint::for_unix_socket_path(regular.clone());
    assert!(IpcServer::bind(reg_ep).is_err());
    assert_eq!(std::fs::read(&regular).unwrap(), b"do-not-delete");

    // Ownership verification must reject dangling symlinks rather than falling through.
    let dangling = base.join("run").join("dangling-link");
    std::os::unix::fs::symlink(base.join("nonexistent-target"), &dangling).unwrap();
    assert!(!runnermesh::verify_path_and_ancestor_ownership(&dangling));

    let _ = std::fs::remove_dir_all(&base);
}
