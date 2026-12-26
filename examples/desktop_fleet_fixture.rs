//! Isolated, read-only acceptance data for the Windows desktop.
#[cfg(not(windows))]
fn main() {
    eprintln!("The fleet fixture requires Windows");
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use runnermesh::{
        AdmissionControlSnapshot, AdmissionDecision, AgentCommand, AgentHealth, AgentResponse,
        AgentSnapshot, BuildProvenance, DesiredAdmissionState, EnrollmentState, IpcEndpoint,
        IpcServer, NodeState, ReasonCode, RunnerCommandReport, RunnerInventory, RunnerPhase,
        RunnerPresentationStatus as Status, RunnerRecordView, RunnerResourceRole,
        RunnerResourceSample, UiPreferences, UserMode, ZenOverride, RUNNER_REGISTRY_SCHEMA_VERSION,
    };
    use std::path::PathBuf;

    let args: Vec<_> = std::env::args().skip(1).collect();
    let [scope, count, home] = args.as_slice() else {
        return Err(
            "usage: desktop_fleet_fixture <32 hex characters> <0|1|32|64> <new fixture root>"
                .into(),
        );
    };
    let count: u64 = count.parse()?;
    let home = PathBuf::from(home);
    if !matches!(count, 0 | 1 | 32 | 64)
        || scope.len() != 32
        || !scope.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !home.is_absolute()
    {
        return Err("invalid fleet fixture scope, count or root".into());
    }
    std::fs::create_dir(&home)?;
    let epoch_ms = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    };
    let inventory: RunnerInventory = serde_json::from_value(serde_json::json!({
        "schema_version": 1,
        "scanned_at_unix_ms": epoch_ms(),
        "service_enumeration": "ok",
        "session_enumeration": "incomplete",
        "process_observation": "ok",
        "cache_write_failed": false,
        "entries": [{
            "candidate": {
                "local_discovery_key": "fleet-unmanaged",
                "backend_kind": "user-session",
                "disposition": "observed-only",
                "enrollment_eligible": true,
                "same_scope_collision": false
            },
            "locations": {
                "runner_name": "fixture-candidate",
                "runner_home": home.join("fixture-candidate")
            },
            "last_seen_unix_ms": epoch_ms(),
            "stale": false
        }]
    }))?;
    let records = (1..=count)
        .map(|index| {
            let presentation_status = match index % 5 {
                1 => Status::Enabled,
                2 => Status::Busy,
                3 => Status::Draining,
                4 => Status::Stopped,
                _ if index > 8 => Status::Refused,
                _ => Status::Enabled,
            };
            RunnerRecordView {
                local_runner_key: format!("fleet-key-{index:02}"),
                runner_id: 5000 + index,
                expected_runner_name: format!("fixture-runner-{index:02}"),
                desired_enabled: matches!(
                    presentation_status,
                    Status::Enabled | Status::Busy | Status::Refused
                ),
                enrollment_state: EnrollmentState::Enrolled,
                managed_admission: true,
                backend_kind: "user-session".into(),
                presentation_status,
                memory_samples: Vec::new(),
                resource_samples: Vec::new(),
                item_applied: None,
                item_reason_code: None,
                observation: None,
                credential_ref_key: None,
            }
        })
        .collect::<Vec<_>>();
    let report = RunnerCommandReport {
        schema_version: RUNNER_REGISTRY_SCHEMA_VERSION,
        read_only: true,
        prepare_only: false,
        applied: false,
        reason_code: None,
        records,
        discovered_keys: Vec::new(),
        same_scope_collisions: 0,
        resource_aggregate: None,
        partial_failure: false,
        discovered_candidates: Vec::new(),
    };
    let reason = ReasonCode::new("isolated-fleet-fixture")?;
    let snapshot = AgentSnapshot {
        schema_version: 1,
        build: BuildProvenance {
            version: "fixture".into(),
            commit: "fixture".into(),
            channel: "isolated-fleet-fixture".into(),
            target: "x86_64-pc-windows-msvc".into(),
        },
        health: AgentHealth::Healthy,
        health_reason_code: None,
        zen: ZenOverride::Disabled,
        user_mode: UserMode::Idle,
        desired_node_state: NodeState::Drained,
        achieved_node_state: None,
        admission: AdmissionDecision {
            allow_new_work: false,
            desired_node_state: NodeState::Drained,
            reason_code: reason.clone(),
            drain_requested: false,
        },
        admission_control: AdmissionControlSnapshot::not_configured(DesiredAdmissionState::Drained),
        runner_phase: RunnerPhase::Unknown,
        links: Vec::new(),
        probes: Vec::new(),
        ui_preferences: UiPreferences::default(),
        effective_ui_preferences: UiPreferences::default().resolve(Default::default()),
        start_on_login_preference: false,
        auto_idle_threshold_seconds: 300,
        update_checks_enabled: false,
        resource_policy: runnermesh::ResourcePolicyConfig::default(),
        resource_capabilities: runnermesh::probe_resource_control_capabilities(),
        active_resource_profile: runnermesh::ResourcePolicyProfileKey::Idle,
        active_resource_reason_code: None,
        runner_resource_controls: Vec::new(),
        auto_policy: runnermesh::AutoPolicyConfig::default(),
        auto_policy_status: runnermesh::AutoPolicyStatus::default(),
        policy_history: Vec::new(),
        admission_sync_statuses: Vec::new(),
        mesh_config: runnermesh::MeshConnectorConfig::default(),
        mesh_status: runnermesh::MeshConnectorStatus::default(),
        policy_revision: 1,
        host_metrics: None,
        host_environment: None,
        parent_node_id: None,
        wsl_bridge_status: None,
        supply_budget: runnermesh::SupplyBudgetConfig::default(),
        supply_budget_status: runnermesh::SupplyBudgetStatus::default(),
    };
    let server = IpcServer::bind(IpcEndpoint::for_test_scope(format!(
        "rm-ui-fixture-{scope}"
    )))?;
    std::fs::write(home.join("ready"), "ready")?;
    while !home.join("disconnect").exists() {
        server.serve_once(|command| {
            Ok(match command {
                AgentCommand::GetSnapshot => AgentResponse::Snapshot(snapshot.clone()),
                AgentCommand::RunnersList | AgentCommand::RunnersStatus { .. } => {
                    let mut sampled = report.clone();
                    for row in &mut sampled.records {
                        if matches!(row.presentation_status, Status::Enabled | Status::Busy) {
                            row.resource_samples
                                .push(RunnerResourceSample::new_verified(
                                    row.local_runner_key.clone(),
                                    RunnerResourceRole::Listener,
                                    row.runner_id as u32 + 1000,
                                    (40 + row.runner_id % 20) * 1048576,
                                    None,
                                    epoch_ms(),
                                ));
                        }
                    }
                    AgentResponse::Runners(sampled)
                }
                AgentCommand::GetRegisteredServiceStatuses
                | AgentCommand::GetInventoryStatuses { .. } => {
                    AgentResponse::InventoryStatuses(Vec::new())
                }
                AgentCommand::GetRunnerInventory { .. } => {
                    AgentResponse::RunnerInventory(inventory.clone())
                }
                AgentCommand::RunnersLocations { local_runner_key } => {
                    let row = report
                        .records
                        .iter()
                        .find(|row| row.local_runner_key == local_runner_key)
                        .ok_or_else(|| reason.clone())?;
                    let runner_home = home.join(&row.expected_runner_name);
                    serde_json::from_value(serde_json::json!({
                        "type": "runner-locations",
                        "payload": {
                            "runner_name": row.expected_runner_name,
                            "work_root": runner_home.join("_work"),
                            "runner_home": runner_home
                        }
                    }))
                    .map_err(|_| reason.clone())?
                }
                _ => return Err(reason.clone()),
            })
        })?;
    }
    Ok(())
}
