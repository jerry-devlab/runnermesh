//! SQLite persistence, schema migrations, credential verification, and bounded history
//! for `runnermesh-hub`.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use runnermesh_protocol::{
    compute_presence, history_point_from_snapshot, summarize_fleet, validate_display_alias,
    validate_node_id, MeshHistoryPoint, MeshNodeHistoryResponse, MeshNodeSnapshotUpload,
    MeshNodeView, MeshNodesListResponse, NodeRegisterRequest, NodeRegisterResponse,
    SnapshotAcceptedResponse, DEFAULT_HEARTBEAT_INTERVAL_SECS, DEFAULT_HISTORY_RETENTION_HOURS,
    DEFAULT_HISTORY_SAMPLE_INTERVAL_SECS, DEFAULT_MAX_HISTORY_PER_NODE, DEFAULT_OFFLINE_AFTER_SECS,
    DEFAULT_STALE_AFTER_SECS, MAX_HISTORY_LIMIT, MAX_NODES_PAGE_LIMIT,
    MESH_PROTOCOL_SCHEMA_VERSION,
};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const HUB_DB_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_MAX_NODES: usize = 128;

type BootstrapRow = (
    String,
    String,
    String,
    Option<String>,
    i64,
    Option<i64>,
    Option<i64>,
);
type CredentialRow = (
    String,
    String,
    Option<String>,
    String,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);
type NodeRow = (
    String,
    Option<String>,
    i64,
    i64,
    i64,
    Option<i64>,
    Option<String>,
    Option<i64>,
);

/// Tunable Hub operational bounds (validated before startup).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HubPolicyBounds {
    #[serde(default = "default_heartbeat")]
    pub heartbeat_interval_secs: u64,
    #[serde(default = "default_stale")]
    pub stale_after_secs: u64,
    #[serde(default = "default_offline")]
    pub offline_after_secs: u64,
    #[serde(default = "default_sample_interval")]
    pub history_sample_interval_secs: u64,
    #[serde(default = "default_retention_hours")]
    pub history_retention_hours: u64,
    #[serde(default = "default_max_history")]
    pub max_history_per_node: usize,
    #[serde(default = "default_max_nodes")]
    pub max_nodes: usize,
}

const fn default_heartbeat() -> u64 {
    DEFAULT_HEARTBEAT_INTERVAL_SECS
}
const fn default_stale() -> u64 {
    DEFAULT_STALE_AFTER_SECS
}
const fn default_offline() -> u64 {
    DEFAULT_OFFLINE_AFTER_SECS
}
const fn default_sample_interval() -> u64 {
    DEFAULT_HISTORY_SAMPLE_INTERVAL_SECS
}
const fn default_retention_hours() -> u64 {
    DEFAULT_HISTORY_RETENTION_HOURS
}
const fn default_max_history() -> usize {
    DEFAULT_MAX_HISTORY_PER_NODE
}
const fn default_max_nodes() -> usize {
    DEFAULT_MAX_NODES
}

impl Default for HubPolicyBounds {
    fn default() -> Self {
        Self {
            heartbeat_interval_secs: DEFAULT_HEARTBEAT_INTERVAL_SECS,
            stale_after_secs: DEFAULT_STALE_AFTER_SECS,
            offline_after_secs: DEFAULT_OFFLINE_AFTER_SECS,
            history_sample_interval_secs: DEFAULT_HISTORY_SAMPLE_INTERVAL_SECS,
            history_retention_hours: DEFAULT_HISTORY_RETENTION_HOURS,
            max_history_per_node: DEFAULT_MAX_HISTORY_PER_NODE,
            max_nodes: DEFAULT_MAX_NODES,
        }
    }
}

impl HubPolicyBounds {
    pub fn validate(&self) -> Result<(), String> {
        if self.heartbeat_interval_secs < 5 || self.heartbeat_interval_secs > 120 {
            return Err("heartbeat_interval_secs must be within 5..=120".to_owned());
        }
        if self.stale_after_secs < self.heartbeat_interval_secs {
            return Err("stale_after_secs must be >= heartbeat_interval_secs".to_owned());
        }
        if self.offline_after_secs < self.stale_after_secs {
            return Err("offline_after_secs must be >= stale_after_secs".to_owned());
        }
        if self.history_sample_interval_secs == 0 || self.history_sample_interval_secs > 3600 {
            return Err("history_sample_interval_secs must be within 1..=3600".to_owned());
        }
        if self.history_retention_hours == 0 || self.history_retention_hours > 24 * 30 {
            return Err("history_retention_hours must be within 1..=720".to_owned());
        }
        if self.max_history_per_node == 0 || self.max_history_per_node > 50_000 {
            return Err("max_history_per_node must be within 1..=50000".to_owned());
        }
        if self.max_nodes == 0 || self.max_nodes > 1024 {
            return Err("max_nodes must be within 1..=1024".to_owned());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CredentialScope {
    NodeWrite,
    ViewerRead,
}

impl CredentialScope {
    fn as_db_str(self) -> &'static str {
        match self {
            Self::NodeWrite => "node-write",
            Self::ViewerRead => "viewer-read",
        }
    }

    fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "node-write" => Some(Self::NodeWrite),
            "viewer-read" => Some(Self::ViewerRead),
            _ => None,
        }
    }
}

/// Verified caller identity resolved from a Bearer token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthenticatedPrincipal {
    pub token_id: String,
    pub scope: CredentialScope,
    pub node_id: Option<String>,
}

/// Non-secret metadata for a provisioned credential (for `list-tokens`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TokenMetadata {
    pub token_id: String,
    pub scope: String,
    pub node_id: Option<String>,
    pub label: Option<String>,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub revoked: bool,
    pub used: bool,
}

/// One-time output of local admin `provision-node`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProvisionedBootstrap {
    pub token_id: String,
    pub node_id: String,
    pub display_alias: Option<String>,
    pub bootstrap_token: String,
    pub expires_at_ms: u64,
}

/// One-time output of local admin `provision-viewer`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProvisionedViewer {
    pub token_id: String,
    pub label: String,
    pub viewer_token: String,
    pub expires_at_ms: Option<u64>,
}

/// Structured non-identifying output of `runnermesh-hub doctor`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HubDoctorReport {
    pub ok: bool,
    pub schema_version: u32,
    pub integrity_check: String,
    pub registered_nodes: usize,
    pub active_credentials: usize,
    pub history_rows: usize,
}

/// Strictly read-only preflight status of `runnermesh-hub status`.
/// Never creates directories, never opens read-write, never runs migrations.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HubReadOnlyStatus {
    pub read_only: bool,
    pub db_exists: bool,
    pub schema_version: Option<u32>,
    pub expected_schema_version: u32,
    pub schema_compatible: bool,
    pub registered_nodes: usize,
    pub active_credentials: usize,
    pub history_rows: usize,
}

/// Receipt emitted by `runnermesh-hub backup` using the SQLite Online Backup API.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HubBackupReceipt {
    pub ok: bool,
    pub output_path: String,
    pub size_bytes: u64,
    pub integrity_check: String,
    pub schema_version: u32,
    pub registered_nodes: usize,
    pub active_credentials: usize,
    pub history_rows: usize,
}

/// Typed storage/authorization errors mapped cleanly to HTTP status codes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HubStoreError {
    BadRequest(&'static str),
    Unauthorized(&'static str),
    Forbidden(&'static str),
    NotFound(&'static str),
    Conflict(&'static str),
    Internal(String),
}

impl std::fmt::Display for HubStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadRequest(c)
            | Self::Unauthorized(c)
            | Self::Forbidden(c)
            | Self::NotFound(c)
            | Self::Conflict(c) => f.write_str(c),
            Self::Internal(m) => f.write_str(m),
        }
    }
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn random_hex(num_bytes: usize) -> Result<String, HubStoreError> {
    let mut buf = vec![0u8; num_bytes];
    getrandom::fill(&mut buf)
        .map_err(|e| HubStoreError::Internal(format!("os entropy unavailable: {e}")))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn sha256_hex(secret: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(secret.as_bytes());
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn ct_eq_hex(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

#[cfg(unix)]
fn restrict_dir_permissions(path: &Path) -> Result<(), HubStoreError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|e| HubStoreError::Internal(format!("chmod data dir failed: {e}")))
}

#[cfg(not(unix))]
fn restrict_dir_permissions(_path: &Path) -> Result<(), HubStoreError> {
    Ok(())
}

#[cfg(unix)]
fn restrict_file_permissions(path: &Path) -> Result<(), HubStoreError> {
    use std::os::unix::fs::PermissionsExt;
    if path.exists() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| HubStoreError::Internal(format!("chmod db file failed: {e}")))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn restrict_file_permissions(_path: &Path) -> Result<(), HubStoreError> {
    Ok(())
}

pub struct HubStore {
    conn: Mutex<Connection>,
    bounds: HubPolicyBounds,
    db_path: PathBuf,
}

impl HubStore {
    pub fn open(data_dir: &Path, bounds: HubPolicyBounds) -> Result<Self, HubStoreError> {
        bounds
            .validate()
            .map_err(|_| HubStoreError::BadRequest("hub-config-invalid"))?;
        fs::create_dir_all(data_dir)
            .map_err(|e| HubStoreError::Internal(format!("create data_dir failed: {e}")))?;
        restrict_dir_permissions(data_dir)?;

        let db_path = data_dir.join("hub.db");
        let conn = Connection::open(&db_path)
            .map_err(|e| HubStoreError::Internal(format!("open sqlite failed: {e}")))?;
        restrict_file_permissions(&db_path)?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(|e| HubStoreError::Internal(format!("sqlite pragma failed: {e}")))?;

        migrate(&conn)?;

        Ok(Self {
            conn: Mutex::new(conn),
            bounds,
            db_path,
        })
    }

    pub fn bounds(&self) -> &HubPolicyBounds {
        &self.bounds
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Strictly read-only inspection for external lifecycle preflight (`runnermesh-hub status`).
    /// Opens SQLite with `SQLITE_OPEN_READ_ONLY`; never creates files, mutates WAL, or runs migrations.
    pub fn inspect_readonly(data_dir: &Path) -> Result<HubReadOnlyStatus, HubStoreError> {
        let db_path = data_dir.join("hub.db");
        if !db_path.is_file() {
            return Ok(HubReadOnlyStatus {
                read_only: true,
                db_exists: false,
                schema_version: None,
                expected_schema_version: HUB_DB_SCHEMA_VERSION,
                schema_compatible: false,
                registered_nodes: 0,
                active_credentials: 0,
                history_rows: 0,
            });
        }
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| HubStoreError::Internal(format!("read-only sqlite open failed: {e}")))?;
        let schema_version: Option<u32> = conn
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get::<_, Option<u32>>(0)
            })
            .ok()
            .flatten();
        let registered_nodes: i64 = conn
            .query_row("SELECT COUNT(*) FROM nodes", [], |row| row.get(0))
            .unwrap_or(0);
        let active_credentials: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM credentials WHERE revoked_at_ms IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let history_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM snapshot_history", [], |row| {
                row.get(0)
            })
            .unwrap_or(0);
        Ok(HubReadOnlyStatus {
            read_only: true,
            db_exists: true,
            schema_version,
            expected_schema_version: HUB_DB_SCHEMA_VERSION,
            schema_compatible: schema_version == Some(HUB_DB_SCHEMA_VERSION),
            registered_nodes: registered_nodes.max(0) as usize,
            active_credentials: active_credentials.max(0) as usize,
            history_rows: history_rows.max(0) as usize,
        })
    }

    /// Runs a bounded global history retention sweep across ALL nodes (including offline/idle nodes).
    /// Preserves `nodes.latest_snapshot_json` so last-known state remains explicitly STALE/OFFLINE.
    /// Logical row deletion does not claim physical SQLite file shrink.
    pub fn prune_expired_history(
        &self,
        now_ms: u64,
        max_delete_rows: usize,
    ) -> Result<usize, HubStoreError> {
        let cutoff_ms = now_ms.saturating_sub(
            self.bounds
                .history_retention_hours
                .saturating_mul(3_600_000),
        );
        let limit = max_delete_rows.clamp(1, 10_000) as i64;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let cutoff_i64 = i64::try_from(cutoff_ms).unwrap_or(i64::MAX);
        let deleted = tx
            .execute(
                "DELETE FROM snapshot_history
                 WHERE id IN (
                     SELECT id FROM snapshot_history WHERE received_at_ms < ?1 LIMIT ?2
                 )",
                params![cutoff_i64, limit],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        Ok(deleted)
    }

    /// Flushes and truncates the SQLite WAL cleanly during graceful shutdown.
    pub fn checkpoint_wal(&self) -> Result<(), HubStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(|e| HubStoreError::Internal(format!("wal checkpoint failed: {e}")))
    }

    /// Creates a consistent, verified SQLite snapshot using the Online Backup API without
    /// exporting raw credentials (DB contains verification hashes only).
    pub fn backup_to(&self, output_path: &Path) -> Result<HubBackupReceipt, HubStoreError> {
        if !output_path.is_absolute() {
            return Err(HubStoreError::BadRequest(
                "hub-backup-path-must-be-absolute",
            ));
        }
        let parent = output_path.parent().ok_or(HubStoreError::BadRequest(
            "hub-backup-path-must-be-absolute",
        ))?;
        fs::create_dir_all(parent)
            .map_err(|e| HubStoreError::Internal(format!("create backup dir failed: {e}")))?;
        let canonical_parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        let file_name = output_path.file_name().ok_or(HubStoreError::BadRequest(
            "hub-backup-path-must-be-absolute",
        ))?;
        let canonical_target = canonical_parent.join(file_name);
        let canonical_live =
            fs::canonicalize(&self.db_path).unwrap_or_else(|_| self.db_path.clone());
        if canonical_target == canonical_live || output_path == self.db_path {
            return Err(HubStoreError::BadRequest(
                "hub-backup-cannot-overwrite-live-db",
            ));
        }

        let mut tmp_name = file_name.to_os_string();
        tmp_name.push(format!(".tmp.{}", std::process::id()));
        let tmp_path = parent.join(tmp_name);
        if tmp_path.exists() {
            let _ = fs::remove_file(&tmp_path);
        }

        struct TempFileGuard {
            path: PathBuf,
            armed: bool,
        }
        impl Drop for TempFileGuard {
            fn drop(&mut self) {
                if self.armed {
                    let _ = fs::remove_file(&self.path);
                }
            }
        }
        let mut tmp_guard = TempFileGuard {
            path: tmp_path.clone(),
            armed: true,
        };

        {
            let src = self.conn.lock().unwrap_or_else(|p| p.into_inner());
            let mut dst = Connection::open(&tmp_path)
                .map_err(|e| HubStoreError::Internal(format!("open backup target failed: {e}")))?;
            restrict_file_permissions(&tmp_path)?;
            let backup = rusqlite::backup::Backup::new(&src, &mut dst)
                .map_err(|e| HubStoreError::Internal(format!("sqlite backup init failed: {e}")))?;
            backup
                .run_to_completion(256, std::time::Duration::from_millis(5), None)
                .map_err(|e| HubStoreError::Internal(format!("sqlite backup run failed: {e}")))?;
        }

        // Verify the freshly created backup copy independently before atomic commit.
        let (integrity, schema_version, registered_nodes, active_credentials, history_rows) = {
            let verify_conn = Connection::open_with_flags(
                &tmp_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(|e| HubStoreError::Internal(format!("open backup verify failed: {e}")))?;
            let integrity: String = verify_conn
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            let schema_version: u32 = verify_conn
                .query_row(
                    "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let registered_nodes: i64 = verify_conn
                .query_row("SELECT COUNT(*) FROM nodes", [], |r| r.get(0))
                .unwrap_or(0);
            let active_credentials: i64 = verify_conn
                .query_row(
                    "SELECT COUNT(*) FROM credentials WHERE revoked_at_ms IS NULL",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let history_rows: i64 = verify_conn
                .query_row("SELECT COUNT(*) FROM snapshot_history", [], |r| r.get(0))
                .unwrap_or(0);
            (
                integrity,
                schema_version,
                registered_nodes,
                active_credentials,
                history_rows,
            )
        };

        if integrity != "ok" || schema_version != HUB_DB_SCHEMA_VERSION {
            return Err(HubStoreError::Internal(format!(
                "backup verification failed: integrity={integrity} schema={schema_version}"
            )));
        }

        fs::rename(&tmp_path, output_path)
            .map_err(|e| HubStoreError::Internal(format!("commit backup file failed: {e}")))?;
        tmp_guard.armed = false;
        restrict_file_permissions(output_path)?;
        let size_bytes = fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);

        Ok(HubBackupReceipt {
            ok: true,
            output_path: output_path.display().to_string(),
            size_bytes,
            integrity_check: integrity,
            schema_version,
            registered_nodes: registered_nodes.max(0) as usize,
            active_credentials: active_credentials.max(0) as usize,
            history_rows: history_rows.max(0) as usize,
        })
    }

    /// Runs integrity and schema verification for `runnermesh-hub doctor`.
    pub fn doctor(&self) -> Result<HubDoctorReport, HubStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let schema_version: u32 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let registered_nodes: i64 = conn
            .query_row("SELECT COUNT(*) FROM nodes", [], |row| row.get(0))
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let active_credentials: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM credentials WHERE revoked_at_ms IS NULL",
                [],
                |row| row.get(0),
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let history_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM snapshot_history", [], |row| {
                row.get(0)
            })
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(HubDoctorReport {
            ok: integrity == "ok" && schema_version == HUB_DB_SCHEMA_VERSION,
            schema_version,
            integrity_check: integrity,
            registered_nodes: registered_nodes.max(0) as usize,
            active_credentials: active_credentials.max(0) as usize,
            history_rows: history_rows.max(0) as usize,
        })
    }

    /// Local-admin provisioning: mints a single-node, one-time, expiring bootstrap token.
    pub fn provision_node_bootstrap(
        &self,
        node_id: &str,
        display_alias: Option<String>,
        ttl_secs: u64,
        now_ms: u64,
    ) -> Result<ProvisionedBootstrap, HubStoreError> {
        validate_node_id(node_id).map_err(HubStoreError::BadRequest)?;
        validate_display_alias(&display_alias).map_err(HubStoreError::BadRequest)?;
        if !(30..=86_400).contains(&ttl_secs) {
            return Err(HubStoreError::BadRequest("hub-bootstrap-ttl-out-of-range"));
        }

        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let existing_node: Option<String> = conn
            .query_row(
                "SELECT node_id FROM nodes WHERE node_id = ?1",
                params![node_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        if existing_node.is_none() {
            let total_nodes: i64 = conn
                .query_row("SELECT COUNT(*) FROM nodes", [], |row| row.get(0))
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            if total_nodes as usize >= self.bounds.max_nodes {
                return Err(HubStoreError::Conflict("hub-max-nodes-reached"));
            }
        }

        let token_id = format!("bt-{}", random_hex(8)?);
        let raw_token = format!("rmb_{}", random_hex(32)?);
        let token_hash = sha256_hex(&raw_token);
        let expires_at_ms = now_ms.saturating_add(ttl_secs.saturating_mul(1_000));

        conn.execute(
            "INSERT INTO bootstrap_tokens (token_id, node_id, token_hash, display_alias, created_at_ms, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                token_id,
                node_id,
                token_hash,
                display_alias,
                now_ms as i64,
                expires_at_ms as i64,
            ],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(ProvisionedBootstrap {
            token_id,
            node_id: node_id.to_owned(),
            display_alias,
            bootstrap_token: raw_token,
            expires_at_ms,
        })
    }

    /// Local-admin provisioning: mints a revocable `viewer-read` token.
    pub fn provision_viewer(
        &self,
        label: &str,
        ttl_secs: Option<u64>,
        now_ms: u64,
    ) -> Result<ProvisionedViewer, HubStoreError> {
        let label_opt = Some(label.to_owned());
        validate_display_alias(&label_opt).map_err(HubStoreError::BadRequest)?;
        let expires_at_ms = match ttl_secs {
            Some(secs) => {
                if !(60..=365 * 86_400).contains(&secs) {
                    return Err(HubStoreError::BadRequest("hub-viewer-ttl-out-of-range"));
                }
                Some(now_ms.saturating_add(secs.saturating_mul(1_000)))
            }
            None => None,
        };

        let token_id = format!("vt-{}", random_hex(8)?);
        let raw_token = format!("rmv_{}", random_hex(32)?);
        let token_hash = sha256_hex(&raw_token);

        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.execute(
            "INSERT INTO credentials (token_id, scope, node_id, token_hash, label, created_at_ms, expires_at_ms)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6)",
            params![
                token_id,
                CredentialScope::ViewerRead.as_db_str(),
                token_hash,
                label.trim(),
                now_ms as i64,
                expires_at_ms.map(|v| v as i64),
            ],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(ProvisionedViewer {
            token_id,
            label: label.trim().to_owned(),
            viewer_token: raw_token,
            expires_at_ms,
        })
    }

    /// Revokes either a `credentials` token or an unused `bootstrap_tokens` entry by `token_id`.
    pub fn revoke_token(&self, token_id: &str, now_ms: u64) -> Result<bool, HubStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let n1 = conn
            .execute(
                "UPDATE credentials SET revoked_at_ms = ?1 WHERE token_id = ?2 AND revoked_at_ms IS NULL",
                params![now_ms as i64, token_id],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let n2 = conn
            .execute(
                "UPDATE bootstrap_tokens SET revoked_at_ms = ?1 WHERE token_id = ?2 AND revoked_at_ms IS NULL",
                params![now_ms as i64, token_id],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        Ok(n1 + n2 > 0)
    }

    /// Revokes a node and all its active bootstrap/node-write credentials immediately.
    pub fn revoke_node(&self, node_id: &str, now_ms: u64) -> Result<bool, HubStoreError> {
        validate_node_id(node_id).map_err(HubStoreError::BadRequest)?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let updated = tx
            .execute(
                "UPDATE nodes SET revoked_at_ms = ?1 WHERE node_id = ?2",
                params![now_ms as i64, node_id],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        tx.execute(
            "UPDATE credentials SET revoked_at_ms = ?1 WHERE node_id = ?2 AND revoked_at_ms IS NULL",
            params![now_ms as i64, node_id],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        tx.execute(
            "UPDATE bootstrap_tokens SET revoked_at_ms = ?1 WHERE node_id = ?2 AND revoked_at_ms IS NULL",
            params![now_ms as i64, node_id],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        Ok(updated > 0)
    }

    /// Lists non-secret metadata for all provisioned tokens (never exports hashes or raw secrets).
    pub fn list_tokens(&self) -> Result<Vec<TokenMetadata>, HubStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT token_id, scope, node_id, label, created_at_ms, expires_at_ms, revoked_at_ms
                     FROM credentials ORDER BY created_at_ms DESC",
                )
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(TokenMetadata {
                        token_id: row.get(0)?,
                        scope: row.get(1)?,
                        node_id: row.get(2)?,
                        label: row.get(3)?,
                        created_at_ms: row.get::<_, i64>(4)?.max(0) as u64,
                        expires_at_ms: row.get::<_, Option<i64>>(5)?.map(|v| v.max(0) as u64),
                        revoked: row.get::<_, Option<i64>>(6)?.is_some(),
                        used: false,
                    })
                })
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| HubStoreError::Internal(e.to_string()))?);
            }
        }
        {
            let mut stmt = conn
                .prepare(
                    "SELECT token_id, node_id, display_alias, created_at_ms, expires_at_ms, revoked_at_ms, used_at_ms
                     FROM bootstrap_tokens ORDER BY created_at_ms DESC",
                )
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(TokenMetadata {
                        token_id: row.get(0)?,
                        scope: "node-bootstrap".to_owned(),
                        node_id: Some(row.get(1)?),
                        label: row.get(2)?,
                        created_at_ms: row.get::<_, i64>(3)?.max(0) as u64,
                        expires_at_ms: Some(row.get::<_, i64>(4)?.max(0) as u64),
                        revoked: row.get::<_, Option<i64>>(5)?.is_some(),
                        used: row.get::<_, Option<i64>>(6)?.is_some(),
                    })
                })
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            for r in rows {
                out.push(r.map_err(|e| HubStoreError::Internal(e.to_string()))?);
            }
        }
        Ok(out)
    }

    /// Consumes a single-use, non-expired, node-bound bootstrap credential, rotates session_epoch,
    /// revokes any prior `node-write` token for that node, and issues a fresh `node-write` token.
    pub fn register_node(
        &self,
        bootstrap_token: &str,
        req: &NodeRegisterRequest,
        now_ms: u64,
    ) -> Result<NodeRegisterResponse, HubStoreError> {
        req.validate().map_err(HubStoreError::BadRequest)?;
        if !bootstrap_token.starts_with("rmb_") || bootstrap_token.len() < 40 {
            return Err(HubStoreError::Unauthorized("hub-bootstrap-token-invalid"));
        }

        let candidate_hash = sha256_hex(bootstrap_token);
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let row: Option<BootstrapRow> = tx
            .query_row(
                "SELECT token_id, node_id, token_hash, display_alias, expires_at_ms, used_at_ms, revoked_at_ms
                 FROM bootstrap_tokens WHERE token_hash = ?1",
                params![candidate_hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let Some((
            token_id,
            bound_node_id,
            stored_hash,
            provisioned_alias,
            expires_at,
            used_at,
            revoked_at,
        )) = row
        else {
            return Err(HubStoreError::Unauthorized("hub-bootstrap-token-invalid"));
        };
        if !ct_eq_hex(&candidate_hash, &stored_hash) {
            return Err(HubStoreError::Unauthorized("hub-bootstrap-token-invalid"));
        }
        if revoked_at.is_some() {
            return Err(HubStoreError::Unauthorized("hub-bootstrap-token-revoked"));
        }
        if used_at.is_some() {
            return Err(HubStoreError::Conflict("hub-bootstrap-token-already-used"));
        }
        if (now_ms as i64) > expires_at {
            return Err(HubStoreError::Unauthorized("hub-bootstrap-token-expired"));
        }
        // Strictly prevent identity takeover: bootstrap token is bound to one exact node_id!
        if bound_node_id != req.node_id {
            return Err(HubStoreError::Forbidden("hub-node-id-mismatch"));
        }

        // Consume bootstrap token atomically (single-use).
        let consumed = tx
            .execute(
                "UPDATE bootstrap_tokens SET used_at_ms = ?1 WHERE token_id = ?2 AND used_at_ms IS NULL",
                params![now_ms as i64, token_id],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        if consumed != 1 {
            return Err(HubStoreError::Conflict("hub-bootstrap-token-already-used"));
        }

        let effective_alias = req.display_alias.clone().or(provisioned_alias);
        let existing_epoch: Option<i64> = tx
            .query_row(
                "SELECT current_session_epoch FROM nodes WHERE node_id = ?1",
                params![req.node_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let next_epoch: u64 = match existing_epoch {
            Some(prev) => {
                let next = (prev.max(0) as u64).saturating_add(1);
                tx.execute(
                    "UPDATE nodes
                     SET display_alias = COALESCE(?1, display_alias),
                         last_registered_at_ms = ?2,
                         current_session_epoch = ?3,
                         last_sequence = 0,
                         revoked_at_ms = NULL
                     WHERE node_id = ?4",
                    params![effective_alias, now_ms as i64, next as i64, req.node_id],
                )
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
                next
            }
            None => {
                let node_count: i64 = tx
                    .query_row("SELECT COUNT(*) FROM nodes", [], |r| r.get(0))
                    .map_err(|e| HubStoreError::Internal(e.to_string()))?;
                if (node_count as usize) >= self.bounds.max_nodes {
                    return Err(HubStoreError::Conflict("hub-max-nodes-reached"));
                }
                tx.execute(
                    "INSERT INTO nodes (node_id, display_alias, created_at_ms, last_registered_at_ms, current_session_epoch, last_sequence)
                     VALUES (?1, ?2, ?3, ?3, 1, 0)",
                    params![req.node_id, effective_alias, now_ms as i64],
                )
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
                1
            }
        };

        // Revoke any previous node-write token for this node so superseded sessions cannot write.
        tx.execute(
            "UPDATE credentials SET revoked_at_ms = ?1 WHERE scope = 'node-write' AND node_id = ?2 AND revoked_at_ms IS NULL",
            params![now_ms as i64, req.node_id],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let new_token_id = format!("nt-{}", random_hex(8)?);
        let raw_node_token = format!("rmn_{}", random_hex(32)?);
        let new_hash = sha256_hex(&raw_node_token);
        tx.execute(
            "INSERT INTO credentials (token_id, scope, node_id, token_hash, label, created_at_ms)
             VALUES (?1, 'node-write', ?2, ?3, ?4, ?5)",
            params![
                new_token_id,
                req.node_id,
                new_hash,
                effective_alias,
                now_ms as i64,
            ],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(NodeRegisterResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: req.node_id.clone(),
            session_epoch: next_epoch,
            node_token: raw_node_token,
            heartbeat_interval_secs: self.bounds.heartbeat_interval_secs,
        })
    }

    /// Authenticates an active `node-write` or `viewer-read` Bearer token.
    pub fn authenticate(
        &self,
        raw_token: &str,
        now_ms: u64,
    ) -> Result<AuthenticatedPrincipal, HubStoreError> {
        if !(raw_token.starts_with("rmn_") || raw_token.starts_with("rmv_")) || raw_token.len() < 40
        {
            return Err(HubStoreError::Unauthorized("hub-token-invalid"));
        }
        let candidate_hash = sha256_hex(raw_token);
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let row: Option<CredentialRow> = conn
            .query_row(
                "SELECT token_id, scope, node_id, token_hash, expires_at_ms, revoked_at_ms, last_used_at_ms
                 FROM credentials WHERE token_hash = ?1",
                params![candidate_hash],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let Some((token_id, scope_str, node_id, stored_hash, expires_at, revoked_at, last_used)) =
            row
        else {
            return Err(HubStoreError::Unauthorized("hub-token-invalid"));
        };
        if !ct_eq_hex(&candidate_hash, &stored_hash) {
            return Err(HubStoreError::Unauthorized("hub-token-invalid"));
        }
        if revoked_at.is_some() {
            return Err(HubStoreError::Unauthorized("hub-token-revoked"));
        }
        if let Some(exp) = expires_at {
            if (now_ms as i64) > exp {
                return Err(HubStoreError::Unauthorized("hub-token-expired"));
            }
        }
        let Some(scope) = CredentialScope::from_db_str(&scope_str) else {
            return Err(HubStoreError::Unauthorized("hub-token-scope-invalid"));
        };
        let should_touch_last_used = last_used
            .map(|prev| (now_ms as i64).saturating_sub(prev) >= 60_000)
            .unwrap_or(true);
        if should_touch_last_used {
            let _ = conn.execute(
                "UPDATE credentials SET last_used_at_ms = ?1 WHERE token_id = ?2",
                params![now_ms as i64, token_id],
            );
        }
        Ok(AuthenticatedPrincipal {
            token_id,
            scope,
            node_id,
        })
    }

    /// Ingests an authenticated node snapshot with strict token-to-node binding,
    /// monotonic session_epoch/sequence replay defense, Hub receipt timestamping,
    /// and bounded coalesced history retention.
    pub fn ingest_snapshot(
        &self,
        principal: &AuthenticatedPrincipal,
        path_node_id: &str,
        snapshot: &MeshNodeSnapshotUpload,
        received_at_ms: u64,
    ) -> Result<SnapshotAcceptedResponse, HubStoreError> {
        if principal.scope != CredentialScope::NodeWrite {
            return Err(HubStoreError::Forbidden("hub-node-write-scope-required"));
        }
        snapshot.validate().map_err(HubStoreError::BadRequest)?;
        let seq_i64 = i64::try_from(snapshot.sequence)
            .map_err(|_| HubStoreError::BadRequest("mesh-sequence-invalid"))?;
        let epoch_i64 = i64::try_from(snapshot.session_epoch)
            .map_err(|_| HubStoreError::BadRequest("mesh-sequence-invalid"))?;
        if path_node_id != snapshot.node_id {
            return Err(HubStoreError::Forbidden("hub-node-path-mismatch"));
        }
        if principal.node_id.as_deref() != Some(path_node_id) {
            return Err(HubStoreError::Forbidden("hub-cross-node-write-denied"));
        }

        let snapshot_json =
            serde_json::to_string(snapshot).map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let node_row: Option<(i64, i64, Option<i64>)> = tx
            .query_row(
                "SELECT current_session_epoch, last_sequence, revoked_at_ms FROM nodes WHERE node_id = ?1",
                params![path_node_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let Some((current_epoch, last_seq, revoked_at)) = node_row else {
            return Err(HubStoreError::NotFound("hub-node-not-registered"));
        };
        if revoked_at.is_some() {
            return Err(HubStoreError::Unauthorized("hub-node-revoked"));
        }
        let current_epoch = current_epoch.max(0) as u64;
        let last_seq = last_seq.max(0) as u64;

        if snapshot.session_epoch < current_epoch {
            return Err(HubStoreError::Conflict("hub-session-epoch-superseded"));
        }
        if snapshot.session_epoch > current_epoch {
            return Err(HubStoreError::Conflict("hub-session-epoch-unregistered"));
        }
        if snapshot.sequence <= last_seq {
            return Err(HubStoreError::Conflict("hub-sequence-replay-or-stale"));
        }

        tx.execute(
            "UPDATE nodes
             SET display_alias = COALESCE(?1, display_alias),
                 last_sequence = ?2,
                 last_received_at_ms = ?3,
                 latest_snapshot_json = ?4
             WHERE node_id = ?5",
            params![
                snapshot.display_alias,
                seq_i64,
                received_at_ms as i64,
                snapshot_json,
                path_node_id,
            ],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let new_point = history_point_from_snapshot(snapshot, received_at_ms);
        let last_hist: Option<(i64, String)> = tx
            .query_row(
                "SELECT received_at_ms, point_json FROM snapshot_history
                 WHERE node_id = ?1 ORDER BY id DESC LIMIT 1",
                params![path_node_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let sample_interval_ms = self
            .bounds
            .history_sample_interval_secs
            .saturating_mul(1_000);
        let should_record = match last_hist {
            None => true,
            Some((prev_ms, prev_json)) => {
                let elapsed = received_at_ms.saturating_sub(prev_ms.max(0) as u64);
                if elapsed >= sample_interval_ms {
                    true
                } else if let Ok(prev_point) = serde_json::from_str::<MeshHistoryPoint>(&prev_json)
                {
                    material_state_changed(&prev_point, &new_point)
                } else {
                    true
                }
            }
        };

        if should_record {
            let point_json = serde_json::to_string(&new_point)
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            tx.execute(
                "INSERT INTO snapshot_history (node_id, received_at_ms, session_epoch, sequence, point_json)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    path_node_id,
                    received_at_ms as i64,
                    epoch_i64,
                    seq_i64,
                    point_json,
                ],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

            // Bounded retention: prune expired rows and enforce per-node cap.
            let cutoff_ms = received_at_ms.saturating_sub(
                self.bounds
                    .history_retention_hours
                    .saturating_mul(3_600_000),
            );
            tx.execute(
                "DELETE FROM snapshot_history WHERE node_id = ?1 AND received_at_ms < ?2",
                params![path_node_id, cutoff_ms as i64],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            tx.execute(
                "DELETE FROM snapshot_history
                 WHERE node_id = ?1 AND id NOT IN (
                     SELECT id FROM snapshot_history WHERE node_id = ?1 ORDER BY id DESC LIMIT ?2
                 )",
                params![path_node_id, self.bounds.max_history_per_node as i64],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        }

        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(SnapshotAcceptedResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: path_node_id.to_owned(),
            session_epoch: snapshot.session_epoch,
            sequence: snapshot.sequence,
            received_at_unix_ms: received_at_ms,
            history_recorded: should_record,
        })
    }

    /// Lists nodes with truthful Hub-clock presence and fresh-only fleet summary (`viewer-read` ONLY).
    pub fn list_nodes(
        &self,
        principal: &AuthenticatedPrincipal,
        limit: usize,
        offset: usize,
        server_now_ms: u64,
    ) -> Result<MeshNodesListResponse, HubStoreError> {
        if principal.scope != CredentialScope::ViewerRead {
            return Err(HubStoreError::Forbidden("hub-viewer-read-scope-required"));
        }
        let bounded_limit = limit.clamp(1, MAX_NODES_PAGE_LIMIT);
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT node_id, display_alias, created_at_ms, current_session_epoch, last_sequence,
                        last_received_at_ms, latest_snapshot_json, revoked_at_ms
                 FROM nodes ORDER BY node_id ASC",
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let rows = stmt
            .query_map([], |row| {
                let node_id: String = row.get(0)?;
                let display_alias: Option<String> = row.get(1)?;
                let created_at_ms = row.get::<_, i64>(2)?.max(0) as u64;
                let current_session_epoch = row.get::<_, i64>(3)?.max(0) as u64;
                let last_sequence = row.get::<_, i64>(4)?.max(0) as u64;
                let received_at_unix_ms = row.get::<_, Option<i64>>(5)?.map(|v| v.max(0) as u64);
                let latest_json: Option<String> = row.get(6)?;
                let revoked = row.get::<_, Option<i64>>(7)?.is_some();
                Ok((
                    node_id,
                    display_alias,
                    created_at_ms,
                    current_session_epoch,
                    last_sequence,
                    received_at_unix_ms,
                    latest_json,
                    revoked,
                ))
            })
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let mut all_views = Vec::new();
        for item in rows {
            let (
                node_id,
                display_alias,
                registered_at_unix_ms,
                current_session_epoch,
                last_sequence,
                received_at_unix_ms,
                latest_json,
                revoked,
            ) = item.map_err(|e| HubStoreError::Internal(e.to_string()))?;
            let (presence, age_seconds) = compute_presence(
                received_at_unix_ms,
                server_now_ms,
                self.bounds.stale_after_secs,
                self.bounds.offline_after_secs,
            );
            let latest_snapshot = latest_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<MeshNodeSnapshotUpload>(raw).ok());
            all_views.push(MeshNodeView {
                node_id,
                display_alias,
                presence,
                revoked,
                registered_at_unix_ms,
                current_session_epoch,
                last_sequence,
                received_at_unix_ms,
                age_seconds,
                latest_snapshot,
            });
        }

        let summary = summarize_fleet(&all_views);
        let total = all_views.len();
        let paged: Vec<MeshNodeView> = all_views
            .into_iter()
            .skip(offset)
            .take(bounded_limit)
            .collect();

        Ok(MeshNodesListResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            server_time_unix_ms: server_now_ms,
            summary,
            nodes: paged,
            total,
            limit: bounded_limit,
            offset,
        })
    }

    /// Returns one node view (`viewer-read` ONLY).
    pub fn get_node(
        &self,
        principal: &AuthenticatedPrincipal,
        node_id: &str,
        server_now_ms: u64,
    ) -> Result<MeshNodeView, HubStoreError> {
        if principal.scope != CredentialScope::ViewerRead {
            return Err(HubStoreError::Forbidden("hub-viewer-read-scope-required"));
        }
        validate_node_id(node_id).map_err(HubStoreError::BadRequest)?;
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let row: Option<NodeRow> = conn
            .query_row(
                "SELECT node_id, display_alias, created_at_ms, current_session_epoch, last_sequence,
                        last_received_at_ms, latest_snapshot_json, revoked_at_ms
                 FROM nodes WHERE node_id = ?1",
                params![node_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let Some((
            node_id,
            display_alias,
            created_at_ms,
            current_session_epoch,
            last_sequence,
            received_at_ms,
            latest_json,
            revoked_at,
        )) = row
        else {
            return Err(HubStoreError::NotFound("hub-node-not-found"));
        };

        let received_at_unix_ms = received_at_ms.map(|v| v.max(0) as u64);
        let (presence, age_seconds) = compute_presence(
            received_at_unix_ms,
            server_now_ms,
            self.bounds.stale_after_secs,
            self.bounds.offline_after_secs,
        );
        let latest_snapshot = latest_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<MeshNodeSnapshotUpload>(raw).ok());

        Ok(MeshNodeView {
            node_id,
            display_alias,
            presence,
            revoked: revoked_at.is_some(),
            registered_at_unix_ms: created_at_ms.max(0) as u64,
            current_session_epoch: current_session_epoch.max(0) as u64,
            last_sequence: last_sequence.max(0) as u64,
            received_at_unix_ms,
            age_seconds,
            latest_snapshot,
        })
    }

    /// Returns bounded coalesced history for one node (`viewer-read` ONLY).
    pub fn get_node_history(
        &self,
        principal: &AuthenticatedPrincipal,
        node_id: &str,
        limit: usize,
        since_ms: Option<u64>,
        server_now_ms: u64,
    ) -> Result<MeshNodeHistoryResponse, HubStoreError> {
        if principal.scope != CredentialScope::ViewerRead {
            return Err(HubStoreError::Forbidden("hub-viewer-read-scope-required"));
        }
        validate_node_id(node_id).map_err(HubStoreError::BadRequest)?;
        let bounded_limit = limit.clamp(1, MAX_HISTORY_LIMIT);

        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let exists: Option<String> = conn
            .query_row(
                "SELECT node_id FROM nodes WHERE node_id = ?1",
                params![node_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        if exists.is_none() {
            return Err(HubStoreError::NotFound("hub-node-not-found"));
        }

        let mut points = Vec::new();
        let retention_cutoff_ms = server_now_ms.saturating_sub(
            self.bounds
                .history_retention_hours
                .saturating_mul(3_600_000),
        );
        let requested_since = since_ms
            .map(|v| i64::try_from(v).unwrap_or(i64::MAX))
            .unwrap_or(0);
        // Enforce age retention on reads too, so offline/idle nodes never surface expired rows.
        let effective_since =
            requested_since.max(i64::try_from(retention_cutoff_ms).unwrap_or(i64::MAX));
        let mut stmt = conn
            .prepare(
                "SELECT point_json FROM snapshot_history
                 WHERE node_id = ?1 AND received_at_ms >= ?2
                 ORDER BY id DESC LIMIT ?3",
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let rows = stmt
            .query_map(
                params![node_id, effective_since, bounded_limit as i64],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        for r in rows {
            let raw = r.map_err(|e| HubStoreError::Internal(e.to_string()))?;
            if let Ok(pt) = serde_json::from_str::<MeshHistoryPoint>(&raw) {
                points.push(pt);
            }
        }
        // Return oldest-to-newest for timeline clarity.
        points.reverse();

        Ok(MeshNodeHistoryResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: node_id.to_owned(),
            server_time_unix_ms: server_now_ms,
            retention_hours: Some(self.bounds.history_retention_hours),
            max_history_per_node: Some(self.bounds.max_history_per_node),
            history_sample_interval_secs: Some(self.bounds.history_sample_interval_secs),
            points,
        })
    }
}

fn material_state_changed(a: &MeshHistoryPoint, b: &MeshHistoryPoint) -> bool {
    a.health != b.health
        || a.user_mode != b.user_mode
        || a.effective_activity != b.effective_activity
        || a.power_context != b.power_context
        || a.allow_new_work != b.allow_new_work
        || a.active_resource_profile != b.active_resource_profile
        || a.resource_control_enabled != b.resource_control_enabled
        || a.runners_total != b.runners_total
        || a.runners_busy != b.runners_busy
        || a.runners_admitted_idle != b.runners_admitted_idle
        || a.runners_unknown != b.runners_unknown
}

fn migrate(conn: &Connection) -> Result<(), HubStoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version INTEGER PRIMARY KEY,
             applied_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS bootstrap_tokens (
             token_id TEXT PRIMARY KEY,
             node_id TEXT NOT NULL,
             token_hash TEXT NOT NULL UNIQUE,
             display_alias TEXT,
             created_at_ms INTEGER NOT NULL,
             expires_at_ms INTEGER NOT NULL,
             used_at_ms INTEGER,
             revoked_at_ms INTEGER
         );
         CREATE TABLE IF NOT EXISTS nodes (
             node_id TEXT PRIMARY KEY,
             display_alias TEXT,
             created_at_ms INTEGER NOT NULL,
             last_registered_at_ms INTEGER NOT NULL,
             current_session_epoch INTEGER NOT NULL,
             last_sequence INTEGER NOT NULL,
             last_received_at_ms INTEGER,
             latest_snapshot_json TEXT,
             revoked_at_ms INTEGER
         );
         CREATE TABLE IF NOT EXISTS credentials (
             token_id TEXT PRIMARY KEY,
             scope TEXT NOT NULL CHECK (scope IN ('node-write', 'viewer-read')),
             node_id TEXT,
             token_hash TEXT NOT NULL UNIQUE,
             label TEXT,
             created_at_ms INTEGER NOT NULL,
             expires_at_ms INTEGER,
             revoked_at_ms INTEGER,
             last_used_at_ms INTEGER
         );
         CREATE TABLE IF NOT EXISTS snapshot_history (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             node_id TEXT NOT NULL REFERENCES nodes(node_id) ON DELETE CASCADE,
             received_at_ms INTEGER NOT NULL,
             session_epoch INTEGER NOT NULL,
             sequence INTEGER NOT NULL,
             point_json TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_snapshot_history_node_time
             ON snapshot_history (node_id, received_at_ms DESC);",
    )
    .map_err(|e| HubStoreError::Internal(format!("sqlite migration failed: {e}")))?;

    conn.execute(
        "INSERT OR IGNORE INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
        params![HUB_DB_SCHEMA_VERSION as i64, now_unix_ms() as i64],
    )
    .map_err(|e| HubStoreError::Internal(format!("record migration failed: {e}")))?;
    Ok(())
}
