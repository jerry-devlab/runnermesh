//! Isolated Desktop fixture for normal managed-admission configuration UI.
#[cfg(not(windows))]
fn main() {
    eprintln!("The admission-config fixture requires Windows");
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use runnermesh::{
        AdmissionControlSnapshot, AdmissionDecision, AgentCommand, AgentHealth, AgentResponse,
        AgentSnapshot, BuildProvenance, DesiredAdmissionState, EnrollmentState, IpcEndpoint,
        IpcServer, NodeState, ReasonCode, RunnerCommandReport, RunnerPresentationStatus as Status,
        RunnerRecordView, UiPreferences, UserMode, ZenOverride, RUNNER_REGISTRY_SCHEMA_VERSION,
    };
    use std::{
        path::PathBuf,
        sync::{Arc, Mutex},
    };

    let args: Vec<_> = std::env::args().skip(1).collect();
    let [scope, home] = args.as_slice() else {
        return Err(
            "usage: desktop_admission_config_fixture <32 hex characters> <new fixture root>".into(),
        );
    };
    let home = PathBuf::from(home);
    if scope.len() != 32
        || !scope.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !home.is_absolute()
    {
        return Err("invalid admission-config fixture scope or root".into());
    }
    std::fs::create_dir(&home)?;

    let records = Arc::new(Mutex::new(vec![RunnerRecordView {
        local_runner_key: "fixture-key-01".into(),
        runner_id: 101,
        expected_runner_name: "fixture-runner-01".into(),
        desired_enabled: false,
        enrollment_state: EnrollmentState::Enrolled,
        managed_admission: false,
        backend_kind: "user-session".into(),
        presentation_status: Status::Disabled,
        memory_samples: Vec::new(),
        resource_samples: Vec::new(),
        item_applied: None,
        item_reason_code: None,
        observation: None,
        credential_ref_key: None,
    }]));

    let reason = ReasonCode::new("isolated-admission-config-fixture")?;
    let snapshot = AgentSnapshot {
        schema_version: 1,
        build: BuildProvenance {
            version: "fixture".into(),
            commit: "fixture".into(),
            channel: "isolated-admission-config-fixture".into(),
            target: "x86_64-pc-windows-msvc".into(),
        },
        health: AgentHealth::Healthy,
        health_reason_code: None,
        zen: ZenOverride::Disabled,
        user_mode: UserMode::Work,
        desired_node_state: NodeState::Drained,
        achieved_node_state: Some(NodeState::Drained),
        admission: AdmissionDecision {
            allow_new_work: false,
            desired_node_state: NodeState::Drained,
            reason_code: reason.clone(),
            drain_requested: false,
        },
        admission_control: AdmissionControlSnapshot::not_configured(DesiredAdmissionState::Drained),
        runner_phase: runnermesh::RunnerPhase::Stopped,
        links: Vec::new(),
        probes: Vec::new(),
        ui_preferences: UiPreferences::default(),
        effective_ui_preferences: UiPreferences::default().resolve(Default::default()),
        start_on_login_preference: false,
        auto_idle_threshold_seconds: 300,
        update_checks_enabled: false,
        resource_policy: runnermesh::ResourcePolicyConfig::default(),
        resource_capabilities: runnermesh::probe_resource_control_capabilities(),
        active_resource_profile: runnermesh::ResourcePolicyProfileKey::Work,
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
        let records = Arc::clone(&records);
        let snapshot = snapshot.clone();
        let reason = reason.clone();
        server.serve_once(move |command| {
            let mut rows = records.lock().unwrap_or_else(|poison| poison.into_inner());
            Ok(match command {
                AgentCommand::GetSnapshot => AgentResponse::Snapshot(snapshot.clone()),
                AgentCommand::RunnersList | AgentCommand::RunnersStatus { .. } => {
                    AgentResponse::Runners(RunnerCommandReport {
                        schema_version: RUNNER_REGISTRY_SCHEMA_VERSION,
                        read_only: true,
                        prepare_only: false,
                        applied: false,
                        reason_code: None,
                        records: rows.clone(),
                        discovered_keys: Vec::new(),
                        same_scope_collisions: 0,
                        resource_aggregate: None,
                        partial_failure: false,
                        discovered_candidates: Vec::new(),
                    })
                }
                AgentCommand::GetRegisteredServiceStatuses
                | AgentCommand::GetInventoryStatuses { .. } => {
                    AgentResponse::InventoryStatuses(Vec::new())
                }
                AgentCommand::GetRunnerInventory { .. } => {
                    AgentResponse::RunnerInventory(Default::default())
                }
                AgentCommand::RunnersConfigureAdmission {
                    local_runner_key,
                    managed_admission,
                    credential_ref,
                    prepare_only,
                } => {
                    let Some(row) = rows
                        .iter_mut()
                        .find(|row| row.local_runner_key == local_runner_key)
                    else {
                        return Ok(AgentResponse::Rejected {
                            reason_code: ReasonCode::new("runners-not-found").unwrap(),
                        });
                    };
                    if prepare_only {
                        return Ok(AgentResponse::Runners(RunnerCommandReport {
                            schema_version: RUNNER_REGISTRY_SCHEMA_VERSION,
                            read_only: false,
                            prepare_only: true,
                            applied: false,
                            reason_code: Some(
                                ReasonCode::new("runners-configure-admission-prepared").unwrap(),
                            ),
                            records: rows.clone(),
                            discovered_keys: vec![local_runner_key],
                            same_scope_collisions: 0,
                            resource_aggregate: None,
                            partial_failure: false,
                            discovered_candidates: Vec::new(),
                        }));
                    }
                    if managed_admission {
                        let key = credential_ref
                            .as_ref()
                            .map(|reference| reference.key.clone())
                            .filter(|key| !key.trim().is_empty())
                            .ok_or_else(|| {
                                ReasonCode::new("runners-admission-credential-missing").unwrap()
                            })?;
                        row.managed_admission = true;
                        row.credential_ref_key = Some(key);
                        row.item_reason_code =
                            Some(ReasonCode::new("runners-configure-admission-enabled").unwrap());
                    } else {
                        row.managed_admission = false;
                        row.item_reason_code =
                            Some(ReasonCode::new("runners-configure-admission-disabled").unwrap());
                    }
                    row.item_applied = Some(true);
                    AgentResponse::Runners(RunnerCommandReport {
                        schema_version: RUNNER_REGISTRY_SCHEMA_VERSION,
                        read_only: false,
                        prepare_only: false,
                        applied: true,
                        reason_code: row.item_reason_code.clone(),
                        records: rows.clone(),
                        discovered_keys: vec![local_runner_key],
                        same_scope_collisions: 0,
                        resource_aggregate: None,
                        partial_failure: false,
                        discovered_candidates: Vec::new(),
                    })
                }
                _ => return Err(reason.clone()),
            })
        })?;
    }
    Ok(())
}
