//! First-use secure Mesh onboarding, Windows Generic Credential Store write/delete,
//! native OS secret prompting, and fail-closed partial-state cleanup (v0.4-A A01).
//!
//! Security invariants:
//! - Only writes or deletes owned credentials with prefix `runnermesh-mesh-` (never touches
//!   GitHub PATs or unrelated Windows Credential Manager entries).
//! - Never accepts raw tokens via CLI arguments, environment variables, URLs, logs, config JSON,
//!   or WebView JS renderer.
//! - Uses inbox Windows `CredUIPromptForWindowsCredentialsW` for Desktop secret entry and
//!   no-echo console / explicit `--*-stdin` for CLI entry, scrubbing all temporary buffers with
//!   `secure_zero_bytes`.
//! - Never enables outbound Mesh publishing automatically after registration (`enabled: false`).
//! - Fails closed if local vault or config persistence fails after the Hub consumed a one-time
//!   bootstrap token, cleans up only newly written owned local state, and surfaces exact Hub
//!   admin revocation/reprovision recovery instructions (never silently retries a consumed token).

use std::{
    collections::HashMap,
    fmt, fs,
    io::BufRead,
    path::{Path, PathBuf},
    sync::Mutex,
};

use runnermesh_protocol::{
    looks_like_secret, validate_display_alias, validate_hub_endpoint_url, validate_node_id,
    NodeRegisterRequest, MESH_PROTOCOL_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};

use crate::{
    admission::secure_zero_bytes, looks_like_secret_token, CredentialLease, MeshClientError,
    MeshConnectorConfig, MeshHttpClient, MeshTokenSource,
};

/// Mandatory prefix for all credentials created or deleted by RunnerMesh Mesh onboarding.
pub const MESH_CREDENTIAL_KEY_PREFIX: &str = "runnermesh-mesh-";
/// Default owned Windows Credential Manager key for the read-only Mesh viewer role.
pub const DEFAULT_MESH_VIEWER_CREDENTIAL_KEY: &str = "runnermesh-mesh-viewer";
/// Default owned Windows Credential Manager key for the v0.4-B remote manager-control role.
pub const DEFAULT_MESH_MANAGER_CREDENTIAL_KEY: &str = "runnermesh-mesh-manager";

/// Validates that a credential key belongs strictly to the owned `runnermesh-mesh-*` namespace
/// and is never a raw secret token. Leading/trailing whitespace and control characters are rejected.
pub fn validate_owned_mesh_credential_key(key: &str) -> Result<(), &'static str> {
    if key != key.trim()
        || key.is_empty()
        || key.len() > 128
        || !key.starts_with(MESH_CREDENTIAL_KEY_PREFIX)
        || key.len() <= MESH_CREDENTIAL_KEY_PREFIX.len()
    {
        return Err("mesh-credential-key-must-use-owned-prefix");
    }
    if looks_like_secret_token(key) || looks_like_secret(key) {
        return Err("mesh-credential-key-invalid");
    }
    if !key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("mesh-credential-key-invalid");
    }
    Ok(())
}

/// Non-secret local Mesh viewer/manager settings persisted atomically at
/// `%LOCALAPPDATA%\RunnerMesh\config\mesh-viewer.json` (shared between Desktop and CLI).
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MeshViewerConfig {
    #[serde(default)]
    pub hub_url: String,
    #[serde(default)]
    pub credential_key: String,
    #[serde(default)]
    pub allow_insecure_loopback: bool,
    /// Optional separate owned Windows Credential Manager key for `manager-control` (`rmm_`) role.
    #[serde(default)]
    pub manager_credential_key: Option<String>,
}

impl MeshViewerConfig {
    pub fn validate(&self) -> Result<(), &'static str> {
        let url = self.hub_url.trim();
        if !url.is_empty() {
            validate_hub_endpoint_url(url, self.allow_insecure_loopback)?;
        }
        let key = self.credential_key.trim();
        if !key.is_empty() {
            validate_owned_mesh_credential_key(key)?;
        }
        if let Some(mkey) = self.manager_credential_key.as_deref().map(str::trim) {
            if !mkey.is_empty() {
                validate_owned_mesh_credential_key(mkey)?;
            }
        }
        Ok(())
    }
}

pub fn default_viewer_config_path() -> Result<PathBuf, &'static str> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or("localappdata-unavailable")?;
    #[cfg(not(windows))]
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".config"))
        .ok_or("home-unavailable")?;
    Ok(base
        .join("RunnerMesh")
        .join("config")
        .join("mesh-viewer.json"))
}

pub fn load_viewer_config_file(path: &Path) -> Result<MeshViewerConfig, String> {
    if !path.is_file() {
        return Ok(MeshViewerConfig::default());
    }
    let raw = fs::read_to_string(path).map_err(|e| format!("read mesh-viewer.json failed: {e}"))?;
    let cfg: MeshViewerConfig =
        serde_json::from_str(&raw).map_err(|_| "invalid mesh-viewer.json".to_owned())?;
    cfg.validate().map_err(|code| code.to_owned())?;
    Ok(cfg)
}

pub fn save_viewer_config_file(path: &Path, config: &MeshViewerConfig) -> Result<(), String> {
    config.validate().map_err(|code| code.to_owned())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create mesh-viewer config dir failed: {e}"))?;
    }
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let serialized = serde_json::to_string_pretty(config)
        .map_err(|_| "serialize mesh-viewer.json failed".to_owned())?;
    fs::write(&tmp, serialized).map_err(|e| format!("write temp mesh-viewer.json failed: {e}"))?;
    // Rust's std::fs::rename uses MoveFileExW(MOVEFILE_REPLACE_EXISTING) on Windows.
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("commit mesh-viewer.json failed: {e}")
    })?;
    Ok(())
}

pub fn clear_viewer_config_file(path: &Path) -> Result<(), String> {
    if path.is_file() {
        fs::remove_file(path).map_err(|e| format!("remove mesh-viewer.json failed: {e}"))?;
    }
    Ok(())
}

/// Prepared non-secret opaque node identity ready for explicit Hub admin bootstrap provisioning.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PreparedNodeIdentity {
    pub node_id: String,
    pub node_salt: String,
    pub default_credential_key: String,
    pub reused_existing: bool,
    pub admin_provision_hint: String,
}

/// Generates or reuses a stable random opaque node ID and private local runner-key salt.
/// Never derives identity from hostnames, usernames, or hardware identifiers.
pub fn prepare_node_identity(
    existing_node_id: Option<&str>,
    existing_node_salt: Option<&str>,
    display_alias: Option<&str>,
) -> Result<PreparedNodeIdentity, &'static str> {
    let valid_existing_id = existing_node_id
        .map(str::trim)
        .filter(|id| !id.is_empty() && validate_node_id(id).is_ok());
    let (node_id, reused_existing) = match valid_existing_id {
        Some(id) => (id.to_owned(), true),
        None => (
            MeshConnectorConfig::generate_random_node_id()
                .map_err(|_| "mesh-entropy-unavailable")?,
            false,
        ),
    };
    let node_salt = match existing_node_salt
        .map(str::trim)
        .filter(|s| s.len() >= 8 && s.len() <= 128 && !looks_like_secret(s))
    {
        Some(s) => s.to_owned(),
        None => MeshConnectorConfig::generate_random_node_salt()
            .map_err(|_| "mesh-entropy-unavailable")?,
    };
    let default_credential_key = format!("{MESH_CREDENTIAL_KEY_PREFIX}node-{node_id}");
    let alias_flag = match display_alias.map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) if validate_display_alias(&Some(a.to_owned())).is_ok() => {
            format!(" --alias {a}")
        }
        _ => String::new(),
    };
    let admin_provision_hint = format!(
        "runnermesh-hub provision-node --config /etc/runnermesh-hub/hub.json --node-id {node_id}{alias_flag} --ttl-secs 900"
    );
    Ok(PreparedNodeIdentity {
        node_id,
        node_salt,
        default_credential_key,
        reused_existing,
        admin_provision_hint,
    })
}

/// Trait abstracting owned Mesh credential write/delete for production Windows Credential Manager
/// and deterministic synthetic tests.
pub trait MeshCredentialStore: Send + Sync {
    fn write_secret(&self, key: &str, secret: &CredentialLease) -> Result<(), &'static str>;
    fn delete_secret(&self, key: &str) -> Result<bool, &'static str>;
}

/// Deterministic in-memory credential store for synthetic onboarding & failure-injection tests.
#[derive(Default)]
pub struct InMemoryMeshCredentialStore {
    entries: Mutex<HashMap<String, String>>,
    fail_writes: Mutex<bool>,
}

impl InMemoryMeshCredentialStore {
    pub fn with_write_failure() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            fail_writes: Mutex::new(true),
        }
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(key)
    }

    pub fn entry_count(&self) -> usize {
        self.entries.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

impl MeshCredentialStore for InMemoryMeshCredentialStore {
    fn write_secret(&self, key: &str, secret: &CredentialLease) -> Result<(), &'static str> {
        validate_owned_mesh_credential_key(key)?;
        if *self.fail_writes.lock().unwrap_or_else(|p| p.into_inner()) {
            return Err("mesh-vault-write-failed");
        }
        let s = std::str::from_utf8(secret.expose_for_transport())
            .map_err(|_| "mesh-credential-invalid")?;
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key.to_owned(), s.to_owned());
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<bool, &'static str> {
        validate_owned_mesh_credential_key(key)?;
        Ok(self
            .entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(key)
            .is_some())
    }
}

impl MeshTokenSource for InMemoryMeshCredentialStore {
    fn resolve_token(&self, credential_key: &str) -> Result<CredentialLease, MeshClientError> {
        let guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let Some(raw) = guard.get(credential_key) else {
            return Err(MeshClientError::CredentialUnavailable(
                "mesh-credential-not-found",
            ));
        };
        CredentialLease::from_secret(raw.clone())
            .map_err(|_| MeshClientError::CredentialUnavailable("mesh-credential-invalid"))
    }
}

/// Production Windows Generic Credential Store writer/deleter restricted strictly to the
/// `runnermesh-mesh-*` owned key namespace. Writes UTF-8 ASCII bytes directly compatible with
/// `WindowsCredentialManagerStore` (`decode_windows_generic_credential_blob`).
#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsMeshCredentialStore;

#[cfg(windows)]
impl MeshCredentialStore for WindowsMeshCredentialStore {
    fn write_secret(&self, key: &str, secret: &CredentialLease) -> Result<(), &'static str> {
        use std::ptr;
        use windows_sys::Win32::Security::Credentials::{
            CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
        };

        validate_owned_mesh_credential_key(key)?;
        let mut target: Vec<u16> = key.encode_utf16().chain(std::iter::once(0)).collect();
        let mut user: Vec<u16> = "runnermesh"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut blob = secret.expose_for_transport().to_vec();
        let blob_len = u32::try_from(blob.len()).map_err(|_| "mesh-credential-too-large")?;

        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            Comment: ptr::null_mut(),
            LastWritten: windows_sys::Win32::Foundation::FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            },
            CredentialBlobSize: blob_len,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: ptr::null_mut(),
            TargetAlias: ptr::null_mut(),
            UserName: user.as_mut_ptr(),
        };

        // SAFETY: all pointers live for the synchronous duration of CredWriteW.
        let ok = unsafe { CredWriteW(&cred, 0) };
        secure_zero_bytes(&mut blob);
        if ok == 0 {
            return Err("mesh-vault-write-failed");
        }
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<bool, &'static str> {
        use windows_sys::Win32::{
            Foundation::{GetLastError, ERROR_NOT_FOUND},
            Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC},
        };

        validate_owned_mesh_credential_key(key)?;
        let target: Vec<u16> = key.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: target is NUL-terminated.
        let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NOT_FOUND {
                return Ok(false);
            }
            return Err("mesh-vault-delete-failed");
        }
        Ok(true)
    }
}

/// Parameters for first-use or re-registration node onboarding.
#[derive(Clone, Debug)]
pub struct NodeEnrollmentRequest {
    pub hub_url: String,
    pub node_id: String,
    pub node_salt: String,
    pub display_alias: Option<String>,
    pub credential_key: String,
    pub agent_version: String,
    pub allow_insecure_loopback: bool,
}

/// Non-secret receipt emitted after verified node registration and local persistence.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NodeEnrollmentReceipt {
    pub node_id: String,
    pub display_alias: Option<String>,
    pub hub_url: String,
    pub credential_key: String,
    pub session_epoch: u64,
    pub heartbeat_interval_secs: u64,
    /// Always `false` after enrollment: outbound Mesh publishing requires explicit user opt-in.
    pub enabled: bool,
    pub hub_version: String,
    pub hub_commit: String,
}

/// Non-secret receipt emitted after verified viewer credential import.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ViewerImportReceipt {
    pub hub_url: String,
    pub credential_key: String,
    pub hub_version: String,
    pub hub_commit: String,
    pub protocol_schema_version: u32,
    pub total_nodes: usize,
}

/// Non-secret result of testing Hub reachability + viewer authentication + version.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ViewerConnectionCheck {
    pub health_status: String,
    pub hub_version: String,
    pub hub_commit: String,
    pub protocol_schema_version: u32,
    pub total_nodes: usize,
}

/// Typed, privacy-safe onboarding errors (never embeds raw tokens).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MeshOnboardingError {
    InvalidInput(&'static str),
    WrongTokenScope(&'static str),
    Cancelled,
    Client(MeshClientError),
    ReadbackFailedAfterConsume {
        node_id: String,
        session_epoch: u64,
        reason: String,
    },
    VaultWriteFailedAfterConsume {
        node_id: String,
        session_epoch: u64,
        reason: &'static str,
    },
    ConfigPersistFailedAfterConsume {
        node_id: String,
        session_epoch: u64,
        vault_cleaned: bool,
        reason: String,
    },
    ViewerPersistFailed {
        vault_cleaned: bool,
        reason: String,
    },
    Io(&'static str),
}

impl fmt::Display for MeshOnboardingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(code) => write!(f, "invalid onboarding input: {code}"),
            Self::WrongTokenScope(code) => write!(f, "wrong token role/scope: {code}"),
            Self::Cancelled => write!(f, "secure prompt cancelled by user"),
            Self::Client(err) => write!(f, "{err}"),
            Self::ReadbackFailedAfterConsume {
                node_id,
                session_epoch,
                reason,
            } => write!(
                f,
                "hub consumed bootstrap for {node_id} (epoch {session_epoch}) but authenticated readback failed ({reason}); nothing was saved locally. Run on Hub: runnermesh-hub revoke-node --node-id {node_id}, then provision a fresh bootstrap token."
            ),
            Self::VaultWriteFailedAfterConsume {
                node_id,
                session_epoch,
                reason,
            } => write!(
                f,
                "hub consumed bootstrap for {node_id} (epoch {session_epoch}) but OS credential vault write failed ({reason}); config was NOT updated. Do not retry the consumed token. Run on Hub: runnermesh-hub revoke-node --node-id {node_id}, then provision a fresh bootstrap token."
            ),
            Self::ConfigPersistFailedAfterConsume {
                node_id,
                session_epoch,
                vault_cleaned,
                reason,
            } => write!(
                f,
                "hub consumed bootstrap for {node_id} (epoch {session_epoch}) but saving Agent config failed ({reason}); owned vault cleanup={vault_cleaned}. Do not retry the consumed token. Run on Hub: runnermesh-hub revoke-node --node-id {node_id}, then provision a fresh bootstrap token."
            ),
            Self::ViewerPersistFailed {
                vault_cleaned,
                reason,
            } => write!(
                f,
                "saving local viewer config failed ({reason}); owned vault cleanup={vault_cleaned}"
            ),
            Self::Io(code) => write!(f, "secure input I/O error: {code}"),
        }
    }
}

impl std::error::Error for MeshOnboardingError {}

/// Executes fail-closed single-node registration with a one-time `rmb_` bootstrap token:
/// 1. Validates inputs and bootstrap token prefix (`rmb_`).
/// 2. Registers once against the Hub over verified TLS (or opted-in loopback).
/// 3. Immediately verifies authenticated readback (`GET /api/v1/version`) with the new `rmn_` token.
/// 4. Writes the `rmn_` token into the owned Windows Generic Credential Store entry.
/// 5. Persists non-secret `MeshConnectorConfig` with **`enabled: false`** via `persist_config`.
/// 6. On any post-consume persistence error, fails closed, removes only newly written owned vault
///    state, and returns exact Hub admin revocation/reprovision recovery instructions.
pub fn enroll_node<F>(
    req: &NodeEnrollmentRequest,
    bootstrap_token: &CredentialLease,
    cred_store: &dyn MeshCredentialStore,
    persist_config: F,
) -> Result<NodeEnrollmentReceipt, MeshOnboardingError>
where
    F: FnOnce(MeshConnectorConfig) -> Result<(), String>,
{
    let hub_url = validate_hub_endpoint_url(&req.hub_url, req.allow_insecure_loopback)
        .map_err(MeshOnboardingError::InvalidInput)?;
    validate_node_id(&req.node_id).map_err(MeshOnboardingError::InvalidInput)?;
    validate_display_alias(&req.display_alias).map_err(MeshOnboardingError::InvalidInput)?;
    validate_owned_mesh_credential_key(&req.credential_key)
        .map_err(MeshOnboardingError::InvalidInput)?;
    if req.node_salt.trim().len() < 8 || req.node_salt.trim().len() > 128 {
        return Err(MeshOnboardingError::InvalidInput("mesh-node-salt-invalid"));
    }

    let raw_boot = std::str::from_utf8(bootstrap_token.expose_for_transport())
        .map_err(|_| MeshOnboardingError::InvalidInput("mesh-bootstrap-token-invalid"))?;
    if !raw_boot.starts_with("rmb_") || raw_boot.len() < 40 {
        return Err(MeshOnboardingError::WrongTokenScope(
            "expected-one-time-bootstrap-token-rmb",
        ));
    }

    let client = MeshHttpClient::new(&hub_url, req.allow_insecure_loopback)
        .map_err(MeshOnboardingError::Client)?;
    let wire_req = NodeRegisterRequest {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        node_id: req.node_id.clone(),
        display_alias: req.display_alias.clone(),
        agent_version: req.agent_version.clone(),
    };
    let mut reg_resp = client
        .register_node(bootstrap_token, &wire_req)
        .map_err(MeshOnboardingError::Client)?;

    // Move newly minted rmn_ token directly into a zeroizing CredentialLease without extra copies.
    let raw_node_token = std::mem::take(&mut reg_resp.node_token);
    let node_lease =
        CredentialLease::from_owned_secret(raw_node_token.into_bytes()).map_err(|_| {
            MeshOnboardingError::ReadbackFailedAfterConsume {
                node_id: reg_resp.node_id.clone(),
                session_epoch: reg_resp.session_epoch,
                reason: "hub-returned-malformed-node-token".to_owned(),
            }
        })?;

    // Verify authenticated readback BEFORE writing vault or Agent config.
    let ver = client.version(&node_lease).map_err(|err| {
        MeshOnboardingError::ReadbackFailedAfterConsume {
            node_id: reg_resp.node_id.clone(),
            session_epoch: reg_resp.session_epoch,
            reason: err.to_string(),
        }
    })?;

    // Write owned credential into OS vault.
    if let Err(code) = cred_store.write_secret(&req.credential_key, &node_lease) {
        return Err(MeshOnboardingError::VaultWriteFailedAfterConsume {
            node_id: reg_resp.node_id,
            session_epoch: reg_resp.session_epoch,
            reason: code,
        });
    }

    let heartbeat_secs = reg_resp.heartbeat_interval_secs.clamp(5, 120);
    let mesh_cfg = MeshConnectorConfig {
        // Explicit opt-in invariants: registration NEVER auto-enables publishing or remote control.
        enabled: false,
        hub_url: Some(hub_url.clone()),
        node_id: Some(reg_resp.node_id.clone()),
        node_salt: Some(req.node_salt.clone()),
        display_alias: req.display_alias.clone(),
        credential_key: Some(req.credential_key.clone()),
        session_epoch: reg_resp.session_epoch,
        heartbeat_interval_secs: heartbeat_secs,
        allow_insecure_loopback: req.allow_insecure_loopback,
        remote_control_enabled: false,
        ..MeshConnectorConfig::default()
    };

    if let Err(reason) = persist_config(mesh_cfg) {
        let vault_cleaned = cred_store
            .delete_secret(&req.credential_key)
            .unwrap_or(false);
        return Err(MeshOnboardingError::ConfigPersistFailedAfterConsume {
            node_id: reg_resp.node_id,
            session_epoch: reg_resp.session_epoch,
            vault_cleaned,
            reason,
        });
    }

    Ok(NodeEnrollmentReceipt {
        node_id: reg_resp.node_id,
        display_alias: req.display_alias.clone(),
        hub_url,
        credential_key: req.credential_key.clone(),
        session_epoch: reg_resp.session_epoch,
        heartbeat_interval_secs: heartbeat_secs,
        enabled: false,
        hub_version: ver.version,
        hub_commit: ver.commit,
    })
}

/// Imports and verifies a least-privilege `rmv_` viewer-read token independently of any local Agent:
/// 1. Validates Hub URL, owned `runnermesh-mesh-*` key, and `rmv_` prefix (rejects `rmn_`/`rmb_`/PAT).
/// 2. Verifies authenticated `GET /api/v1/version` AND `GET /api/v1/nodes?limit=1` against the Hub.
/// 3. Writes the `rmv_` token to the owned credential store and persists non-secret `MeshViewerConfig`.
/// 4. Cleans up the owned vault entry if saving `MeshViewerConfig` fails.
pub fn import_viewer_credential<F>(
    hub_url: &str,
    credential_key: &str,
    allow_insecure_loopback: bool,
    viewer_token: &CredentialLease,
    cred_store: &dyn MeshCredentialStore,
    persist_viewer_config: F,
) -> Result<ViewerImportReceipt, MeshOnboardingError>
where
    F: FnOnce(&MeshViewerConfig) -> Result<(), String>,
{
    let normalized_url = validate_hub_endpoint_url(hub_url, allow_insecure_loopback)
        .map_err(MeshOnboardingError::InvalidInput)?;
    validate_owned_mesh_credential_key(credential_key)
        .map_err(MeshOnboardingError::InvalidInput)?;

    let raw_tok = std::str::from_utf8(viewer_token.expose_for_transport())
        .map_err(|_| MeshOnboardingError::InvalidInput("mesh-viewer-token-invalid"))?;
    if !raw_tok.starts_with("rmv_") || raw_tok.len() < 40 {
        return Err(MeshOnboardingError::WrongTokenScope(
            "expected-viewer-read-token-rmv",
        ));
    }

    let client = MeshHttpClient::new(&normalized_url, allow_insecure_loopback)
        .map_err(MeshOnboardingError::Client)?;
    let ver = client
        .version(viewer_token)
        .map_err(MeshOnboardingError::Client)?;
    let nodes = client
        .list_nodes(viewer_token, 1, 0)
        .map_err(MeshOnboardingError::Client)?;

    cred_store
        .write_secret(credential_key, viewer_token)
        .map_err(MeshOnboardingError::InvalidInput)?;

    let cfg = MeshViewerConfig {
        hub_url: normalized_url.clone(),
        credential_key: credential_key.to_owned(),
        allow_insecure_loopback,
        manager_credential_key: None,
    };
    if let Err(reason) = persist_viewer_config(&cfg) {
        let vault_cleaned = cred_store.delete_secret(credential_key).unwrap_or(false);
        return Err(MeshOnboardingError::ViewerPersistFailed {
            vault_cleaned,
            reason,
        });
    }

    Ok(ViewerImportReceipt {
        hub_url: normalized_url,
        credential_key: cfg.credential_key,
        hub_version: ver.version,
        hub_commit: ver.commit,
        protocol_schema_version: ver.protocol_schema_version,
        total_nodes: nodes.total,
    })
}

/// Imports and verifies a separate `rmm_` manager-control credential for v0.4-B remote management.
/// Rejects `rmv_`, `rmn_`, `rmb_`, and GitHub PAT tokens.
pub fn import_manager_credential<F>(
    hub_url: &str,
    credential_key: &str,
    allow_insecure_loopback: bool,
    manager_token: &CredentialLease,
    cred_store: &dyn MeshCredentialStore,
    persist_manager_config: F,
) -> Result<ViewerImportReceipt, MeshOnboardingError>
where
    F: FnOnce(&str, &str, bool) -> Result<(), String>,
{
    let normalized_url = validate_hub_endpoint_url(hub_url, allow_insecure_loopback)
        .map_err(MeshOnboardingError::InvalidInput)?;
    validate_owned_mesh_credential_key(credential_key)
        .map_err(MeshOnboardingError::InvalidInput)?;

    let raw_tok = std::str::from_utf8(manager_token.expose_for_transport())
        .map_err(|_| MeshOnboardingError::InvalidInput("mesh-manager-token-invalid"))?;
    if !raw_tok.starts_with("rmm_") || raw_tok.len() < 40 {
        return Err(MeshOnboardingError::WrongTokenScope(
            "expected-manager-control-token-rmm",
        ));
    }

    let client = MeshHttpClient::new(&normalized_url, allow_insecure_loopback)
        .map_err(MeshOnboardingError::Client)?;
    let ver = client
        .version(manager_token)
        .map_err(MeshOnboardingError::Client)?;
    let nodes = client
        .list_nodes(manager_token, 1, 0)
        .map_err(MeshOnboardingError::Client)?;

    cred_store
        .write_secret(credential_key, manager_token)
        .map_err(MeshOnboardingError::InvalidInput)?;

    if let Err(reason) =
        persist_manager_config(&normalized_url, credential_key, allow_insecure_loopback)
    {
        let vault_cleaned = cred_store.delete_secret(credential_key).unwrap_or(false);
        return Err(MeshOnboardingError::ViewerPersistFailed {
            vault_cleaned,
            reason,
        });
    }

    Ok(ViewerImportReceipt {
        hub_url: normalized_url,
        credential_key: credential_key.to_owned(),
        hub_version: ver.version,
        hub_commit: ver.commit,
        protocol_schema_version: ver.protocol_schema_version,
        total_nodes: nodes.total,
    })
}

/// Reads one bounded, trimmed secret line from an arbitrary `BufRead` (stdin pipe or test reader),
/// moving bytes directly into a zeroizing `CredentialLease` and scrubbing all temporary buffers.
pub fn read_secret_from_reader<R: BufRead>(
    reader: R,
) -> Result<CredentialLease, MeshOnboardingError> {
    const MAX_SECRET_LINE_BYTES: u64 = 8192;
    let mut buf = Vec::new();
    let n = match reader
        .take(MAX_SECRET_LINE_BYTES)
        .read_until(b'\n', &mut buf)
    {
        Ok(n) => n,
        Err(_) => {
            secure_zero_bytes(&mut buf);
            return Err(MeshOnboardingError::Io("stdin-read-failed"));
        }
    };
    if n == 0 {
        secure_zero_bytes(&mut buf);
        return Err(MeshOnboardingError::Cancelled);
    }
    while matches!(buf.last(), Some(b'\n' | b'\r' | b' ' | b'\t')) {
        buf.pop();
    }
    let start = buf
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t'))
        .unwrap_or(buf.len());
    let mut trimmed = buf[start..].to_vec();
    secure_zero_bytes(&mut buf);
    if trimmed.is_empty() {
        secure_zero_bytes(&mut trimmed);
        return Err(MeshOnboardingError::Cancelled);
    }
    if std::str::from_utf8(&trimmed).is_err() {
        secure_zero_bytes(&mut trimmed);
        return Err(MeshOnboardingError::InvalidInput("secret-not-utf8"));
    }
    CredentialLease::from_owned_secret(trimmed)
        .map_err(|_| MeshOnboardingError::InvalidInput("secret-contains-invalid-chars"))
}

/// Reads a secret in CLI mode: from piped stdin if `force_stdin` or non-console stdin, or via a
/// Windows no-echo console prompt (`SetConsoleMode` disabling `ENABLE_ECHO_INPUT` with RAII restore).
#[cfg(windows)]
pub fn read_secret_from_console_or_stdin(
    prompt: &str,
    force_stdin: bool,
) -> Result<CredentialLease, MeshOnboardingError> {
    use std::io::Write;
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE,
    };

    if force_stdin {
        let stdin = std::io::stdin();
        return read_secret_from_reader(stdin.lock());
    }

    let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut old_mode: u32 = 0;
    let is_console = unsafe { GetConsoleMode(handle, &mut old_mode) } != 0;
    if !is_console {
        let stdin = std::io::stdin();
        return read_secret_from_reader(stdin.lock());
    }

    struct ConsoleModeGuard {
        handle: windows_sys::Win32::Foundation::HANDLE,
        old_mode: u32,
    }
    impl Drop for ConsoleModeGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = SetConsoleMode(self.handle, self.old_mode);
            }
        }
    }

    let _guard = ConsoleModeGuard { handle, old_mode };
    if unsafe { SetConsoleMode(handle, old_mode & !ENABLE_ECHO_INPUT) } == 0 {
        return Err(MeshOnboardingError::Io("console-no-echo-failed"));
    }
    let _ = write!(std::io::stderr(), "{prompt}");
    let _ = std::io::stderr().flush();
    let stdin = std::io::stdin();
    let res = read_secret_from_reader(stdin.lock());
    let _ = writeln!(std::io::stderr());
    res
}

/// Reads a secret in CLI mode on Unix: from piped stdin if `force_stdin` or non-TTY stdin,
/// or via POSIX `termios` no-echo TTY prompt with RAII echo restoration.
#[cfg(unix)]
pub fn read_secret_from_console_or_stdin(
    prompt: &str,
    force_stdin: bool,
) -> Result<CredentialLease, MeshOnboardingError> {
    use std::io::Write;
    use std::os::unix::io::AsRawFd;

    let stdin = std::io::stdin();
    let fd = stdin.as_raw_fd();
    if force_stdin || unsafe { libc::isatty(fd) } == 0 {
        return read_secret_from_reader(stdin.lock());
    }

    let mut old_termios: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut old_termios) } != 0 {
        return Err(MeshOnboardingError::Io("tty-no-echo-failed"));
    }

    struct TermiosGuard {
        fd: libc::c_int,
        old: libc::termios,
    }
    impl Drop for TermiosGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = libc::tcsetattr(self.fd, libc::TCSANOW, &self.old);
            }
        }
    }

    let _guard = TermiosGuard {
        fd,
        old: old_termios,
    };
    let mut no_echo = old_termios;
    no_echo.c_lflag &= !libc::ECHO;
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &no_echo) } != 0 {
        return Err(MeshOnboardingError::Io("tty-no-echo-failed"));
    }
    let _ = write!(std::io::stderr(), "{prompt}");
    let _ = std::io::stderr().flush();
    let res = read_secret_from_reader(stdin.lock());
    let _ = writeln!(std::io::stderr());
    res
}

/// Prompts the user for a single Mesh token using the inbox Windows OS protected credential dialog
/// (`CredUIPromptForWindowsCredentialsW`). Raw secret bytes stay strictly inside Rust memory,
/// never touching the WebView DOM/JS renderer, IPC JSON, argv, environment, or logs, and all
/// temporary Win32 auth buffers are zeroized before release.
#[cfg(windows)]
pub fn prompt_windows_os_secret(
    caption: &str,
    message: &str,
    default_user_label: &str,
) -> Result<CredentialLease, MeshOnboardingError> {
    use std::{ffi::c_void, mem, ptr};
    use windows_sys::Win32::{
        Foundation::{ERROR_CANCELLED, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
        Security::Credentials::{
            CredPackAuthenticationBufferW, CredUIPromptForWindowsCredentialsW,
            CredUnPackAuthenticationBufferW, CREDUIWIN_GENERIC, CREDUI_INFOW,
        },
        System::Com::CoTaskMemFree,
    };

    fn wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let caption_w = wide_nul(caption);
    let message_w = wide_nul(message);
    let mut user_w = wide_nul(default_user_label);
    let mut empty_pw_w = wide_nul("");

    // Pre-pack a non-secret label in the username field so the user only pastes the token into Password.
    let mut packed_size: u32 = 0;
    let _ = unsafe {
        CredPackAuthenticationBufferW(
            0,
            user_w.as_mut_ptr(),
            empty_pw_w.as_mut_ptr(),
            ptr::null_mut(),
            &mut packed_size,
        )
    };
    let mut in_buf = vec![0u8; packed_size as usize];
    let in_ptr = if packed_size > 0
        && unsafe {
            CredPackAuthenticationBufferW(
                0,
                user_w.as_mut_ptr(),
                empty_pw_w.as_mut_ptr(),
                in_buf.as_mut_ptr(),
                &mut packed_size,
            )
        } != 0
    {
        in_buf.as_ptr().cast::<c_void>()
    } else {
        packed_size = 0;
        ptr::null()
    };

    let info = CREDUI_INFOW {
        cbSize: mem::size_of::<CREDUI_INFOW>() as u32,
        hwndParent: ptr::null_mut(),
        pszMessageText: message_w.as_ptr(),
        pszCaptionText: caption_w.as_ptr(),
        hbmBanner: ptr::null_mut(),
    };

    let mut auth_package: u32 = 0;
    let mut out_buf: *mut c_void = ptr::null_mut();
    let mut out_size: u32 = 0;
    let mut save_checked: i32 = 0;

    // SAFETY: all pointers are valid and NUL-terminated for the duration of the modal dialog.
    let rc = unsafe {
        CredUIPromptForWindowsCredentialsW(
            &info,
            0,
            &mut auth_package,
            in_ptr,
            packed_size,
            &mut out_buf,
            &mut out_size,
            &mut save_checked,
            CREDUIWIN_GENERIC,
        )
    };
    secure_zero_bytes(&mut in_buf);

    struct OutAuthGuard {
        ptr: *mut c_void,
        len: usize,
    }
    impl Drop for OutAuthGuard {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                unsafe {
                    if self.len > 0 {
                        let slice = std::slice::from_raw_parts_mut(self.ptr.cast::<u8>(), self.len);
                        secure_zero_bytes(slice);
                    }
                    CoTaskMemFree(self.ptr);
                }
            }
        }
    }
    // Bind OutAuthGuard immediately so any non-null Win32 output buffer is always scrubbed & freed.
    let _out_guard = OutAuthGuard {
        ptr: out_buf,
        len: out_size as usize,
    };

    if rc == ERROR_CANCELLED {
        return Err(MeshOnboardingError::Cancelled);
    }
    if rc != ERROR_SUCCESS || out_buf.is_null() || out_size == 0 {
        return Err(MeshOnboardingError::Io("windows-credui-failed"));
    }

    let mut user_len: u32 = 0;
    let mut domain_len: u32 = 0;
    let mut pw_len: u32 = 0;
    let probe_ok = unsafe {
        CredUnPackAuthenticationBufferW(
            0,
            out_buf,
            out_size,
            ptr::null_mut(),
            &mut user_len,
            ptr::null_mut(),
            &mut domain_len,
            ptr::null_mut(),
            &mut pw_len,
        )
    };
    if probe_ok == 0 {
        let err = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        if err != ERROR_INSUFFICIENT_BUFFER {
            return Err(MeshOnboardingError::Io(
                "windows-credui-unpack-probe-failed",
            ));
        }
    }
    if pw_len <= 1 || pw_len > 1024 || user_len > 2048 || domain_len > 2048 {
        return Err(MeshOnboardingError::InvalidInput(
            "secret-empty-or-too-long",
        ));
    }

    let mut u_buf = vec![0u16; user_len.max(1) as usize];
    let mut d_buf = vec![0u16; domain_len.max(1) as usize];
    let mut p_buf = vec![0u16; pw_len as usize];
    user_len = u_buf.len() as u32;
    domain_len = d_buf.len() as u32;
    let unpack_ok = unsafe {
        CredUnPackAuthenticationBufferW(
            0,
            out_buf,
            out_size,
            u_buf.as_mut_ptr(),
            &mut user_len,
            d_buf.as_mut_ptr(),
            &mut domain_len,
            p_buf.as_mut_ptr(),
            &mut pw_len,
        )
    };
    let res = if unpack_ok == 0 {
        Err(MeshOnboardingError::Io("windows-credui-unpack-failed"))
    } else {
        let nul_pos = p_buf.iter().position(|&c| c == 0).unwrap_or(p_buf.len());
        match String::from_utf16(&p_buf[..nul_pos]) {
            Ok(raw) => {
                let mut trimmed_bytes = raw.trim().as_bytes().to_vec();
                let mut raw_bytes = raw.into_bytes();
                secure_zero_bytes(&mut raw_bytes);
                if trimmed_bytes.is_empty() {
                    secure_zero_bytes(&mut trimmed_bytes);
                    Err(MeshOnboardingError::Cancelled)
                } else {
                    CredentialLease::from_owned_secret(trimmed_bytes).map_err(|_| {
                        MeshOnboardingError::InvalidInput("secret-contains-invalid-chars")
                    })
                }
            }
            Err(_) => Err(MeshOnboardingError::InvalidInput("secret-not-utf16")),
        }
    };

    // Explicitly scrub ALL unpacked wide buffers (password, username, domain) before returning.
    for wide_buf in [&mut p_buf, &mut u_buf, &mut d_buf] {
        unsafe {
            let bytes = std::slice::from_raw_parts_mut(
                wide_buf.as_mut_ptr().cast::<u8>(),
                mem::size_of_val(wide_buf.as_slice()),
            );
            secure_zero_bytes(bytes);
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_credential_key_enforces_prefix_and_rejects_secrets() {
        assert!(validate_owned_mesh_credential_key("runnermesh-mesh-viewer").is_ok());
        assert!(
            validate_owned_mesh_credential_key("runnermesh-mesh-node-node-1234abcd5678ef90")
                .is_ok()
        );
        assert!(validate_owned_mesh_credential_key("runnermesh-github-pat").is_err());
        assert!(validate_owned_mesh_credential_key("runnermesh-mesh-").is_err());
        assert!(validate_owned_mesh_credential_key(" runnermesh-mesh-viewer").is_err());
        assert!(validate_owned_mesh_credential_key("runnermesh-mesh-viewer\n").is_err());
        assert!(validate_owned_mesh_credential_key(&format!("rmv_{}", "a".repeat(64))).is_err());
    }

    #[test]
    fn prepare_node_identity_reuses_valid_or_generates_opaque_random() {
        let fresh = prepare_node_identity(None, None, Some("dev-laptop")).unwrap();
        assert!(!fresh.reused_existing);
        assert!(fresh.node_id.starts_with("node-"));
        assert!(fresh
            .default_credential_key
            .starts_with("runnermesh-mesh-node-"));
        assert!(fresh.admin_provision_hint.contains(&fresh.node_id));

        let reused =
            prepare_node_identity(Some(&fresh.node_id), Some(&fresh.node_salt), None).unwrap();
        assert!(reused.reused_existing);
        assert_eq!(reused.node_id, fresh.node_id);
        assert_eq!(reused.node_salt, fresh.node_salt);
    }

    #[test]
    fn read_secret_from_reader_trims_and_rejects_empty() {
        let tok = format!("rmb_{}", "a".repeat(64));
        let input = format!("  {tok}\r\n");
        let lease = read_secret_from_reader(input.as_bytes()).unwrap();
        assert_eq!(lease.expose_for_transport(), tok.as_bytes());
        assert!(matches!(
            read_secret_from_reader(&b"   \r\n"[..]),
            Err(MeshOnboardingError::Cancelled)
        ));
    }
}
