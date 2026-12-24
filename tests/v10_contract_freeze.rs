//! Stage 4 (`RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001`) v1.0 Public Contract Freeze &
//! Backward-Compatibility Golden Fixture Matrix (G00 + G01).
//!
//! Locks:
//! - Persistent `agent.json` compatibility from `0.2.0-rc.7` through `1.0.0-rc.1`.
//! - Persistent `runners-registry.json` (`RunnerRegistry`) and `mesh-viewer.json` (`MeshViewerConfig`).
//! - Local IPC wire envelope (`IPC_PROTOCOL_VERSION == 2`, legacy read-only `1`) & typed `AgentCommand`/`AgentResponse`.
//! - Frozen v1.0 CLI command grammar (`parse_cli`).
//! - Mesh Protocol v1 (`MESH_PROTOCOL_SCHEMA_VERSION == 1`) DTO stability & bidirectional v0.5 compat.
//! - Actionable `doctor` checks emitting stable reason codes + privacy-safe remediation hints.

use runnermesh::{
    doctor_remediation_hint, execute_cli, parse_cli, AgentCommand, AgentConfig, AgentCore,
    AgentHealth, AgentObservation, AgentObserver, AgentReconciler, AgentResponse, AgentTransport,
    BuildProvenance, CliCommand, CliError, DesiredAdmissionState, DoctorCheck, DoctorReport,
    DoctorStatus, IpcRequest, IpcResponse, IpcResponseBody, IpcTransportError, MemoryConfigStore,
    MeshViewerConfig, ReasonCode, RunnerRegistry, CONFIG_SCHEMA_VERSION, IPC_PROTOCOL_VERSION,
};
use runnermesh_protocol::{
    CoordinationPolicy, DemandSignalRequest, MeshNodeSnapshotUpload, QuietHoursRule,
    MESH_PROTOCOL_SCHEMA_VERSION,
};

#[test]
fn golden_agent_config_matrix_migrates_losslessly_from_0_2_to_1_0() {
    // 1. Historical 0.2.0-rc.7 config (no resource_policy, auto_policy, mesh, node_profile, server_guard, wsl_host_bridge, update_channel).
    let cfg_020 = r#"{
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
    let d020: AgentConfig = serde_json::from_str(cfg_020).expect("decode 0.2.0-rc.7 config");
    assert_eq!(d020.schema_version, CONFIG_SCHEMA_VERSION);
    assert!(!d020.resource_policy.enabled);
    assert!(!d020.auto_policy.enhanced_enabled);
    assert!(!d020.mesh.enabled);
    assert!(!d020.mesh.remote_control_enabled);
    assert!(!d020.mesh.coordination_enabled);
    assert!(!d020.wsl_host_bridge.enabled);
    assert!(!d020.auto_policy.pressure_policy.enabled);
    assert!(d020.auto_policy.quiet_hours.is_empty());
    assert!(!d020.update_channel.check_enabled);

    // 2. Historical 0.3.0-rc.1 config (adds resource_policy & auto_policy without pressure_policy or quiet_hours).
    let cfg_030 = r#"{
        "schema_version": 1,
        "user_mode": "auto",
        "zen": "disabled",
        "probe_enabled": {},
        "auto_idle_threshold_seconds": 600,
        "ui_preferences": { "theme": "dark", "language": "zh-CN", "menu_hints_enabled": true },
        "start_on_login": true,
        "update_checks_enabled": false,
        "auto_policy": {
            "enhanced_enabled": true,
            "protect_debounce_seconds": 3,
            "idle_admission_seconds": 300,
            "game_exit_cooldown_seconds": 45,
            "resume_reverify_seconds": 15,
            "evidence_stale_after_seconds": 30,
            "battery_policy": {
                "block_admission_on_battery": true,
                "low_battery_threshold_percent": 30,
                "throttle_active_work_on_battery": true,
                "allow_manual_force_ci_override": false
            },
            "high_performance_maps_to": "gaming",
            "app_rules": []
        }
    }"#;
    let d030: AgentConfig = serde_json::from_str(cfg_030).expect("decode 0.3.0-rc.1 config");
    assert!(d030.auto_policy.enhanced_enabled);
    assert!(!d030.auto_policy.pressure_policy.enabled);
    assert!(d030.auto_policy.quiet_hours.is_empty());
    assert!(d030.auto_policy.validate().is_ok());

    // 3. Historical 0.5.0-rc.1 config (adds mesh with coordination_enabled, lacks v0.6/v0.7 fields).
    let cfg_050 = r#"{
        "schema_version": 1,
        "user_mode": "auto",
        "zen": "disabled",
        "probe_enabled": {},
        "auto_idle_threshold_seconds": 300,
        "ui_preferences": { "theme": "light", "language": "en-US", "menu_hints_enabled": false },
        "start_on_login": false,
        "update_checks_enabled": false,
        "mesh": {
            "enabled": true,
            "hub_url": "https://hub.example.invalid:8443",
            "node_id": "node-0500000000000001",
            "node_salt": "salt-0500000000000001",
            "display_alias": "workstation-a",
            "credential_key": "runnermesh-mesh-node-0500000000000001",
            "session_epoch": 1,
            "heartbeat_interval_secs": 30,
            "allow_insecure_loopback": false,
            "remote_control_enabled": true,
            "coordination_enabled": true,
            "max_admitted_runners": 2,
            "battery_contribution_allowed": false,
            "priority_weight": 150,
            "capability_tags": ["windows-x64"]
        }
    }"#;
    let d050: AgentConfig = serde_json::from_str(cfg_050).expect("decode 0.5.0-rc.1 config");
    assert!(d050.mesh.validate().is_ok());
    assert_eq!(d050.mesh.priority_weight, 150);
    assert_eq!(d050.mesh.max_admitted_runners, 2);

    // 4. Full 1.0.0-rc.1 config roundtrip.
    let mut cfg_100 = AgentConfig::default();
    cfg_100.auto_policy.quiet_hours.push(QuietHoursRule {
        id: "workday-quiet".to_owned(),
        enabled: true,
        days_of_week: vec![1, 2, 3, 4, 5],
        start_hhmm: "09:00".to_owned(),
        end_hhmm: "18:00".to_owned(),
        utc: true,
        local_utc_offset_minutes: 0,
        weight_multiplier_percent: 50,
        prefer_work_profile: true,
    });
    cfg_100.update_channel.check_enabled = true;
    cfg_100.update_channel.channel_url =
        Some("https://example.invalid/runnermesh/release.json".to_owned());
    let ser = serde_json::to_string_pretty(&cfg_100).unwrap();
    let round: AgentConfig = serde_json::from_str(&ser).unwrap();
    assert_eq!(round, cfg_100);
    assert!(round.update_channel.validate().is_ok());
}

#[test]
fn golden_registry_viewer_ipc_and_mesh_protocol_v1_contracts_are_frozen() {
    // 1. Frozen runners-registry.json v1 contract.
    let registry_json = r#"{
        "schema_version": 1,
        "records": [],
        "legacy_v01_binding_key": null
    }"#;
    let reg: RunnerRegistry = serde_json::from_str(registry_json).expect("decode RunnerRegistry");
    assert_eq!(reg.schema_version, 1);
    assert!(reg.records.is_empty());

    // 2. Frozen mesh-viewer.json contract (both v0.4-A without manager key and v0.4-B+ with manager key).
    let viewer_v04a = r#"{
        "hub_url": "https://hub.example.invalid:8443",
        "credential_key": "runnermesh-mesh-viewer",
        "allow_insecure_loopback": false
    }"#;
    let mv: MeshViewerConfig = serde_json::from_str(viewer_v04a).expect("decode mesh-viewer.json");
    assert!(mv.validate().is_ok());
    assert!(mv.manager_credential_key.is_none());

    // 3. Frozen Local IPC protocol version & envelope.
    assert_eq!(IPC_PROTOCOL_VERSION, 2);
    let ipc_req = IpcRequest {
        protocol_version: IPC_PROTOCOL_VERSION,
        request_id: 1001,
        command: AgentCommand::RunDoctor,
    };
    let ipc_req_json = serde_json::to_string(&ipc_req).unwrap();
    assert!(ipc_req_json.contains("\"protocol_version\":2"));
    assert!(ipc_req_json.contains("\"type\":\"run-doctor\""));
    let decoded_req: IpcRequest = serde_json::from_str(&ipc_req_json).unwrap();
    assert_eq!(decoded_req, ipc_req);

    let ipc_resp = IpcResponse {
        protocol_version: IPC_PROTOCOL_VERSION,
        request_id: 1001,
        body: IpcResponseBody::Success(Box::new(AgentResponse::Doctor(DoctorReport {
            checks: vec![DoctorCheck {
                id: ReasonCode::new("agent-health").unwrap(),
                status: DoctorStatus::Pass,
                reason_code: None,
                remediation_hint: None,
            }],
        }))),
    };
    let ipc_resp_json = serde_json::to_string(&ipc_resp).unwrap();
    let decoded_resp: IpcResponse = serde_json::from_str(&ipc_resp_json).unwrap();
    assert_eq!(decoded_resp, ipc_resp);

    // 4. Frozen Mesh Protocol v1 contracts (v0.5 CoordinationPolicy + v0.7 DemandSignalRequest + snapshot compat).
    assert_eq!(MESH_PROTOCOL_SCHEMA_VERSION, 1);
    let v05_policy: CoordinationPolicy = serde_json::from_str(
        r#"{
            "enabled": false,
            "target_warm_admitted_runners": 1,
            "min_switch_cooldown_secs": 120,
            "lease_ttl_secs": 180,
            "max_commands_per_hour": 24,
            "prefer_ac_power": true,
            "max_host_cpu_percent": 80,
            "required_capability_tags": []
        }"#,
    )
    .expect("v0.5 coordination policy must remain valid in v1.0");
    assert!(v05_policy.validate().is_ok());

    let demand = DemandSignalRequest {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        queued_jobs: 2,
        capability_tags: vec!["linux-arm64".to_owned()],
        ttl_secs: 90,
        source_id: "ci-signal-v10".to_owned(),
    };
    assert!(demand.validate().is_ok());

    // Golden minimal MeshNodeSnapshotUpload v1 decode.
    let snap_v1: MeshNodeSnapshotUpload = serde_json::from_str(
        r#"{
            "schema_version": 1,
            "node_id": "node-v100000000000001",
            "display_alias": "ci-node-arm64",
            "session_epoch": 1,
            "sequence": 1,
            "agent_version": "1.0.0-rc.1",
            "agent_commit": "0000000000000000000000000000000000000000",
            "observed_at_unix_ms": 1790000000000,
            "health": "HEALTHY",
            "host": {
                "os": "linux",
                "arch": "aarch64",
                "logical_cpu_count": 4,
                "environment": "linux-server",
                "load_avg_1m_x100": 45
            },
            "activity": {
                "engine_mode": "auto-lite",
                "effective_activity": "IDLE",
                "power_context": "AC",
                "session_context": "UNAVAILABLE",
                "evidence_fresh": true
            },
            "policy": {
                "user_mode": "auto",
                "zen": "disabled",
                "desired_node_state": "FULL",
                "allow_new_work": true,
                "active_resource_profile": "idle",
                "resource_control_enabled": false,
                "reason_code": "linux-server-baseline-admit",
                "policy_revision": 1,
                "remote_control_enabled": false
            },
            "resource_capabilities": {
                "job_object_cpu_rate": "UNSUPPORTED",
                "process_priority": "SUPPORTED",
                "eco_qos": "UNSUPPORTED",
                "memory_monitoring": "SUPPORTED",
                "requires_elevation": false,
                "cgroup_v2_cpu_max": "SUPPORTED"
            },
            "runners": []
        }"#,
    )
    .expect("decode v1.0 ARM64 Linux snapshot");
    assert!(snap_v1.validate().is_ok());
}

#[test]
fn actionable_doctor_emits_reason_codes_and_safe_remediation_hints_for_all_non_pass_states() {
    struct DegradedObs;
    impl AgentObserver for DegradedObs {
        fn observe(&mut self) -> Result<AgentObservation, String> {
            let mut obs = AgentObservation::unobserved();
            obs.health = AgentHealth::Degraded;
            obs.health_reason_code = Some(ReasonCode::new("probe-observation-degraded").unwrap());
            Ok(obs)
        }
    }
    struct DummyRec;
    impl AgentReconciler for DummyRec {
        fn reconcile(
            &mut self,
            decision: &runnermesh::AdmissionDecision,
            _observation: &AgentObservation,
        ) -> Result<runnermesh::AdmissionControlSnapshot, String> {
            Ok(runnermesh::AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::from_decision(decision),
            ))
        }
    }

    let mut core = AgentCore::new(
        DegradedObs,
        DummyRec,
        MemoryConfigStore::new(AgentConfig::default()),
        BuildProvenance {
            version: "1.0.0-rc.1".to_owned(),
            commit: "0".repeat(40),
            channel: "rc".to_owned(),
            target: "x86_64-pc-windows-msvc".to_owned(),
        },
    )
    .expect("init core");
    let _ = core
        .observe_decide_reconcile()
        .expect("observe_decide_reconcile");
    let AgentResponse::Doctor(report) = core.handle_command(AgentCommand::RunDoctor).unwrap()
    else {
        panic!("expected DoctorReport");
    };
    for check in &report.checks {
        if check.status != DoctorStatus::Pass {
            assert!(
                check.reason_code.is_some(),
                "non-PASS check `{}` must emit a stable reason_code",
                check.id
            );
            let hint = check.remediation_hint.as_deref().unwrap_or("");
            assert!(
                !hint.is_empty(),
                "non-PASS check `{}` must emit an actionable remediation_hint",
                check.id
            );
            assert!(!hint.contains("ghp_"));
            assert!(!hint.contains("rmn_"));
            assert!(!hint.contains("C:\\Users\\"));
        }
    }
    struct StaticDoctorTransport(DoctorReport);
    impl AgentTransport for StaticDoctorTransport {
        fn call(&self, request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
            Ok(IpcResponse {
                protocol_version: request.protocol_version,
                request_id: request.request_id,
                body: IpcResponseBody::Success(Box::new(AgentResponse::Doctor(self.0.clone()))),
            })
        }
    }
    let rendered = execute_cli(
        &["doctor".to_owned()],
        &StaticDoctorTransport(report),
        "1.0.0-rc.1",
    )
    .expect("render doctor");
    assert!(rendered.contains("hint:"));

    // Verify all doctor check IDs (including runtime observer/admission/work-root IDs)
    // produce check-specific safe hints for Warn/Fail/Unknown and None for Pass.
    for id in [
        "agent-health",
        "runner-registry",
        "host-observation",
        "runner-observation",
        "runner-observer",
        "work-root-safety",
        "supervisor-adapter",
        "admission-control",
        "admission-local-binding",
        "runner-admission-control",
        "resource-control",
        "mesh-connector",
        "wsl-host-bridge",
    ] {
        assert!(doctor_remediation_hint(id, DoctorStatus::Pass, None).is_none());
        for st in [
            DoctorStatus::Warn,
            DoctorStatus::Fail,
            DoctorStatus::Unknown,
        ] {
            let h = doctor_remediation_hint(id, st, Some("sample-reason"))
                .expect("non-PASS must yield hint");
            assert!(!h.is_empty());
            assert!(
                !h.contains("docs/v1.0-operator-guide.md"),
                "known check `{id}` should emit a check-specific hint, not generic fallback"
            );
        }
    }
}

#[test]
fn golden_v1_cli_command_grammar_matches_frozen_contract() {
    let args = |parts: &[&str]| parts.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();

    // Runners commands match docs/v1.0-contracts.md exactly.
    assert!(matches!(
        parse_cli(&args(&["runners", "discover", "--json"])),
        Ok(CliCommand::Runners {
            command: AgentCommand::RunnersDiscover,
            json: true
        })
    ));
    assert!(matches!(
        parse_cli(&args(&["runners", "inspect", "rk-1", "--json"])),
        Ok(CliCommand::Runners {
            command: AgentCommand::RunnersInspect { .. },
            json: true
        })
    ));
    assert!(matches!(
        parse_cli(&args(&["runners", "enable-all", "--prepare", "--json"])),
        Ok(CliCommand::Runners {
            command: AgentCommand::RunnersEnableAll { prepare_only: true },
            json: true
        })
    ));
    assert!(matches!(
        parse_cli(&args(&["runners", "disable-all", "--when-idle", "--json"])),
        Ok(CliCommand::Runners {
            command: AgentCommand::RunnersDisableAll {
                when_idle: true,
                prepare_only: false
            },
            json: true
        })
    ));
    assert!(matches!(
        parse_cli(&args(&["runners", "discover", "--path", "/tmp"])),
        Err(CliError::Usage)
    ));
    assert!(matches!(
        parse_cli(&args(&["runners", "locations", "rk-1"])),
        Err(CliError::Usage)
    ));

    // Mesh remote-control and coordination grammar match docs/v1.0-contracts.md exactly.
    assert!(matches!(
        parse_cli(&args(&["mesh", "remote-control", "enable"])),
        Ok(CliCommand::Mesh { .. })
    ));
    assert!(matches!(
        parse_cli(&args(&["mesh", "remote-control", "disable"])),
        Ok(CliCommand::Mesh { .. })
    ));
    assert!(matches!(
        parse_cli(&args(&["mesh", "remote-control", "on"])),
        Err(CliError::Usage)
    ));
    assert!(matches!(
        parse_cli(&args(&["mesh", "coordination", "enable"])),
        Ok(CliCommand::Mesh { .. })
    ));
    assert!(matches!(
        parse_cli(&args(&["mesh", "coordination", "disable"])),
        Ok(CliCommand::Mesh { .. })
    ));
    assert!(matches!(
        parse_cli(&args(&["mesh", "coordination", "dry-run", "--json"])),
        Ok(CliCommand::Mesh { .. })
    ));
    assert!(matches!(
        parse_cli(&args(&["mesh", "coordination", "evaluate", "--json"])),
        Ok(CliCommand::Mesh { .. })
    ));
    assert!(matches!(
        parse_cli(&args(&["mesh", "coordination", "evaluate", "--live"])),
        Err(CliError::Usage)
    ));
    assert!(matches!(
        parse_cli(&args(&["mesh", "metrics"])),
        Ok(CliCommand::Mesh { .. })
    ));
    assert!(matches!(
        parse_cli(&args(&[
            "update",
            "check",
            "--channel-url",
            "https://updates.example.invalid/channel.json",
            "--json"
        ])),
        Ok(CliCommand::UpdateCheck { json: true, .. })
    ));
}
