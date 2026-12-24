//! Integration tests for RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001 (0.6.0-rc.2).

use std::path::PathBuf;

use runnermesh::{
    build_mesh_snapshot_upload, compute_attributed_pressure, read_host_activity_hint_readonly,
    write_host_activity_hint_atomic, AdmissionControlSnapshot, AdmissionDecision, AgentCommand,
    AgentConfig, AgentCore, AgentObservation, AgentObserver, AgentReconciler, AutoPolicyConfig,
    BuildProvenance, DesiredAdmissionState, EffectiveActivityContext, ForegroundAppEvidence,
    HardSafetyState, HostActivityHint, IntelligentAutoEngine, MemoryConfigStore, NodeProfile,
    NodeState, ObservationValidity, PowerContextSummary, PowerEvidence, PowerSourceState,
    PressurePolicyConfig, ResourcePolicyConfig, ResourcePolicyProfileKey, RunnerPhase,
    SessionEvidence, SteamEvidence, UserInputEvidence, UserMode, WorkstationEvidence,
    WorkstationSessionState, WslHostBridgeConfig, ZenOverride, DEFAULT_HOST_HINT_TTL_SECS,
    ENV_LINUX_WSL2, HOST_ACTIVITY_HINT_FILENAME, HOST_ACTIVITY_HINT_SCHEMA_VERSION,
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
        version: "0.6.0-rc.2".to_owned(),
        commit: "b".repeat(40),
        channel: "rc".to_owned(),
        target: "x86_64-unknown-linux-gnu".to_owned(),
    }
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[test]
fn windows_writer_and_wsl2_reader_coordinate_idle_busy_and_stale_fail_closed() {
    let dir = std::env::temp_dir().join(format!(
        "runnermesh-v06b-bridge-e2e-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let hint_path = dir.join(HOST_ACTIVITY_HINT_FILENAME);

    // 1. Windows host Agent binds hint output path and writes sanitized hint atomically.
    let mut win_cfg = AgentConfig::default();
    win_cfg.mesh.node_id = Some("node-0600000000000001".to_owned());
    let mut win_obs = AgentObservation::unobserved();
    win_obs.hard_safety = HardSafetyState::Clear;
    win_obs.runner_phase = RunnerPhase::Listening;
    let mut win_core = AgentCore::new(
        StaticObserver(win_obs),
        NoopReconciler,
        MemoryConfigStore::new(win_cfg),
        test_build(),
    )
    .unwrap();
    win_core.bind_host_activity_hint(&dir);
    let _ = win_core
        .handle_command(AgentCommand::SetMode {
            mode: UserMode::Work,
        })
        .unwrap();
    let _ = win_core.observe_decide_reconcile().unwrap();

    let exported = read_host_activity_hint_readonly(&hint_path).expect("Windows hint exported");
    assert_eq!(
        exported.parent_node_id.as_deref(),
        Some("node-0600000000000001")
    );
    assert_eq!(exported.user_mode, UserMode::Work);
    assert!(!exported.allow_new_work);

    // 2. WSL2 child Agent reads the Windows Work hint -> immediately withdraws admission & throttles.
    let wsl_cfg = AgentConfig {
        node_profile: NodeProfile::LinuxWsl2,
        wsl_host_bridge: WslHostBridgeConfig {
            enabled: true,
            hint_file_path: Some(hint_path.clone()),
            fail_closed_on_stale: true,
        },
        ..AgentConfig::default()
    };
    let mut wsl_obs = AgentObservation::unobserved();
    wsl_obs.hard_safety = HardSafetyState::Clear;
    wsl_obs.runner_phase = RunnerPhase::Listening;
    let mut wsl_core = AgentCore::new(
        StaticObserver(wsl_obs),
        NoopReconciler,
        MemoryConfigStore::new(wsl_cfg),
        test_build(),
    )
    .unwrap();

    let busy_snap = wsl_core.observe_decide_reconcile().unwrap();
    assert!(!busy_snap.admission.allow_new_work);
    assert_eq!(busy_snap.desired_node_state, NodeState::Drained);
    assert_eq!(
        busy_snap.admission.reason_code.as_str(),
        "wsl-host-busy-protect"
    );
    assert_eq!(
        busy_snap.active_resource_profile,
        ResourcePolicyProfileKey::Work
    );
    assert_eq!(
        busy_snap.parent_node_id.as_deref(),
        Some("node-0600000000000001")
    );

    // 3. Windows host becomes fresh Auto + Idle + Ac -> WSL2 admits and exports parent_node_id in Mesh upload.
    let idle_hint = HostActivityHint {
        schema_version: HOST_ACTIVITY_HINT_SCHEMA_VERSION,
        parent_node_id: Some("node-0600000000000001".to_owned()),
        effective_activity: EffectiveActivityContext::Idle,
        power_context: PowerContextSummary::Ac,
        user_mode: UserMode::Auto,
        zen: ZenOverride::Disabled,
        allow_new_work: true,
        observed_at_unix_ms: now_unix_ms(),
        ttl_secs: DEFAULT_HOST_HINT_TTL_SECS,
    };
    write_host_activity_hint_atomic(&hint_path, &idle_hint).unwrap();

    let idle_snap = wsl_core.observe_decide_reconcile().unwrap();
    assert!(idle_snap.admission.allow_new_work);
    assert_eq!(idle_snap.desired_node_state, NodeState::Full);
    assert_eq!(
        idle_snap.admission.reason_code.as_str(),
        "wsl-host-idle-clear"
    );
    assert_eq!(
        idle_snap.active_resource_profile,
        ResourcePolicyProfileKey::Idle
    );
    assert_eq!(
        idle_snap.auto_policy_status.effective_activity,
        EffectiveActivityContext::Idle
    );
    assert!(idle_snap.auto_policy_status.evidence_fresh);
    let upload = build_mesh_snapshot_upload(
        &idle_snap,
        &[],
        &[],
        "node-0600000000000002",
        "salt-v06b",
        Some("wsl-child-a".to_owned()),
        1,
        1,
        now_unix_ms(),
    );
    assert!(upload.validate().is_ok());
    assert_eq!(upload.host.environment.as_deref(), Some(ENV_LINUX_WSL2));
    assert_eq!(
        upload.host.parent_node_id.as_deref(),
        Some("node-0600000000000001")
    );

    // 4. Stale hint past TTL fails closed conservatively (`wsl-host-hint-stale`).
    let stale_hint = HostActivityHint {
        observed_at_unix_ms: now_unix_ms().saturating_sub(60_000),
        ..idle_hint
    };
    write_host_activity_hint_atomic(&hint_path, &stale_hint).unwrap();
    let stale_snap = wsl_core.observe_decide_reconcile().unwrap();
    assert!(!stale_snap.admission.allow_new_work);
    assert_eq!(
        stale_snap.admission.reason_code.as_str(),
        "wsl-host-hint-stale"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn idle_workstation_evidence(
    now_ms: u64,
    pressure: runnermesh::PressureEvidence,
) -> WorkstationEvidence {
    WorkstationEvidence {
        observed_at_ms: now_ms,
        user_input: UserInputEvidence {
            validity: ObservationValidity::Valid,
            idle_seconds: Some(600),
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
            executable_name: Some("explorer.exe".to_owned()),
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
        same_user_running_exes: std::collections::BTreeSet::new(),
        process_snapshot_validity: ObservationValidity::Valid,
        power: PowerEvidence {
            validity: ObservationValidity::Valid,
            source: PowerSourceState::Ac,
            battery_percent: Some(100),
            observed_at_ms: now_ms,
            reason_code: None,
        },
        pressure,
    }
}

#[test]
fn fake_clock_attribution_prevents_self_ci_oscillation_while_external_cpu_and_gpu_protect_and_recover(
) {
    let auto_cfg = AutoPolicyConfig {
        enhanced_enabled: true,
        protect_debounce_seconds: 0,
        idle_admission_seconds: 300,
        pressure_policy: PressurePolicyConfig {
            enabled: true,
            non_runner_cpu_protect_percent: 80,
            gpu_protect_percent: Some(75),
            pressure_exit_cooldown_seconds: 30,
        },
        ..AutoPolicyConfig::default()
    };
    assert!(auto_cfg.validate().is_ok());
    let res_cfg = ResourcePolicyConfig::default();
    let mut engine = IntelligentAutoEngine::new();

    // T=10s: Own CI job burns 85% CPU (total host 95%, non-runner 10%) -> MUST NOT oscillate/withdraw!
    let self_ci_pressure = compute_attributed_pressure(
        Some(95),
        Some(32_768),
        Some(12_000),
        Some(85),
        Some(4_096),
        true,
        ObservationValidity::Valid,
        Some(8),
        10_000,
    );
    assert!(self_ci_pressure.attributed);
    assert_eq!(self_ci_pressure.non_runner_cpu_percent, Some(10));
    assert_eq!(
        self_ci_pressure.non_runner_memory_available_mib,
        Some(16_096)
    );
    let ev1 = idle_workstation_evidence(10_000, self_ci_pressure);
    let r1 = engine.evaluate(
        &auto_cfg,
        &res_cfg,
        UserMode::Auto,
        ZenOverride::Disabled,
        HardSafetyState::Clear,
        &[],
        &ev1,
        10_000,
        1_700_000_010_000,
    );
    assert!(
        r1.admission.allow_new_work,
        "self-CI CPU load must NEVER trigger self-inflicted pressure oscillation"
    );
    assert_eq!(r1.status.non_runner_cpu_percent, Some(10));
    assert_eq!(r1.status.gpu_utilization_percent, Some(8));
    assert_eq!(r1.status.pressure_attributed, Some(true));

    // T=20s: External non-Runner workload spikes host to 92% (runner 5% -> non_runner 87% >= 80%) -> protect!
    let ext_cpu_pressure = compute_attributed_pressure(
        Some(92),
        Some(32_768),
        Some(16_000),
        Some(5),
        Some(512),
        true,
        ObservationValidity::Valid,
        Some(15),
        20_000,
    );
    let ev2 = idle_workstation_evidence(20_000, ext_cpu_pressure);
    let r2 = engine.evaluate(
        &auto_cfg,
        &res_cfg,
        UserMode::Auto,
        ZenOverride::Disabled,
        HardSafetyState::Clear,
        &[],
        &ev2,
        20_000,
        1_700_000_020_000,
    );
    assert!(!r2.admission.allow_new_work);
    assert_eq!(
        r2.admission.reason_code.as_str(),
        "auto-non-runner-cpu-pressure"
    );

    // T=35s (15s after pressure cleared, inside 30s cooldown): holds protection (`auto-pressure-exit-cooldown`).
    let calm_35 = compute_attributed_pressure(
        Some(18),
        Some(32_768),
        Some(24_000),
        Some(0),
        Some(0),
        true,
        ObservationValidity::Valid,
        Some(5),
        35_000,
    );
    let ev3 = idle_workstation_evidence(35_000, calm_35);
    let r3 = engine.evaluate(
        &auto_cfg,
        &res_cfg,
        UserMode::Auto,
        ZenOverride::Disabled,
        HardSafetyState::Clear,
        &[],
        &ev3,
        35_000,
        1_700_000_035_000,
    );
    assert!(!r3.admission.allow_new_work);
    assert_eq!(
        r3.admission.reason_code.as_str(),
        "auto-pressure-exit-cooldown"
    );

    // T=55s (35s after pressure cleared, past 30s cooldown): recovers cleanly to Idle admission.
    let calm_55 = compute_attributed_pressure(
        Some(14),
        Some(32_768),
        Some(24_000),
        Some(0),
        Some(0),
        true,
        ObservationValidity::Valid,
        Some(4),
        55_000,
    );
    let ev4 = idle_workstation_evidence(55_000, calm_55);
    let r4 = engine.evaluate(
        &auto_cfg,
        &res_cfg,
        UserMode::Auto,
        ZenOverride::Disabled,
        HardSafetyState::Clear,
        &[],
        &ev4,
        55_000,
        1_700_000_055_000,
    );
    assert!(r4.admission.allow_new_work);

    // T=70s: External 3D/ML GPU load (88% >= 75%, CPU low) -> read-only GPU protection triggers cleanly!
    let gpu_pressure = compute_attributed_pressure(
        Some(25),
        Some(32_768),
        Some(20_000),
        Some(0),
        Some(0),
        true,
        ObservationValidity::Valid,
        Some(88),
        70_000,
    );
    let ev5 = idle_workstation_evidence(70_000, gpu_pressure);
    let r5 = engine.evaluate(
        &auto_cfg,
        &res_cfg,
        UserMode::Auto,
        ZenOverride::Disabled,
        HardSafetyState::Clear,
        &[],
        &ev5,
        70_000,
        1_700_000_070_000,
    );
    assert!(!r5.admission.allow_new_work);
    assert_eq!(r5.admission.reason_code.as_str(), "auto-gpu-pressure");

    // Incomplete attribution (e.g. external service) MUST report attributed=false truthfully.
    let unattr = compute_attributed_pressure(
        Some(95),
        Some(32_768),
        Some(10_000),
        None,
        None,
        false,
        ObservationValidity::Unavailable,
        None,
        80_000,
    );
    assert!(!unattr.attributed);
    assert_eq!(unattr.non_runner_cpu_percent, None);
    assert_eq!(
        unattr.reason_code.as_ref().map(|r| r.as_str()),
        Some("pressure-attribution-incomplete")
    );
}

#[test]
fn v06a_agent_config_migrates_with_wsl_bridge_and_pressure_policy_opt_in_disabled() {
    let legacy_json = r#"{
        "schema_version": 1,
        "user_mode": "auto",
        "zen": "disabled",
        "probe_enabled": {},
        "auto_idle_threshold_seconds": 300,
        "ui_preferences": { "theme": "system", "language": "system" },
        "start_on_login": false,
        "update_checks_enabled": false,
        "node_profile": "linux-wsl2"
    }"#;
    let cfg: AgentConfig = serde_json::from_str(legacy_json).expect("v0.6-A config parses");
    assert_eq!(cfg.node_profile, NodeProfile::LinuxWsl2);
    assert!(!cfg.wsl_host_bridge.enabled);
    assert!(cfg.wsl_host_bridge.fail_closed_on_stale);
    assert_eq!(cfg.wsl_host_bridge.hint_file_path, None);
    assert!(!cfg.auto_policy.pressure_policy.enabled);
    assert_eq!(cfg.auto_policy.pressure_policy.gpu_protect_percent, None);

    // Path traversal in wsl_host_bridge must fail validation cleanly.
    let bad_bridge = WslHostBridgeConfig {
        enabled: true,
        hint_file_path: Some(PathBuf::from("/mnt/c/Users/../Windows/hint.json")),
        fail_closed_on_stale: true,
    };
    assert!(bad_bridge.validate().is_err());
}
