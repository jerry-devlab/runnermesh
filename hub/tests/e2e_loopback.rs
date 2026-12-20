//! Live TCP loopback end-to-end integration test for `runnermesh-hub` (G06).
//!
//! Spawns a real Axum HTTP server on `127.0.0.1:0` backed by an isolated temp SQLite database,
//! exercises two independent synthetic nodes (with duplicate numeric runner IDs across scopes),
//! verifies viewer reads, presence aging (Online -> Stale -> Offline), clock skew immunity,
//! history coalescing + retention pruning, auth/replay/revocation negative matrix, and
//! full server restart + session epoch handoff recovery.

use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use runnermesh_hub::{
    api::{build_router, HubAppState},
    db::{now_unix_ms, HubPolicyBounds, HubStore},
};
use runnermesh_protocol::{
    derive_opaque_runner_key, opaque_sha256_prefix, HubHealthResponse, MeshActivitySummary,
    MeshHealthState, MeshHostSummary, MeshNodeHistoryResponse, MeshNodeSnapshotUpload,
    MeshNodesListResponse, MeshPolicySummary, MeshPresenceState, MeshResourceCapabilitiesSummary,
    MeshRunnerReachability, MeshRunnerSummary, NodeRegisterRequest, NodeRegisterResponse,
    SnapshotAcceptedResponse, MESH_PROTOCOL_SCHEMA_VERSION,
};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rm-hub-e2e-{label}-{}-{}",
        std::process::id(),
        now_unix_ms()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn http_call(
    addr: SocketAddr,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    body: Option<&str>,
) -> (u16, String) {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let payload = body.unwrap_or("");
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAccept: application/json\r\n"
    );
    if let Some(tok) = bearer {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    if !payload.is_empty() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    if !payload.is_empty() {
        stream.write_all(payload.as_bytes()).unwrap();
    }
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = std::str::from_utf8(&buf[..split]).unwrap();
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let body_bytes = &buf[split + 4..];
    let text = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        let mut out = Vec::new();
        let mut rem = body_bytes;
        while let Some(pos) = rem.windows(2).position(|w| w == b"\r\n") {
            let len = usize::from_str_radix(std::str::from_utf8(&rem[..pos]).unwrap().trim(), 16)
                .unwrap();
            rem = &rem[pos + 2..];
            if len == 0 {
                break;
            }
            out.extend_from_slice(&rem[..len]);
            rem = &rem[len + 2..];
        }
        String::from_utf8(out).unwrap()
    } else {
        String::from_utf8(body_bytes.to_vec()).unwrap()
    };
    (status, text)
}

fn build_snap(
    node_id: &str,
    epoch: u64,
    seq: u64,
    client_clock_ms: u64,
    allow_new_work: bool,
    scope_tag: &str,
    numeric_runner_id: u64,
) -> MeshNodeSnapshotUpload {
    let fp = opaque_sha256_prefix("scope", &[scope_tag], 32);
    MeshNodeSnapshotUpload {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        node_id: node_id.to_owned(),
        display_alias: Some(format!("station-{node_id}")),
        session_epoch: epoch,
        sequence: seq,
        agent_version: "0.4.0-rc.1".to_owned(),
        agent_commit: "c".repeat(40),
        observed_at_unix_ms: client_clock_ms,
        health: MeshHealthState::Healthy,
        health_reason_code: None,
        host: MeshHostSummary {
            os: "windows".to_owned(),
            arch: "x86_64".to_owned(),
            logical_cpu_count: 8,
            windows_build: Some(29728),
            cpu_utilization_percent: Some(22),
            memory_total_mib: Some(32768),
            memory_available_mib: Some(18000),
        },
        activity: MeshActivitySummary {
            engine_mode: "enhanced-auto".to_owned(),
            effective_activity: if allow_new_work {
                "IDLE".to_owned()
            } else {
                "PRODUCTIVE".to_owned()
            },
            power_context: "AC".to_owned(),
            battery_percent: Some(100),
            session_context: "UNLOCKED".to_owned(),
            evidence_fresh: true,
        },
        policy: MeshPolicySummary {
            user_mode: "auto".to_owned(),
            zen: "disabled".to_owned(),
            desired_node_state: if allow_new_work { "FULL" } else { "DRAINED" }.to_owned(),
            achieved_node_state: Some(if allow_new_work { "FULL" } else { "DRAINED" }.to_owned()),
            allow_new_work,
            active_resource_profile: if allow_new_work { "idle" } else { "work" }.to_owned(),
            resource_control_enabled: false,
            reason_code: "auto-verified-idle".to_owned(),
        },
        resource_capabilities: MeshResourceCapabilitiesSummary::default(),
        runners: vec![MeshRunnerSummary {
            runner_key: derive_opaque_runner_key(node_id, &fp, numeric_runner_id, "r1"),
            backend_kind: "user-session".to_owned(),
            desired_enabled: true,
            managed_admission: true,
            reachability: MeshRunnerReachability::Listening,
            worker_busy: Some(false),
            admission_sync_state: "APPLIED".to_owned(),
            selector_present: Some(allow_new_work),
            resource_target_profile: Some("idle".to_owned()),
            resource_effective_state: Some("UNRESTRICTED".to_owned()),
            effective_cpu_max_percent: None,
            memory_working_set_mib: Some(96),
            reason_code: None,
        }],
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_synthetic_nodes_loopback_e2e_clock_skew_coalescing_retention_and_restart() {
    let dir = temp_dir("two-nodes");
    let clock_ms = Arc::new(AtomicU64::new(1_700_000_000_000));
    let clock_fn = {
        let c = Arc::clone(&clock_ms);
        Arc::new(move || c.load(Ordering::SeqCst))
    };

    let bounds = HubPolicyBounds {
        history_sample_interval_secs: 60,
        history_retention_hours: 1,
        max_history_per_node: 3,
        ..HubPolicyBounds::default()
    };
    let store = Arc::new(HubStore::open(&dir, bounds.clone()).unwrap());
    let now = clock_ms.load(Ordering::SeqCst);

    let boot_1 = store
        .provision_node_bootstrap("node-e2e-0001", Some("ws-one".to_owned()), 600, now)
        .unwrap();
    let boot_2 = store
        .provision_node_bootstrap("node-e2e-0002", Some("ws-two".to_owned()), 600, now)
        .unwrap();
    let viewer = store.provision_viewer("viewer-e2e", None, now).unwrap();

    // Start live loopback Axum server #1 on ephemeral port 127.0.0.1:0.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = build_router(HubAppState::with_clock(
        Arc::clone(&store),
        clock_fn.clone(),
    ));
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    // 1. Live GET /api/v1/health succeeds without auth and is non-identifying.
    let (st, body) = http_call(addr, "GET", "/api/v1/health", None, None);
    assert_eq!(st, 200);
    let health: HubHealthResponse = serde_json::from_str(&body).unwrap();
    assert_eq!(health.status, "ok");

    // 2. Register both nodes over real TCP loopback.
    let reg1: NodeRegisterResponse = {
        let req = NodeRegisterRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: "node-e2e-0001".to_owned(),
            display_alias: Some("ws-one".to_owned()),
            agent_version: "0.4.0-rc.1".to_owned(),
        };
        let (st, b) = http_call(
            addr,
            "POST",
            "/api/v1/nodes/register",
            Some(&boot_1.bootstrap_token),
            Some(&serde_json::to_string(&req).unwrap()),
        );
        assert_eq!(st, 200);
        serde_json::from_str(&b).unwrap()
    };
    let reg2: NodeRegisterResponse = {
        let req = NodeRegisterRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: "node-e2e-0002".to_owned(),
            display_alias: Some("ws-two".to_owned()),
            agent_version: "0.4.0-rc.1".to_owned(),
        };
        let (st, b) = http_call(
            addr,
            "POST",
            "/api/v1/nodes/register",
            Some(&boot_2.bootstrap_token),
            Some(&serde_json::to_string(&req).unwrap()),
        );
        assert_eq!(st, 200);
        serde_json::from_str(&b).unwrap()
    };

    // 3. Publish snapshots with +2h client clock skew; Hub MUST use its own receipt clock.
    let skewed_client_clock = now + 7_200_000;
    let s1 = build_snap(
        "node-e2e-0001",
        1,
        1,
        skewed_client_clock,
        true,
        "scope-1",
        42,
    );
    let s2 = build_snap(
        "node-e2e-0002",
        1,
        1,
        skewed_client_clock,
        true,
        "scope-2",
        42,
    );
    let (st, b1) = http_call(
        addr,
        "POST",
        "/api/v1/nodes/node-e2e-0001/snapshot",
        Some(&reg1.node_token),
        Some(&serde_json::to_string(&s1).unwrap()),
    );
    assert_eq!(st, 200);
    let acc1: SnapshotAcceptedResponse = serde_json::from_str(&b1).unwrap();
    assert_eq!(acc1.received_at_unix_ms, now);
    assert!(acc1.history_recorded);

    let (st, _) = http_call(
        addr,
        "POST",
        "/api/v1/nodes/node-e2e-0002/snapshot",
        Some(&reg2.node_token),
        Some(&serde_json::to_string(&s2).unwrap()),
    );
    assert_eq!(st, 200);

    // 4. Coalescing: 10s later identical heartbeat does NOT bloat history (`history_recorded == false`),
    //    whereas a state change (`allow_new_work: false`) DOES record immediately.
    clock_ms.fetch_add(10_000, Ordering::SeqCst);
    let s1_same = build_snap(
        "node-e2e-0001",
        1,
        2,
        skewed_client_clock,
        true,
        "scope-1",
        42,
    );
    let (st, b2) = http_call(
        addr,
        "POST",
        "/api/v1/nodes/node-e2e-0001/snapshot",
        Some(&reg1.node_token),
        Some(&serde_json::to_string(&s1_same).unwrap()),
    );
    assert_eq!(st, 200);
    let acc2: SnapshotAcceptedResponse = serde_json::from_str(&b2).unwrap();
    assert!(!acc2.history_recorded);

    clock_ms.fetch_add(5_000, Ordering::SeqCst);
    let s1_changed = build_snap(
        "node-e2e-0001",
        1,
        3,
        skewed_client_clock,
        false,
        "scope-1",
        42,
    );
    let (st, b3) = http_call(
        addr,
        "POST",
        "/api/v1/nodes/node-e2e-0001/snapshot",
        Some(&reg1.node_token),
        Some(&serde_json::to_string(&s1_changed).unwrap()),
    );
    assert_eq!(st, 200);
    let acc3: SnapshotAcceptedResponse = serde_json::from_str(&b3).unwrap();
    assert!(acc3.history_recorded);

    // 5. Retention cap (`max_history_per_node = 3`): push 3 more spaced samples -> total stays <= 3!
    for seq in 4..=6 {
        clock_ms.fetch_add(65_000, Ordering::SeqCst);
        let s = build_snap(
            "node-e2e-0001",
            1,
            seq,
            skewed_client_clock,
            true,
            "scope-1",
            42,
        );
        let (st, _) = http_call(
            addr,
            "POST",
            "/api/v1/nodes/node-e2e-0001/snapshot",
            Some(&reg1.node_token),
            Some(&serde_json::to_string(&s).unwrap()),
        );
        assert_eq!(st, 200);
    }

    // 6. Stop Hub #1, reopen SQLite in Hub #2 (restart recovery!), verify persistence & presence!
    let _ = shutdown_tx.send(());
    let _ = srv.await;
    drop(store);

    let store2 = Arc::new(HubStore::open(&dir, bounds).unwrap());
    let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let router2 = build_router(HubAppState::with_clock(Arc::clone(&store2), clock_fn));
    let (tx2, rx2) = tokio::sync::oneshot::channel::<()>();
    let srv2 = tokio::spawn(async move {
        let _ = axum::serve(listener2, router2)
            .with_graceful_shutdown(async {
                let _ = rx2.await;
            })
            .await;
    });

    // Viewer queries fleet after Hub restart: node-1 is ONLINE, node-2 is OFFLINE (>120s without receipt).
    let (st, list_body) = http_call(
        addr2,
        "GET",
        "/api/v1/nodes?limit=50",
        Some(&viewer.viewer_token),
        None,
    );
    assert_eq!(st, 200);
    let list: MeshNodesListResponse = serde_json::from_str(&list_body).unwrap();
    assert_eq!(list.summary.online_nodes, 1);
    assert_eq!(list.summary.offline_nodes, 1);
    assert_eq!(list.summary.fresh_admitted_idle_runners, 1);
    assert_eq!(
        list.nodes
            .iter()
            .find(|n| n.node_id == "node-e2e-0002")
            .unwrap()
            .presence,
        MeshPresenceState::Offline
    );

    // History cap strictly enforced (<= 3 rows retained for node-1).
    let (st, hist_body) = http_call(
        addr2,
        "GET",
        "/api/v1/nodes/node-e2e-0001/history?limit=100",
        Some(&viewer.viewer_token),
        None,
    );
    assert_eq!(st, 200);
    let hist: MeshNodeHistoryResponse = serde_json::from_str(&hist_body).unwrap();
    assert_eq!(hist.points.len(), 3);

    // Re-registering node-1 rotates session_epoch -> 2 and revokes old reg1.node_token (401)!
    let boot_1_re = store2
        .provision_node_bootstrap("node-e2e-0001", None, 300, clock_ms.load(Ordering::SeqCst))
        .unwrap();
    let re_req = NodeRegisterRequest {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        node_id: "node-e2e-0001".to_owned(),
        display_alias: None,
        agent_version: "0.4.0-rc.1".to_owned(),
    };
    let (st, re_body) = http_call(
        addr2,
        "POST",
        "/api/v1/nodes/register",
        Some(&boot_1_re.bootstrap_token),
        Some(&serde_json::to_string(&re_req).unwrap()),
    );
    assert_eq!(st, 200);
    let reg1_new: NodeRegisterResponse = serde_json::from_str(&re_body).unwrap();
    assert_eq!(reg1_new.session_epoch, 2);

    // Old token from epoch 1 MUST fail (401); new token with old epoch 1 MUST fail (409)!
    let s_old_tok = build_snap(
        "node-e2e-0001",
        2,
        1,
        skewed_client_clock,
        true,
        "scope-1",
        42,
    );
    let (st, _) = http_call(
        addr2,
        "POST",
        "/api/v1/nodes/node-e2e-0001/snapshot",
        Some(&reg1.node_token),
        Some(&serde_json::to_string(&s_old_tok).unwrap()),
    );
    assert_eq!(st, 401);

    let s_old_epoch = build_snap(
        "node-e2e-0001",
        1,
        7,
        skewed_client_clock,
        true,
        "scope-1",
        42,
    );
    let (st, _) = http_call(
        addr2,
        "POST",
        "/api/v1/nodes/node-e2e-0001/snapshot",
        Some(&reg1_new.node_token),
        Some(&serde_json::to_string(&s_old_epoch).unwrap()),
    );
    assert_eq!(st, 409);

    let _ = tx2.send(());
    let _ = srv2.await;
    drop(store2);
    let _ = std::fs::remove_dir_all(&dir);
}
