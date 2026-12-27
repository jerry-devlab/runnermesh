//! Portable Hub HTTP JSON client and protected credential resolution for RunnerMesh v0.4-A.
//!
//! Security & transport invariants:
//! - Enforces `https://` for ALL non-loopback Hub endpoints via `validate_hub_endpoint_url`.
//! - On Windows, HTTPS uses native WinHTTP with strict OS TLS certificate validation
//!   (never sets `SECURITY_FLAG_IGNORE_*` flags).
//! - Plain `http://` is strictly restricted to loopback (`127.0.0.1`, `localhost`, `[::1]`)
//!   and ONLY when explicitly opted in (`allow_insecure_loopback = true`).
//! - Bearer tokens are NEVER placed in URLs, query strings, CLI arguments, logs, or error text.

use std::{
    fmt,
    io::{Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    time::Duration,
};

use runnermesh_protocol::{
    validate_hub_endpoint_url, CommandReceiptRequest, CreateRemoteCommandRequest,
    HubHealthResponse, HubVersionResponse, MeshNodeHistoryResponse, MeshNodeSnapshotUpload,
    MeshNodeView, MeshNodesListResponse, MeshRemoteCommandRecord, NodeCommandsListResponse,
    NodeRegisterRequest, NodeRegisterResponse, PendingCommandsResponse, SnapshotAcceptedResponse,
    MAX_COMMANDS_HISTORY_LIMIT, MAX_HISTORY_LIMIT, MAX_NODES_PAGE_LIMIT,
};

use crate::CredentialLease;
#[cfg(windows)]
use crate::CredentialProvider;

/// Maximum response body size accepted from the Hub (1 MiB).
const MAX_HUB_RESPONSE_BYTES: usize = 1024 * 1024;
/// Default connect/read/write timeout for Hub HTTP requests (15s accommodates Windows Schannel OCSP/CRL checks).
pub const DEFAULT_HUB_HTTP_TIMEOUT: Duration = Duration::from_secs(15);

/// Secret-safe trait for resolving a Mesh Bearer token (node-write, bootstrap, or viewer-read).
pub trait MeshTokenSource: Send + Sync {
    fn resolve_token(&self, credential_key: &str) -> Result<CredentialLease, MeshClientError>;
}

/// Production Windows Credential Manager token source (standard-user OS secret store).
#[cfg(windows)]
pub struct WindowsMeshTokenSource;

#[cfg(windows)]
impl MeshTokenSource for WindowsMeshTokenSource {
    fn resolve_token(&self, credential_key: &str) -> Result<CredentialLease, MeshClientError> {
        let cred_ref = crate::CredentialReference::new(
            crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
            credential_key.trim().to_owned(),
        )
        .map_err(|_| MeshClientError::InvalidConfig("mesh-credential-key-invalid"))?;
        let mut provider = crate::WindowsCredentialManagerProvider::new();
        provider
            .resolve(&cred_ref)
            .map_err(|_| MeshClientError::CredentialUnavailable("mesh-credential-unavailable"))
    }
}

/// Static synthetic token source for isolated loopback tests (NEVER used with real secrets).
#[derive(Clone)]
pub struct SyntheticMeshTokenSource {
    token: String,
}

impl SyntheticMeshTokenSource {
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
        }
    }
}

impl fmt::Debug for SyntheticMeshTokenSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyntheticMeshTokenSource([REDACTED])")
    }
}

impl MeshTokenSource for SyntheticMeshTokenSource {
    fn resolve_token(&self, _credential_key: &str) -> Result<CredentialLease, MeshClientError> {
        CredentialLease::from_secret(self.token.as_bytes())
            .map_err(|_| MeshClientError::CredentialUnavailable("mesh-credential-invalid"))
    }
}

/// Redacted, structured error type for Mesh HTTP client operations (never contains raw tokens).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MeshClientError {
    InvalidConfig(&'static str),
    CredentialUnavailable(&'static str),
    TransportUnavailable(&'static str),
    HttpStatus { status: u16, code: String },
    InvalidResponse(&'static str),
}

impl fmt::Display for MeshClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(c)
            | Self::CredentialUnavailable(c)
            | Self::TransportUnavailable(c)
            | Self::InvalidResponse(c) => f.write_str(c),
            Self::HttpStatus { status, code } => write!(f, "hub-http-{status}:{code}"),
        }
    }
}

impl std::error::Error for MeshClientError {}

#[derive(Clone, Debug)]
struct ParsedEndpoint {
    is_https: bool,
    host: String,
    port: u16,
    base_path: String,
}

fn parse_validated_endpoint(
    raw_url: &str,
    allow_insecure_loopback: bool,
) -> Result<ParsedEndpoint, MeshClientError> {
    let normalized = validate_hub_endpoint_url(raw_url, allow_insecure_loopback)
        .map_err(MeshClientError::InvalidConfig)?;
    let (is_https, rest) = if let Some(r) = normalized.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = normalized.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(MeshClientError::InvalidConfig("mesh-hub-url-invalid"));
    };
    let (authority, base_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].trim_end_matches('/').to_owned()),
        None => (rest, String::new()),
    };
    let default_port = if is_https { 443 } else { 80 };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let end = bracketed
            .find(']')
            .ok_or(MeshClientError::InvalidConfig("mesh-hub-url-invalid"))?;
        let host = bracketed[..end].to_owned();
        let after = &bracketed[end + 1..];
        let port = if let Some(p) = after.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| MeshClientError::InvalidConfig("mesh-hub-url-invalid"))?
        } else {
            default_port
        };
        (host, port)
    } else if let Some((h, p)) = authority.split_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| MeshClientError::InvalidConfig("mesh-hub-url-invalid"))?;
        (h.to_owned(), port)
    } else {
        (authority.to_owned(), default_port)
    };
    Ok(ParsedEndpoint {
        is_https,
        host,
        port,
        base_path,
    })
}

/// Outbound HTTP JSON client for communicating with a RunnerMesh Headless Hub.
#[derive(Clone, Debug)]
pub struct MeshHttpClient {
    endpoint: ParsedEndpoint,
    timeout: Duration,
}

impl MeshHttpClient {
    pub fn new(raw_url: &str, allow_insecure_loopback: bool) -> Result<Self, MeshClientError> {
        let endpoint = parse_validated_endpoint(raw_url, allow_insecure_loopback)?;
        Ok(Self {
            endpoint,
            timeout: DEFAULT_HUB_HTTP_TIMEOUT,
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn health(&self) -> Result<HubHealthResponse, MeshClientError> {
        let bytes = self.request("GET", "/api/v1/health", None, None)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    pub fn version(&self, bearer: &CredentialLease) -> Result<HubVersionResponse, MeshClientError> {
        let bytes = self.request("GET", "/api/v1/version", Some(bearer), None)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    pub fn register_node(
        &self,
        bootstrap_bearer: &CredentialLease,
        req: &NodeRegisterRequest,
    ) -> Result<NodeRegisterResponse, MeshClientError> {
        req.validate().map_err(MeshClientError::InvalidConfig)?;
        let body = serde_json::to_vec(req)
            .map_err(|_| MeshClientError::InvalidConfig("hub-encode-err"))?;
        let bytes = self.request(
            "POST",
            "/api/v1/nodes/register",
            Some(bootstrap_bearer),
            Some(&body),
        )?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    pub fn publish_snapshot(
        &self,
        node_bearer: &CredentialLease,
        snapshot: &MeshNodeSnapshotUpload,
    ) -> Result<SnapshotAcceptedResponse, MeshClientError> {
        snapshot
            .validate()
            .map_err(MeshClientError::InvalidConfig)?;
        let body = serde_json::to_vec(snapshot)
            .map_err(|_| MeshClientError::InvalidConfig("hub-encode-err"))?;
        let path = format!("/api/v1/nodes/{}/snapshot", snapshot.node_id);
        let bytes = match self.request("POST", &path, Some(node_bearer), Some(&body)) {
            Ok(b) => b,
            Err(MeshClientError::HttpStatus {
                status: 400 | 422, ..
            }) if snapshot.has_v06_extensions() => {
                // Seamless rolling-upgrade fallback for strict 0.5.0-rc.1 Hubs.
                let compat = snapshot.without_v06_extensions();
                let compat_body = serde_json::to_vec(&compat)
                    .map_err(|_| MeshClientError::InvalidConfig("hub-encode-err"))?;
                self.request("POST", &path, Some(node_bearer), Some(&compat_body))?
            }
            Err(err) => return Err(err),
        };
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    pub fn list_nodes(
        &self,
        viewer_bearer: &CredentialLease,
        limit: usize,
        offset: usize,
    ) -> Result<MeshNodesListResponse, MeshClientError> {
        let bounded = limit.clamp(1, MAX_NODES_PAGE_LIMIT);
        let path = format!("/api/v1/nodes?limit={bounded}&offset={offset}");
        let bytes = self.request("GET", &path, Some(viewer_bearer), None)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    pub fn get_node(
        &self,
        viewer_bearer: &CredentialLease,
        node_id: &str,
    ) -> Result<MeshNodeView, MeshClientError> {
        runnermesh_protocol::validate_node_id(node_id).map_err(MeshClientError::InvalidConfig)?;
        let path = format!("/api/v1/nodes/{node_id}");
        let bytes = self.request("GET", &path, Some(viewer_bearer), None)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    pub fn get_node_history(
        &self,
        viewer_bearer: &CredentialLease,
        node_id: &str,
        limit: usize,
        since_ms: Option<u64>,
    ) -> Result<MeshNodeHistoryResponse, MeshClientError> {
        runnermesh_protocol::validate_node_id(node_id).map_err(MeshClientError::InvalidConfig)?;
        let bounded = limit.clamp(1, MAX_HISTORY_LIMIT);
        let path = match since_ms {
            Some(since) => {
                format!("/api/v1/nodes/{node_id}/history?limit={bounded}&since_ms={since}")
            }
            None => format!("/api/v1/nodes/{node_id}/history?limit={bounded}"),
        };
        let bytes = self.request("GET", &path, Some(viewer_bearer), None)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Issues a bounded, typed v0.4-B remote management command (`manager-control` scope ONLY).
    pub fn create_remote_command(
        &self,
        manager_bearer: &CredentialLease,
        node_id: &str,
        req: &CreateRemoteCommandRequest,
    ) -> Result<MeshRemoteCommandRecord, MeshClientError> {
        runnermesh_protocol::validate_node_id(node_id).map_err(MeshClientError::InvalidConfig)?;
        req.validate().map_err(MeshClientError::InvalidConfig)?;
        let body = serde_json::to_vec(req)
            .map_err(|_| MeshClientError::InvalidConfig("hub-encode-err"))?;
        let path = format!("/api/v1/nodes/{node_id}/commands");
        let bytes = self.request("POST", &path, Some(manager_bearer), Some(&body))?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Lists bounded recent remote commands & receipts for one node (`viewer-read` or `manager-control`).
    pub fn list_node_commands(
        &self,
        bearer: &CredentialLease,
        node_id: &str,
        limit: usize,
    ) -> Result<NodeCommandsListResponse, MeshClientError> {
        runnermesh_protocol::validate_node_id(node_id).map_err(MeshClientError::InvalidConfig)?;
        let bounded = limit.clamp(1, MAX_COMMANDS_HISTORY_LIMIT);
        let path = format!("/api/v1/nodes/{node_id}/commands?limit={bounded}");
        let bytes = self.request("GET", &path, Some(bearer), None)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Polls active non-expired pending remote commands for this node (`node-write` scope ONLY).
    pub fn get_pending_commands(
        &self,
        node_bearer: &CredentialLease,
        node_id: &str,
    ) -> Result<PendingCommandsResponse, MeshClientError> {
        runnermesh_protocol::validate_node_id(node_id).map_err(MeshClientError::InvalidConfig)?;
        let path = format!("/api/v1/nodes/{node_id}/commands/pending");
        let bytes = self.request("GET", &path, Some(node_bearer), None)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Submits a redacted execution receipt for a remote command (`node-write` scope ONLY).
    pub fn submit_command_receipt(
        &self,
        node_bearer: &CredentialLease,
        node_id: &str,
        receipt: &CommandReceiptRequest,
    ) -> Result<MeshRemoteCommandRecord, MeshClientError> {
        runnermesh_protocol::validate_node_id(node_id).map_err(MeshClientError::InvalidConfig)?;
        receipt.validate().map_err(MeshClientError::InvalidConfig)?;
        let body = serde_json::to_vec(receipt)
            .map_err(|_| MeshClientError::InvalidConfig("hub-encode-err"))?;
        let path = format!("/api/v1/nodes/{node_id}/receipts");
        let bytes = self.request("POST", &path, Some(node_bearer), Some(&body))?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Reads fleet-wide v0.5 coordination policy, live dry-run evaluation, and recent audit rows.
    pub fn get_coordination_status(
        &self,
        bearer: &CredentialLease,
        limit: usize,
    ) -> Result<runnermesh_protocol::CoordinationStatusResponse, MeshClientError> {
        let bounded = limit.clamp(1, runnermesh_protocol::MAX_COORDINATION_DECISIONS_LIMIT);
        let path = format!("/api/v1/coordination/status?limit={bounded}");
        let bytes = self.request("GET", &path, Some(bearer), None)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Updates fleet-wide v0.5 coordination policy (`manager-control` scope ONLY).
    pub fn update_coordination_policy(
        &self,
        manager_bearer: &CredentialLease,
        policy: &runnermesh_protocol::CoordinationPolicy,
    ) -> Result<runnermesh_protocol::CoordinationPolicy, MeshClientError> {
        let req = runnermesh_protocol::UpdateCoordinationPolicyRequest {
            schema_version: runnermesh_protocol::MESH_PROTOCOL_SCHEMA_VERSION,
            policy: policy.clone(),
        };
        req.validate().map_err(MeshClientError::InvalidConfig)?;
        let body = serde_json::to_vec(&req)
            .map_err(|_| MeshClientError::InvalidConfig("hub-encode-err"))?;
        let bytes = self.request(
            "PUT",
            "/api/v1/coordination/policy",
            Some(manager_bearer),
            Some(&body),
        )?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Runs a bounded v0.5 coordination evaluation (`dry_run: true` simulates without writes).
    pub fn evaluate_coordination(
        &self,
        manager_bearer: &CredentialLease,
        dry_run: bool,
    ) -> Result<runnermesh_protocol::EvaluateCoordinationResponse, MeshClientError> {
        let req = runnermesh_protocol::EvaluateCoordinationRequest {
            schema_version: runnermesh_protocol::MESH_PROTOCOL_SCHEMA_VERSION,
            dry_run,
        };
        req.validate().map_err(MeshClientError::InvalidConfig)?;
        let body = serde_json::to_vec(&req)
            .map_err(|_| MeshClientError::InvalidConfig("hub-encode-err"))?;
        let bytes = self.request(
            "POST",
            "/api/v1/coordination/evaluate",
            Some(manager_bearer),
            Some(&body),
        )?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Submits a bounded, redacted v0.7 queue-depth demand hint (`manager-control` scope ONLY).
    pub fn submit_demand_signal(
        &self,
        manager_bearer: &CredentialLease,
        req: &runnermesh_protocol::DemandSignalRequest,
    ) -> Result<runnermesh_protocol::DemandSignalResponse, MeshClientError> {
        req.validate().map_err(MeshClientError::InvalidConfig)?;
        let body = serde_json::to_vec(req)
            .map_err(|_| MeshClientError::InvalidConfig("hub-encode-err"))?;
        let bytes = self.request(
            "POST",
            "/api/v1/coordination/demand-signal",
            Some(manager_bearer),
            Some(&body),
        )?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Fetches authenticated redacted Prometheus metrics text (`viewer-read` or `manager-control`).
    pub fn fetch_metrics(&self, bearer: &CredentialLease) -> Result<String, MeshClientError> {
        let bytes = self.request("GET", "/api/v1/metrics", Some(bearer), None)?;
        String::from_utf8(bytes).map_err(|_| MeshClientError::InvalidResponse("hub-invalid-utf8"))
    }

    /// Fetches authenticated redacted 24h/7d fleet capacity insights (`viewer-read` or `manager-control`).
    pub fn get_fleet_insights(
        &self,
        bearer: &CredentialLease,
    ) -> Result<runnermesh_protocol::FleetInsightsResponse, MeshClientError> {
        let bytes = self.request("GET", "/api/v1/insights", Some(bearer), None)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Fetches authenticated redacted webhook alert status (`viewer-read` or `manager-control`).
    pub fn get_alert_status(
        &self,
        bearer: &CredentialLease,
    ) -> Result<runnermesh_protocol::HubAlertStatusResponse, MeshClientError> {
        let bytes = self.request("GET", "/api/v1/alerts/status", Some(bearer), None)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    /// Triggers one redacted Hub webhook test alert (`manager-control` scope ONLY).
    pub fn send_test_alert(
        &self,
        manager_bearer: &CredentialLease,
    ) -> Result<runnermesh_protocol::HubAlertStatusResponse, MeshClientError> {
        let bytes = self.request(
            "POST",
            "/api/v1/alerts/test",
            Some(manager_bearer),
            Some(b"{}"),
        )?;
        serde_json::from_slice(&bytes)
            .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-json"))
    }

    fn request(
        &self,
        method: &str,
        route_path: &str,
        bearer: Option<&CredentialLease>,
        body: Option<&[u8]>,
    ) -> Result<Vec<u8>, MeshClientError> {
        let full_path = format!("{}{}", self.endpoint.base_path, route_path);
        let (status, resp_bytes) = if !self.endpoint.is_https {
            // Validated loopback-only HTTP/1.1 transport works identically on Windows & Linux.
            execute_loopback_http(
                &self.endpoint.host,
                self.endpoint.port,
                method,
                &full_path,
                bearer,
                body,
                self.timeout,
                MAX_HUB_RESPONSE_BYTES,
            )?
        } else {
            #[cfg(windows)]
            {
                execute_windows_https(
                    &self.endpoint.host,
                    self.endpoint.port,
                    method,
                    &full_path,
                    bearer,
                    body,
                    self.timeout,
                    MAX_HUB_RESPONSE_BYTES,
                )?
            }
            #[cfg(unix)]
            {
                crate::unix_tls::execute_mesh_unix_https(
                    &self.endpoint.host,
                    self.endpoint.port,
                    method,
                    &full_path,
                    bearer,
                    body,
                    self.timeout,
                    MAX_HUB_RESPONSE_BYTES,
                )?
            }
            #[cfg(not(any(windows, unix)))]
            {
                let _ = (method, full_path, bearer, body);
                return Err(MeshClientError::TransportUnavailable(
                    "mesh-https-client-unsupported-platform",
                ));
            }
        };

        if (200..300).contains(&status) {
            return Ok(resp_bytes);
        }
        let code = serde_json::from_slice::<serde_json::Value>(&resp_bytes)
            .ok()
            .and_then(|v| {
                v.get("error")
                    .or_else(|| v.get("error_code"))
                    .and_then(|e| e.as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("http-{status}"));
        Err(MeshClientError::HttpStatus { status, code })
    }
}

/// Executes a strictly unauthenticated, redirect-free, size-bounded GET request to an explicit
/// HTTPS (or explicitly opted-in loopback HTTP) release-channel JSON metadata URL.
pub(crate) fn fetch_unauthenticated_json_url(
    raw_url: &str,
    allow_insecure_loopback: bool,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Vec<u8>, MeshClientError> {
    let parsed = parse_validated_endpoint(raw_url, allow_insecure_loopback)?;
    let path = if parsed.base_path.is_empty() {
        "/".to_owned()
    } else {
        parsed.base_path
    };
    let (status, bytes) = if !parsed.is_https {
        execute_loopback_http(
            &parsed.host,
            parsed.port,
            "GET",
            &path,
            None,
            None,
            timeout,
            max_bytes,
        )?
    } else {
        #[cfg(windows)]
        {
            execute_windows_https(
                &parsed.host,
                parsed.port,
                "GET",
                &path,
                None,
                None,
                timeout,
                max_bytes,
            )?
        }
        #[cfg(unix)]
        {
            crate::unix_tls::execute_mesh_unix_https(
                &parsed.host,
                parsed.port,
                "GET",
                &path,
                None,
                None,
                timeout,
                max_bytes,
            )?
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = (path, timeout, max_bytes);
            return Err(MeshClientError::TransportUnavailable(
                "update-https-client-unsupported-platform",
            ));
        }
    };
    if bytes.len() > max_bytes {
        return Err(MeshClientError::InvalidResponse(
            "update-manifest-too-large",
        ));
    }
    if !(200..300).contains(&status) {
        return Err(MeshClientError::HttpStatus {
            status,
            code: format!("http-{status}"),
        });
    }
    Ok(bytes)
}

#[allow(clippy::too_many_arguments)]
fn execute_loopback_http(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    bearer: Option<&CredentialLease>,
    body: Option<&[u8]>,
    timeout: Duration,
    max_response_bytes: usize,
) -> Result<(u16, Vec<u8>), MeshClientError> {
    let host_for_addr = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let addrs: Vec<SocketAddr> = host_for_addr
        .to_socket_addrs()
        .map_err(|_| MeshClientError::TransportUnavailable("mesh-dns-resolve-failed"))?
        .collect();
    let addr = addrs
        .into_iter()
        .find(|a| a.ip().is_loopback())
        .ok_or(MeshClientError::InvalidConfig("mesh-hub-tls-required"))?;

    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|_| MeshClientError::TransportUnavailable("mesh-connect-failed"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let payload = body.unwrap_or(&[]);
    let mut header = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_for_addr}\r\nUser-Agent: RunnerMesh/0.4\r\nAccept: application/json\r\nConnection: close\r\n"
    );
    if let Some(lease) = bearer {
        let token_str = std::str::from_utf8(lease.expose_for_transport())
            .map_err(|_| MeshClientError::CredentialUnavailable("mesh-credential-invalid"))?;
        header.push_str("Authorization: Bearer ");
        header.push_str(token_str);
        header.push_str("\r\n");
    }
    if !payload.is_empty() {
        header.push_str("Content-Type: application/json\r\n");
        header.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    header.push_str("\r\n");

    let mut header_bytes = header.into_bytes();
    let write_res = stream.write_all(&header_bytes);
    crate::admission::secure_zero_bytes(&mut header_bytes);
    write_res.map_err(|_| MeshClientError::TransportUnavailable("mesh-write-failed"))?;
    if !payload.is_empty() {
        stream
            .write_all(payload)
            .map_err(|_| MeshClientError::TransportUnavailable("mesh-write-failed"))?;
    }
    let _ = stream.flush();

    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len().saturating_add(n) > max_response_bytes + 16_384 {
                    return Err(MeshClientError::InvalidResponse("hub-response-too-large"));
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::ConnectionReset && !raw.is_empty() => {
                break;
            }
            Err(_) => {
                return Err(MeshClientError::TransportUnavailable("mesh-read-failed"));
            }
        }
    }

    parse_http1_response(&raw)
}

fn parse_http1_response(raw: &[u8]) -> Result<(u16, Vec<u8>), MeshClientError> {
    let header_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or(MeshClientError::InvalidResponse("hub-malformed-http"))?;
    let head_str = std::str::from_utf8(&raw[..header_end])
        .map_err(|_| MeshClientError::InvalidResponse("hub-malformed-http"))?;
    let mut lines = head_str.lines();
    let status_line = lines
        .next()
        .ok_or(MeshClientError::InvalidResponse("hub-malformed-http"))?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or(MeshClientError::InvalidResponse("hub-malformed-status"))?;

    let mut is_chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            } else if k.eq_ignore_ascii_case("content-length") {
                let parsed = v
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| MeshClientError::InvalidResponse("hub-invalid-content-length"))?;
                if content_length.is_some() {
                    return Err(MeshClientError::InvalidResponse(
                        "hub-invalid-content-length",
                    ));
                }
                content_length = Some(parsed);
            }
        }
    }
    let body_slice = &raw[header_end + 4..];
    let body = if is_chunked {
        decode_chunked(body_slice)?
    } else if let Some(expected) = content_length {
        if body_slice.len() < expected {
            return Err(MeshClientError::InvalidResponse("hub-truncated-body"));
        }
        body_slice[..expected].to_vec()
    } else {
        body_slice.to_vec()
    };
    if body.len() > MAX_HUB_RESPONSE_BYTES {
        return Err(MeshClientError::InvalidResponse("hub-response-too-large"));
    }
    Ok((status, body))
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>, MeshClientError> {
    let mut out = Vec::new();
    let mut saw_zero_chunk = false;
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let len_str = std::str::from_utf8(&data[..pos])
            .map_err(|_| MeshClientError::InvalidResponse("hub-malformed-chunk"))?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let len = usize::from_str_radix(len_str, 16)
            .map_err(|_| MeshClientError::InvalidResponse("hub-malformed-chunk"))?;
        data = &data[pos + 2..];
        if len == 0 {
            saw_zero_chunk = true;
            break;
        }
        if len > MAX_HUB_RESPONSE_BYTES || out.len().saturating_add(len) > MAX_HUB_RESPONSE_BYTES {
            return Err(MeshClientError::InvalidResponse("hub-response-too-large"));
        }
        let Some(chunk_end) = len.checked_add(2) else {
            return Err(MeshClientError::InvalidResponse("hub-malformed-chunk"));
        };
        if data.len() < chunk_end || &data[len..chunk_end] != b"\r\n" {
            return Err(MeshClientError::InvalidResponse("hub-truncated-chunk"));
        }
        out.extend_from_slice(&data[..len]);
        data = &data[chunk_end..];
    }
    if !saw_zero_chunk {
        return Err(MeshClientError::InvalidResponse("hub-truncated-chunk"));
    }
    Ok(out)
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn execute_windows_https(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    bearer: Option<&CredentialLease>,
    body: Option<&[u8]>,
    timeout: Duration,
    max_response_bytes: usize,
) -> Result<(u16, Vec<u8>), MeshClientError> {
    use std::ffi::c_void;
    use windows_sys::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct SensitiveWide(Vec<u16>);
    impl SensitiveWide {
        fn build(
            has_body: bool,
            bearer: Option<&CredentialLease>,
        ) -> Result<Self, MeshClientError> {
            let mut out = Vec::with_capacity(256);
            out.extend(
                b"Accept: application/json\r\n"
                    .iter()
                    .map(|b| u16::from(*b)),
            );
            if has_body {
                out.extend(
                    b"Content-Type: application/json\r\n"
                        .iter()
                        .map(|b| u16::from(*b)),
                );
            }
            if let Some(lease) = bearer {
                let raw = lease.expose_for_transport();
                if std::str::from_utf8(raw).is_err() {
                    return Err(MeshClientError::CredentialUnavailable(
                        "mesh-credential-invalid",
                    ));
                }
                out.extend(b"Authorization: Bearer ".iter().map(|b| u16::from(*b)));
                out.extend(raw.iter().map(|b| u16::from(*b)));
                out.extend(b"\r\n".iter().map(|b| u16::from(*b)));
            }
            out.push(0);
            Ok(Self(out))
        }

        fn as_ptr(&self) -> *const u16 {
            self.0.as_ptr()
        }

        fn len_without_nul(&self) -> u32 {
            self.0.len().saturating_sub(1) as u32
        }
    }
    impl Drop for SensitiveWide {
        fn drop(&mut self) {
            let bytes = unsafe {
                std::slice::from_raw_parts_mut(
                    self.0.as_mut_ptr().cast::<u8>(),
                    std::mem::size_of_val(self.0.as_slice()),
                )
            };
            crate::admission::secure_zero_bytes(bytes);
        }
    }

    struct WinHttpHandle(*mut c_void);
    impl Drop for WinHttpHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    let ua = wide("RunnerMesh/0.4");
    let session = unsafe {
        WinHttpOpen(
            ua.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if session.is_null() {
        return Err(MeshClientError::TransportUnavailable(
            "mesh-winhttp-open-failed",
        ));
    }
    let session = WinHttpHandle(session);
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
    unsafe {
        WinHttpSetTimeouts(session.0, ms, ms, ms, ms);
    }

    let host_w = wide(host);
    let conn = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
    if conn.is_null() {
        return Err(MeshClientError::TransportUnavailable(
            "mesh-winhttp-connect-failed",
        ));
    }
    let conn = WinHttpHandle(conn);

    let method_w = wide(method);
    let path_w = wide(path);
    // Strict OS TLS validation: WINHTTP_FLAG_SECURE with ZERO SECURITY_FLAG_IGNORE_* flags!
    let req = unsafe {
        WinHttpOpenRequest(
            conn.0,
            method_w.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    if req.is_null() {
        return Err(MeshClientError::TransportUnavailable(
            "mesh-winhttp-req-failed",
        ));
    }
    let req = WinHttpHandle(req);

    // Refuse redirects to prevent Bearer token forwarding across redirect targets.
    let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
    let opt_ok = unsafe {
        WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&redirect_policy as *const u32).cast::<c_void>(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    if opt_ok == 0 {
        return Err(MeshClientError::TransportUnavailable(
            "mesh-winhttp-redirect-policy-failed",
        ));
    }

    let headers_w = SensitiveWide::build(body.is_some(), bearer)?;
    let payload = body.unwrap_or(&[]);
    let body_ptr = if payload.is_empty() {
        std::ptr::null()
    } else {
        payload.as_ptr().cast::<c_void>()
    };
    let sent = unsafe {
        WinHttpSendRequest(
            req.0,
            headers_w.as_ptr(),
            headers_w.len_without_nul(),
            body_ptr as *mut c_void,
            payload.len() as u32,
            payload.len() as u32,
            0,
        )
    };
    drop(headers_w);
    if sent == 0 {
        return Err(MeshClientError::TransportUnavailable(
            "mesh-winhttp-send-failed",
        ));
    }
    let recvd = unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) };
    if recvd == 0 {
        return Err(MeshClientError::TransportUnavailable(
            "mesh-winhttp-recv-failed",
        ));
    }

    let mut status: u32 = 0;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    let q_ok = unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            (&mut status as *mut u32).cast::<c_void>(),
            &mut status_len,
            std::ptr::null_mut(),
        )
    };
    if q_ok == 0 {
        return Err(MeshClientError::InvalidResponse(
            "mesh-winhttp-status-failed",
        ));
    }

    let mut out = Vec::new();
    loop {
        let mut avail: u32 = 0;
        let ok = unsafe { WinHttpQueryDataAvailable(req.0, &mut avail) };
        if ok == 0 {
            return Err(MeshClientError::TransportUnavailable(
                "mesh-winhttp-query-data-failed",
            ));
        }
        if avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(16_384);
        if out.len().saturating_add(to_read) > max_response_bytes {
            return Err(MeshClientError::InvalidResponse("hub-response-too-large"));
        }
        let start = out.len();
        out.resize(start + to_read, 0);
        let mut read: u32 = 0;
        let read_ok = unsafe {
            WinHttpReadData(
                req.0,
                out[start..].as_mut_ptr().cast::<c_void>(),
                to_read as u32,
                &mut read,
            )
        };
        if read_ok == 0 {
            return Err(MeshClientError::TransportUnavailable(
                "mesh-winhttp-read-failed",
            ));
        }
        out.truncate(start + read as usize);
        if read == 0 {
            break;
        }
    }

    Ok((status as u16, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http1_parser_rejects_duplicate_content_length_and_truncated_chunks() {
        let dup = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}";
        assert!(matches!(
            parse_http1_response(dup),
            Err(MeshClientError::InvalidResponse(
                "hub-invalid-content-length"
            ))
        ));

        let trunc_chunk = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n";
        assert!(matches!(
            parse_http1_response(trunc_chunk),
            Err(MeshClientError::InvalidResponse("hub-truncated-chunk"))
        ));

        let valid_chunk =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n";
        let (st, body) = parse_http1_response(valid_chunk).unwrap();
        assert_eq!(st, 200);
        assert_eq!(body, b"{}");
    }
}
