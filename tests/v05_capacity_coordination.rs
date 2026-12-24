//! v0.5 Dynamic Capacity Coordination local sovereignty & loopback tests (`ADR 0009`).

use std::{
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use runnermesh::{
    AdmissionControlSnapshot, AdmissionDecision, AgentCommand, AgentCore, AgentHealth,
    AgentObservation, AgentObserver, AgentReconciler, BuildProvenance, CredentialReference,
    DesiredAdmissionState, DiscoveredLifecycle, EnrollmentState, HardSafetyState,
    MemoryConfigStore, MemoryRegistryStore, MeshConnectorConfig, OpaqueIdentityReference,
    PerRunnerDesired, PerRunnerObservation, PerRunnerPlan, ProbeHealth, ProbeId, ProbeRuntimeState,
    ProbeSnapshot, ReasonCode, RegistrationScope, RegistryBackendBinding, RegistryStore,
    RunnerPhase, RunnerRecord, RunnerRegistry, SyntheticMeshTokenSource, SystemPreferences,
    UserMode, ZenOverride, WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
    WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
};
use runnermesh_protocol::{
    CommandReceiptRequest, MeshCommandStatus, MeshRemoteCommandKind, MeshRemoteCommandRecord,
    PendingCommandsResponse, SnapshotAcceptedResponse, MESH_PROTOCOL_SCHEMA_VERSION,
};

struct StaticObserver {
    obs: Mutex<AgentObservation>,
}

impl StaticObserver {
    fn idle() -> Self {
        let mut obs = AgentObservation::unobserved();
        obs.health = AgentHealth::Healthy;
        obs.hard_safety = HardSafetyState::Clear;
        obs.runner_phase = RunnerPhase::Listening;
        obs.system_preferences = SystemPreferences::default();
        obs.probes = vec![
            ProbeSnapshot {
                id: ProbeId::new("user-activity").unwrap(),
                enabled: true,
                health: ProbeHealth::Healthy,
                runtime_state: ProbeRuntimeState::Inactive,
                reason_code: Some(ReasonCode::new("idle").unwrap()),
            },
            ProbeSnapshot {
                id: ProbeId::new("steam-game").unwrap(),
                enabled: true,
                health: ProbeHealth::Healthy,
                runtime_state: ProbeRuntimeState::Inactive,
                reason_code: Some(ReasonCode::new("inactive").unwrap()),
            },
            ProbeSnapshot {
                id: ProbeId::new("process-list").unwrap(),
                enabled: true,
                health: ProbeHealth::Healthy,
                runtime_state: ProbeRuntimeState::Inactive,
                reason_code: Some(ReasonCode::new("inactive").unwrap()),
            },
        ];
        Self {
            obs: Mutex::new(obs),
        }
    }
}

impl AgentObserver for StaticObserver {
    fn observe(&mut self) -> Result<AgentObservation, String> {
        Ok(self.obs.lock().unwrap().clone())
    }
}

#[derive(Default)]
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

#[test]
fn v05_agent_enforces_coordination_opt_in_local_zen_and_surplus_pause() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();

    let pending: Arc<Mutex<Vec<MeshRemoteCommandRecord>>> = Arc::new(Mutex::new(Vec::new()));
    let receipts: Arc<Mutex<Vec<CommandReceiptRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let p_srv = Arc::clone(&pending);
    let r_srv = Arc::clone(&receipts);
    let s_srv = Arc::clone(&stop);
    let server = thread::spawn(move || {
        while !s_srv.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut raw = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let mut content_len: Option<usize> = None;
                    let mut header_end: Option<usize> = None;
                    loop {
                        let n = stream.read(&mut chunk).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&chunk[..n]);
                        if header_end.is_none() {
                            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                header_end = Some(pos + 4);
                                let head = String::from_utf8_lossy(&raw[..pos]);
                                for line in head.lines() {
                                    if let Some((k, v)) = line.split_once(':') {
                                        if k.eq_ignore_ascii_case("content-length") {
                                            content_len = v.trim().parse().ok();
                                        }
                                    }
                                }
                            }
                        }
                        if let (Some(h_end), Some(c_len)) = (header_end, content_len) {
                            if raw.len() >= h_end + c_len {
                                break;
                            }
                        } else if header_end.is_some() && content_len.is_none() {
                            break;
                        }
                    }
                    let h_end = header_end.unwrap_or(raw.len());
                    let head = String::from_utf8_lossy(&raw[..h_end]);
                    let first_line = head.lines().next().unwrap_or("");
                    let body_str = String::from_utf8_lossy(&raw[h_end..]);
                    let resp_body = if first_line.contains("/snapshot") {
                        let parsed: serde_json::Value =
                            serde_json::from_str(&body_str).unwrap_or_default();
                        let seq = parsed["sequence"].as_u64().unwrap_or(1);
                        serde_json::to_string(&SnapshotAcceptedResponse {
                            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                            node_id: "node-v05-agent-0001".to_owned(),
                            session_epoch: 1,
                            sequence: seq,
                            received_at_unix_ms: now_ms,
                            history_recorded: false,
                        })
                        .unwrap()
                    } else if first_line.contains("/commands/pending") {
                        let done_ids: std::collections::HashSet<String> = r_srv
                            .lock()
                            .unwrap()
                            .iter()
                            .map(|r| r.command_id.clone())
                            .collect();
                        let cmds: Vec<MeshRemoteCommandRecord> = p_srv
                            .lock()
                            .unwrap()
                            .iter()
                            .filter(|c| !done_ids.contains(&c.command_id))
                            .cloned()
                            .collect();
                        serde_json::to_string(&PendingCommandsResponse {
                            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                            node_id: "node-v05-agent-0001".to_owned(),
                            server_time_unix_ms: now_ms,
                            commands: cmds,
                        })
                        .unwrap()
                    } else if first_line.contains("/receipts") {
                        let rec = serde_json::from_str::<CommandReceiptRequest>(&body_str).ok();
                        let ack_id = rec
                            .as_ref()
                            .map(|r| r.command_id.clone())
                            .unwrap_or_else(|| "cmd-0000000000000000".to_owned());
                        let ack_status = rec
                            .as_ref()
                            .map(|r| r.status)
                            .unwrap_or(MeshCommandStatus::Applied);
                        if let Some(r) = rec {
                            r_srv.lock().unwrap().push(r);
                        }
                        serde_json::to_string(&MeshRemoteCommandRecord {
                            command_id: ack_id,
                            target_node_id: "node-v05-agent-0001".to_owned(),
                            issued_by_token_id: "hub-coordinator".to_owned(),
                            idempotency_key: None,
                            kind: MeshRemoteCommandKind::CoordinationHint {
                                admit_preferred: false,
                                lease_ttl_secs: 120,
                                reason_code: "coord-trim-surplus-warm".to_owned(),
                            },
                            expected_policy_revision: None,
                            status: ack_status,
                            issued_at_unix_ms: now_ms,
                            expires_at_unix_ms: now_ms + 120_000,
                            acknowledged_at_unix_ms: Some(now_ms),
                            completed_at_unix_ms: Some(now_ms),
                            result_reason_code: None,
                            observed_policy_revision: None,
                            observed_user_mode: None,
                            observed_allow_new_work: None,
                        })
                        .unwrap()
                    } else {
                        "{}".to_owned()
                    };
                    let http = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = stream.write_all(http.as_bytes());
                    let _ = stream.flush();
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(_) => break,
            }
        }
    });

    let mut registry = RunnerRegistry::default();
    registry.records.push(RunnerRecord {
        local_runner_key: "runner-v05-user".to_owned(),
        expected_runner_name: "SAMPLE-V05-RUNNER".to_owned(),
        runner_id: 5001,
        registration_scope: RegistrationScope::Repository {
            owner: "example-org".to_owned(),
            repository: "example-repo".to_owned(),
        },
        runner_home: PathBuf::from(r"C:\runners\sample-v05"),
        work_root: PathBuf::from(r"C:\runners\work-v05"),
        backend: RegistryBackendBinding::UserSession,
        execution_identity_ref: OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "c".repeat(64),
        )
        .unwrap(),
        enrollment_state: EnrollmentState::Enrolled,
        desired_enabled: true,
        managed_admission: true,
        credential_ref: Some(
            CredentialReference::new(
                WINDOWS_CREDENTIAL_MANAGER_PROVIDER.to_owned(),
                "runnermesh-sample-v05-cred".to_owned(),
            )
            .unwrap(),
        ),
    });
    let registry_store = MemoryRegistryStore::default();
    registry_store.save(&registry).unwrap();

    let store = MemoryConfigStore::default();
    let mut core = AgentCore::with_registry_store(
        StaticObserver::idle(),
        NoopReconciler,
        store,
        BuildProvenance {
            version: "0.5.0-rc.1".to_owned(),
            commit: "0".repeat(40),
            channel: "rc".to_owned(),
            target: "x86_64-pc-windows-msvc".to_owned(),
        },
        Box::new(registry_store),
    )
    .unwrap()
    .with_mesh_token_source(Arc::new(SyntheticMeshTokenSource::new(format!(
        "rmn_{}",
        "a".repeat(64)
    ))));
    // Confirm default Auto Lite (enhanced_enabled == false) is exercised!
    assert!(!core.config().auto_policy.enhanced_enabled);

    // Enable mesh + remote_control, but leave coordination_enabled = false first.
    let mut cfg = MeshConnectorConfig {
        enabled: true,
        hub_url: Some(format!("http://{addr}")),
        node_id: Some("node-v05-agent-0001".to_owned()),
        node_salt: Some("salt".to_owned()),
        display_alias: Some("agent-1".to_owned()),
        credential_key: Some("runnermesh-mesh-node-test".to_owned()),
        session_epoch: 1,
        heartbeat_interval_secs: 5,
        allow_insecure_loopback: true,
        remote_control_enabled: true,
        coordination_enabled: false,
        ..MeshConnectorConfig::default()
    };
    core.handle_command(AgentCommand::SetMeshConfig {
        config: cfg.clone(),
    })
    .unwrap();

    let push_hint = |id: &str, admit_preferred: bool| {
        pending.lock().unwrap().push(MeshRemoteCommandRecord {
            command_id: id.to_owned(),
            target_node_id: "node-v05-agent-0001".to_owned(),
            issued_by_token_id: "hub-coordinator".to_owned(),
            idempotency_key: None,
            kind: MeshRemoteCommandKind::CoordinationHint {
                admit_preferred,
                lease_ttl_secs: 120,
                reason_code: if admit_preferred {
                    "coord-fill-warm-target".to_owned()
                } else {
                    "coord-trim-surplus-warm".to_owned()
                },
            },
            expected_policy_revision: None,
            status: MeshCommandStatus::Pending,
            issued_at_unix_ms: now_ms,
            expires_at_unix_ms: now_ms + 120_000,
            acknowledged_at_unix_ms: None,
            completed_at_unix_ms: None,
            result_reason_code: None,
            observed_policy_revision: None,
            observed_user_mode: None,
            observed_allow_new_work: None,
        });
    };

    let wait_for_receipt =
        |core: &mut AgentCore<StaticObserver, NoopReconciler, MemoryConfigStore>,
         cmd_id: &str|
         -> CommandReceiptRequest {
            let deadline = Instant::now() + Duration::from_secs(15);
            while Instant::now() < deadline {
                let _ = core.observe_decide_reconcile().unwrap();
                if let Some(found) = receipts
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|r| r.command_id == cmd_id)
                    .cloned()
                {
                    return found;
                }
                thread::sleep(Duration::from_millis(50));
            }
            panic!("timed out waiting for receipt {cmd_id}");
        };

    // 1. coordination_enabled == false -> REJECTED (coordination-disabled-locally)
    push_hint("cmd-0000000000000001", false);
    let r1 = wait_for_receipt(&mut core, "cmd-0000000000000001");
    assert_eq!(r1.status, MeshCommandStatus::Rejected);
    assert_eq!(r1.reason_code, "coordination-disabled-locally");

    // 2. Enable coordination -> surplus pause hint APPLIED -> allow_new_work becomes false!
    cfg.coordination_enabled = true;
    core.handle_command(AgentCommand::SetMeshConfig {
        config: cfg.clone(),
    })
    .unwrap();
    push_hint("cmd-0000000000000002", false);
    let r2 = wait_for_receipt(&mut core, "cmd-0000000000000002");
    assert_eq!(r2.status, MeshCommandStatus::Applied);
    assert_eq!(r2.reason_code, "coordination-surplus-paused");
    assert_eq!(r2.observed_allow_new_work, Some(false));
    let snap = core.observe_decide_reconcile().unwrap();
    assert!(!snap.admission.allow_new_work);
    assert!(snap.admission.drain_requested);
    assert_eq!(
        snap.admission.reason_code.as_str(),
        "coordination-surplus-paused"
    );

    // 2b. Default Auto Lite reconcile_runners() MUST honor the coordination pause lease
    // and emit PerRunnerPlan::WithdrawSelector when selector is currently advertised!
    let obs_advertised = vec![PerRunnerObservation {
        local_runner_key: "runner-v05-user".to_owned(),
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
    let paused_report = core.reconcile_runners(&obs_advertised);
    assert_eq!(paused_report.results.len(), 1);
    assert_eq!(paused_report.results[0].desired, PerRunnerDesired::Drained);
    assert_eq!(
        paused_report.results[0].plan,
        PerRunnerPlan::WithdrawSelector
    );

    // 2c. Disabling remote_control_enabled (while coordination_enabled stays true) MUST
    // immediately release the active pause lease and resume AdvertiseSelector!
    let mut cfg_rc_off = cfg.clone();
    cfg_rc_off.remote_control_enabled = false;
    core.handle_command(AgentCommand::SetMeshConfig { config: cfg_rc_off })
        .unwrap();
    let resumed_snap = core.observe_decide_reconcile().unwrap();
    assert!(resumed_snap.admission.allow_new_work);
    let mut obs_withdrawn = obs_advertised.clone();
    obs_withdrawn[0].selector_present = Some(false);
    let resumed_report = core.reconcile_runners(&obs_withdrawn);
    assert_eq!(resumed_report.results[0].desired, PerRunnerDesired::Full);
    assert_eq!(
        resumed_report.results[0].plan,
        PerRunnerPlan::AdvertiseSelector
    );

    // Re-enable remote_control_enabled for subsequent Zen & manual-mode precedence checks.
    core.handle_command(AgentCommand::SetMeshConfig {
        config: cfg.clone(),
    })
    .unwrap();

    // 3. Local Zen ON -> CoordinationHint REJECTED (local-zen-precedence)!
    core.handle_command(AgentCommand::SetZen {
        zen: ZenOverride::Enabled,
    })
    .unwrap();
    push_hint("cmd-0000000000000003", true);
    let r3 = wait_for_receipt(&mut core, "cmd-0000000000000003");
    assert_eq!(r3.status, MeshCommandStatus::Rejected);
    assert_eq!(r3.reason_code, "local-zen-precedence");

    // 4. Local Zen OFF + Manual Mode Work -> REJECTED (local-manual-mode-precedence)!
    core.handle_command(AgentCommand::SetZen {
        zen: ZenOverride::Disabled,
    })
    .unwrap();
    core.handle_command(AgentCommand::SetMode {
        mode: UserMode::Work,
    })
    .unwrap();
    push_hint("cmd-0000000000000004", true);
    let r4 = wait_for_receipt(&mut core, "cmd-0000000000000004");
    assert_eq!(r4.status, MeshCommandStatus::Rejected);
    assert_eq!(r4.reason_code, "local-manual-mode-precedence");

    // Clean up background threads.
    stop.store(true, Ordering::Release);
    drop(core);
    let _ = server.join();
}
