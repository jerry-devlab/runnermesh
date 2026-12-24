//! Stage 4 (`RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001`) Hub SQLite Full Migration Matrix
//! (`v1 -> v4`, `v2 -> v4`, `v3 -> v4`) & Online Backup/Restore Verification (G00 + G01).

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use runnermesh_hub::db::{HubPolicyBounds, HubStore, HUB_DB_SCHEMA_VERSION};
use runnermesh_protocol::{
    CoordinationPolicy, DemandSignalRequest, MeshActivitySummary, MeshHealthState, MeshHostSummary,
    MeshNodeSnapshotUpload, MeshPolicySummary, MeshResourceCapabilitiesSummary,
    MESH_PROTOCOL_SCHEMA_VERSION,
};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(label: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "runnermesh-hub-v10-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha256_hex(raw: &str) -> String {
    let digest = Sha256::digest(raw.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn sqlite_v1_v2_v3_all_migrate_losslessly_to_v4_with_verified_backup_restore() {
    let t0: u64 = 1_790_000_000_000;

    // --- 1. v1 -> v4 migration ---
    let dir_v1 = temp_dir("v1-to-v4");
    let v1_viewer_tok = format!("rmv_{}", "1".repeat(64));
    let v1_node_tok = format!("rmn_{}", "2".repeat(64));
    {
        let conn = Connection::open(dir_v1.join("hub.db")).unwrap();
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
            "INSERT INTO nodes (node_id, display_alias, created_at_ms, last_registered_at_ms, current_session_epoch, last_sequence, last_received_at_ms, latest_snapshot_json)
             VALUES ('node-legacy-v1-0001', 'legacy-v1', ?1, ?1, 1, 3, ?1, NULL)",
            rusqlite::params![t0 as i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO credentials (token_id, scope, node_id, token_hash, label, created_at_ms)
             VALUES ('vt-v1', 'viewer-read', NULL, ?1, 'v1-viewer', ?2),
                    ('nt-v1', 'node-write', 'node-legacy-v1-0001', ?3, 'v1-node', ?2)",
            rusqlite::params![
                sha256_hex(&v1_viewer_tok),
                t0 as i64,
                sha256_hex(&v1_node_tok)
            ],
        )
        .unwrap();
    }
    let store_v1 = HubStore::open(&dir_v1, HubPolicyBounds::default()).unwrap();
    let doc_v1 = store_v1.doctor().unwrap();
    assert!(doc_v1.ok);
    assert_eq!(doc_v1.schema_version, HUB_DB_SCHEMA_VERSION);
    assert_eq!(doc_v1.registered_nodes, 1);
    assert_eq!(doc_v1.active_credentials, 2);
    assert!(doc_v1.remediation_hints.is_empty());
    assert!(store_v1.authenticate(&v1_viewer_tok, t0 + 1000).is_ok());
    assert!(store_v1.authenticate(&v1_node_tok, t0 + 1000).is_ok());
    drop(store_v1);
    let _ = fs::remove_dir_all(&dir_v1);

    // --- 2. v2 -> v4 migration ---
    let dir_v2 = temp_dir("v2-to-v4");
    let v2_mgr_tok = format!("rmm_{}", "3".repeat(64));
    {
        let conn = Connection::open(dir_v2.join("hub.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);
             CREATE TABLE bootstrap_tokens (token_id TEXT PRIMARY KEY, node_id TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE, display_alias TEXT, created_at_ms INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL, used_at_ms INTEGER, revoked_at_ms INTEGER);
             CREATE TABLE nodes (node_id TEXT PRIMARY KEY, display_alias TEXT, created_at_ms INTEGER NOT NULL, last_registered_at_ms INTEGER NOT NULL, current_session_epoch INTEGER NOT NULL, last_sequence INTEGER NOT NULL, last_received_at_ms INTEGER, latest_snapshot_json TEXT, revoked_at_ms INTEGER);
             CREATE TABLE credentials (token_id TEXT PRIMARY KEY, scope TEXT NOT NULL CHECK (scope IN ('node-write', 'viewer-read', 'manager-control')), node_id TEXT, token_hash TEXT NOT NULL UNIQUE, label TEXT, created_at_ms INTEGER NOT NULL, expires_at_ms INTEGER, revoked_at_ms INTEGER, last_used_at_ms INTEGER);
             CREATE TABLE snapshot_history (id INTEGER PRIMARY KEY AUTOINCREMENT, node_id TEXT NOT NULL REFERENCES nodes(node_id) ON DELETE CASCADE, received_at_ms INTEGER NOT NULL, session_epoch INTEGER NOT NULL, sequence INTEGER NOT NULL, point_json TEXT NOT NULL);
             CREATE TABLE remote_commands (command_id TEXT PRIMARY KEY, node_id TEXT NOT NULL REFERENCES nodes(node_id) ON DELETE CASCADE, issued_by_token_id TEXT NOT NULL, idempotency_key TEXT, kind_json TEXT NOT NULL, expected_policy_revision INTEGER, status TEXT NOT NULL CHECK (status IN ('PENDING', 'ACCEPTED', 'APPLIED', 'REJECTED', 'EXPIRED', 'FAILED')), issued_at_ms INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL, acknowledged_at_ms INTEGER, completed_at_ms INTEGER, result_reason_code TEXT, observed_policy_revision INTEGER, observed_user_mode TEXT, observed_allow_new_work INTEGER);
             INSERT INTO schema_migrations (version, applied_at_ms) VALUES (1, 1700000000000), (2, 1710000000000);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO credentials (token_id, scope, node_id, token_hash, label, created_at_ms)
             VALUES ('mt-v2', 'manager-control', NULL, ?1, 'v2-mgr', ?2)",
            rusqlite::params![sha256_hex(&v2_mgr_tok), t0 as i64],
        )
        .unwrap();
    }
    let store_v2 = HubStore::open(&dir_v2, HubPolicyBounds::default()).unwrap();
    assert_eq!(
        store_v2.doctor().unwrap().schema_version,
        HUB_DB_SCHEMA_VERSION
    );
    let mgr_p = store_v2.authenticate(&v2_mgr_tok, t0 + 1000).unwrap();
    let sig = store_v2
        .record_demand_signal(
            &mgr_p,
            &DemandSignalRequest {
                schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                queued_jobs: 3,
                capability_tags: vec!["linux-x64".to_owned()],
                ttl_secs: 120,
                source_id: "mig-v2-check".to_owned(),
            },
            t0 + 1000,
        )
        .unwrap();
    assert_eq!(sig.effective_queued_jobs, 3);
    drop(store_v2);
    let _ = fs::remove_dir_all(&dir_v2);

    // --- 3. v3 -> v4 migration + online backup & clean restore roundtrip ---
    let dir_v3 = temp_dir("v3-to-v4");
    let v3_mgr_tok = format!("rmm_{}", "4".repeat(64));
    let v3_node_tok = format!("rmn_{}", "5".repeat(64));
    {
        let conn = Connection::open(dir_v3.join("hub.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);
             CREATE TABLE bootstrap_tokens (token_id TEXT PRIMARY KEY, node_id TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE, display_alias TEXT, created_at_ms INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL, used_at_ms INTEGER, revoked_at_ms INTEGER);
             CREATE TABLE nodes (node_id TEXT PRIMARY KEY, display_alias TEXT, created_at_ms INTEGER NOT NULL, last_registered_at_ms INTEGER NOT NULL, current_session_epoch INTEGER NOT NULL, last_sequence INTEGER NOT NULL, last_received_at_ms INTEGER, latest_snapshot_json TEXT, revoked_at_ms INTEGER);
             CREATE TABLE credentials (token_id TEXT PRIMARY KEY, scope TEXT NOT NULL CHECK (scope IN ('node-write', 'viewer-read', 'manager-control')), node_id TEXT, token_hash TEXT NOT NULL UNIQUE, label TEXT, created_at_ms INTEGER NOT NULL, expires_at_ms INTEGER, revoked_at_ms INTEGER, last_used_at_ms INTEGER);
             CREATE TABLE snapshot_history (id INTEGER PRIMARY KEY AUTOINCREMENT, node_id TEXT NOT NULL REFERENCES nodes(node_id) ON DELETE CASCADE, received_at_ms INTEGER NOT NULL, session_epoch INTEGER NOT NULL, sequence INTEGER NOT NULL, point_json TEXT NOT NULL);
             CREATE TABLE remote_commands (command_id TEXT PRIMARY KEY, node_id TEXT NOT NULL REFERENCES nodes(node_id) ON DELETE CASCADE, issued_by_token_id TEXT NOT NULL, idempotency_key TEXT, kind_json TEXT NOT NULL, expected_policy_revision INTEGER, status TEXT NOT NULL CHECK (status IN ('PENDING', 'ACCEPTED', 'APPLIED', 'REJECTED', 'EXPIRED', 'FAILED')), issued_at_ms INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL, acknowledged_at_ms INTEGER, completed_at_ms INTEGER, result_reason_code TEXT, observed_policy_revision INTEGER, observed_user_mode TEXT, observed_allow_new_work INTEGER);
             CREATE TABLE coordination_policy (id INTEGER PRIMARY KEY CHECK (id = 1), policy_json TEXT NOT NULL, updated_at_ms INTEGER NOT NULL);
             CREATE TABLE coordination_decisions (decision_id TEXT PRIMARY KEY, evaluated_at_ms INTEGER NOT NULL, actor_token_id TEXT NOT NULL, dry_run INTEGER NOT NULL, target_warm INTEGER NOT NULL, eligible_nodes INTEGER NOT NULL, admitted_idle INTEGER NOT NULL, busy_runners INTEGER NOT NULL, planned_count INTEGER NOT NULL, emitted_count INTEGER NOT NULL, rate_limited INTEGER NOT NULL, summary_reason TEXT NOT NULL);
             INSERT INTO schema_migrations (version, applied_at_ms) VALUES (1, 1700000000000), (2, 1710000000000), (3, 1720000000000);",
        )
        .unwrap();
        let legacy_policy_v3 = r#"{
            "enabled": true,
            "target_warm_admitted_runners": 2,
            "min_switch_cooldown_secs": 120,
            "lease_ttl_secs": 180,
            "max_commands_per_hour": 24,
            "prefer_ac_power": true,
            "max_host_cpu_percent": 80,
            "required_capability_tags": []
        }"#;
        conn.execute(
            "INSERT INTO coordination_policy (id, policy_json, updated_at_ms) VALUES (1, ?1, ?2)",
            rusqlite::params![legacy_policy_v3, t0 as i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO nodes (node_id, display_alias, created_at_ms, last_registered_at_ms, current_session_epoch, last_sequence, last_received_at_ms, latest_snapshot_json)
             VALUES ('node-v3-migrated-0001', 'migrated-v3', ?1, ?1, 1, 1, ?1, NULL)",
            rusqlite::params![t0 as i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO credentials (token_id, scope, node_id, token_hash, label, created_at_ms)
             VALUES ('mt-v3', 'manager-control', NULL, ?1, 'v3-mgr', ?2),
                    ('nt-v3', 'node-write', 'node-v3-migrated-0001', ?3, 'v3-node', ?2)",
            rusqlite::params![sha256_hex(&v3_mgr_tok), t0 as i64, sha256_hex(&v3_node_tok)],
        )
        .unwrap();
    }

    let store_v3 = HubStore::open(&dir_v3, HubPolicyBounds::default()).unwrap();
    let mgr_v3 = store_v3.authenticate(&v3_mgr_tok, t0 + 5_000).unwrap();
    let node_v3 = store_v3.authenticate(&v3_node_tok, t0 + 5_000).unwrap();
    // Existing v3 coordination_policy (enabled=true, target_warm=2) MUST survive migration intact!
    let coord_st = store_v3
        .get_coordination_status(&mgr_v3, 10, t0 + 5_000)
        .unwrap();
    assert!(coord_st.policy.enabled);
    assert_eq!(coord_st.policy.target_warm_admitted_runners, 2);
    assert!(!coord_st.policy.demand_elasticity_enabled);

    // Ingest a fresh v1.0 snapshot and perform online backup + restore into clean dir.
    let snap = MeshNodeSnapshotUpload {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        node_id: "node-v3-migrated-0001".to_owned(),
        display_alias: Some("migrated-v3".to_owned()),
        session_epoch: 1,
        sequence: 2,
        agent_version: "1.0.0-rc.1".to_owned(),
        agent_commit: "a".repeat(40),
        observed_at_unix_ms: t0 + 5_000,
        health: MeshHealthState::Healthy,
        health_reason_code: None,
        host: MeshHostSummary {
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            logical_cpu_count: 4,
            environment: Some("linux-server".to_owned()),
            ..MeshHostSummary::default()
        },
        activity: MeshActivitySummary {
            engine_mode: "auto-lite".to_owned(),
            effective_activity: "IDLE".to_owned(),
            power_context: "AC".to_owned(),
            battery_percent: None,
            session_context: "UNAVAILABLE".to_owned(),
            evidence_fresh: true,
        },
        policy: MeshPolicySummary {
            user_mode: "auto".to_owned(),
            zen: "disabled".to_owned(),
            desired_node_state: "FULL".to_owned(),
            achieved_node_state: Some("FULL".to_owned()),
            allow_new_work: true,
            active_resource_profile: "idle".to_owned(),
            resource_control_enabled: false,
            reason_code: "linux-server-baseline-admit".to_owned(),
            policy_revision: 1,
            remote_control_enabled: false,
        },
        resource_capabilities: MeshResourceCapabilitiesSummary::default(),
        runners: Vec::new(),
        supply_profile: None,
    };
    store_v3
        .ingest_snapshot(&node_v3, "node-v3-migrated-0001", &snap, t0 + 5_000)
        .unwrap();

    // Update policy to include v0.7 elasticity and back up online.
    let updated_policy = CoordinationPolicy {
        enabled: true,
        demand_elasticity_enabled: true,
        min_warm_admitted_runners: 1,
        max_warm_admitted_runners: 3,
        ..CoordinationPolicy::default()
    };
    store_v3
        .update_coordination_policy(&mgr_v3, &updated_policy, t0 + 6_000)
        .unwrap();

    let backup_dir = temp_dir("backup-dst");
    let backup_path = backup_dir.join("hub-v10-backup.db");
    let receipt = store_v3.backup_to(&backup_path).unwrap();
    assert!(receipt.ok);
    assert_eq!(receipt.schema_version, HUB_DB_SCHEMA_VERSION);
    assert_eq!(receipt.integrity_check, "ok");
    let backup_bytes = fs::read(&backup_path).unwrap();
    assert!(!backup_bytes
        .windows(v3_mgr_tok.len())
        .any(|w| w == v3_mgr_tok.as_bytes()));
    assert!(!backup_bytes
        .windows(v3_node_tok.len())
        .any(|w| w == v3_node_tok.as_bytes()));

    let restore_dir = temp_dir("restore-dst");
    fs::copy(&backup_path, restore_dir.join("hub.db")).unwrap();
    let ro = HubStore::inspect_readonly(&restore_dir).unwrap();
    assert!(ro.schema_compatible);
    assert_eq!(ro.registered_nodes, 1);
    assert_eq!(ro.active_credentials, 2);

    let restored = HubStore::open(&restore_dir, HubPolicyBounds::default()).unwrap();
    let restored_mgr = restored.authenticate(&v3_mgr_tok, t0 + 7_000).unwrap();
    let restored_status = restored
        .get_coordination_status(&restored_mgr, 10, t0 + 7_000)
        .unwrap();
    assert!(restored_status.policy.demand_elasticity_enabled);
    assert_eq!(restored_status.policy.max_warm_admitted_runners, 3);
    let metrics = restored
        .collect_metrics_snapshot(&restored_mgr, t0 + 7_000)
        .unwrap();
    assert_eq!(metrics.sqlite_schema_version, HUB_DB_SCHEMA_VERSION);

    drop(restored);
    drop(store_v3);
    let _ = fs::remove_dir_all(&dir_v3);
    let _ = fs::remove_dir_all(&backup_dir);
    let _ = fs::remove_dir_all(&restore_dir);
}
