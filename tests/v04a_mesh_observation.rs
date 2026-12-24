//! Integration tests for v0.4-A Mesh Observation: scoped runner identity,
//! migration defaults, offline non-blocking resilience, and CLI scope contracts (G00/G03/G05/G06).

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use runnermesh::{
    build_mesh_snapshot_upload, parse_cli, scope_fingerprint, AdmissionControlSnapshot,
    AdmissionDecision, AdmissionSyncState, AgentCommand, AgentConfig, AgentCore, AgentObservation,
    AgentObserver, AgentReconciler, AgentResponse, BuildProvenance, ConfigStore,
    CredentialReference, DesiredAdmissionState, DesiredSelectorIntent, EnrollmentState,
    FileConfigStore, HardSafetyState, MemoryConfigStore, MemoryRegistryStore, MeshConnectorConfig,
    MeshConnectorState, NodeSnapshot, OpaqueIdentityReference, ProbeHealth, ProbeId,
    ProbeRuntimeState, ProbeSnapshot, RegistrationScope, RegistryBackendBinding, RegistryStore,
    RunnerAdmissionSyncStatus, RunnerRecord, RunnerRegistry, SyntheticMeshTokenSource, UserMode,
    WINDOWS_CREDENTIAL_MANAGER_PROVIDER, WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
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
        _observation: &AgentObservation,
    ) -> Result<AdmissionControlSnapshot, String> {
        Ok(AdmissionControlSnapshot::not_configured(
            DesiredAdmissionState::from_decision(decision),
        ))
    }
}

fn test_build() -> BuildProvenance {
    BuildProvenance {
        version: "0.4.0-rc.1".to_owned(),
        commit: "b".repeat(40),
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
        "runnermesh-v04a-{label}-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn same_numeric_runner_id_across_two_scopes_never_cross_associates_sync_or_opaque_keys() {
    let scope_a = RegistrationScope::Repository {
        owner: "sample-org-alpha".to_owned(),
        repository: "sample-repo-one".to_owned(),
    };
    let scope_b = RegistrationScope::Repository {
        owner: "sample-org-beta".to_owned(),
        repository: "sample-repo-two".to_owned(),
    };
    let fp_a = scope_fingerprint(&scope_a);
    let fp_b = scope_fingerprint(&scope_b);
    assert_ne!(fp_a, fp_b);

    let cred = CredentialReference::new(
        WINDOWS_CREDENTIAL_MANAGER_PROVIDER.to_owned(),
        "runnermesh-sample-cred".to_owned(),
    )
    .unwrap();

    // Both runners share identical numeric runner_id = 2 across two different scopes!
    let rec_a = RunnerRecord {
        local_runner_key: "local-runner-scope-a".to_owned(),
        expected_runner_name: "SAMPLE-RUNNER-ALPHA".to_owned(),
        runner_id: 2,
        registration_scope: scope_a,
        runner_home: PathBuf::from(r"C:\runners\alpha"),
        work_root: PathBuf::from(r"C:\runners\alpha\_work"),
        backend: RegistryBackendBinding::UserSession,
        execution_identity_ref: OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "a".repeat(64),
        )
        .unwrap(),
        enrollment_state: EnrollmentState::Enrolled,
        desired_enabled: true,
        managed_admission: true,
        credential_ref: Some(cred.clone()),
    };
    let rec_b = RunnerRecord {
        local_runner_key: "local-runner-scope-b".to_owned(),
        expected_runner_name: "SAMPLE-RUNNER-BETA".to_owned(),
        runner_id: 2,
        registration_scope: scope_b,
        runner_home: PathBuf::from(r"C:\runners\beta"),
        work_root: PathBuf::from(r"C:\runners\beta\_work"),
        backend: RegistryBackendBinding::UserSession,
        execution_identity_ref: OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "b".repeat(64),
        )
        .unwrap(),
        enrollment_state: EnrollmentState::Enrolled,
        desired_enabled: false,
        managed_admission: true,
        credential_ref: Some(cred),
    };

    let sync_a = RunnerAdmissionSyncStatus {
        runner_id: 2,
        scope_fingerprint: Some(fp_a),
        local_runner_key: None,
        desired_revision: 3,
        applied_revision: 3,
        desired_intent: DesiredSelectorIntent::Advertise,
        sync_state: AdmissionSyncState::Applied,
        selector_present: Some(true),
        runner_busy: Some(false),
        last_observed_unix_ms: 1_700_000_000_000,
        reason_code: None,
    };
    let sync_b = RunnerAdmissionSyncStatus {
        runner_id: 2,
        scope_fingerprint: Some(fp_b),
        local_runner_key: None,
        desired_revision: 2,
        applied_revision: 1,
        desired_intent: DesiredSelectorIntent::Withdraw,
        sync_state: AdmissionSyncState::Pending,
        selector_present: Some(false),
        runner_busy: Some(true),
        last_observed_unix_ms: 1_700_000_000_000,
        reason_code: None,
    };

    let mut obs = AgentObservation::unobserved();
    obs.hard_safety = HardSafetyState::Clear;
    obs.probes = vec![ProbeSnapshot {
        id: ProbeId::new("user-activity").unwrap(),
        enabled: true,
        health: ProbeHealth::Healthy,
        runtime_state: ProbeRuntimeState::Inactive,
        reason_code: None,
    }];
    let core = AgentCore::new(
        StaticObserver(obs),
        NoopReconciler,
        MemoryConfigStore::default(),
        test_build(),
    )
    .unwrap();
    let snap = core.snapshot();

    let records = vec![rec_a, rec_b];
    let syncs = vec![sync_a, sync_b];

    // 1. Local NodeSnapshot separates both numeric runner_id=2 entries by scope_fingerprint!
    let node_dto = NodeSnapshot::from_agent_snapshot(&snap, &records, &syncs, 1_700_000_000_000);
    assert_eq!(node_dto.runners.len(), 2);
    assert_eq!(
        node_dto.runners[0].admission_sync_state,
        AdmissionSyncState::Applied
    );
    assert_eq!(node_dto.runners[0].selector_present, Some(true));
    assert_eq!(
        node_dto.runners[1].admission_sync_state,
        AdmissionSyncState::Pending
    );
    assert_eq!(node_dto.runners[1].selector_present, Some(false));
    assert_ne!(
        node_dto.runners[0].runner_key,
        node_dto.runners[1].runner_key
    );

    // 2. Wire MeshNodeSnapshotUpload uses distinct opaque runner_keys and leaks zero private scope/paths.
    let upload = build_mesh_snapshot_upload(
        &snap,
        &records,
        &syncs,
        "node-aaaa1111bbbb2222",
        "local-salt-node-1",
        Some("ws-1".to_owned()),
        1,
        1,
        1_700_000_000_000,
    );
    assert!(upload.validate().is_ok());
    assert_eq!(upload.runners.len(), 2);
    assert_ne!(upload.runners[0].runner_key, upload.runners[1].runner_key);
    assert_eq!(upload.runners[0].selector_present, Some(true));
    assert_eq!(upload.runners[0].worker_busy, Some(false));
    assert_eq!(upload.runners[1].selector_present, Some(false));
    assert_eq!(upload.runners[1].worker_busy, Some(true));

    let wire_json = serde_json::to_string(&upload).unwrap();
    for forbidden in [
        "sample-org-alpha",
        "sample-repo-one",
        "sample-org-beta",
        "sample-repo-two",
        "SAMPLE-RUNNER-ALPHA",
        "SAMPLE-RUNNER-BETA",
        "local-runner-scope-a",
        "local-runner-scope-b",
        "runnermesh-sample-cred",
        "C:\\runners",
        "local-salt-node-1",
    ] {
        assert!(
            !wire_json.contains(forbidden),
            "Mesh wire payload must not leak `{forbidden}`: {wire_json}"
        );
    }
}

#[test]
fn legacy_v03_config_migrates_with_mesh_disabled_and_invalid_mesh_config_fails_closed() {
    let dir = temp_dir("mesh-migration");
    let cfg_path = dir.join("agent.json");

    // Authentic 0.3.0-rc.1 config without `"mesh"` field.
    let v03_json = r#"{
  "schema_version": 1,
  "user_mode": "auto",
  "zen": "disabled",
  "probe_enabled": {},
  "auto_idle_threshold_seconds": 300,
  "ui_preferences": { "theme": "system", "language": "zh-CN", "menu_hints_enabled": true },
  "start_on_login": true,
  "update_checks_enabled": true
}"#;
    std::fs::write(&cfg_path, v03_json).unwrap();

    let loaded = FileConfigStore::new(&cfg_path)
        .load()
        .unwrap()
        .expect("v0.3 config must load");
    assert!(!loaded.mesh.enabled);
    assert!(!loaded.mesh.allow_insecure_loopback);
    assert_eq!(loaded.mesh.hub_url, None);

    // Loading into AgentCore leaves disk untouched and reports MeshConnectorState::Disabled.
    let core = AgentCore::new(
        StaticObserver(AgentObservation::unobserved()),
        NoopReconciler,
        FileConfigStore::new(&cfg_path),
        test_build(),
    )
    .unwrap();
    assert_eq!(
        core.snapshot().mesh_status.state,
        MeshConnectorState::Disabled
    );
    assert_eq!(std::fs::read_to_string(&cfg_path).unwrap(), v03_json);

    // Tampered on-disk mesh config with off-loopback http:// MUST fail closed.
    let bad_cfg = AgentConfig {
        mesh: MeshConnectorConfig {
            enabled: true,
            hub_url: Some("http://hub.internal.example:8787".to_owned()),
            node_id: Some("node-1111222233334444".to_owned()),
            credential_key: Some("runnermesh-node-key".to_owned()),
            session_epoch: 1,
            allow_insecure_loopback: true,
            ..MeshConnectorConfig::default()
        },
        ..AgentConfig::default()
    };
    std::fs::write(&cfg_path, serde_json::to_string_pretty(&bad_cfg).unwrap()).unwrap();
    let err = FileConfigStore::new(&cfg_path)
        .load()
        .expect_err("off-loopback http:// in disk agent.json must fail closed");
    assert!(err.to_string().contains("mesh-hub-tls-required"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unreachable_hub_never_stalls_local_agent_or_drop_and_cli_rejects_raw_tokens() {
    // 1. CLI parser contracts for explicit read-only `mesh` scope.
    let ok = parse_cli(&[
        "mesh".to_owned(),
        "nodes".to_owned(),
        "--hub-url".to_owned(),
        "https://hub.example:8443".to_owned(),
        "--credential-key".to_owned(),
        "runnermesh-viewer".to_owned(),
        "--json".to_owned(),
    ]);
    assert!(ok.is_ok());

    // Plaintext --token flag MUST be rejected.
    let bad_flag = parse_cli(&[
        "mesh".to_owned(),
        "nodes".to_owned(),
        "--hub-url".to_owned(),
        "https://hub.example:8443".to_owned(),
        "--token".to_owned(),
        "rmv_secret".to_owned(),
    ]);
    assert!(bad_flag.is_err());

    // Raw token passed into --credential-key MUST be rejected.
    let bad_key = parse_cli(&[
        "mesh".to_owned(),
        "nodes".to_owned(),
        "--hub-url".to_owned(),
        "https://hub.example:8443".to_owned(),
        "--credential-key".to_owned(),
        format!("rmv_{}", "a".repeat(64)),
    ]);
    assert!(bad_key.is_err());

    // 2. Agent with unreachable loopback Hub stays responsive locally & drops non-blocking.
    let mut registry = RunnerRegistry::default();
    let scope = RegistrationScope::Repository {
        owner: "example-org".to_owned(),
        repository: "example-repo".to_owned(),
    };
    registry.records.push(RunnerRecord {
        local_runner_key: "runner-local".to_owned(),
        expected_runner_name: "SAMPLE-RUNNER".to_owned(),
        runner_id: 7,
        registration_scope: scope,
        runner_home: PathBuf::from(r"C:\runners\sample"),
        work_root: PathBuf::from(r"C:\runners\sample\_work"),
        backend: RegistryBackendBinding::UserSession,
        execution_identity_ref: OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "c".repeat(64),
        )
        .unwrap(),
        enrollment_state: EnrollmentState::Enrolled,
        desired_enabled: true,
        managed_admission: false,
        credential_ref: None,
    });
    let reg_store = MemoryRegistryStore::default();
    reg_store.save(&registry).unwrap();

    let mut core = AgentCore::with_registry_store(
        StaticObserver(AgentObservation::unobserved()),
        NoopReconciler,
        MemoryConfigStore::default(),
        test_build(),
        Box::new(reg_store),
    )
    .unwrap()
    .with_mesh_token_source(Arc::new(SyntheticMeshTokenSource::new(format!(
        "rmn_{}",
        "1".repeat(64)
    ))));

    // Bind a local loopback listener that accepts connections and intentionally stalls for 3s.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let stall_addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((_stream, _)) = listener.accept() {
            std::thread::sleep(Duration::from_secs(3));
        }
    });

    let mesh_cfg = MeshConnectorConfig {
        enabled: true,
        hub_url: Some(format!("http://{stall_addr}")),
        node_id: Some("node-9999888877776666".to_owned()),
        node_salt: Some("salt-9999".to_owned()),
        display_alias: Some("offline-test".to_owned()),
        credential_key: Some("synthetic-key".to_owned()),
        session_epoch: 1,
        heartbeat_interval_secs: 5,
        allow_insecure_loopback: true,
        remote_control_enabled: false,
        ..MeshConnectorConfig::default()
    };

    let resp = core
        .handle_command(AgentCommand::SetMeshConfig { config: mesh_cfg })
        .unwrap();
    assert!(matches!(resp, AgentResponse::Accepted { .. }));
    // Give the background connector a moment to enter the stalled HTTP request.
    std::thread::sleep(Duration::from_millis(50));

    // Local snapshot and mode commands must complete far faster than the 3-second Hub stall.
    let t0 = Instant::now();
    let snap_resp = core.handle_command(AgentCommand::GetSnapshot).unwrap();
    assert!(matches!(snap_resp, AgentResponse::Snapshot(_)));
    let node_snap_resp = core.handle_command(AgentCommand::GetNodeSnapshot).unwrap();
    assert!(matches!(node_snap_resp, AgentResponse::NodeSnapshot(_)));
    let read_elapsed = t0.elapsed();
    assert!(
        read_elapsed < Duration::from_millis(250),
        "stalled Hub must never block local snapshot reads (took {read_elapsed:?})"
    );

    let mode_start = Instant::now();
    let resp = core
        .handle_command(AgentCommand::SetMode {
            mode: UserMode::Work,
        })
        .unwrap();
    assert!(matches!(resp, AgentResponse::Accepted { .. }));
    let mode_elapsed = mode_start.elapsed();
    assert!(
        mode_elapsed < Duration::from_millis(1500),
        "stalled 3s Hub must never block local mode commands (took {mode_elapsed:?})"
    );

    // Non-blocking disable/drop returns immediately without waiting for the 3-second stalled socket.
    let drop_start = Instant::now();
    let _ = core.handle_command(AgentCommand::ResetMeshConfig).unwrap();
    drop(core);
    let drop_elapsed = drop_start.elapsed();
    assert!(
        drop_elapsed < Duration::from_millis(1500),
        "disabling/dropping stalled connector must not wait for 3s socket timeout (took {drop_elapsed:?})"
    );
}

#[test]
fn connector_and_client_loopback_wire_contract_handles_accept_conflict_and_auth_reject() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_srv = Arc::clone(&calls);

    let server = std::thread::spawn(move || {
        for _ in 0..3 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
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
                }
            }
            let req = String::from_utf8_lossy(&raw);
            assert!(
                req.contains("POST /api/v1/nodes/node-wire11223344/snapshot HTTP/1.1"),
                "unexpected request line: {req}"
            );
            assert!(req.contains("Authorization: Bearer rmn_"));
            let idx = calls_srv.fetch_add(1, Ordering::SeqCst);
            let (status, body) = match idx {
                0 => (
                    "200 OK",
                    r#"{"schema_version":1,"node_id":"node-wire11223344","session_epoch":1,"sequence":1,"received_at_unix_ms":1770000010000,"history_recorded":true}"#,
                ),
                1 => (
                    "409 Conflict",
                    r#"{"error_code":"mesh-session-superseded","message":"stale epoch"}"#,
                ),
                _ => (
                    "401 Unauthorized",
                    r#"{"error_code":"mesh-unauthorized","message":"revoked"}"#,
                ),
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });

    let client = runnermesh::MeshHttpClient::new(&format!("http://{addr}"), true).unwrap();
    let lease =
        runnermesh::CredentialLease::from_secret(format!("rmn_{}", "a".repeat(64))).unwrap();
    let agent_snap = AgentCore::new(
        StaticObserver(AgentObservation::unobserved()),
        NoopReconciler,
        MemoryConfigStore::default(),
        test_build(),
    )
    .unwrap()
    .snapshot();
    let upload = build_mesh_snapshot_upload(
        &agent_snap,
        &[],
        &[],
        "node-wire11223344",
        "salt-wire",
        Some("wire-node".to_owned()),
        1,
        1,
        1_770_000_000_000,
    );

    let accepted = client.publish_snapshot(&lease, &upload).unwrap();
    assert_eq!(accepted.sequence, 1);
    assert_eq!(accepted.received_at_unix_ms, 1_770_000_010_000);

    let conflict = client.publish_snapshot(&lease, &upload).unwrap_err();
    assert!(matches!(
        conflict,
        runnermesh::MeshClientError::HttpStatus { status: 409, .. }
    ));

    let unauth = client.publish_snapshot(&lease, &upload).unwrap_err();
    assert!(matches!(
        unauth,
        runnermesh::MeshClientError::HttpStatus { status: 401, .. }
    ));

    let _ = server.join();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn connector_preserves_monotonic_sequence_and_honors_heartbeat_on_steady_state() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen_sequences: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
    let seq_srv = Arc::clone(&seen_sequences);

    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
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
                }
            }
            let h_end = header_end.unwrap_or(raw.len());
            let parsed: serde_json::Value =
                serde_json::from_slice(&raw[h_end..]).unwrap_or_default();
            let seq = parsed["sequence"].as_u64().unwrap_or(0);
            seq_srv.lock().unwrap().push(seq);
            let body = format!(
                r#"{{"schema_version":1,"node_id":"node-b1m100001111","session_epoch":1,"sequence":{seq},"received_at_unix_ms":1770000020000,"history_recorded":true}}"#
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });

    let cfg = MeshConnectorConfig {
        enabled: true,
        hub_url: Some(format!("http://{addr}")),
        node_id: Some("node-b1m100001111".to_owned()),
        node_salt: Some("salt-b1".to_owned()),
        display_alias: Some("b1-node".to_owned()),
        credential_key: Some("synthetic-b1".to_owned()),
        session_epoch: 1,
        heartbeat_interval_secs: 60,
        allow_insecure_loopback: true,
        remote_control_enabled: false,
        ..MeshConnectorConfig::default()
    };
    let tok: Arc<dyn runnermesh::MeshTokenSource> = Arc::new(SyntheticMeshTokenSource::new(
        format!("rmn_{}", "b".repeat(64)),
    ));
    let agent_snap = AgentCore::new(
        StaticObserver(AgentObservation::unobserved()),
        NoopReconciler,
        MemoryConfigStore::default(),
        test_build(),
    )
    .unwrap()
    .snapshot();
    let upload1 = build_mesh_snapshot_upload(
        &agent_snap,
        &[],
        &[],
        "node-b1m100001111",
        "salt-b1",
        Some("b1-node".to_owned()),
        1,
        1,
        1_770_000_000_000,
    );

    let conn1 = runnermesh::BackgroundMeshConnector::spawn(cfg.clone(), Arc::clone(&tok)).unwrap();
    conn1.submit_snapshot(upload1.clone(), false);

    // Wait for initial publish.
    for _ in 0..40 {
        if conn1.status().last_published_sequence > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let first_seq = conn1.status().last_published_sequence;
    assert!(
        first_seq > 1,
        "initial sequence must be monotonically seeded"
    );

    // M1: submitting identical semantic snapshots with urgent=false MUST NOT trigger extra publishes inside 60s heartbeat!
    let mut upload_same = upload1.clone();
    upload_same.observed_at_unix_ms += 1_000;
    conn1.submit_snapshot(upload_same, false);
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(
        seen_sequences.lock().unwrap().len(),
        1,
        "steady-state identical snapshot must honor heartbeat_interval_secs"
    );

    // B1: replacing connector with next_sequence_floor() (simulating SetMeshConfig/restart) strictly increases sequence!
    let floor = conn1.next_sequence_floor();
    drop(conn1);
    let conn2 =
        runnermesh::BackgroundMeshConnector::spawn_with_initial_sequence(cfg, tok, floor).unwrap();
    conn2.submit_snapshot(upload1, false);
    for _ in 0..40 {
        if conn2.status().last_published_sequence > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let second_seq = conn2.status().last_published_sequence;
    assert!(
        second_seq > first_seq,
        "reconfigured/restarted connector sequence ({second_seq}) must exceed previous ({first_seq})"
    );
    drop(conn2);
    let _ = server.join();
}

#[test]
fn first_use_onboarding_enrollment_viewer_import_and_fail_closed_cleanup() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Reject plaintext secret CLI flags across all onboarding subcommands.
    for flag in ["--token", "--bootstrap-token", "--viewer-token", "--secret"] {
        let bad = vec![
            "mesh".to_owned(),
            "register".to_owned(),
            "--hub-url".to_owned(),
            "https://hub.example".to_owned(),
            flag.to_owned(),
            format!("rmb_{}", "a".repeat(64)),
        ];
        assert!(parse_cli(&bad).is_err(), "CLI must reject {flag}");
    }

    // Spawn a minimal synthetic loopback Hub server supporting register, version, and nodes list.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let reg_calls = Arc::new(AtomicUsize::new(0));
    let reg_calls_srv = Arc::clone(&reg_calls);
    let issued_node_token = format!("rmn_{}", "c".repeat(64));
    let issued_viewer_token = format!("rmv_{}", "d".repeat(64));
    let nt_srv = issued_node_token.clone();
    let vt_srv = issued_viewer_token.clone();

    let server = std::thread::spawn(move || {
        // Expect: 3x (register + version) + 1x (viewer version + viewer list_nodes) = 8 requests
        for _ in 0..8 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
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
            let req = String::from_utf8_lossy(&raw);
            let (status, body) = if req.starts_with("POST /api/v1/nodes/register ") {
                let epoch = reg_calls_srv.fetch_add(1, Ordering::SeqCst) as u64 + 1;
                (
                    "200 OK",
                    format!(
                        r#"{{"schema_version":1,"node_id":"node-onboard000001","session_epoch":{epoch},"node_token":"{nt_srv}","heartbeat_interval_secs":30}}"#
                    ),
                )
            } else if req.starts_with("GET /api/v1/version ") {
                assert!(
                    req.contains(&format!("Authorization: Bearer {nt_srv}"))
                        || req.contains(&format!("Authorization: Bearer {vt_srv}"))
                );
                (
                    "200 OK",
                    r#"{"version":"0.4.0-rc.2","commit":"1111111111111111111111111111111111111111","protocol_schema_version":1}"#
                        .to_owned(),
                )
            } else if req.starts_with("GET /api/v1/nodes?") {
                assert!(req.contains(&format!("Authorization: Bearer {vt_srv}")));
                (
                    "200 OK",
                    r#"{"schema_version":1,"server_time_unix_ms":1780000000000,"summary":{"total_nodes":1,"online_nodes":1,"stale_nodes":0,"offline_nodes":0,"unknown_nodes":0,"fresh_total_runners":0,"fresh_admitted_idle_runners":0,"fresh_busy_runners":0,"fresh_unknown_runners":0,"fresh_online_logical_cpus":8},"nodes":[],"total":1,"limit":1,"offset":0}"#
                        .to_owned(),
                )
            } else {
                ("404 Not Found", r#"{"error":"not-found"}"#.to_owned())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    });

    let hub_url = format!("http://{addr}");
    let boot_lease =
        runnermesh::CredentialLease::from_secret(format!("rmb_{}", "e".repeat(64))).unwrap();
    let viewer_lease = runnermesh::CredentialLease::from_secret(issued_viewer_token).unwrap();

    // 1. Wrong role tokens MUST be rejected before touching network or vault.
    let bad_req = runnermesh::NodeEnrollmentRequest {
        hub_url: hub_url.clone(),
        node_id: "node-onboard000001".to_owned(),
        node_salt: "salt-onboard-123456".to_owned(),
        display_alias: Some("dev-box".to_owned()),
        credential_key: "runnermesh-mesh-node-onboard000001".to_owned(),
        agent_version: "0.4.0-rc.2".to_owned(),
        allow_insecure_loopback: true,
    };
    let mem_store = runnermesh::InMemoryMeshCredentialStore::default();
    let wrong_role = runnermesh::enroll_node(&bad_req, &viewer_lease, &mem_store, |_| Ok(()));
    assert!(matches!(
        wrong_role,
        Err(runnermesh::MeshOnboardingError::WrongTokenScope(_))
    ));
    let wrong_viewer = runnermesh::import_viewer_credential(
        &hub_url,
        runnermesh::DEFAULT_MESH_VIEWER_CREDENTIAL_KEY,
        true,
        &boot_lease,
        &mem_store,
        |_| Ok(()),
    );
    assert!(matches!(
        wrong_viewer,
        Err(runnermesh::MeshOnboardingError::WrongTokenScope(_))
    ));

    // 2. First-time node enrollment succeeds, saves owned key, keeps enabled=false, persists via AgentCore.
    let mut core = AgentCore::new(
        StaticObserver(AgentObservation::unobserved()),
        NoopReconciler,
        MemoryConfigStore::default(),
        test_build(),
    )
    .unwrap();
    let receipt = runnermesh::enroll_node(&bad_req, &boot_lease, &mem_store, |cfg| {
        match core.handle_command(AgentCommand::SetMeshConfig { config: cfg }) {
            Ok(AgentResponse::Accepted { .. }) => Ok(()),
            other => Err(format!("unexpected: {other:?}")),
        }
    })
    .unwrap();
    assert!(
        !receipt.enabled,
        "enrollment MUST NOT auto-enable publishing"
    );
    assert_eq!(receipt.session_epoch, 1);
    assert!(mem_store.contains_key(&bad_req.credential_key));
    assert!(!core.snapshot().mesh_config.enabled);
    assert_eq!(core.snapshot().mesh_config.session_epoch, 1);

    // 3. Vault write failure after server consumption fails closed with explicit revoke-node guidance.
    let failing_vault = runnermesh::InMemoryMeshCredentialStore::with_write_failure();
    let vault_err =
        runnermesh::enroll_node(&bad_req, &boot_lease, &failing_vault, |_| Ok(())).unwrap_err();
    assert!(matches!(
        vault_err,
        runnermesh::MeshOnboardingError::VaultWriteFailedAfterConsume {
            session_epoch: 2,
            ..
        }
    ));
    assert!(vault_err.to_string().contains("revoke-node"));

    // 4. Config persist failure after vault write cleans up ONLY the owned newly written vault entry.
    let cleanup_store = runnermesh::InMemoryMeshCredentialStore::default();
    let cfg_err = runnermesh::enroll_node(&bad_req, &boot_lease, &cleanup_store, |_| {
        Err("simulated-ipc-failure".to_owned())
    })
    .unwrap_err();
    assert!(matches!(
        cfg_err,
        runnermesh::MeshOnboardingError::ConfigPersistFailedAfterConsume {
            session_epoch: 3,
            vault_cleaned: true,
            ..
        }
    ));
    assert_eq!(
        cleanup_store.entry_count(),
        0,
        "owned vault entry must be deleted on config failure"
    );

    // 5. Independent viewer import verifies version + list_nodes and persists non-secret mesh-viewer.json.
    let tmp_viewer_path = std::env::temp_dir().join(format!(
        "runnermesh-viewer-test-{}-{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let v_receipt = runnermesh::import_viewer_credential(
        &hub_url,
        runnermesh::DEFAULT_MESH_VIEWER_CREDENTIAL_KEY,
        true,
        &viewer_lease,
        &mem_store,
        |cfg| runnermesh::save_viewer_config_file(&tmp_viewer_path, cfg),
    )
    .unwrap();
    assert_eq!(v_receipt.total_nodes, 1);
    let loaded = runnermesh::load_viewer_config_file(&tmp_viewer_path).unwrap();
    assert_eq!(
        loaded.credential_key,
        runnermesh::DEFAULT_MESH_VIEWER_CREDENTIAL_KEY
    );
    let raw_file = std::fs::read_to_string(&tmp_viewer_path).unwrap();
    assert!(
        !raw_file.contains("rmv_"),
        "mesh-viewer.json must never contain raw token"
    );
    runnermesh::clear_viewer_config_file(&tmp_viewer_path).unwrap();

    let _ = server.join();
    assert_eq!(reg_calls.load(Ordering::SeqCst), 3);
}

#[cfg(windows)]
#[test]
fn windows_generic_credential_store_synthetic_sandbox_roundtrip_and_cleanup() {
    use runnermesh::{
        MeshCredentialStore, MeshTokenSource, WindowsMeshCredentialStore, WindowsMeshTokenSource,
    };

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let sandbox_key = format!(
        "runnermesh-mesh-test-sandbox-{}-{nonce}",
        std::process::id()
    );
    struct CleanupGuard(String);
    impl Drop for CleanupGuard {
        fn drop(&mut self) {
            let _ = WindowsMeshCredentialStore.delete_secret(&self.0);
        }
    }
    let _guard = CleanupGuard(sandbox_key.clone());

    let synthetic = format!("rmv_{}", "9".repeat(64));
    let lease = runnermesh::CredentialLease::from_secret(synthetic.clone()).unwrap();
    WindowsMeshCredentialStore
        .write_secret(&sandbox_key, &lease)
        .expect("writing owned sandbox key to Windows Credential Manager must succeed");

    let resolved = WindowsMeshTokenSource
        .resolve_token(&sandbox_key)
        .expect("reading back owned sandbox key must succeed with ASCII/UTF-16LE decoder");
    assert_eq!(resolved.expose_for_transport(), synthetic.as_bytes());

    let deleted = WindowsMeshCredentialStore
        .delete_secret(&sandbox_key)
        .expect("deleting owned sandbox key must succeed");
    assert!(deleted);

    let missing = WindowsMeshTokenSource.resolve_token(&sandbox_key);
    assert!(
        missing.is_err(),
        "deleted sandbox key must no longer resolve"
    );
}
