//! SQLite persistence, schema migrations, credential verification, and bounded history
//! for `runnermesh-hub`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use runnermesh_protocol::{
    compute_presence, history_point_from_snapshot, summarize_fleet, validate_command_id,
    validate_display_alias, validate_node_id, CommandReceiptRequest, CoordinationDecisionRecord,
    CoordinationPolicy, CoordinationStatusResponse, CreateRemoteCommandRequest, DemandSignalRecord,
    DemandSignalRequest, DemandSignalResponse, EvaluateCoordinationResponse,
    FleetCoordinationInsights, FleetInsightsResponse, FleetInsightsWindow, MeshCommandStatus,
    MeshHistoryPoint, MeshNodeHistoryResponse, MeshNodeSnapshotUpload, MeshNodeView,
    MeshNodesListResponse, MeshRemoteCommandKind, MeshRemoteCommandRecord,
    NodeCommandsListResponse, NodeRegisterRequest, NodeRegisterResponse, PendingCommandsResponse,
    SnapshotAcceptedResponse, DEFAULT_HEARTBEAT_INTERVAL_SECS, DEFAULT_HISTORY_RETENTION_HOURS,
    DEFAULT_HISTORY_SAMPLE_INTERVAL_SECS, DEFAULT_MAX_HISTORY_PER_NODE, DEFAULT_OFFLINE_AFTER_SECS,
    DEFAULT_STALE_AFTER_SECS, MAX_ACTIVE_DEMAND_SIGNALS, MAX_COMMANDS_HISTORY_LIMIT,
    MAX_COORDINATION_DECISIONS_LIMIT, MAX_DEMAND_QUEUED_JOBS, MAX_HISTORY_LIMIT,
    MAX_NODES_PAGE_LIMIT, MAX_PENDING_COMMANDS_PER_NODE, MESH_PROTOCOL_SCHEMA_VERSION,
};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const HUB_DB_SCHEMA_VERSION: u32 = 4;
pub const DEFAULT_MAX_NODES: usize = 128;
pub const MAX_COMMANDS_RETAINED_PER_NODE: usize = 500;
pub const MAX_COORDINATION_DECISIONS_RETAINED: usize = 500;
pub const HUB_COORDINATOR_ACTOR_ID: &str = "hub-coordinator";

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
    ManagerControl,
}

impl CredentialScope {
    fn as_db_str(self) -> &'static str {
        match self {
            Self::NodeWrite => "node-write",
            Self::ViewerRead => "viewer-read",
            Self::ManagerControl => "manager-control",
        }
    }

    fn from_db_str(s: &str) -> Option<Self> {
        match s {
            "node-write" => Some(Self::NodeWrite),
            "viewer-read" => Some(Self::ViewerRead),
            "manager-control" => Some(Self::ManagerControl),
            _ => None,
        }
    }

    pub const fn can_read_fleet(self) -> bool {
        matches!(self, Self::ViewerRead | Self::ManagerControl)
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

/// One-time output of local admin `provision-manager` (v0.4-B remote management authority).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProvisionedManager {
    pub token_id: String,
    pub label: String,
    pub manager_token: String,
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
    /// Actionable privacy-safe remediation hints when integrity/schema or provisioning needs attention.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remediation_hints: Vec<String>,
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

/// Strictly sanitized operational counters/gauges for authenticated `GET /api/v1/metrics`.
/// Contains ZERO hostnames, node IDs, aliases, paths, repo scopes, tokens, or runner IDs.
#[derive(Clone, Debug, Default)]
pub struct HubMetricsSnapshot {
    pub nodes_by_presence_env: BTreeMap<(&'static str, &'static str), usize>,
    pub runners_admitted_idle: usize,
    pub runners_busy: usize,
    pub runners_unknown: usize,
    pub coordination_warm_gap: i64,
    pub coordination_commands_emitted_total: u64,
    pub coordination_rate_limited_total: u64,
    pub sqlite_schema_version: u32,
    pub db_history_rows: u64,
}

fn sanitize_environment_label(raw: Option<&str>) -> &'static str {
    match raw {
        Some("windows-workstation") => "windows-workstation",
        Some("linux-server") => "linux-server",
        Some("linux-wsl2") => "linux-wsl2",
        Some("linux-workstation") => "linux-workstation",
        Some("macos-workstation") => "macos-workstation",
        _ => "unknown",
    }
}

fn presence_label(p: runnermesh_protocol::MeshPresenceState) -> &'static str {
    match p {
        runnermesh_protocol::MeshPresenceState::Online => "online",
        runnermesh_protocol::MeshPresenceState::Stale => "stale",
        runnermesh_protocol::MeshPresenceState::Offline => "offline",
        runnermesh_protocol::MeshPresenceState::Unknown => "unknown",
    }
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
        let mut conn = Connection::open(&db_path)
            .map_err(|e| HubStoreError::Internal(format!("open sqlite failed: {e}")))?;
        restrict_file_permissions(&db_path)?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .map_err(|e| HubStoreError::Internal(format!("sqlite pragma failed: {e}")))?;

        migrate(&mut conn)?;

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
        let _ = tx.execute(
            "DELETE FROM remote_commands
             WHERE command_id IN (
                 SELECT command_id FROM remote_commands
                 WHERE issued_at_ms < ?1 AND status != 'PENDING'
                 LIMIT ?2
             )",
            params![cutoff_i64, limit],
        );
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

        let mut remediation_hints = Vec::new();
        if integrity != "ok" {
            remediation_hints.push(
                "SQLite integrity check failed; stop runnermesh-hub.service and restore from the latest verified `runnermesh-hub backup` snapshot.".to_owned(),
            );
        }
        if schema_version != HUB_DB_SCHEMA_VERSION {
            remediation_hints.push(format!(
                "SQLite schema version ({schema_version}) differs from expected v{HUB_DB_SCHEMA_VERSION}; verify binary version match and backup before upgrading."
            ));
        }
        if active_credentials == 0 {
            remediation_hints.push(
                "No active viewer/manager/node credentials provisioned yet; run `runnermesh-hub provision-viewer` or `provision-node`.".to_owned(),
            );
        }

        Ok(HubDoctorReport {
            ok: integrity == "ok" && schema_version == HUB_DB_SCHEMA_VERSION,
            schema_version,
            integrity_check: integrity,
            registered_nodes: registered_nodes.max(0) as usize,
            active_credentials: active_credentials.max(0) as usize,
            history_rows: history_rows.max(0) as usize,
            remediation_hints,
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

    /// Local-admin provisioning: mints a revocable `manager-control` token (`rmm_`, v0.4-B).
    /// Separate from `viewer-read` (`rmv_`) and `node-write` (`rmn_`).
    pub fn provision_manager(
        &self,
        label: &str,
        ttl_secs: Option<u64>,
        now_ms: u64,
    ) -> Result<ProvisionedManager, HubStoreError> {
        let label_opt = Some(label.to_owned());
        validate_display_alias(&label_opt).map_err(HubStoreError::BadRequest)?;
        let expires_at_ms = match ttl_secs {
            Some(secs) => {
                if !(60..=365 * 86_400).contains(&secs) {
                    return Err(HubStoreError::BadRequest("hub-manager-ttl-out-of-range"));
                }
                Some(now_ms.saturating_add(secs.saturating_mul(1_000)))
            }
            None => None,
        };

        let token_id = format!("mt-{}", random_hex(8)?);
        let raw_token = format!("rmm_{}", random_hex(32)?);
        let token_hash = sha256_hex(&raw_token);

        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        conn.execute(
            "INSERT INTO credentials (token_id, scope, node_id, token_hash, label, created_at_ms, expires_at_ms)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6)",
            params![
                token_id,
                CredentialScope::ManagerControl.as_db_str(),
                token_hash,
                label.trim(),
                now_ms as i64,
                expires_at_ms.map(|v| v as i64),
            ],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(ProvisionedManager {
            token_id,
            label: label.trim().to_owned(),
            manager_token: raw_token,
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

    /// Authenticates an active `node-write`, `viewer-read`, or `manager-control` Bearer token.
    pub fn authenticate(
        &self,
        raw_token: &str,
        now_ms: u64,
    ) -> Result<AuthenticatedPrincipal, HubStoreError> {
        if !(raw_token.starts_with("rmn_")
            || raw_token.starts_with("rmv_")
            || raw_token.starts_with("rmm_"))
            || raw_token.len() < 40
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

    /// Lists nodes with truthful Hub-clock presence and fresh-only fleet summary (`viewer-read` or `manager-control`).
    pub fn list_nodes(
        &self,
        principal: &AuthenticatedPrincipal,
        limit: usize,
        offset: usize,
        server_now_ms: u64,
    ) -> Result<MeshNodesListResponse, HubStoreError> {
        if !principal.scope.can_read_fleet() {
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

    /// Returns one node view (`viewer-read` or `manager-control`).
    pub fn get_node(
        &self,
        principal: &AuthenticatedPrincipal,
        node_id: &str,
        server_now_ms: u64,
    ) -> Result<MeshNodeView, HubStoreError> {
        if !principal.scope.can_read_fleet() {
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

    /// Returns bounded coalesced history for one node (`viewer-read` or `manager-control`).
    pub fn get_node_history(
        &self,
        principal: &AuthenticatedPrincipal,
        node_id: &str,
        limit: usize,
        since_ms: Option<u64>,
        server_now_ms: u64,
    ) -> Result<MeshNodeHistoryResponse, HubStoreError> {
        if !principal.scope.can_read_fleet() {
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

    /// Enqueues a bounded, typed v0.4-B remote management command (`manager-control` ONLY).
    pub fn create_remote_command(
        &self,
        principal: &AuthenticatedPrincipal,
        node_id: &str,
        req: &CreateRemoteCommandRequest,
        now_ms: u64,
    ) -> Result<MeshRemoteCommandRecord, HubStoreError> {
        if principal.scope != CredentialScope::ManagerControl {
            return Err(HubStoreError::Forbidden(
                "hub-manager-control-scope-required",
            ));
        }
        validate_node_id(node_id).map_err(HubStoreError::BadRequest)?;
        req.validate().map_err(HubStoreError::BadRequest)?;

        let kind_json =
            serde_json::to_string(&req.kind).map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let node_row: Option<(Option<String>, Option<i64>)> = tx
            .query_row(
                "SELECT latest_snapshot_json, revoked_at_ms FROM nodes WHERE node_id = ?1",
                params![node_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let Some((latest_json, revoked_at)) = node_row else {
            return Err(HubStoreError::NotFound("hub-node-not-found"));
        };
        if revoked_at.is_some() {
            return Err(HubStoreError::Conflict("hub-node-revoked"));
        }
        let parsed_snap = latest_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<MeshNodeSnapshotUpload>(raw).ok());
        let consented = parsed_snap
            .as_ref()
            .is_some_and(|snap| snap.policy.remote_control_enabled);
        if !consented {
            return Err(HubStoreError::Forbidden(
                "hub-node-remote-control-not-consented",
            ));
        }
        if matches!(req.kind, MeshRemoteCommandKind::CoordinationHint { .. }) {
            let coord_opted_in = parsed_snap
                .as_ref()
                .and_then(|snap| snap.supply_profile.as_ref())
                .is_some_and(|s| s.coordination_enabled);
            if !coord_opted_in {
                return Err(HubStoreError::Forbidden(
                    "hub-node-coordination-not-consented",
                ));
            }
        }

        expire_overdue_commands(&tx, node_id, now_ms)?;

        if let Some(idem) = req.idempotency_key.as_deref() {
            if let Some(existing) = query_command_by_idempotency(&tx, node_id, idem)? {
                if existing.kind != req.kind
                    || existing.expected_policy_revision != req.expected_policy_revision
                    || existing.issued_by_token_id != principal.token_id
                {
                    return Err(HubStoreError::Conflict("hub-idempotency-key-conflict"));
                }
                tx.commit()
                    .map_err(|e| HubStoreError::Internal(e.to_string()))?;
                return Ok(existing);
            }
        }

        let pending_count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM remote_commands WHERE node_id = ?1 AND status = 'PENDING'",
                params![node_id],
                |r| r.get(0),
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        if pending_count as usize >= MAX_PENDING_COMMANDS_PER_NODE {
            return Err(HubStoreError::Conflict("hub-pending-commands-limit"));
        }

        let command_id = format!("cmd-{}", random_hex(12)?);
        let expires_at_ms = now_ms.saturating_add(req.ttl_secs.saturating_mul(1_000));
        let expected_rev_i64 = req
            .expected_policy_revision
            .map(|v| i64::try_from(v).unwrap_or(i64::MAX));

        tx.execute(
            "INSERT INTO remote_commands (
                 command_id, node_id, issued_by_token_id, idempotency_key, kind_json,
                 expected_policy_revision, status, issued_at_ms, expires_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'PENDING', ?7, ?8)",
            params![
                command_id,
                node_id,
                principal.token_id,
                req.idempotency_key,
                kind_json,
                expected_rev_i64,
                now_ms as i64,
                expires_at_ms as i64,
            ],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        tx.execute(
            "DELETE FROM remote_commands
             WHERE node_id = ?1 AND status != 'PENDING'
               AND command_id NOT IN (
                   SELECT command_id FROM remote_commands
                   WHERE node_id = ?1
                   ORDER BY issued_at_ms DESC LIMIT ?2
               )",
            params![node_id, MAX_COMMANDS_RETAINED_PER_NODE as i64],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let created = query_command_by_id(&tx, &command_id)?
            .ok_or_else(|| HubStoreError::Internal("inserted command missing".to_owned()))?;
        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        Ok(created)
    }

    /// Returns active, non-expired `PENDING` commands for one node (`node-write` for `{node_id}` ONLY).
    pub fn get_pending_commands(
        &self,
        principal: &AuthenticatedPrincipal,
        node_id: &str,
        now_ms: u64,
    ) -> Result<PendingCommandsResponse, HubStoreError> {
        if principal.scope != CredentialScope::NodeWrite {
            return Err(HubStoreError::Forbidden("hub-node-write-scope-required"));
        }
        validate_node_id(node_id).map_err(HubStoreError::BadRequest)?;
        if principal.node_id.as_deref() != Some(node_id) {
            return Err(HubStoreError::Forbidden(
                "hub-cross-node-command-access-denied",
            ));
        }

        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let revoked: Option<Option<i64>> = tx
            .query_row(
                "SELECT revoked_at_ms FROM nodes WHERE node_id = ?1",
                params![node_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let Some(revoked_at) = revoked else {
            return Err(HubStoreError::NotFound("hub-node-not-registered"));
        };
        if revoked_at.is_some() {
            return Err(HubStoreError::Unauthorized("hub-node-revoked"));
        }

        expire_overdue_commands(&tx, node_id, now_ms)?;
        let commands = query_commands_for_node(
            &tx,
            node_id,
            Some("PENDING"),
            MAX_PENDING_COMMANDS_PER_NODE,
            true,
        )?;
        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(PendingCommandsResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: node_id.to_owned(),
            server_time_unix_ms: now_ms,
            commands,
        })
    }

    /// Records a redacted execution receipt from the target node (`node-write` for `{node_id}` ONLY).
    pub fn submit_command_receipt(
        &self,
        principal: &AuthenticatedPrincipal,
        node_id: &str,
        receipt: &CommandReceiptRequest,
        now_ms: u64,
    ) -> Result<MeshRemoteCommandRecord, HubStoreError> {
        if principal.scope != CredentialScope::NodeWrite {
            return Err(HubStoreError::Forbidden("hub-node-write-scope-required"));
        }
        validate_node_id(node_id).map_err(HubStoreError::BadRequest)?;
        if principal.node_id.as_deref() != Some(node_id) {
            return Err(HubStoreError::Forbidden(
                "hub-cross-node-command-access-denied",
            ));
        }
        receipt.validate().map_err(HubStoreError::BadRequest)?;
        validate_command_id(&receipt.command_id).map_err(HubStoreError::BadRequest)?;

        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let node_revoked: Option<Option<i64>> = tx
            .query_row(
                "SELECT revoked_at_ms FROM nodes WHERE node_id = ?1",
                params![node_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let Some(revoked_at) = node_revoked else {
            return Err(HubStoreError::NotFound("hub-node-not-found"));
        };
        if revoked_at.is_some() {
            return Err(HubStoreError::Forbidden("hub-node-revoked"));
        }

        let existing = query_command_by_id(&tx, &receipt.command_id)?
            .ok_or(HubStoreError::NotFound("hub-command-not-found"))?;
        if existing.target_node_id != node_id {
            return Err(HubStoreError::Forbidden(
                "hub-cross-node-command-access-denied",
            ));
        }

        if existing.status.is_terminal() {
            if existing.status == receipt.status {
                tx.commit()
                    .map_err(|e| HubStoreError::Internal(e.to_string()))?;
                return Ok(existing);
            }
            return Err(HubStoreError::Conflict("hub-command-already-terminal"));
        }

        if now_ms >= existing.expires_at_unix_ms
            && matches!(
                receipt.status,
                MeshCommandStatus::Accepted | MeshCommandStatus::Applied
            )
        {
            tx.execute(
                "UPDATE remote_commands
                 SET status = 'EXPIRED',
                     completed_at_ms = COALESCE(completed_at_ms, ?1),
                     result_reason_code = COALESCE(result_reason_code, 'command-expired-before-receipt')
                 WHERE command_id = ?2",
                params![now_ms as i64, receipt.command_id],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            tx.commit()
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            return Err(HubStoreError::Conflict("hub-command-already-expired"));
        }

        let ack_ms = existing.acknowledged_at_unix_ms.unwrap_or(now_ms) as i64;
        let completed_ms = if receipt.status.is_terminal() {
            Some(now_ms as i64)
        } else {
            None
        };
        let obs_rev = receipt
            .observed_policy_revision
            .map(|v| i64::try_from(v).unwrap_or(i64::MAX));
        let obs_allow = receipt.observed_allow_new_work.map(i64::from);

        tx.execute(
            "UPDATE remote_commands
             SET status = ?1,
                 acknowledged_at_ms = ?2,
                 completed_at_ms = ?3,
                 result_reason_code = ?4,
                 observed_policy_revision = COALESCE(?5, observed_policy_revision),
                 observed_user_mode = COALESCE(?6, observed_user_mode),
                 observed_allow_new_work = COALESCE(?7, observed_allow_new_work)
             WHERE command_id = ?8",
            params![
                receipt.status.as_db_str(),
                ack_ms,
                completed_ms,
                receipt.reason_code,
                obs_rev,
                receipt.observed_user_mode,
                obs_allow,
                receipt.command_id,
            ],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let updated = query_command_by_id(&tx, &receipt.command_id)?
            .ok_or_else(|| HubStoreError::Internal("updated command missing".to_owned()))?;
        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        Ok(updated)
    }

    /// Lists bounded recent remote commands & receipts for one node (`viewer-read` or `manager-control`).
    pub fn list_node_commands(
        &self,
        principal: &AuthenticatedPrincipal,
        node_id: &str,
        limit: usize,
        now_ms: u64,
    ) -> Result<NodeCommandsListResponse, HubStoreError> {
        if !principal.scope.can_read_fleet() {
            return Err(HubStoreError::Forbidden("hub-viewer-read-scope-required"));
        }
        validate_node_id(node_id).map_err(HubStoreError::BadRequest)?;
        let bounded = limit.clamp(1, MAX_COMMANDS_HISTORY_LIMIT);

        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let exists: Option<String> = tx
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

        expire_overdue_commands(&tx, node_id, now_ms)?;
        let total: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM remote_commands WHERE node_id = ?1",
                params![node_id],
                |r| r.get(0),
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let commands = query_commands_for_node(&tx, node_id, None, bounded, false)?;
        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(NodeCommandsListResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: node_id.to_owned(),
            server_time_unix_ms: now_ms,
            commands,
            total: total.max(0) as usize,
        })
    }

    /// Reads the persisted v0.5 coordination policy, computes a pure read-only live evaluation
    /// preview, and returns recent redacted decision records (`viewer-read` or `manager-control`).
    pub fn get_coordination_status(
        &self,
        principal: &AuthenticatedPrincipal,
        limit: usize,
        now_ms: u64,
    ) -> Result<CoordinationStatusResponse, HubStoreError> {
        if !principal.scope.can_read_fleet() {
            return Err(HubStoreError::Forbidden("hub-viewer-read-scope-required"));
        }
        let bounded = limit.clamp(1, MAX_COORDINATION_DECISIONS_LIMIT);
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let policy = load_coordination_policy(&conn)?;
        let (nodes, last_switch, inflight, inflight_hints, hourly_count, demand_input) =
            load_coordination_inputs(&conn, &self.bounds, now_ms)?;
        let evaluation = crate::coordinator::evaluate_fleet_coordination_with_demand(
            now_ms,
            &policy,
            true,
            &nodes,
            &last_switch,
            &inflight,
            &inflight_hints,
            hourly_count,
            &demand_input,
        );
        let recent_decisions = query_recent_coordination_decisions(&conn, bounded)?;
        Ok(CoordinationStatusResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            server_time_unix_ms: now_ms,
            policy,
            evaluation,
            recent_decisions,
        })
    }

    /// Records or refreshes a bounded, redacted queue-depth hint (`manager-control` scope ONLY).
    pub fn record_demand_signal(
        &self,
        principal: &AuthenticatedPrincipal,
        req: &DemandSignalRequest,
        now_ms: u64,
    ) -> Result<DemandSignalResponse, HubStoreError> {
        if principal.scope != CredentialScope::ManagerControl {
            return Err(HubStoreError::Forbidden(
                "hub-manager-control-scope-required",
            ));
        }
        req.validate().map_err(HubStoreError::BadRequest)?;
        let tags_json = serde_json::to_string(&req.capability_tags)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let expires_at_ms = now_ms.saturating_add(req.ttl_secs.saturating_mul(1_000));

        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        tx.execute(
            "DELETE FROM demand_signals WHERE expires_at_ms <= ?1",
            params![now_ms as i64],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let existing: Option<String> = tx
            .query_row(
                "SELECT source_id FROM demand_signals WHERE source_id = ?1",
                params![req.source_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        if existing.is_none() {
            let active_count: i64 = tx
                .query_row("SELECT COUNT(*) FROM demand_signals", [], |r| r.get(0))
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            if active_count as usize >= MAX_ACTIVE_DEMAND_SIGNALS {
                return Err(HubStoreError::Conflict(
                    "coord-demand-signals-capacity-reached",
                ));
            }
        }

        tx.execute(
            "INSERT INTO demand_signals (
                 source_id, queued_jobs, capability_tags_json, submitted_by_token_id,
                 received_at_ms, expires_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(source_id) DO UPDATE SET
                 queued_jobs = excluded.queued_jobs,
                 capability_tags_json = excluded.capability_tags_json,
                 submitted_by_token_id = excluded.submitted_by_token_id,
                 received_at_ms = excluded.received_at_ms,
                 expires_at_ms = excluded.expires_at_ms",
            params![
                req.source_id,
                i64::from(req.queued_jobs),
                tags_json,
                principal.token_id,
                now_ms as i64,
                expires_at_ms as i64,
            ],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let policy = load_coordination_policy(&tx)?;
        let active_signals_vec = load_active_demand_signals(&tx, now_ms)?;
        let mut active_signals = 0usize;
        let mut effective_queued_jobs = 0u32;
        for sig in &active_signals_vec {
            let matches_policy = policy.required_capability_tags.is_empty()
                || sig.capability_tags.is_empty()
                || policy
                    .required_capability_tags
                    .iter()
                    .all(|req_tag| sig.capability_tags.iter().any(|t| t == req_tag));
            if matches_policy {
                active_signals += 1;
                effective_queued_jobs = effective_queued_jobs
                    .saturating_add(sig.queued_jobs)
                    .min(MAX_DEMAND_QUEUED_JOBS);
            }
        }
        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(DemandSignalResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            server_time_unix_ms: now_ms,
            signal: DemandSignalRecord {
                source_id: req.source_id.clone(),
                queued_jobs: req.queued_jobs,
                capability_tags: req.capability_tags.clone(),
                received_at_unix_ms: now_ms,
                expires_at_unix_ms: expires_at_ms,
                submitted_by_token_id: principal.token_id.clone(),
            },
            active_signals,
            effective_queued_jobs,
        })
    }

    /// Collects strictly redacted operational gauges/counters for authenticated `GET /api/v1/metrics`.
    pub fn collect_metrics_snapshot(
        &self,
        principal: &AuthenticatedPrincipal,
        now_ms: u64,
    ) -> Result<HubMetricsSnapshot, HubStoreError> {
        if !principal.scope.can_read_fleet() {
            return Err(HubStoreError::Forbidden("hub-viewer-read-scope-required"));
        }
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let policy = load_coordination_policy(&conn)?;
        let (nodes, last_switch, inflight, inflight_hints, hourly_count, demand_input) =
            load_coordination_inputs(&conn, &self.bounds, now_ms)?;
        let eval = crate::coordinator::evaluate_fleet_coordination_with_demand(
            now_ms,
            &policy,
            true,
            &nodes,
            &last_switch,
            &inflight,
            &inflight_hints,
            hourly_count,
            &demand_input,
        );
        let fleet = summarize_fleet(&nodes);
        let mut nodes_by_presence_env: BTreeMap<(&'static str, &'static str), usize> =
            BTreeMap::new();
        for node in &nodes {
            let p_label = presence_label(node.presence);
            let env_label = sanitize_environment_label(
                node.latest_snapshot
                    .as_ref()
                    .and_then(|s| s.host.environment.as_deref()),
            );
            *nodes_by_presence_env
                .entry((p_label, env_label))
                .or_insert(0) += 1;
        }
        let (commands_emitted_total, rate_limited_total): (i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(emitted_count), 0),
                        COALESCE(SUM(CASE WHEN rate_limited != 0 THEN 1 ELSE 0 END), 0)
                 FROM coordination_decisions",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let schema_version: u32 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |r| r.get(0),
            )
            .unwrap_or(HUB_DB_SCHEMA_VERSION);
        let db_history_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM snapshot_history", [], |r| r.get(0))
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(HubMetricsSnapshot {
            nodes_by_presence_env,
            runners_admitted_idle: fleet.fresh_admitted_idle_runners,
            runners_busy: fleet.fresh_busy_runners,
            runners_unknown: fleet.fresh_unknown_runners,
            coordination_warm_gap: eval.warm_gap,
            coordination_commands_emitted_total: commands_emitted_total.max(0) as u64,
            coordination_rate_limited_total: rate_limited_total.max(0) as u64,
            sqlite_schema_version: schema_version,
            db_history_rows: db_history_rows.max(0) as u64,
        })
    }

    /// Collects strictly redacted fleet presence + warm-gap counters for internal alert evaluation.
    pub fn collect_alert_counters(
        &self,
        now_ms: u64,
    ) -> Result<(usize, usize, usize, i64), HubStoreError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let policy = load_coordination_policy(&conn)?;
        let (nodes, last_switch, inflight, inflight_hints, hourly_count, demand_input) =
            load_coordination_inputs(&conn, &self.bounds, now_ms)?;
        let warm_gap = if policy.enabled {
            let eval = crate::coordinator::evaluate_fleet_coordination_with_demand(
                now_ms,
                &policy,
                true,
                &nodes,
                &last_switch,
                &inflight,
                &inflight_hints,
                hourly_count,
                &demand_input,
            );
            eval.warm_gap
        } else {
            0
        };
        let fleet = summarize_fleet(&nodes);
        Ok((
            fleet.online_nodes,
            fleet.stale_nodes,
            fleet.offline_nodes,
            warm_gap,
        ))
    }

    /// Collects strictly redacted 24h & 7d fleet capacity insights (`viewer-read` / `manager-control`).
    /// Never exports hostnames, node IDs, aliases, paths, repo scopes, or credentials.
    pub fn collect_fleet_insights(
        &self,
        principal: &AuthenticatedPrincipal,
        now_ms: u64,
    ) -> Result<FleetInsightsResponse, HubStoreError> {
        if !principal.scope.can_read_fleet() {
            return Err(HubStoreError::Forbidden("hub-viewer-read-scope-required"));
        }
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let (nodes, _, _, _, _, _) = load_coordination_inputs(&conn, &self.bounds, now_ms)?;
        let fleet = summarize_fleet(&nodes);

        let mut nodes_by_environment: BTreeMap<String, usize> = BTreeMap::new();
        for node in &nodes {
            let env_label = sanitize_environment_label(
                node.latest_snapshot
                    .as_ref()
                    .and_then(|s| s.host.environment.as_deref()),
            );
            *nodes_by_environment
                .entry(env_label.to_owned())
                .or_insert(0) += 1;
        }

        const WINDOW_24H_MS: u64 = 24 * 60 * 60 * 1_000;
        const WINDOW_7D_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
        let cutoff_24h = now_ms.saturating_sub(WINDOW_24H_MS);
        let cutoff_7d = now_ms.saturating_sub(WINDOW_7D_MS);

        let (window_24h, window_7d) = collect_history_windows(&conn, cutoff_24h, cutoff_7d)?;
        let coordination_24h = collect_coordination_window(&conn, cutoff_24h)?;
        let coordination_7d = collect_coordination_window(&conn, cutoff_7d)?;

        Ok(FleetInsightsResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            server_time_unix_ms: now_ms,
            total_registered_nodes: fleet.total_nodes,
            online_nodes: fleet.online_nodes,
            stale_nodes: fleet.stale_nodes,
            offline_nodes: fleet.offline_nodes,
            nodes_by_environment,
            window_24h,
            window_7d,
            coordination_24h,
            coordination_7d,
        })
    }

    /// Validates and persists the fleet-wide v0.5 coordination policy (`manager-control` ONLY).
    pub fn update_coordination_policy(
        &self,
        principal: &AuthenticatedPrincipal,
        policy: &CoordinationPolicy,
        now_ms: u64,
    ) -> Result<CoordinationPolicy, HubStoreError> {
        if principal.scope != CredentialScope::ManagerControl {
            return Err(HubStoreError::Forbidden(
                "hub-manager-control-scope-required",
            ));
        }
        policy.validate().map_err(HubStoreError::BadRequest)?;
        let policy_json =
            serde_json::to_string(policy).map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        tx.execute(
            "INSERT INTO coordination_policy (id, policy_json, updated_at_ms)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET policy_json = excluded.policy_json, updated_at_ms = excluded.updated_at_ms",
            params![policy_json, now_ms as i64],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        if !policy.demand_elasticity_enabled {
            tx.execute("DELETE FROM demand_elasticity_state WHERE id = 1", [])
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        }
        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        Ok(policy.clone())
    }

    /// Evaluates fleet coordination (`manager-control` ONLY).
    /// When `dry_run == true`, performs zero database writes and emits zero commands.
    /// When `dry_run == false` and `policy.enabled == true`, atomically queues bounded
    /// `CoordinationHint` commands and appends a redacted audit decision row.
    pub fn evaluate_coordination(
        &self,
        principal: &AuthenticatedPrincipal,
        dry_run: bool,
        now_ms: u64,
    ) -> Result<EvaluateCoordinationResponse, HubStoreError> {
        if principal.scope != CredentialScope::ManagerControl {
            return Err(HubStoreError::Forbidden(
                "hub-manager-control-scope-required",
            ));
        }
        self.evaluate_coordination_inner(&principal.token_id, dry_run, now_ms)
    }

    /// Periodic background Hub reconciliation tick (no-op when `policy.enabled == false`).
    pub fn reconcile_coordination_tick(&self, now_ms: u64) -> Result<usize, HubStoreError> {
        let resp = self.evaluate_coordination_inner(HUB_COORDINATOR_ACTOR_ID, false, now_ms)?;
        Ok(resp.emitted_command_ids.len())
    }

    fn evaluate_coordination_inner(
        &self,
        actor_token_id: &str,
        dry_run: bool,
        now_ms: u64,
    ) -> Result<EvaluateCoordinationResponse, HubStoreError> {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        if dry_run {
            let policy = load_coordination_policy(&conn)?;
            let (nodes, last_switch, inflight, inflight_hints, hourly_count, demand_input) =
                load_coordination_inputs(&conn, &self.bounds, now_ms)?;
            let evaluation = crate::coordinator::evaluate_fleet_coordination_with_demand(
                now_ms,
                &policy,
                true,
                &nodes,
                &last_switch,
                &inflight,
                &inflight_hints,
                hourly_count,
                &demand_input,
            );
            return Ok(EvaluateCoordinationResponse {
                schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                server_time_unix_ms: now_ms,
                evaluation,
                emitted_command_ids: Vec::new(),
            });
        }

        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        // Expire overdue pending commands and expired demand signals before evaluating.
        tx.execute(
            "UPDATE remote_commands
             SET status = 'EXPIRED',
                 completed_at_ms = COALESCE(completed_at_ms, ?1),
                 result_reason_code = COALESCE(result_reason_code, 'command-expired-before-delivery')
             WHERE status = 'PENDING' AND expires_at_ms <= ?1",
            params![now_ms as i64],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        tx.execute(
            "DELETE FROM demand_signals WHERE expires_at_ms <= ?1",
            params![now_ms as i64],
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        let policy = load_coordination_policy(&tx)?;
        let (nodes, last_switch, inflight, inflight_hints, hourly_count, demand_input) =
            load_coordination_inputs(&tx, &self.bounds, now_ms)?;
        let evaluation = crate::coordinator::evaluate_fleet_coordination_with_demand(
            now_ms,
            &policy,
            false,
            &nodes,
            &last_switch,
            &inflight,
            &inflight_hints,
            hourly_count,
            &demand_input,
        );
        if policy.enabled && policy.demand_elasticity_enabled {
            let baseline_unchanged = demand_input.previous_effective_target.is_none()
                && evaluation.target_warm_admitted_runners == policy.min_warm_admitted_runners;
            if !baseline_unchanged
                && demand_input.previous_effective_target
                    != Some(evaluation.target_warm_admitted_runners)
            {
                tx.execute(
                    "INSERT INTO demand_elasticity_state (id, effective_target_warm, last_changed_at_ms)
                     VALUES (1, ?1, ?2)
                     ON CONFLICT(id) DO UPDATE SET
                         effective_target_warm = excluded.effective_target_warm,
                         last_changed_at_ms = excluded.last_changed_at_ms",
                    params![i64::from(evaluation.target_warm_admitted_runners), now_ms as i64],
                )
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            }
        }

        let mut emitted_command_ids = Vec::new();
        if policy.enabled && !evaluation.planned_actions.is_empty() {
            for plan in &evaluation.planned_actions {
                let pending_count: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM remote_commands WHERE node_id = ?1 AND status = 'PENDING'",
                        params![plan.target_node_id],
                        |r| r.get(0),
                    )
                    .map_err(|e| HubStoreError::Internal(e.to_string()))?;
                if pending_count as usize >= MAX_PENDING_COMMANDS_PER_NODE {
                    continue;
                }
                let kind = MeshRemoteCommandKind::CoordinationHint {
                    admit_preferred: plan.admit_preferred,
                    lease_ttl_secs: plan.lease_ttl_secs,
                    reason_code: plan.reason_code.clone(),
                };
                if kind.validate().is_err() {
                    continue;
                }
                let kind_json = serde_json::to_string(&kind)
                    .map_err(|e| HubStoreError::Internal(e.to_string()))?;
                let command_id = format!("cmd-{}", random_hex(12)?);
                let expires_at_ms =
                    now_ms.saturating_add(plan.lease_ttl_secs.saturating_mul(1_000));
                let expected_rev_i64 = plan
                    .expected_policy_revision
                    .map(|v| i64::try_from(v).unwrap_or(i64::MAX));
                tx.execute(
                    "INSERT INTO remote_commands (
                         command_id, node_id, issued_by_token_id, idempotency_key, kind_json,
                         expected_policy_revision, status, issued_at_ms, expires_at_ms
                     ) VALUES (?1, ?2, ?3, NULL, ?4, ?5, 'PENDING', ?6, ?7)",
                    params![
                        command_id,
                        plan.target_node_id,
                        actor_token_id,
                        kind_json,
                        expected_rev_i64,
                        now_ms as i64,
                        expires_at_ms as i64,
                    ],
                )
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
                tx.execute(
                    "DELETE FROM remote_commands
                     WHERE node_id = ?1 AND status != 'PENDING'
                       AND command_id NOT IN (
                           SELECT command_id FROM remote_commands
                           WHERE node_id = ?1
                           ORDER BY issued_at_ms DESC LIMIT ?2
                       )",
                    params![plan.target_node_id, MAX_COMMANDS_RETAINED_PER_NODE as i64],
                )
                .map_err(|e| HubStoreError::Internal(e.to_string()))?;
                emitted_command_ids.push(command_id);
            }
        }

        if policy.enabled && (!emitted_command_ids.is_empty() || evaluation.rate_limited) {
            let decision_id = format!("dec-{}", random_hex(10)?);
            tx.execute(
                "INSERT INTO coordination_decisions (
                     decision_id, evaluated_at_ms, actor_token_id, dry_run, target_warm,
                     eligible_nodes, admitted_idle, busy_runners, planned_count,
                     emitted_count, rate_limited, summary_reason
                 ) VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    decision_id,
                    now_ms as i64,
                    actor_token_id,
                    i64::from(evaluation.target_warm_admitted_runners),
                    evaluation.eligible_nodes as i64,
                    evaluation.admitted_idle_runners as i64,
                    evaluation.busy_runners as i64,
                    evaluation.planned_actions.len() as i64,
                    emitted_command_ids.len() as i64,
                    i64::from(evaluation.rate_limited),
                    evaluation.summary_reason,
                ],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
            tx.execute(
                "DELETE FROM coordination_decisions
                 WHERE decision_id NOT IN (
                     SELECT decision_id FROM coordination_decisions
                     ORDER BY evaluated_at_ms DESC LIMIT ?1
                 )",
                params![MAX_COORDINATION_DECISIONS_RETAINED as i64],
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        }

        tx.commit()
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;

        Ok(EvaluateCoordinationResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            server_time_unix_ms: now_ms,
            evaluation,
            emitted_command_ids,
        })
    }
}

fn load_coordination_policy(conn: &Connection) -> Result<CoordinationPolicy, HubStoreError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT policy_json FROM coordination_policy WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
    match raw {
        Some(json) => serde_json::from_str(&json)
            .map_err(|e| HubStoreError::Internal(format!("corrupt coordination_policy: {e}"))),
        None => Ok(CoordinationPolicy::default()),
    }
}

fn load_active_demand_signals(
    conn: &Connection,
    now_ms: u64,
) -> Result<Vec<DemandSignalRecord>, HubStoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT source_id, queued_jobs, capability_tags_json, submitted_by_token_id,
                    received_at_ms, expires_at_ms
             FROM demand_signals
             WHERE expires_at_ms > ?1
             ORDER BY source_id ASC",
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
    let rows = stmt
        .query_map(params![now_ms as i64], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        let (source_id, jobs, tags_json, token_id, recv_ms, exp_ms) =
            row.map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let capability_tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
        out.push(DemandSignalRecord {
            source_id,
            queued_jobs: jobs.max(0) as u32,
            capability_tags,
            received_at_unix_ms: recv_ms.max(0) as u64,
            expires_at_unix_ms: exp_ms.max(0) as u64,
            submitted_by_token_id: token_id,
        });
    }
    Ok(out)
}

#[allow(clippy::type_complexity)]
fn load_coordination_inputs(
    conn: &Connection,
    bounds: &HubPolicyBounds,
    now_ms: u64,
) -> Result<
    (
        Vec<MeshNodeView>,
        BTreeMap<String, u64>,
        BTreeSet<String>,
        BTreeMap<String, bool>,
        u32,
        crate::coordinator::DemandElasticityInput,
    ),
    HubStoreError,
> {
    let mut stmt = conn
        .prepare(
            "SELECT node_id, display_alias, last_registered_at_ms, current_session_epoch,
                    last_sequence, last_received_at_ms, latest_snapshot_json, revoked_at_ms
             FROM nodes ORDER BY node_id ASC",
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<i64>>(7)?,
            ))
        })
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

    let mut nodes = Vec::new();
    for row in rows {
        let (node_id, alias, reg_ms, epoch, seq, recv_ms, snap_json, rev_ms) =
            row.map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let recv_u64 = recv_ms.map(|v| v.max(0) as u64);
        let (presence, age_seconds) = compute_presence(
            recv_u64,
            now_ms,
            bounds.stale_after_secs,
            bounds.offline_after_secs,
        );
        let latest_snapshot = snap_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<MeshNodeSnapshotUpload>(s).ok());
        nodes.push(MeshNodeView {
            node_id,
            display_alias: alias,
            presence,
            revoked: rev_ms.is_some(),
            registered_at_unix_ms: reg_ms.max(0) as u64,
            current_session_epoch: epoch.max(0) as u64,
            last_sequence: seq.max(0) as u64,
            received_at_unix_ms: recv_u64,
            age_seconds,
            latest_snapshot,
        });
    }

    let one_hour_ago = now_ms.saturating_sub(3_600_000) as i64;
    let hourly_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM remote_commands
             WHERE json_extract(kind_json, '$.action') = 'coordination-hint' AND issued_at_ms >= ?1",
            params![one_hour_ago],
            |r| r.get(0),
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

    let mut last_switch = BTreeMap::new();
    {
        let mut s = conn
            .prepare(
                "SELECT node_id, MAX(issued_at_ms) FROM remote_commands
                 WHERE json_extract(kind_json, '$.action') = 'coordination-hint'
                 GROUP BY node_id",
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let mapped = s
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        for item in mapped {
            let (nid, ts) = item.map_err(|e| HubStoreError::Internal(e.to_string()))?;
            last_switch.insert(nid, ts.max(0) as u64);
        }
    }

    let mut inflight = BTreeSet::new();
    let mut inflight_hints = BTreeMap::new();
    {
        let mut s = conn
            .prepare(
                "SELECT node_id, kind_json FROM remote_commands
                 WHERE status = 'PENDING' AND expires_at_ms > ?1
                 ORDER BY issued_at_ms ASC",
            )
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let mapped = s
            .query_map(params![now_ms as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        for item in mapped {
            let (nid, kind_json) = item.map_err(|e| HubStoreError::Internal(e.to_string()))?;
            if let Ok(MeshRemoteCommandKind::CoordinationHint {
                admit_preferred, ..
            }) = serde_json::from_str::<MeshRemoteCommandKind>(&kind_json)
            {
                inflight_hints.insert(nid.clone(), admit_preferred);
            }
            inflight.insert(nid);
        }
    }

    let active_signals = load_active_demand_signals(conn, now_ms)?;
    let elasticity_row: Option<(i64, i64)> = conn
        .query_row(
            "SELECT effective_target_warm, last_changed_at_ms FROM demand_elasticity_state WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
    let demand_input = crate::coordinator::DemandElasticityInput {
        active_signals,
        previous_effective_target: elasticity_row.map(|(t, _)| t.max(0) as u32),
        last_target_change_unix_ms: elasticity_row.map(|(_, ts)| ts.max(0) as u64),
    };

    Ok((
        nodes,
        last_switch,
        inflight,
        inflight_hints,
        hourly_count.max(0) as u32,
        demand_input,
    ))
}

fn query_recent_coordination_decisions(
    conn: &Connection,
    limit: usize,
) -> Result<Vec<CoordinationDecisionRecord>, HubStoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT decision_id, evaluated_at_ms, actor_token_id, dry_run, target_warm,
                    eligible_nodes, admitted_idle, busy_runners, planned_count,
                    emitted_count, rate_limited, summary_reason
             FROM coordination_decisions
             ORDER BY evaluated_at_ms DESC
             LIMIT ?1",
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
    let rows = stmt
        .query_map(params![limit as i64], |r| {
            Ok(CoordinationDecisionRecord {
                decision_id: r.get(0)?,
                evaluated_at_unix_ms: r.get::<_, i64>(1)?.max(0) as u64,
                actor_token_id: r.get(2)?,
                dry_run: r.get::<_, i64>(3)? != 0,
                target_warm_admitted_runners: r.get::<_, i64>(4)?.max(0) as u32,
                eligible_nodes: r.get::<_, i64>(5)?.max(0) as usize,
                admitted_idle_runners: r.get::<_, i64>(6)?.max(0) as usize,
                busy_runners: r.get::<_, i64>(7)?.max(0) as usize,
                planned_count: r.get::<_, i64>(8)?.max(0) as usize,
                emitted_count: r.get::<_, i64>(9)?.max(0) as usize,
                rate_limited: r.get::<_, i64>(10)? != 0,
                summary_reason: r.get(11)?,
            })
        })
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| HubStoreError::Internal(e.to_string()))?);
    }
    Ok(out)
}

fn expire_overdue_commands(
    conn: &Connection,
    node_id: &str,
    now_ms: u64,
) -> Result<(), HubStoreError> {
    conn.execute(
        "UPDATE remote_commands
         SET status = 'EXPIRED',
             completed_at_ms = COALESCE(completed_at_ms, ?1),
             result_reason_code = COALESCE(result_reason_code, 'command-expired-before-delivery')
         WHERE node_id = ?2 AND status = 'PENDING' AND expires_at_ms <= ?1",
        params![now_ms as i64, node_id],
    )
    .map_err(|e| HubStoreError::Internal(e.to_string()))?;
    Ok(())
}

fn map_command_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MeshRemoteCommandRecord> {
    let kind_json: String = row.get(4)?;
    let kind: MeshRemoteCommandKind = serde_json::from_str(&kind_json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(err))
    })?;
    let status_raw: String = row.get(6)?;
    let status = MeshCommandStatus::from_db_str(&status_raw).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            6,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("corrupted command status: {status_raw}"),
            )),
        )
    })?;
    Ok(MeshRemoteCommandRecord {
        command_id: row.get(0)?,
        target_node_id: row.get(1)?,
        issued_by_token_id: row.get(2)?,
        idempotency_key: row.get(3)?,
        kind,
        expected_policy_revision: row.get::<_, Option<i64>>(5)?.map(|v| v.max(0) as u64),
        status,
        issued_at_unix_ms: row.get::<_, i64>(7)?.max(0) as u64,
        expires_at_unix_ms: row.get::<_, i64>(8)?.max(0) as u64,
        acknowledged_at_unix_ms: row.get::<_, Option<i64>>(9)?.map(|v| v.max(0) as u64),
        completed_at_unix_ms: row.get::<_, Option<i64>>(10)?.map(|v| v.max(0) as u64),
        result_reason_code: row.get(11)?,
        observed_policy_revision: row.get::<_, Option<i64>>(12)?.map(|v| v.max(0) as u64),
        observed_user_mode: row.get(13)?,
        observed_allow_new_work: row.get::<_, Option<i64>>(14)?.map(|v| v != 0),
    })
}

fn query_command_by_id(
    conn: &Connection,
    command_id: &str,
) -> Result<Option<MeshRemoteCommandRecord>, HubStoreError> {
    conn.query_row(
        "SELECT command_id, node_id, issued_by_token_id, idempotency_key, kind_json,
                expected_policy_revision, status, issued_at_ms, expires_at_ms,
                acknowledged_at_ms, completed_at_ms, result_reason_code,
                observed_policy_revision, observed_user_mode, observed_allow_new_work
         FROM remote_commands WHERE command_id = ?1",
        params![command_id],
        map_command_row,
    )
    .optional()
    .map_err(|e| HubStoreError::Internal(e.to_string()))
}

fn query_command_by_idempotency(
    conn: &Connection,
    node_id: &str,
    idempotency_key: &str,
) -> Result<Option<MeshRemoteCommandRecord>, HubStoreError> {
    conn.query_row(
        "SELECT command_id, node_id, issued_by_token_id, idempotency_key, kind_json,
                expected_policy_revision, status, issued_at_ms, expires_at_ms,
                acknowledged_at_ms, completed_at_ms, result_reason_code,
                observed_policy_revision, observed_user_mode, observed_allow_new_work
         FROM remote_commands WHERE node_id = ?1 AND idempotency_key = ?2",
        params![node_id, idempotency_key],
        map_command_row,
    )
    .optional()
    .map_err(|e| HubStoreError::Internal(e.to_string()))
}

fn query_commands_for_node(
    conn: &Connection,
    node_id: &str,
    status_filter: Option<&str>,
    limit: usize,
    ascending: bool,
) -> Result<Vec<MeshRemoteCommandRecord>, HubStoreError> {
    let order = if ascending { "ASC" } else { "DESC" };
    let mut out = Vec::new();
    if let Some(status) = status_filter {
        let sql = format!(
            "SELECT command_id, node_id, issued_by_token_id, idempotency_key, kind_json,
                    expected_policy_revision, status, issued_at_ms, expires_at_ms,
                    acknowledged_at_ms, completed_at_ms, result_reason_code,
                    observed_policy_revision, observed_user_mode, observed_allow_new_work
             FROM remote_commands
             WHERE node_id = ?1 AND status = ?2
             ORDER BY issued_at_ms {order} LIMIT ?3"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![node_id, status, limit as i64], map_command_row)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        for r in rows {
            out.push(r.map_err(|e| HubStoreError::Internal(e.to_string()))?);
        }
    } else {
        let sql = format!(
            "SELECT command_id, node_id, issued_by_token_id, idempotency_key, kind_json,
                    expected_policy_revision, status, issued_at_ms, expires_at_ms,
                    acknowledged_at_ms, completed_at_ms, result_reason_code,
                    observed_policy_revision, observed_user_mode, observed_allow_new_work
             FROM remote_commands
             WHERE node_id = ?1
             ORDER BY issued_at_ms {order} LIMIT ?2"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let rows = stmt
            .query_map(params![node_id, limit as i64], map_command_row)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        for r in rows {
            out.push(r.map_err(|e| HubStoreError::Internal(e.to_string()))?);
        }
    }
    Ok(out)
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

fn migrate(conn: &mut Connection) -> Result<(), HubStoreError> {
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
             scope TEXT NOT NULL CHECK (scope IN ('node-write', 'viewer-read', 'manager-control')),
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
    .map_err(|e| HubStoreError::Internal(format!("sqlite migration v1 failed: {e}")))?;

    let current_ver: u32 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |r| r.get(0),
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

    if current_ver < 2 {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| {
                HubStoreError::Internal(format!("sqlite migration v2 begin failed: {e}"))
            })?;
        tx.execute_batch(
            "CREATE TABLE credentials_v2 (
                 token_id TEXT PRIMARY KEY,
                 scope TEXT NOT NULL CHECK (scope IN ('node-write', 'viewer-read', 'manager-control')),
                 node_id TEXT,
                 token_hash TEXT NOT NULL UNIQUE,
                 label TEXT,
                 created_at_ms INTEGER NOT NULL,
                 expires_at_ms INTEGER,
                 revoked_at_ms INTEGER,
                 last_used_at_ms INTEGER
             );
             INSERT INTO credentials_v2 (
                 token_id, scope, node_id, token_hash, label,
                 created_at_ms, expires_at_ms, revoked_at_ms, last_used_at_ms
             )
             SELECT token_id, scope, node_id, token_hash, label,
                    created_at_ms, expires_at_ms, revoked_at_ms, last_used_at_ms
             FROM credentials;
             DROP TABLE credentials;
             ALTER TABLE credentials_v2 RENAME TO credentials;
             CREATE TABLE IF NOT EXISTS remote_commands (
                 command_id TEXT PRIMARY KEY,
                 node_id TEXT NOT NULL REFERENCES nodes(node_id) ON DELETE CASCADE,
                 issued_by_token_id TEXT NOT NULL,
                 idempotency_key TEXT,
                 kind_json TEXT NOT NULL,
                 expected_policy_revision INTEGER,
                 status TEXT NOT NULL CHECK (status IN ('PENDING', 'ACCEPTED', 'APPLIED', 'REJECTED', 'EXPIRED', 'FAILED')),
                 issued_at_ms INTEGER NOT NULL,
                 expires_at_ms INTEGER NOT NULL,
                 acknowledged_at_ms INTEGER,
                 completed_at_ms INTEGER,
                 result_reason_code TEXT,
                 observed_policy_revision INTEGER,
                 observed_user_mode TEXT,
                 observed_allow_new_work INTEGER
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_remote_commands_idempotency
                 ON remote_commands (node_id, idempotency_key) WHERE idempotency_key IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_remote_commands_node_status
                 ON remote_commands (node_id, status, issued_at_ms DESC);",
        )
        .map_err(|e| HubStoreError::Internal(format!("sqlite migration v2 failed: {e}")))?;
        tx.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![2_i64, now_unix_ms() as i64],
        )
        .map_err(|e| HubStoreError::Internal(format!("record migration v2 failed: {e}")))?;
        tx.commit().map_err(|e| {
            HubStoreError::Internal(format!("sqlite migration v2 commit failed: {e}"))
        })?;
    }

    if current_ver < 3 {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| {
                HubStoreError::Internal(format!("sqlite migration v3 begin failed: {e}"))
            })?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS coordination_policy (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 policy_json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS coordination_decisions (
                 decision_id TEXT PRIMARY KEY,
                 evaluated_at_ms INTEGER NOT NULL,
                 actor_token_id TEXT NOT NULL,
                 dry_run INTEGER NOT NULL,
                 target_warm INTEGER NOT NULL,
                 eligible_nodes INTEGER NOT NULL,
                 admitted_idle INTEGER NOT NULL,
                 busy_runners INTEGER NOT NULL,
                 planned_count INTEGER NOT NULL,
                 emitted_count INTEGER NOT NULL,
                 rate_limited INTEGER NOT NULL,
                 summary_reason TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_coord_decisions_time
                 ON coordination_decisions (evaluated_at_ms DESC);",
        )
        .map_err(|e| HubStoreError::Internal(format!("sqlite migration v3 failed: {e}")))?;
        let default_json = serde_json::to_string(&CoordinationPolicy::default())
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        tx.execute(
            "INSERT OR IGNORE INTO coordination_policy (id, policy_json, updated_at_ms) VALUES (1, ?1, ?2)",
            params![default_json, now_unix_ms() as i64],
        )
        .map_err(|e| HubStoreError::Internal(format!("seed coordination_policy failed: {e}")))?;
        tx.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![3_i64, now_unix_ms() as i64],
        )
        .map_err(|e| HubStoreError::Internal(format!("record migration v3 failed: {e}")))?;
        tx.commit().map_err(|e| {
            HubStoreError::Internal(format!("sqlite migration v3 commit failed: {e}"))
        })?;
    }

    if current_ver < 4 {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| {
                HubStoreError::Internal(format!("sqlite migration v4 begin failed: {e}"))
            })?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS demand_signals (
                 source_id TEXT PRIMARY KEY,
                 queued_jobs INTEGER NOT NULL,
                 capability_tags_json TEXT NOT NULL,
                 submitted_by_token_id TEXT NOT NULL,
                 received_at_ms INTEGER NOT NULL,
                 expires_at_ms INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_demand_signals_expires
                 ON demand_signals (expires_at_ms);
             CREATE TABLE IF NOT EXISTS demand_elasticity_state (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 effective_target_warm INTEGER NOT NULL,
                 last_changed_at_ms INTEGER NOT NULL
             );",
        )
        .map_err(|e| HubStoreError::Internal(format!("sqlite migration v4 failed: {e}")))?;
        tx.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![HUB_DB_SCHEMA_VERSION as i64, now_unix_ms() as i64],
        )
        .map_err(|e| HubStoreError::Internal(format!("record migration v4 failed: {e}")))?;
        tx.commit().map_err(|e| {
            HubStoreError::Internal(format!("sqlite migration v4 commit failed: {e}"))
        })?;
    } else {
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
            params![HUB_DB_SCHEMA_VERSION as i64, now_unix_ms() as i64],
        )
        .map_err(|e| HubStoreError::Internal(format!("record migration failed: {e}")))?;
    }
    Ok(())
}

#[derive(Default)]
struct WindowAcc {
    samples: u64,
    unique_nodes: BTreeSet<String>,
    busy_samples: u64,
    admitted_idle_samples: u64,
    total_busy_runners: u64,
    total_admitted_idle_runners: u64,
}

impl WindowAcc {
    fn record(&mut self, node_id: &str, pt: &MeshHistoryPoint) {
        self.samples = self.samples.saturating_add(1);
        self.unique_nodes.insert(node_id.to_owned());
        if pt.runners_busy > 0 {
            self.busy_samples = self.busy_samples.saturating_add(1);
        }
        if pt.runners_admitted_idle > 0 {
            self.admitted_idle_samples = self.admitted_idle_samples.saturating_add(1);
        }
        self.total_busy_runners = self
            .total_busy_runners
            .saturating_add(pt.runners_busy as u64);
        self.total_admitted_idle_runners = self
            .total_admitted_idle_runners
            .saturating_add(pt.runners_admitted_idle as u64);
    }

    fn finish(self) -> FleetInsightsWindow {
        let (busy_sample_ratio_percent, avg_admitted_idle_x100, avg_busy_x100) = match self
            .busy_samples
            .saturating_mul(100)
            .saturating_add(self.samples / 2)
            .checked_div(self.samples)
        {
            Some(ratio) => {
                let avg_idle = self
                    .total_admitted_idle_runners
                    .saturating_mul(100)
                    .saturating_add(self.samples / 2)
                    .checked_div(self.samples)
                    .unwrap_or(0);
                let avg_busy = self
                    .total_busy_runners
                    .saturating_mul(100)
                    .saturating_add(self.samples / 2)
                    .checked_div(self.samples)
                    .unwrap_or(0);
                (
                    Some(ratio.min(100) as u8),
                    avg_idle.min(u64::from(u32::MAX)) as u32,
                    avg_busy.min(u64::from(u32::MAX)) as u32,
                )
            }
            None => (None, 0, 0),
        };
        FleetInsightsWindow {
            snapshot_samples: self.samples,
            unique_reporting_nodes: self.unique_nodes.len(),
            busy_runner_samples: self.busy_samples,
            admitted_idle_runner_samples: self.admitted_idle_samples,
            busy_sample_ratio_percent,
            avg_admitted_idle_x100,
            avg_busy_x100,
        }
    }
}

/// Aggregates both 24h and 7d history windows in a single pass over the 7d range.
fn collect_history_windows(
    conn: &Connection,
    cutoff_24h: u64,
    cutoff_7d: u64,
) -> Result<(FleetInsightsWindow, FleetInsightsWindow), HubStoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT node_id, received_at_ms, point_json FROM snapshot_history
             WHERE received_at_ms >= ?1",
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;
    let mut rows = stmt
        .query(params![cutoff_7d as i64])
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

    let mut acc_24h = WindowAcc::default();
    let mut acc_7d = WindowAcc::default();

    while let Some(row) = rows
        .next()
        .map_err(|e| HubStoreError::Internal(e.to_string()))?
    {
        let node_id: String = row
            .get(0)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let received_at_ms: i64 = row
            .get(1)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        let point_json: String = row
            .get(2)
            .map_err(|e| HubStoreError::Internal(e.to_string()))?;
        if let Ok(pt) = serde_json::from_str::<MeshHistoryPoint>(&point_json) {
            acc_7d.record(&node_id, &pt);
            if received_at_ms >= cutoff_24h as i64 {
                acc_24h.record(&node_id, &pt);
            }
        }
    }

    Ok((acc_24h.finish(), acc_7d.finish()))
}

fn collect_coordination_window(
    conn: &Connection,
    cutoff_ms: u64,
) -> Result<FleetCoordinationInsights, HubStoreError> {
    let (total, deficit, emitted, rate_limited): (i64, i64, i64, i64) = conn
        .query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN admitted_idle < target_warm THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(emitted_count), 0),
                    COALESCE(SUM(CASE WHEN rate_limited != 0 THEN 1 ELSE 0 END), 0)
             FROM coordination_decisions
             WHERE evaluated_at_ms >= ?1",
            params![cutoff_ms as i64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|e| HubStoreError::Internal(e.to_string()))?;

    let evaluations_total = total.max(0) as u64;
    let warm_deficit_evaluations = deficit.max(0) as u64;
    let warm_deficit_ratio_percent = warm_deficit_evaluations
        .saturating_mul(100)
        .saturating_add(evaluations_total / 2)
        .checked_div(evaluations_total)
        .map(|pct| pct.min(100) as u8);

    Ok(FleetCoordinationInsights {
        evaluations_total,
        warm_deficit_evaluations,
        warm_deficit_ratio_percent,
        commands_emitted_total: emitted.max(0) as u64,
        rate_limited_evaluations: rate_limited.max(0) as u64,
    })
}
