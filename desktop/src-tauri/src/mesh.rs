//! Management-only read-only Mesh Hub viewer backend for RunnerMesh Desktop (v0.4-A G05).
//!
//! Security boundaries:
//! - Independent of local Agent IPC: works even when no local Agent is running.
//! - Separate from local Agent outbound publish credentials.
//! - Resolves viewer-read Bearer tokens ONLY inside Rust via Windows Credential Manager
//!   (never passes raw tokens to WebView JS renderer, config files, URLs, or logs).
//! - Strictly read-only observation (health, nodes list, node detail, bounded history).

use std::{fs, path::PathBuf};

use runnermesh::{
    looks_like_secret_token,
    runnermesh_protocol::{
        looks_like_secret, validate_hub_endpoint_url, HubHealthResponse, MeshNodeHistoryResponse,
        MeshNodeView, MeshNodesListResponse,
    },
    MeshHttpClient,
};
use serde::{Deserialize, Serialize};

/// Non-secret local Desktop viewer connection settings (NEVER stores raw tokens).
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MeshViewerConfig {
    #[serde(default)]
    pub hub_url: String,
    #[serde(default)]
    pub credential_key: String,
    #[serde(default)]
    pub allow_insecure_loopback: bool,
}

impl MeshViewerConfig {
    pub fn validate(&self) -> Result<(), String> {
        let url = self.hub_url.trim();
        if !url.is_empty() {
            validate_hub_endpoint_url(url, self.allow_insecure_loopback)
                .map_err(|code| code.to_owned())?;
        }
        let key = self.credential_key.trim();
        if !key.is_empty()
            && (key.len() > 128 || looks_like_secret_token(key) || looks_like_secret(key))
        {
            return Err(
                "credential_key must be a Windows Credential Manager key name, never a raw token"
                    .to_owned(),
            );
        }
        Ok(())
    }
}

fn viewer_config_path() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "LOCALAPPDATA unavailable".to_owned())?;
    #[cfg(not(windows))]
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".config"))
        .ok_or_else(|| "HOME unavailable".to_owned())?;
    Ok(base
        .join("RunnerMesh")
        .join("config")
        .join("mesh-viewer.json"))
}

fn load_viewer_config(sandbox: bool) -> Result<MeshViewerConfig, String> {
    if sandbox {
        return Ok(MeshViewerConfig::default());
    }
    let path = viewer_config_path()?;
    if !path.is_file() {
        return Ok(MeshViewerConfig::default());
    }
    let raw =
        fs::read_to_string(&path).map_err(|e| format!("read mesh-viewer.json failed: {e}"))?;
    let cfg: MeshViewerConfig =
        serde_json::from_str(&raw).map_err(|_| "invalid mesh-viewer.json".to_owned())?;
    cfg.validate()?;
    Ok(cfg)
}

fn persist_viewer_config(sandbox: bool, config: &MeshViewerConfig) -> Result<(), String> {
    config.validate()?;
    if sandbox {
        return Ok(());
    }
    let path = viewer_config_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create mesh-viewer config dir failed: {e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let serialized = serde_json::to_string_pretty(config)
        .map_err(|_| "serialize mesh-viewer.json failed".to_owned())?;
    fs::write(&tmp, serialized).map_err(|e| format!("write temp mesh-viewer.json failed: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("commit mesh-viewer.json failed: {e}"))?;
    Ok(())
}

fn resolve_viewer_lease(credential_key: &str) -> Result<runnermesh::CredentialLease, String> {
    let trimmed = credential_key.trim();
    if trimmed.is_empty() {
        return Err("mesh-viewer-credential-key-required".to_owned());
    }
    if looks_like_secret_token(trimmed) || looks_like_secret(trimmed) {
        return Err("mesh-credential-key-invalid".to_owned());
    }
    #[cfg(windows)]
    {
        use runnermesh::MeshTokenSource;
        runnermesh::WindowsMeshTokenSource
            .resolve_token(trimmed)
            .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        Err("mesh-credential-store-unavailable".to_owned())
    }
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

#[cfg(test)]
mod tests {
    use super::MeshViewerConfig;

    #[test]
    fn viewer_config_rejects_raw_tokens_and_off_loopback_http() {
        let bad_tok = MeshViewerConfig {
            hub_url: "https://hub.example:8443".to_owned(),
            credential_key: format!("rmv_{}", "a".repeat(64)),
            allow_insecure_loopback: false,
        };
        assert!(bad_tok.validate().is_err());

        let bad_http = MeshViewerConfig {
            hub_url: "http://hub.example:8787".to_owned(),
            credential_key: "runnermesh-viewer-key".to_owned(),
            allow_insecure_loopback: true,
        };
        assert!(bad_http.validate().is_err());

        let good = MeshViewerConfig {
            hub_url: "https://hub.example:8443".to_owned(),
            credential_key: "runnermesh-viewer-key".to_owned(),
            allow_insecure_loopback: false,
        };
        assert!(good.validate().is_ok());
    }
}
