//! Integration tests for v0.4-B Mesh Remote Management:
//! - End-to-end loopback outbound polling -> AgentCore::observe_decide_reconcile() -> receipt submission -> urgent snapshot upload
//! - Manager credential (`rmm_`) onboarding & strict scope separation from viewer (`rmv_`) / bootstrap (`rmb_`) tokens
//! - Local consent default OFF & fail-closed behavior on legacy config migration.

use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use runnermesh::{
    import_manager_credential, AdmissionControlSnapshot, AdmissionDecision, AgentCommand,
    AgentCore, AgentObservation, AgentObserver, AgentReconciler, AgentResponse, BuildProvenance,
    CredentialLease, DesiredAdmissionState, HardSafetyState, InMemoryMeshCredentialStore,
    MemoryConfigStore, MeshConnectorConfig, MeshOnboardingError, SyntheticMeshTokenSource,
    UserMode, DEFAULT_MESH_MANAGER_CREDENTIAL_KEY,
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
        version: "0.4.0-rc.3".to_owned(),
        commit: "c".repeat(40),
        channel: "rc".to_owned(),
        target: "x86_64-pc-windows-msvc".to_owned(),
    }
}

#[test]
fn v04b_outbound_loopback_command_poll_execute_and_receipt_submission() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let receipts_seen: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let snapshots_seen: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let receipts_srv = Arc::clone(&receipts_seen);
    let snaps_srv = Arc::clone(&snapshots_seen);

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let expires_ms = now_ms + 120_000;
    let node_id = "node-v04b112233445566";
    let cmd_delivered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cmd_delivered_srv = Arc::clone(&cmd_delivered);

    let server = std::thread::spawn(move || {
        let _ = listener.set_nonblocking(false);
        for _ in 0..16 {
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
            let h_end = header_end.unwrap_or(raw.len());
            let head = String::from_utf8_lossy(&raw[..h_end]);
            let body_bytes = &raw[h_end..];
            let (status, resp_body) = if head
                .starts_with(&format!("POST /api/v1/nodes/{node_id}/snapshot "))
            {
                let parsed: serde_json::Value =
                    serde_json::from_slice(body_bytes).unwrap_or_default();
                let seq = parsed["sequence"].as_u64().unwrap_or(1);
                snaps_srv.lock().unwrap().push(parsed);
                (
                    "200 OK",
                    format!(
                        r#"{{"schema_version":1,"node_id":"{node_id}","session_epoch":1,"sequence":{seq},"received_at_unix_ms":{now_ms},"history_recorded":true}}"#
                    ),
                )
            } else if head.starts_with(&format!("GET /api/v1/nodes/{node_id}/commands/pending ")) {
                let cmds = if !cmd_delivered_srv.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    format!(
                        r#"[{{"command_id":"cmd-0123456789abcdef","target_node_id":"{node_id}","issued_by_token_id":"mt-test","idempotency_key":null,"kind":{{"action":"set-mode","mode":"work"}},"expected_policy_revision":null,"status":"PENDING","issued_at_unix_ms":{now_ms},"expires_at_unix_ms":{expires_ms},"acknowledged_at_unix_ms":null,"completed_at_unix_ms":null,"result_reason_code":null,"observed_policy_revision":null,"observed_user_mode":null,"observed_allow_new_work":null}}]"#
                    )
                } else {
                    "[]".to_owned()
                };
                (
                    "200 OK",
                    format!(
                        r#"{{"schema_version":1,"node_id":"{node_id}","server_time_unix_ms":{now_ms},"commands":{cmds}}}"#
                    ),
                )
            } else if head.starts_with(&format!("POST /api/v1/nodes/{node_id}/receipts ")) {
                let parsed: serde_json::Value =
                    serde_json::from_slice(body_bytes).unwrap_or_default();
                receipts_srv.lock().unwrap().push(parsed);
                (
                    "200 OK",
                    format!(
                        r#"{{"command_id":"cmd-0123456789abcdef","target_node_id":"{node_id}","issued_by_token_id":"mt-test","idempotency_key":null,"kind":{{"action":"set-mode","mode":"work"}},"expected_policy_revision":null,"status":"APPLIED","issued_at_unix_ms":{now_ms},"expires_at_unix_ms":{expires_ms},"acknowledged_at_unix_ms":{now_ms},"completed_at_unix_ms":{now_ms},"result_reason_code":"remote-mode-applied","observed_policy_revision":3,"observed_user_mode":"work","observed_allow_new_work":false}}"#
                    ),
                )
            } else {
                ("404 Not Found", r#"{"error_code":"not-found"}"#.to_owned())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Both);

            if !receipts_srv.lock().unwrap().is_empty()
                && snaps_srv
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|s| s["policy"]["user_mode"] == "work")
            {
                break;
            }
        }
    });

    let mut obs = AgentObservation::unobserved();
    obs.hard_safety = HardSafetyState::Clear;
    let mut core = AgentCore::new(
        StaticObserver(obs),
        NoopReconciler,
        MemoryConfigStore::default(),
        test_build(),
    )
    .unwrap()
    .with_mesh_token_source(Arc::new(SyntheticMeshTokenSource::new(format!(
        "rmn_{}",
        "7".repeat(64)
    ))));

    let cfg = MeshConnectorConfig {
        enabled: true,
        hub_url: Some(format!("http://{addr}")),
        node_id: Some(node_id.to_owned()),
        node_salt: Some("salt-v04b-test".to_owned()),
        display_alias: Some("v04b-node".to_owned()),
        credential_key: Some("runnermesh-mesh-v04b".to_owned()),
        session_epoch: 1,
        heartbeat_interval_secs: 60,
        allow_insecure_loopback: true,
        remote_control_enabled: true,
        ..MeshConnectorConfig::default()
    };
    let resp = core
        .handle_command(AgentCommand::SetMeshConfig { config: cfg })
        .unwrap();
    assert!(matches!(resp, AgentResponse::Accepted { .. }));

    // Pump observe_decide_reconcile() briefly until background poll delivers the command,
    // AgentCore applies `work` mode, submits receipt, and uploads updated snapshot.
    for _ in 0..80 {
        let _ = core.observe_decide_reconcile().unwrap();
        if core.config().user_mode == UserMode::Work
            && !receipts_seen.lock().unwrap().is_empty()
            && snapshots_seen
                .lock()
                .unwrap()
                .iter()
                .any(|s| s["policy"]["user_mode"] == "work")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    assert_eq!(core.config().user_mode, UserMode::Work);
    let receipts = receipts_seen.lock().unwrap();
    assert_eq!(receipts.len(), 1, "expected exactly 1 receipt POST");
    assert_eq!(receipts[0]["command_id"], "cmd-0123456789abcdef");
    assert_eq!(receipts[0]["status"], "APPLIED");
    assert_eq!(receipts[0]["observed_user_mode"], "work");
    assert!(
        snapshots_seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| s["policy"]["user_mode"] == "work"
                && s["policy"]["remote_control_enabled"] == true),
        "Hub must observe urgent updated snapshot reflecting remote command outcome"
    );

    drop(core);
    let _ = server.join();
}

#[test]
fn manager_credential_import_rejects_viewer_and_bootstrap_tokens() {
    let store = InMemoryMeshCredentialStore::default();
    let viewer = CredentialLease::from_secret(format!("rmv_{}", "a".repeat(64))).unwrap();
    let bootstrap = CredentialLease::from_secret(format!("rmb_{}", "b".repeat(64))).unwrap();

    assert!(matches!(
        import_manager_credential(
            "https://hub.example.test",
            DEFAULT_MESH_MANAGER_CREDENTIAL_KEY,
            false,
            &viewer,
            &store,
            |_, _, _| Ok(()),
        ),
        Err(MeshOnboardingError::WrongTokenScope(_))
    ));
    assert!(matches!(
        import_manager_credential(
            "https://hub.example.test",
            DEFAULT_MESH_MANAGER_CREDENTIAL_KEY,
            false,
            &bootstrap,
            &store,
            |_, _, _| Ok(()),
        ),
        Err(MeshOnboardingError::WrongTokenScope(_))
    ));
    assert_eq!(store.entry_count(), 0);
}
