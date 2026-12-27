//! Management-only Mesh Hub viewer, guided native-OS-prompted onboarding, and bounded v0.4-B
//! remote management backend for RunnerMesh Desktop (v0.4-A / v0.4-B).
//!
//! Security boundaries:
//! - Independent of local Agent IPC for viewing & remote management: works even when no local Agent is running.
//! - Separate from local Agent outbound publish credentials; viewer (`rmv_`) and manager (`rmm_`) scopes stay distinct.
//! - Resolves and prompts for Bearer / bootstrap / manager tokens ONLY inside Rust via Windows Credential
//!   Manager (`CredReadW`/`CredWriteW`/`CredDeleteW`) and inbox Windows OS secure dialog
//!   (`CredUIPromptForWindowsCredentialsW`). Raw tokens NEVER enter WebView JS renderer, IPC JSON,
//!   config files, URLs, or logs.
//! - Remote commands are strictly allowlisted, TTL-bounded, revision-checked, and never kill active workers.

use std::time::Duration;

use runnermesh::{
    clear_viewer_config_file, default_viewer_config_path, load_viewer_config_file,
    looks_like_secret_token, prepare_node_identity,
    runnermesh_protocol::{
        looks_like_secret, CoordinationPolicy, CoordinationStatusResponse,
        CreateRemoteCommandRequest, EvaluateCoordinationResponse, FleetInsightsResponse,
        HubAlertStatusResponse, HubHealthResponse, MeshNodeHistoryResponse, MeshNodeView,
        MeshNodesListResponse, MeshRemoteCommandKind, MeshRemoteCommandRecord,
        NodeCommandsListResponse, DEFAULT_COMMAND_TTL_SECS, MESH_PROTOCOL_SCHEMA_VERSION,
    },
    save_viewer_config_file, validate_owned_mesh_credential_key, AgentCommand, AgentResponse,
    MeshHttpClient, MeshViewerConfig, NodeEnrollmentReceipt, PreparedNodeIdentity,
    ViewerConnectionCheck, ViewerImportReceipt, DEFAULT_MESH_MANAGER_CREDENTIAL_KEY,
    DEFAULT_MESH_VIEWER_CREDENTIAL_KEY,
};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct ViewerDisconnectReceipt {
    pub disconnected_local: bool,
    pub deleted_local_credential: bool,
    pub remote_revoked: bool,
}

fn load_viewer_config(sandbox: bool) -> Result<MeshViewerConfig, String> {
    if sandbox {
        return Ok(MeshViewerConfig::default());
    }
    let path = default_viewer_config_path().map_err(|e| e.to_owned())?;
    load_viewer_config_file(&path)
}

fn persist_viewer_config(sandbox: bool, config: &MeshViewerConfig) -> Result<(), String> {
    config.validate().map_err(|e| e.to_owned())?;
    if sandbox {
        return Ok(());
    }
    let path = default_viewer_config_path().map_err(|e| e.to_owned())?;
    save_viewer_config_file(&path, config)
}

fn resolve_owned_mesh_lease(
    credential_key: &str,
    expected_prefixes: &[&str],
    wrong_scope_code: &'static str,
) -> Result<runnermesh::CredentialLease, String> {
    let trimmed = credential_key.trim();
    if trimmed.is_empty() {
        return Err("mesh-credential-key-required".to_owned());
    }
    if looks_like_secret_token(trimmed) || looks_like_secret(trimmed) {
        return Err("mesh-credential-key-invalid".to_owned());
    }
    validate_owned_mesh_credential_key(trimmed).map_err(|e| e.to_owned())?;
    #[cfg(windows)]
    {
        use runnermesh::MeshTokenSource;
        let lease = runnermesh::WindowsMeshTokenSource
            .resolve_token(trimmed)
            .map_err(|e| e.to_string())?;
        let raw = std::str::from_utf8(lease.expose_for_transport())
            .map_err(|_| "mesh-credential-invalid".to_owned())?;
        if !expected_prefixes.iter().any(|p| raw.starts_with(p)) {
            return Err(wrong_scope_code.to_owned());
        }
        Ok(lease)
    }
    #[cfg(not(windows))]
    {
        let _ = (expected_prefixes, wrong_scope_code);
        Err("mesh-credential-store-unavailable".to_owned())
    }
}

fn resolve_viewer_lease(credential_key: &str) -> Result<runnermesh::CredentialLease, String> {
    resolve_owned_mesh_lease(
        credential_key,
        &["rmv_", "rmm_"],
        "expected-viewer-read-token-rmv",
    )
}

fn resolve_manager_lease(credential_key: &str) -> Result<runnermesh::CredentialLease, String> {
    resolve_owned_mesh_lease(
        credential_key,
        &["rmm_"],
        "expected-manager-control-token-rmm",
    )
}

#[tauri::command]
pub async fn mesh_viewer_config(
    connection: tauri::State<'_, super::DesktopConnection>,
) -> Result<MeshViewerConfig, String> {
    let sandbox = connection.sandbox;
    tauri::async_runtime::spawn_blocking(move || load_viewer_config(sandbox))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn save_mesh_viewer_config(
    config: MeshViewerConfig,
    connection: tauri::State<'_, super::DesktopConnection>,
) -> Result<MeshViewerConfig, String> {
    let sandbox = connection.sandbox;
    tauri::async_runtime::spawn_blocking(move || {
        persist_viewer_config(sandbox, &config)?;
        Ok(config)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_health(
    hub_url: String,
    allow_insecure_loopback: bool,
) -> Result<HubHealthResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        client.health().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_test_connection(
    hub_url: String,
    credential_key: String,
    allow_insecure_loopback: bool,
) -> Result<ViewerConnectionCheck, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let health = client.health().map_err(|e| e.to_string())?;
        let lease = resolve_viewer_lease(&credential_key)?;
        let version = client.version(&lease).map_err(|e| e.to_string())?;
        let nodes = client.list_nodes(&lease, 1, 0).map_err(|e| e.to_string())?;
        Ok(ViewerConnectionCheck {
            health_status: health.status,
            hub_version: version.version,
            hub_commit: version.commit,
            protocol_schema_version: version.protocol_schema_version,
            total_nodes: nodes.total,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_prompt_import_viewer(
    hub_url: String,
    credential_key: Option<String>,
    allow_insecure_loopback: bool,
    connection: tauri::State<'_, super::DesktopConnection>,
) -> Result<ViewerImportReceipt, String> {
    let sandbox = connection.sandbox;
    tauri::async_runtime::spawn_blocking(move || {
        let key = credential_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .unwrap_or(DEFAULT_MESH_VIEWER_CREDENTIAL_KEY)
            .to_owned();
        validate_owned_mesh_credential_key(&key).map_err(|e| e.to_owned())?;

        #[cfg(windows)]
        {
            if sandbox {
                return Err("sandbox mode disables OS credential vault writes".to_owned());
            }
            let lease = runnermesh::prompt_windows_os_secret(
                "RunnerMesh — Import Read-Only Hub Viewer Token",
                "Paste the Hub viewer-read token (rmv_...) into the Password field. The token stays strictly inside Rust & Windows Credential Manager and never enters the WebView.",
                "runnermesh-viewer",
            )
            .map_err(|e| e.to_string())?;
            let cfg_path = default_viewer_config_path().map_err(|e| e.to_owned())?;
            runnermesh::import_viewer_credential(
                &hub_url,
                &key,
                allow_insecure_loopback,
                &lease,
                &runnermesh::WindowsMeshCredentialStore,
                |cfg| {
                    let mut merged = cfg.clone();
                    if let Ok(prev) = load_viewer_config_file(&cfg_path) {
                        if prev.hub_url == merged.hub_url {
                            merged.manager_credential_key = prev.manager_credential_key;
                        }
                    }
                    save_viewer_config_file(&cfg_path, &merged)
                },
            )
            .map_err(|e| e.to_string())
        }
        #[cfg(not(windows))]
        {
            let _ = (hub_url, allow_insecure_loopback, sandbox);
            Err("native Windows OS credential prompt is only available on Windows".to_owned())
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_prompt_import_manager(
    hub_url: String,
    manager_credential_key: Option<String>,
    allow_insecure_loopback: bool,
    connection: tauri::State<'_, super::DesktopConnection>,
) -> Result<ViewerImportReceipt, String> {
    let sandbox = connection.sandbox;
    tauri::async_runtime::spawn_blocking(move || {
        let key = manager_credential_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .unwrap_or(DEFAULT_MESH_MANAGER_CREDENTIAL_KEY)
            .to_owned();
        validate_owned_mesh_credential_key(&key).map_err(|e| e.to_owned())?;

        #[cfg(windows)]
        {
            if sandbox {
                return Err("sandbox mode disables OS credential vault writes".to_owned());
            }
            let lease = runnermesh::prompt_windows_os_secret(
                "RunnerMesh — Import Hub Manager-Control Token (v0.4-B)",
                "Paste the Hub manager-control token (rmm_...) into the Password field. This token is strictly separate from read-only viewer tokens and never enters the WebView.",
                "runnermesh-manager",
            )
            .map_err(|e| e.to_string())?;
            let cfg_path = default_viewer_config_path().map_err(|e| e.to_owned())?;
            runnermesh::import_manager_credential(
                &hub_url,
                &key,
                allow_insecure_loopback,
                &lease,
                &runnermesh::WindowsMeshCredentialStore,
                |normalized_url, mgr_key, allow_loopback| {
                    let mut merged = load_viewer_config_file(&cfg_path).unwrap_or_else(|_| {
                        MeshViewerConfig {
                            hub_url: normalized_url.to_owned(),
                            credential_key: DEFAULT_MESH_VIEWER_CREDENTIAL_KEY.to_owned(),
                            allow_insecure_loopback: allow_loopback,
                            manager_credential_key: None,
                        }
                    });
                    merged.hub_url = normalized_url.to_owned();
                    merged.allow_insecure_loopback = allow_loopback;
                    merged.manager_credential_key = Some(mgr_key.to_owned());
                    save_viewer_config_file(&cfg_path, &merged)
                },
            )
            .map_err(|e| e.to_string())
        }
        #[cfg(not(windows))]
        {
            let _ = (hub_url, allow_insecure_loopback, sandbox);
            Err("native Windows OS credential prompt is only available on Windows".to_owned())
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_disconnect_viewer(
    credential_key: Option<String>,
    delete_local_credential: bool,
    connection: tauri::State<'_, super::DesktopConnection>,
) -> Result<ViewerDisconnectReceipt, String> {
    let sandbox = connection.sandbox;
    tauri::async_runtime::spawn_blocking(move || {
        if sandbox {
            return Ok(ViewerDisconnectReceipt {
                disconnected_local: true,
                deleted_local_credential: false,
                remote_revoked: false,
            });
        }
        let path = default_viewer_config_path().map_err(|e| e.to_owned())?;
        let existing = load_viewer_config_file(&path).unwrap_or_default();
        let mut keys_to_delete: Vec<String> = Vec::new();
        if delete_local_credential {
            let candidate = credential_key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .unwrap_or(existing.credential_key.trim());
            if !candidate.is_empty() {
                validate_owned_mesh_credential_key(candidate).map_err(|e| e.to_owned())?;
                keys_to_delete.push(candidate.to_owned());
            }
            if let Some(mgr) = existing
                .manager_credential_key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
            {
                validate_owned_mesh_credential_key(mgr).map_err(|e| e.to_owned())?;
                if !keys_to_delete.iter().any(|k| k == mgr) {
                    keys_to_delete.push(mgr.to_owned());
                }
            }
        }
        clear_viewer_config_file(&path)?;
        let mut deleted_local_credential = false;
        for key_to_delete in &keys_to_delete {
            #[cfg(windows)]
            {
                use runnermesh::MeshCredentialStore;
                if runnermesh::WindowsMeshCredentialStore
                    .delete_secret(key_to_delete)
                    .map_err(|e| e.to_owned())?
                {
                    deleted_local_credential = true;
                }
            }
        }
        Ok(ViewerDisconnectReceipt {
            disconnected_local: true,
            deleted_local_credential,
            remote_revoked: false,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_prepare_node_identity(
    existing_node_id: Option<String>,
    existing_node_salt: Option<String>,
    display_alias: Option<String>,
) -> Result<PreparedNodeIdentity, String> {
    tauri::async_runtime::spawn_blocking(move || {
        prepare_node_identity(
            existing_node_id.as_deref(),
            existing_node_salt.as_deref(),
            display_alias.as_deref(),
        )
        .map_err(|e| e.to_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_prompt_register_node(
    hub_url: String,
    node_id: String,
    node_salt: String,
    display_alias: Option<String>,
    credential_key: Option<String>,
    allow_insecure_loopback: bool,
    connection: tauri::State<'_, super::DesktopConnection>,
) -> Result<NodeEnrollmentReceipt, String> {
    let sandbox = connection.sandbox;
    let endpoint = connection.resolve_endpoint()?;
    tauri::async_runtime::spawn_blocking(move || {
        let prepared = prepare_node_identity(
            Some(node_id.as_str()),
            Some(node_salt.as_str()),
            display_alias.as_deref(),
        )
        .map_err(|e| e.to_owned())?;
        let key = credential_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| prepared.default_credential_key.clone());
        validate_owned_mesh_credential_key(&key).map_err(|e| e.to_owned())?;

        #[cfg(windows)]
        {
            if sandbox {
                return Err("sandbox mode disables OS credential vault writes".to_owned());
            }
            let bootstrap_lease = runnermesh::prompt_windows_os_secret(
                "RunnerMesh — Register Node with One-Time Bootstrap Token",
                "Paste the single-node Hub bootstrap token (rmb_...) into the Password field. Registration keeps publishing OFF until you explicitly enable it.",
                &prepared.node_id,
            )
            .map_err(|e| e.to_string())?;
            let req = runnermesh::NodeEnrollmentRequest {
                hub_url,
                node_id: prepared.node_id,
                node_salt: prepared.node_salt,
                display_alias: display_alias
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                credential_key: key,
                agent_version: env!("CARGO_PKG_VERSION").to_owned(),
                allow_insecure_loopback,
            };
            runnermesh::enroll_node(
                &req,
                &bootstrap_lease,
                &runnermesh::WindowsMeshCredentialStore,
                |mesh_cfg| match super::request_agent(
                    &endpoint,
                    AgentCommand::SetMeshConfig { config: mesh_cfg },
                    Duration::from_secs(5),
                )? {
                    AgentResponse::Accepted { .. } | AgentResponse::Snapshot(_) => Ok(()),
                    AgentResponse::Rejected { reason_code } => {
                        Err(format!("agent rejected mesh config: {reason_code}"))
                    }
                    _ => Err("unexpected Agent response during mesh registration".to_owned()),
                },
            )
            .map_err(|e| e.to_string())
        }
        #[cfg(not(windows))]
        {
            let _ = (hub_url, allow_insecure_loopback, sandbox, endpoint);
            Err("native Windows OS credential prompt is only available on Windows".to_owned())
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_nodes(
    hub_url: String,
    credential_key: String,
    allow_insecure_loopback: bool,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<MeshNodesListResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let lease = resolve_viewer_lease(&credential_key)?;
        client
            .list_nodes(&lease, limit.unwrap_or(100), offset.unwrap_or(0))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_node_detail(
    hub_url: String,
    credential_key: String,
    allow_insecure_loopback: bool,
    node_id: String,
) -> Result<MeshNodeView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let lease = resolve_viewer_lease(&credential_key)?;
        client.get_node(&lease, &node_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_node_history(
    hub_url: String,
    credential_key: String,
    allow_insecure_loopback: bool,
    node_id: String,
    limit: Option<usize>,
) -> Result<MeshNodeHistoryResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let lease = resolve_viewer_lease(&credential_key)?;
        client
            .get_node_history(&lease, &node_id, limit.unwrap_or(100), None)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_node_commands(
    hub_url: String,
    credential_key: String,
    allow_insecure_loopback: bool,
    node_id: String,
    limit: Option<usize>,
) -> Result<NodeCommandsListResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let lease = resolve_viewer_lease(&credential_key)?;
        client
            .list_node_commands(&lease, &node_id, limit.unwrap_or(50))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mesh_send_remote_command(
    hub_url: String,
    manager_credential_key: String,
    allow_insecure_loopback: bool,
    node_id: String,
    kind: MeshRemoteCommandKind,
    ttl_secs: Option<u64>,
    expected_policy_revision: Option<u64>,
    idempotency_key: Option<String>,
) -> Result<MeshRemoteCommandRecord, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let req = CreateRemoteCommandRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            idempotency_key,
            ttl_secs: ttl_secs.unwrap_or(DEFAULT_COMMAND_TTL_SECS),
            expected_policy_revision,
            kind,
        };
        req.validate().map_err(|e| e.to_owned())?;
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let lease = resolve_manager_lease(&manager_credential_key)?;
        client
            .create_remote_command(&lease, &node_id, &req)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_coordination_status(
    hub_url: String,
    credential_key: String,
    allow_insecure_loopback: bool,
    limit: Option<usize>,
) -> Result<CoordinationStatusResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let lease = resolve_viewer_lease(&credential_key)?;
        client
            .get_coordination_status(&lease, limit.unwrap_or(20))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_update_coordination_policy(
    hub_url: String,
    manager_credential_key: String,
    allow_insecure_loopback: bool,
    policy: CoordinationPolicy,
) -> Result<CoordinationPolicy, String> {
    tauri::async_runtime::spawn_blocking(move || {
        policy.validate().map_err(|e| e.to_owned())?;
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let lease = resolve_manager_lease(&manager_credential_key)?;
        client
            .update_coordination_policy(&lease, &policy)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_evaluate_coordination(
    hub_url: String,
    manager_credential_key: String,
    allow_insecure_loopback: bool,
    dry_run: bool,
) -> Result<EvaluateCoordinationResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let lease = resolve_manager_lease(&manager_credential_key)?;
        client
            .evaluate_coordination(&lease, dry_run)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_insights(
    hub_url: String,
    credential_key: String,
    allow_insecure_loopback: bool,
) -> Result<FleetInsightsResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let lease = resolve_viewer_lease(&credential_key)?;
        client.get_fleet_insights(&lease).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn mesh_alerts_status(
    hub_url: String,
    credential_key: String,
    allow_insecure_loopback: bool,
) -> Result<HubAlertStatusResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client =
            MeshHttpClient::new(&hub_url, allow_insecure_loopback).map_err(|e| e.to_string())?;
        let lease = resolve_viewer_lease(&credential_key)?;
        client.get_alert_status(&lease).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::MeshViewerConfig;

    #[test]
    fn viewer_config_rejects_raw_tokens_and_off_loopback_http() {
        let bad_tok = MeshViewerConfig {
            hub_url: "https://hub.example:8443".to_owned(),
            credential_key: format!("rmv_{}", "a".repeat(64)),
            allow_insecure_loopback: false,
            manager_credential_key: None,
        };
        assert!(bad_tok.validate().is_err());

        let bad_mgr_tok = MeshViewerConfig {
            hub_url: "https://hub.example:8443".to_owned(),
            credential_key: "runnermesh-mesh-viewer".to_owned(),
            allow_insecure_loopback: false,
            manager_credential_key: Some(format!("rmm_{}", "b".repeat(64))),
        };
        assert!(bad_mgr_tok.validate().is_err());

        let bad_http = MeshViewerConfig {
            hub_url: "http://hub.example:8787".to_owned(),
            credential_key: "runnermesh-mesh-viewer".to_owned(),
            allow_insecure_loopback: true,
            manager_credential_key: None,
        };
        assert!(bad_http.validate().is_err());

        let good = MeshViewerConfig {
            hub_url: "https://hub.example:8443".to_owned(),
            credential_key: "runnermesh-mesh-viewer".to_owned(),
            allow_insecure_loopback: false,
            manager_credential_key: Some("runnermesh-mesh-manager".to_owned()),
        };
        assert!(good.validate().is_ok());
    }
}
