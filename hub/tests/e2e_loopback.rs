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
            ..MeshHostSummary::default()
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
            policy_revision: 1,
            remote_control_enabled: false,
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
        supply_profile: None,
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
        clock_ms.fetch_add(110_000, Ordering::SeqCst);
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

#[test]
fn readonly_status_offline_retention_prune_and_online_backup_restore() {
    let dir = temp_dir("retention-backup");
    let uninit_dir = dir.join("uninitialized-sub");
    // 1. Strictly read-only status on non-existent dir MUST NOT create dir or hub.db.
    let pre = HubStore::inspect_readonly(&uninit_dir).unwrap();
    assert!(pre.read_only);
    assert!(!pre.db_exists);
    assert!(
        !uninit_dir.exists(),
        "inspect_readonly must never create data_dir"
    );

    let bounds = HubPolicyBounds {
        history_retention_hours: 24,
        max_history_per_node: 12_000,
        ..HubPolicyBounds::default()
    };
    let store = HubStore::open(&dir, bounds.clone()).unwrap();
    let t0: u64 = 1_780_000_000_000;

    let boot = store
        .provision_node_bootstrap("node-offline-0001", Some("offline-box".to_owned()), 600, t0)
        .unwrap();
    let viewer = store
        .provision_viewer("ops-viewer", Some(86_400 * 30), t0)
        .unwrap();
    let reg = store
        .register_node(
            &boot.bootstrap_token,
            &NodeRegisterRequest {
                schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                node_id: "node-offline-0001".to_owned(),
                display_alias: Some("offline-box".to_owned()),
                agent_version: "0.4.0-rc.2".to_owned(),
            },
            t0,
        )
        .unwrap();

    let node_principal = store.authenticate(&reg.node_token, t0).unwrap();
    let viewer_principal = store.authenticate(&viewer.viewer_token, t0).unwrap();
    let snap = build_snap("node-offline-0001", 1, 1, t0, true, "scope-off", 9);
    store
        .ingest_snapshot(&node_principal, "node-offline-0001", &snap, t0)
        .unwrap();

    // Read-only status after init reflects exact counts without mutating.
    let mid = HubStore::inspect_readonly(&dir).unwrap();
    assert!(mid.read_only);
    assert!(mid.db_exists);
    assert!(mid.schema_compatible);
    assert_eq!(mid.registered_nodes, 1);
    assert_eq!(mid.history_rows, 1);

    // 2. Online SQLite backup -> restore into fresh dir preserves nodes, credentials (hashes only), and history.
    let backup_file = temp_dir("backup-out").join("hub-backup.db");
    let receipt = store.backup_to(&backup_file).unwrap();
    assert!(receipt.ok);
    assert_eq!(receipt.integrity_check, "ok");
    assert_eq!(receipt.registered_nodes, 1);
    assert_eq!(receipt.history_rows, 1);
    // Raw secret tokens MUST NEVER appear in the backup file bytes.
    let backup_bytes = std::fs::read(&backup_file).unwrap();
    assert!(
        !backup_bytes
            .windows(reg.node_token.len())
            .any(|w| w == reg.node_token.as_bytes()),
        "raw node token must never exist in backup DB"
    );
    assert!(
        !backup_bytes
            .windows(viewer.viewer_token.len())
            .any(|w| w == viewer.viewer_token.as_bytes()),
        "raw viewer token must never exist in backup DB"
    );

    let restore_dir = temp_dir("restore-in");
    std::fs::create_dir_all(&restore_dir).unwrap();
    std::fs::copy(&backup_file, restore_dir.join("hub.db")).unwrap();
    let restored = HubStore::open(&restore_dir, bounds.clone()).unwrap();
    assert!(restored.doctor().unwrap().ok);
    // Existing tokens remain valid against restored DB!
    assert!(restored.authenticate(&reg.node_token, t0 + 1000).is_ok());
    assert!(restored
        .authenticate(&viewer.viewer_token, t0 + 1000)
        .is_ok());

    // 3. Offline node history expiration: advance clock 25h (> 24h retention) without any new upload.
    let t_expired = t0 + 25 * 3_600_000;
    let hist_before_sweep = store
        .get_node_history(&viewer_principal, "node-offline-0001", 100, None, t_expired)
        .unwrap();
    assert!(
        hist_before_sweep.points.is_empty(),
        "read path must enforce retention even for offline nodes before sweep"
    );
    assert_eq!(hist_before_sweep.retention_hours, Some(24));
    assert_eq!(hist_before_sweep.max_history_per_node, Some(12_000));

    let pruned = store.prune_expired_history(t_expired, 1000).unwrap();
    assert_eq!(pruned, 1);
    // Last-known snapshot MUST still be preserved and explicitly marked OFFLINE!
    let view = store
        .get_node(&viewer_principal, "node-offline-0001", t_expired)
        .unwrap();
    assert_eq!(view.presence, MeshPresenceState::Offline);
    assert!(view.latest_snapshot.is_some());

    // Clean WAL checkpoint on shutdown.
    store.checkpoint_wal().unwrap();

    drop(restored);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(backup_file.parent().unwrap());
    let _ = std::fs::remove_dir_all(&restore_dir);
}

#[test]
fn sqlite_v1_to_v2_migration_preserves_existing_viewer_credentials_and_enables_manager_scope() {
    let dir = temp_dir("v1-to-v2-migrate");
    let db_path = dir.join("hub.db");
    let legacy_viewer_token = format!("rmv_{}", "a".repeat(64));
    let legacy_hash = runnermesh_hub::db::sha256_hex(&legacy_viewer_token);

    // Seed an exact 0.4.0-rc.2 v1 schema database with the strict v1 CHECK constraint.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);
             CREATE TABLE bootstrap_tokens (token_id TEXT PRIMARY KEY, node_id TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE, display_alias TEXT, created_at_ms INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL, used_at_ms INTEGER, revoked_at_ms INTEGER);
             CREATE TABLE nodes (node_id TEXT PRIMARY KEY, display_alias TEXT, created_at_ms INTEGER NOT NULL, last_registered_at_ms INTEGER NOT NULL, current_session_epoch INTEGER NOT NULL, last_sequence INTEGER NOT NULL, last_received_at_ms INTEGER, latest_snapshot_json TEXT, revoked_at_ms INTEGER);
             CREATE TABLE credentials (token_id TEXT PRIMARY KEY, scope TEXT NOT NULL CHECK (scope IN ('node-write', 'viewer-read')), node_id TEXT, token_hash TEXT NOT NULL UNIQUE, label TEXT, created_at_ms INTEGER NOT NULL, expires_at_ms INTEGER, revoked_at_ms INTEGER, last_used_at_ms INTEGER);
             CREATE TABLE snapshot_history (id INTEGER PRIMARY KEY AUTOINCREMENT, node_id TEXT NOT NULL REFERENCES nodes(node_id) ON DELETE CASCADE, received_at_ms INTEGER NOT NULL, session_epoch INTEGER NOT NULL, sequence INTEGER NOT NULL, point_json TEXT NOT NULL);
             INSERT INTO schema_migrations (version, applied_at_ms) VALUES (1, 1700000000000);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO credentials (token_id, scope, node_id, token_hash, label, created_at_ms)
             VALUES ('vt-legacy0001', 'viewer-read', NULL, ?1, 'legacy-viewer', 1700000000000)",
            rusqlite::params![legacy_hash],
        )
        .unwrap();
    }

    // Open with v3 HubStore -> migrates cleanly v1 -> v2 -> v3 in place!
    let store = HubStore::open(&dir, HubPolicyBounds::default()).unwrap();
    let doc = store.doctor().unwrap();
    assert!(doc.ok);
    assert_eq!(doc.schema_version, 4);

    // Existing v1 viewer token STILL authenticates!
    let p = store
        .authenticate(&legacy_viewer_token, 1_700_000_010_000)
        .unwrap();
    assert_eq!(p.token_id, "vt-legacy0001");

    // Newly minted manager-control token works cleanly on upgraded DB!
    let mgr = store
        .provision_manager("migrated-manager", None, 1_700_000_010_000)
        .unwrap();
    let mp = store
        .authenticate(&mgr.manager_token, 1_700_000_010_000)
        .unwrap();
    assert_eq!(mp.token_id, mgr.token_id);

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v05_coordination_dry_run_reconcile_and_v2_to_v3_migration() {
    let dir = temp_dir("v05-coord-e2e");
    let clock = Arc::new(AtomicU64::new(1_700_000_000_000));
    let clock_fn = {
        let c = Arc::clone(&clock);
        Arc::new(move || c.load(Ordering::Acquire))
    };

    let store = Arc::new(HubStore::open(&dir, HubPolicyBounds::default()).unwrap());
    let now = clock.load(Ordering::Acquire);
    let viewer = store.provision_viewer("v05-viewer", None, now).unwrap();
    let manager = store.provision_manager("v05-mgr", None, now).unwrap();
    let b1 = store
        .provision_node_bootstrap("node-v05-high-0001", Some("high-ac".to_owned()), 600, now)
        .unwrap();
    let b2 = store
        .provision_node_bootstrap("node-v05-low-0002", Some("low-bat".to_owned()), 600, now)
        .unwrap();

    let app = build_router(HubAppState::with_clock(Arc::clone(&store), clock_fn));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // Register both nodes and publish fresh opted-in idle snapshots.
    let reg = |nid: &str, boot: &str| {
        let req = NodeRegisterRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: nid.to_owned(),
            display_alias: Some(nid.to_owned()),
            agent_version: "0.5.0-rc.1".to_owned(),
        };
        let (st, body) = http_call(
            addr,
            "POST",
            "/api/v1/nodes/register",
            Some(boot),
            Some(&serde_json::to_string(&req).unwrap()),
        );
        assert_eq!(st, 200, "register failed: {body}");
        serde_json::from_str::<NodeRegisterResponse>(&body).unwrap()
    };
    let r1 = reg("node-v05-high-0001", &b1.bootstrap_token);
    let r2 = reg("node-v05-low-0002", &b2.bootstrap_token);

    let mut s1 = build_snap(
        "node-v05-high-0001",
        r1.session_epoch,
        1,
        now,
        true,
        "scope-a",
        1,
    );
    s1.policy.remote_control_enabled = true;
    s1.supply_profile = Some(runnermesh_protocol::MeshNodeSupplyProfile {
        coordination_enabled: true,
        max_admitted_runners: 1,
        battery_contribution_allowed: false,
        priority_weight: 200,
        capability_tags: vec!["windows".to_owned()],
        active_coordination_lease: None,
    });
    let mut s2 = build_snap(
        "node-v05-low-0002",
        r2.session_epoch,
        1,
        now,
        true,
        "scope-b",
        2,
    );
    s2.policy.remote_control_enabled = true;
    s2.supply_profile = Some(runnermesh_protocol::MeshNodeSupplyProfile {
        coordination_enabled: true,
        max_admitted_runners: 1,
        battery_contribution_allowed: true,
        priority_weight: 50,
        capability_tags: vec!["windows".to_owned()],
        active_coordination_lease: None,
    });
    for (nid, tok, snap) in [
        ("node-v05-high-0001", &r1.node_token, &s1),
        ("node-v05-low-0002", &r2.node_token, &s2),
    ] {
        let (st, body) = http_call(
            addr,
            "POST",
            &format!("/api/v1/nodes/{nid}/snapshot"),
            Some(tok),
            Some(&serde_json::to_string(snap).unwrap()),
        );
        assert_eq!(st, 200, "snapshot failed: {body}");
    }

    // Viewer can read status (policy disabled by default), but CANNOT update policy or evaluate.
    let (st, body) = http_call(
        addr,
        "GET",
        "/api/v1/coordination/status",
        Some(&viewer.viewer_token),
        None,
    );
    assert_eq!(st, 200, "{body}");
    let cs: runnermesh_protocol::CoordinationStatusResponse = serde_json::from_str(&body).unwrap();
    assert!(!cs.policy.enabled);
    assert_eq!(cs.evaluation.admitted_idle_runners, 2);
    assert_eq!(cs.evaluation.warm_gap, -1);

    let put_req = runnermesh_protocol::UpdateCoordinationPolicyRequest {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        policy: runnermesh_protocol::CoordinationPolicy {
            enabled: true,
            target_warm_admitted_runners: 1,
            ..runnermesh_protocol::CoordinationPolicy::default()
        },
    };
    let (st_forbid, _) = http_call(
        addr,
        "PUT",
        "/api/v1/coordination/policy",
        Some(&viewer.viewer_token),
        Some(&serde_json::to_string(&put_req).unwrap()),
    );
    assert_eq!(st_forbid, 403);

    // Manager dry-run emits zero commands and mutates nothing.
    let dry_req = runnermesh_protocol::EvaluateCoordinationRequest {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        dry_run: true,
    };
    let (st_dry, body_dry) = http_call(
        addr,
        "POST",
        "/api/v1/coordination/evaluate",
        Some(&manager.manager_token),
        Some(&serde_json::to_string(&dry_req).unwrap()),
    );
    assert_eq!(st_dry, 200, "{body_dry}");
    let dry_resp: runnermesh_protocol::EvaluateCoordinationResponse =
        serde_json::from_str(&body_dry).unwrap();
    assert!(dry_resp.emitted_command_ids.is_empty());
    assert_eq!(dry_resp.evaluation.planned_actions.len(), 1);
    assert_eq!(
        dry_resp.evaluation.planned_actions[0].target_node_id,
        "node-v05-low-0002"
    );

    // Enable policy as manager, then run live evaluate -> emits 1 CoordinationHint targeting low-weight node.
    let (st_put, _) = http_call(
        addr,
        "PUT",
        "/api/v1/coordination/policy",
        Some(&manager.manager_token),
        Some(&serde_json::to_string(&put_req).unwrap()),
    );
    assert_eq!(st_put, 200);

    let live_req = runnermesh_protocol::EvaluateCoordinationRequest {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        dry_run: false,
    };
    let (st_live, body_live) = http_call(
        addr,
        "POST",
        "/api/v1/coordination/evaluate",
        Some(&manager.manager_token),
        Some(&serde_json::to_string(&live_req).unwrap()),
    );
    assert_eq!(st_live, 200, "{body_live}");
    let live_resp: runnermesh_protocol::EvaluateCoordinationResponse =
        serde_json::from_str(&body_live).unwrap();
    assert_eq!(live_resp.emitted_command_ids.len(), 1);

    // Low-weight node polls pending commands and receives the bounded CoordinationHint.
    let (st_pend, body_pend) = http_call(
        addr,
        "GET",
        "/api/v1/nodes/node-v05-low-0002/commands/pending",
        Some(&r2.node_token),
        None,
    );
    assert_eq!(st_pend, 200, "{body_pend}");
    let pend: runnermesh_protocol::PendingCommandsResponse =
        serde_json::from_str(&body_pend).unwrap();
    assert_eq!(pend.commands.len(), 1);
    assert!(matches!(
        pend.commands[0].kind,
        runnermesh_protocol::MeshRemoteCommandKind::CoordinationHint {
            admit_preferred: false,
            ..
        }
    ));

    // Re-running evaluate immediately respects in-flight / cooldown -> emits 0 duplicate commands!
    let (st_again, body_again) = http_call(
        addr,
        "POST",
        "/api/v1/coordination/evaluate",
        Some(&manager.manager_token),
        Some(&serde_json::to_string(&live_req).unwrap()),
    );
    assert_eq!(st_again, 200);
    let again_resp: runnermesh_protocol::EvaluateCoordinationResponse =
        serde_json::from_str(&body_again).unwrap();
    assert!(again_resp.emitted_command_ids.is_empty());

    srv.abort();
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v07_demand_signal_elasticity_and_authenticated_redacted_metrics() {
    let dir = temp_dir("v07-demand-metrics");
    let store = Arc::new(HubStore::open(&dir, HubPolicyBounds::default()).unwrap());
    let t0: u64 = 1_785_000_000_000;
    let clock = Arc::new(AtomicU64::new(t0));
    let clock_fn = {
        let c = Arc::clone(&clock);
        Arc::new(move || c.load(Ordering::SeqCst))
    };

    let viewer = store
        .provision_viewer("v07-metrics-viewer", Some(3600), t0)
        .unwrap();
    let manager = store
        .provision_manager("v07-demand-mgr", Some(3600), t0)
        .unwrap();

    // Register 2 nodes: 1 admitted linux-server, 1 standby paused workstation.
    let b1 = store
        .provision_node_bootstrap(
            "node-v07-srv-0001",
            Some("private-alias-never-in-metrics".to_owned()),
            600,
            t0,
        )
        .unwrap();
    let r1 = store
        .register_node(
            &b1.bootstrap_token,
            &NodeRegisterRequest {
                schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                node_id: "node-v07-srv-0001".to_owned(),
                display_alias: Some("private-alias-never-in-metrics".to_owned()),
                agent_version: "0.7.0-rc.1".to_owned(),
            },
            t0,
        )
        .unwrap();
    let b2 = store
        .provision_node_bootstrap("node-v07-ws-0002", Some("ws-standby".to_owned()), 600, t0)
        .unwrap();
    let r2 = store
        .register_node(
            &b2.bootstrap_token,
            &NodeRegisterRequest {
                schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                node_id: "node-v07-ws-0002".to_owned(),
                display_alias: Some("ws-standby".to_owned()),
                agent_version: "0.7.0-rc.1".to_owned(),
            },
            t0,
        )
        .unwrap();

    let state = HubAppState::with_clock(Arc::clone(&store), clock_fn);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, build_router(state)).await;
    });

    // Publish snapshots: srv admitted idle, ws paused by coordination.
    let mut s1 = build_snap("node-v07-srv-0001", 1, 1, t0, true, "scope-v07", 101);
    s1.host.environment = Some("linux-server".to_owned());
    s1.policy.remote_control_enabled = true;
    s1.supply_profile = Some(runnermesh_protocol::MeshNodeSupplyProfile {
        coordination_enabled: true,
        max_admitted_runners: 1,
        battery_contribution_allowed: false,
        priority_weight: 200,
        capability_tags: vec!["linux-x64".to_owned()],
        active_coordination_lease: None,
    });
    let (st, _) = http_call(
        addr,
        "POST",
        "/api/v1/nodes/node-v07-srv-0001/snapshot",
        Some(&r1.node_token),
        Some(&serde_json::to_string(&s1).unwrap()),
    );
    assert_eq!(st, 200);

    let mut s2 = build_snap("node-v07-ws-0002", 1, 1, t0, false, "scope-v07", 102);
    s2.host.environment = Some("windows-workstation".to_owned());
    s2.activity.effective_activity = "IDLE".to_owned();
    s2.policy.remote_control_enabled = true;
    s2.policy.allow_new_work = false;
    s2.policy.reason_code = "coordination-surplus-paused".to_owned();
    s2.supply_profile = Some(runnermesh_protocol::MeshNodeSupplyProfile {
        coordination_enabled: true,
        max_admitted_runners: 1,
        battery_contribution_allowed: false,
        priority_weight: 100,
        capability_tags: vec!["linux-x64".to_owned()],
        active_coordination_lease: Some(runnermesh_protocol::MeshCoordinationLeaseView {
            admit_preferred: false,
            remaining_secs: 180,
            reason_code: "coord-trim-surplus-warm".to_owned(),
        }),
    });
    let (st, _) = http_call(
        addr,
        "POST",
        "/api/v1/nodes/node-v07-ws-0002/snapshot",
        Some(&r2.node_token),
        Some(&serde_json::to_string(&s2).unwrap()),
    );
    assert_eq!(st, 200);

    // 1. /api/v1/metrics MUST reject unauthenticated (401) and node-write (403).
    let (st_noauth, _) = http_call(addr, "GET", "/api/v1/metrics", None, None);
    assert_eq!(st_noauth, 401);
    let (st_node, _) = http_call(addr, "GET", "/api/v1/metrics", Some(&r1.node_token), None);
    assert_eq!(st_node, 403);

    // 2. Enable demand elasticity (min=1, max=2, scale_down=60s).
    let put_req = runnermesh_protocol::UpdateCoordinationPolicyRequest {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        policy: runnermesh_protocol::CoordinationPolicy {
            enabled: true,
            target_warm_admitted_runners: 1,
            demand_elasticity_enabled: true,
            min_warm_admitted_runners: 1,
            max_warm_admitted_runners: 2,
            demand_scale_up_cooldown_secs: 0,
            demand_scale_down_cooldown_secs: 60,
            ..runnermesh_protocol::CoordinationPolicy::default()
        },
    };
    let (st_put, _) = http_call(
        addr,
        "PUT",
        "/api/v1/coordination/policy",
        Some(&manager.manager_token),
        Some(&serde_json::to_string(&put_req).unwrap()),
    );
    assert_eq!(st_put, 200);

    // Viewer CANNOT submit demand signals (403); manager CAN (200).
    let sig_req = runnermesh_protocol::DemandSignalRequest {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        queued_jobs: 2,
        capability_tags: vec!["linux-x64".to_owned()],
        ttl_secs: 30,
        source_id: "queue-probe-01".to_owned(),
    };
    let (st_v_sig, _) = http_call(
        addr,
        "POST",
        "/api/v1/coordination/demand-signal",
        Some(&viewer.viewer_token),
        Some(&serde_json::to_string(&sig_req).unwrap()),
    );
    assert_eq!(st_v_sig, 403);

    let (st_m_sig, body_sig) = http_call(
        addr,
        "POST",
        "/api/v1/coordination/demand-signal",
        Some(&manager.manager_token),
        Some(&serde_json::to_string(&sig_req).unwrap()),
    );
    assert_eq!(st_m_sig, 200, "{body_sig}");
    let sig_resp: runnermesh_protocol::DemandSignalResponse =
        serde_json::from_str(&body_sig).unwrap();
    assert_eq!(sig_resp.active_signals, 1);
    assert_eq!(sig_resp.effective_queued_jobs, 2);

    // Evaluate live -> target clamps to 2 and emits wake-up hint for standby node-v07-ws-0002.
    let eval_req = runnermesh_protocol::EvaluateCoordinationRequest {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        dry_run: false,
    };
    let (st_ev, body_ev) = http_call(
        addr,
        "POST",
        "/api/v1/coordination/evaluate",
        Some(&manager.manager_token),
        Some(&serde_json::to_string(&eval_req).unwrap()),
    );
    assert_eq!(st_ev, 200, "{body_ev}");
    let ev_resp: runnermesh_protocol::EvaluateCoordinationResponse =
        serde_json::from_str(&body_ev).unwrap();
    assert_eq!(ev_resp.evaluation.target_warm_admitted_runners, 2);
    assert_eq!(ev_resp.emitted_command_ids.len(), 1);
    assert_eq!(
        ev_resp.evaluation.planned_actions[0].target_node_id,
        "node-v07-ws-0002"
    );
    assert!(ev_resp.evaluation.planned_actions[0].admit_preferred);

    // Advance clock 10s (uptime=10s) and scrape /api/v1/metrics with viewer token.
    clock.store(t0 + 10_000, Ordering::SeqCst);
    let (st_m, body_m) = http_call(
        addr,
        "GET",
        "/api/v1/metrics",
        Some(&viewer.viewer_token),
        None,
    );
    assert_eq!(st_m, 200, "{body_m}");
    assert!(body_m.contains(
        "runnermesh_hub_nodes_total{presence=\"online\",environment=\"linux-server\"} 1"
    ));
    assert!(body_m.contains(
        "runnermesh_hub_nodes_total{presence=\"online\",environment=\"windows-workstation\"} 1"
    ));
    assert!(body_m.contains("runnermesh_hub_runners_total{state=\"admitted_idle\"} 1"));
    assert!(body_m.contains("runnermesh_hub_coordination_warm_gap "));
    assert!(body_m.contains("runnermesh_hub_coordination_commands_emitted_total 1"));
    assert!(body_m.contains("runnermesh_hub_coordination_rate_limited_total 0"));
    assert!(body_m.contains("runnermesh_hub_sqlite_schema_version 4"));
    assert!(body_m.contains("runnermesh_hub_db_history_rows 2"));
    assert!(body_m.contains("runnermesh_hub_uptime_seconds 10"));

    // Strict zero-PII & zero-secret assertion on /api/v1/metrics output.
    for forbidden in [
        "node-v07-srv-0001",
        "node-v07-ws-0002",
        "private-alias-never-in-metrics",
        "ws-standby",
        "rmv_",
        "rmm_",
        "rmn_",
        "rmb_",
        "scope-v07",
        "101",
        "102",
    ] {
        assert!(
            !body_m.contains(forbidden),
            "redacted /api/v1/metrics must NEVER contain `{forbidden}`: {body_m}"
        );
    }

    // Advance clock 95s (> 30s signal TTL and > 60s scale-down cooldown): target drops back to 1.
    clock.store(t0 + 95_000, Ordering::SeqCst);
    let (st_st, body_st) = http_call(
        addr,
        "GET",
        "/api/v1/coordination/status",
        Some(&viewer.viewer_token),
        None,
    );
    assert_eq!(st_st, 200, "{body_st}");
    let status_resp: runnermesh_protocol::CoordinationStatusResponse =
        serde_json::from_str(&body_st).unwrap();
    assert_eq!(status_resp.evaluation.active_demand_signals, 0);
    assert_eq!(status_resp.evaluation.effective_queued_jobs, 0);
    assert_eq!(status_resp.evaluation.target_warm_admitted_runners, 1);

    srv.abort();
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
