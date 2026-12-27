//! Opt-in redacted outbound Webhook alerts for `runnermesh-hub` (v1.4).
//!
//! Security & privacy boundaries:
//! - Disabled by default (`enabled = false`); configured strictly via local `hub.json`.
//! - Off-loopback endpoints MUST use `https://`; `http://` is permitted ONLY on loopback
//!   (`127.0.0.1`, `localhost`, `[::1]`) with explicit `allow_insecure_loopback = true`.
//! - Refuses cloud metadata / link-local / unspecified IPs (`169.254.0.0/16`, `fe80::/10`,
//!   `0.0.0.0`, `::`) both statically and after DNS resolution (SSRF defense).
//! - Strictly redacted JSON payloads: ZERO hostnames, node IDs, aliases, paths, repo
//!   scopes, or secrets ever leave the Hub.
//! - Optional `X-RunnerMesh-Signature-256: sha256=<hex>` HMAC-SHA256 signature loaded
//!   from a non-symlink `0600` secret file (never inline in `hub.json`).
//! - Bounded timeout (`<= 5s`), zero HTTP redirects, per-event-type cooldown deduplication.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use hmac::{Hmac, Mac};
use runnermesh_protocol::{
    validate_hub_endpoint_url, HubAlertEventType, HubAlertPayload, HubAlertStatusResponse,
    MESH_PROTOCOL_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

const DEFAULT_COOLDOWN_SECS: u64 = 300;
const MIN_COOLDOWN_SECS: u64 = 30;
const MAX_COOLDOWN_SECS: u64 = 86_400;
const DEFAULT_TIMEOUT_SECS: u64 = 5;
const MAX_TIMEOUT_SECS: u64 = 15;
const MAX_SECRET_FILE_BYTES: usize = 4 * 1024;
const MAX_RESPONSE_PEEK_BYTES: usize = 1024;
const MAX_INFLIGHT_WEBHOOKS: usize = 4;

fn default_cooldown_secs() -> u64 {
    DEFAULT_COOLDOWN_SECS
}

fn default_timeout_secs() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

/// Optional outbound webhook alert configuration stored in `hub.json`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HubWebhookConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub allow_insecure_loopback: bool,
    #[serde(default = "default_cooldown_secs")]
    pub cooldown_secs: u64,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub signing_secret_file: Option<PathBuf>,
}

impl Default for HubWebhookConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            allow_insecure_loopback: false,
            cooldown_secs: DEFAULT_COOLDOWN_SECS,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            signing_secret_file: None,
        }
    }
}

#[derive(Clone, Debug)]
struct ParsedWebhookEndpoint {
    is_https: bool,
    host: String,
    port: u16,
    path_and_query: String,
}

impl HubWebhookConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(MIN_COOLDOWN_SECS..=MAX_COOLDOWN_SECS).contains(&self.cooldown_secs) {
            return Err(format!(
                "webhook cooldown_secs must be in {MIN_COOLDOWN_SECS}..={MAX_COOLDOWN_SECS}"
            ));
        }
        if self.timeout_secs == 0 || self.timeout_secs > MAX_TIMEOUT_SECS {
            return Err(format!(
                "webhook timeout_secs must be in 1..={MAX_TIMEOUT_SECS}"
            ));
        }
        if let Some(ref secret_path) = self.signing_secret_file {
            if !secret_path.is_absolute() {
                return Err("webhook signing_secret_file must be an absolute path".to_owned());
            }
            if secret_path
                .components()
                .any(|c| matches!(c, Component::ParentDir))
            {
                return Err(
                    "webhook signing_secret_file must not contain `..` traversal".to_owned(),
                );
            }
        }
        if self.enabled {
            let _ = parse_and_validate_webhook_url(&self.url, self.allow_insecure_loopback)?;
        }
        Ok(())
    }
}

fn is_forbidden_ipv4(v4: Ipv4Addr, allow_loopback: bool) -> bool {
    if v4.is_loopback() {
        return !allow_loopback;
    }
    let octets = v4.octets();
    let is_zero_net = octets[0] == 0; // 0.0.0.0/8 (routes to loopback on Linux)
    let is_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64; // 100.64.0.0/10 (incl. cloud IMDS 100.100.100.200)
    is_zero_net || v4.is_link_local() || is_cgnat || v4.is_broadcast() || v4.is_multicast()
}

fn is_forbidden_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4, allow_loopback),
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                return !allow_loopback;
            }
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_forbidden_ipv4(v4, allow_loopback);
            }
            #[allow(deprecated)]
            if !v6.is_unspecified() && !v6.is_loopback() {
                if let Some(v4) = v6.to_ipv4() {
                    return is_forbidden_ipv4(v4, allow_loopback);
                }
            }
            let segs = v6.segments();
            let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
            let is_ula = (segs[0] & 0xfe00) == 0xfc00; // blocks fc00::/7 incl. AWS EC2 IPv6 IMDS fd00:ec2::254
            v6.is_unspecified() || is_link_local || is_ula || v6.is_multicast()
        }
    }
}

fn select_validated_target_addr(
    addrs: &[SocketAddr],
    allow_loopback: bool,
) -> Result<SocketAddr, &'static str> {
    if addrs.is_empty() {
        return Err("webhook-dns-empty");
    }
    // Fail closed if ANY resolved address is forbidden (SSRF / dual-record DNS defense).
    if addrs
        .iter()
        .any(|a| is_forbidden_ip(a.ip(), allow_loopback))
    {
        return Err("webhook-resolved-ip-forbidden");
    }
    Ok(addrs[0])
}

fn parse_and_validate_webhook_url(
    raw_url: &str,
    allow_insecure_loopback: bool,
) -> Result<ParsedWebhookEndpoint, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("webhook-url-empty".to_owned());
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("webhook-url-control-char".to_owned());
    }
    validate_hub_endpoint_url(trimmed, allow_insecure_loopback).map_err(str::to_owned)?;

    let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("webhook-url-scheme-invalid".to_owned());
    };

    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_owned()),
        None => (rest, "/".to_owned()),
    };
    if authority.contains('@') {
        return Err("webhook-url-userinfo-forbidden".to_owned());
    }

    let (host, port) = if authority.starts_with('[') {
        let close = authority
            .find(']')
            .ok_or_else(|| "webhook-url-ipv6-invalid".to_owned())?;
        let host = authority[1..close].to_owned();
        let after = &authority[close + 1..];
        let port = if after.is_empty() {
            if is_https {
                443
            } else {
                80
            }
        } else if let Some(p_str) = after.strip_prefix(':') {
            p_str
                .parse::<u16>()
                .map_err(|_| "webhook-url-port-invalid".to_owned())?
        } else {
            return Err("webhook-url-authority-invalid".to_owned());
        };
        (host, port)
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        let port = p_str
            .parse::<u16>()
            .map_err(|_| "webhook-url-port-invalid".to_owned())?;
        (h.to_owned(), port)
    } else {
        (authority.to_owned(), if is_https { 443 } else { 80 })
    };

    if host.is_empty() || port == 0 {
        return Err("webhook-url-host-invalid".to_owned());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_forbidden_ip(ip, allow_insecure_loopback) {
            return Err("webhook-url-forbidden-ip".to_owned());
        }
    }

    Ok(ParsedWebhookEndpoint {
        is_https,
        host,
        port,
        path_and_query,
    })
}

fn is_reparse_or_symlink_meta(path: &Path, meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        #[cfg(target_os = "macos")]
        {
            if matches!(path.to_str(), Some("/var" | "/tmp" | "/etc")) {
                return false;
            }
        }
        let _ = path;
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if (meta.file_attributes() & 0x400) != 0 {
            return true;
        }
    }
    let _ = path;
    false
}

fn ensure_no_reparse_ancestors(path: &Path) -> Result<(), String> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("webhook signing_secret_file must not contain `..` traversal".to_owned());
    }
    let mut cur = PathBuf::new();
    for comp in path.components() {
        cur.push(comp);
        if matches!(
            comp,
            Component::Prefix(_) | Component::RootDir | Component::CurDir
        ) {
            continue;
        }
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_reparse_or_symlink_meta(&cur, &meta) {
                    return Err(
                        "webhook signing_secret_file path must not traverse symlinks or junctions"
                            .to_owned(),
                    );
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => break,
            Err(err) => {
                return Err(format!(
                    "failed to inspect webhook signing_secret_file path: {err}"
                ))
            }
        }
    }
    Ok(())
}

fn load_signing_secret(path: &Path) -> Result<Vec<u8>, String> {
    if !path.is_absolute() {
        return Err("webhook signing_secret_file must be an absolute path".to_owned());
    }
    ensure_no_reparse_ancestors(path)?;
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("failed to inspect webhook signing_secret_file: {e}"))?;
    if is_reparse_or_symlink_meta(path, &meta) || !meta.file_type().is_file() {
        return Err("webhook signing_secret_file must be a regular non-symlink file".to_owned());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        if (mode & 0o077) != 0 {
            return Err(
                "webhook signing_secret_file permissions must be 0600 or stricter".to_owned(),
            );
        }
    }
    if meta.len() > MAX_SECRET_FILE_BYTES as u64 {
        return Err("webhook signing_secret_file exceeds 4 KiB bound".to_owned());
    }
    let file =
        File::open(path).map_err(|e| format!("failed to open webhook signing_secret_file: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened_meta = file
            .metadata()
            .map_err(|e| format!("failed to fstat webhook signing_secret_file: {e}"))?;
        if opened_meta.dev() != meta.dev() || opened_meta.ino() != meta.ino() {
            return Err("webhook signing_secret_file changed during open".to_owned());
        }
    }
    let mut buf = Vec::new();
    file.take((MAX_SECRET_FILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read webhook signing_secret_file: {e}"))?;
    if buf.len() > MAX_SECRET_FILE_BYTES {
        return Err("webhook signing_secret_file grew past 4 KiB bound".to_owned());
    }
    // Trim trailing newline only.
    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    if buf.is_empty() {
        return Err("webhook signing_secret_file is empty".to_owned());
    }
    Ok(buf)
}

/// Computes `sha256=<64-hex>` HMAC-SHA256 signature for `body`.
pub fn compute_webhook_signature(secret: &[u8], body: &[u8]) -> String {
    type HmacSha256 = Hmac<Sha256>;
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(body);
    let hex: String = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256={hex}")
}

#[derive(Default)]
struct DispatcherState {
    last_sent_by_type_ms: HashMap<HubAlertEventType, u64>,
    sent_total: u64,
    failed_total: u64,
    suppressed_cooldown_total: u64,
    last_event_type: Option<HubAlertEventType>,
    last_sent_at_unix_ms: Option<u64>,
    last_error_code: Option<String>,
    last_observed_offline_nodes: Option<usize>,
    inflight_deliveries: usize,
}

struct InflightGuard<'a>(&'a Mutex<DispatcherState>);
impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        let mut st = self.0.lock().unwrap_or_else(|p| p.into_inner());
        st.inflight_deliveries = st.inflight_deliveries.saturating_sub(1);
    }
}

/// Thread-safe, cooldown-bounded outbound alert dispatcher owned by `HubAppState`.
pub struct WebhookDispatcher {
    config: HubWebhookConfig,
    endpoint: Option<ParsedWebhookEndpoint>,
    signing_secret: Option<Vec<u8>>,
    state: Mutex<DispatcherState>,
}

impl WebhookDispatcher {
    pub fn disabled() -> Self {
        Self {
            config: HubWebhookConfig::default(),
            endpoint: None,
            signing_secret: None,
            state: Mutex::new(DispatcherState::default()),
        }
    }

    pub fn from_config(config: HubWebhookConfig) -> Result<Self, String> {
        config.validate()?;
        let endpoint = if config.enabled {
            Some(parse_and_validate_webhook_url(
                &config.url,
                config.allow_insecure_loopback,
            )?)
        } else {
            None
        };
        let signing_secret = if config.enabled {
            match &config.signing_secret_file {
                Some(path) => Some(load_signing_secret(path)?),
                None => None,
            }
        } else {
            None
        };
        Ok(Self {
            config,
            endpoint,
            signing_secret,
            state: Mutex::new(DispatcherState::default()),
        })
    }

    pub fn is_enabled(&self) -> bool {
        self.config.enabled && self.endpoint.is_some()
    }

    /// Returns a strictly redacted status snapshot (NEVER includes raw webhook URL or secret).
    pub fn status(&self) -> HubAlertStatusResponse {
        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        HubAlertStatusResponse {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            enabled: self.config.enabled,
            endpoint_configured: self.endpoint.is_some(),
            signing_enabled: self.signing_secret.is_some(),
            cooldown_secs: self.config.cooldown_secs,
            sent_total: st.sent_total,
            failed_total: st.failed_total,
            suppressed_cooldown_total: st.suppressed_cooldown_total,
            last_event_type: st.last_event_type,
            last_sent_at_unix_ms: st.last_sent_at_unix_ms,
            last_error_code: st.last_error_code.clone(),
        }
    }

    /// Evaluates periodic fleet counters and dispatches `NodeOffline` or `WarmDeficit`
    /// non-blockingly when transitions/deficits occur outside cooldown.
    pub fn evaluate_periodic_counters(
        self: &Arc<Self>,
        online_nodes: usize,
        stale_nodes: usize,
        offline_nodes: usize,
        warm_gap: i64,
        now_ms: u64,
    ) {
        if !self.is_enabled() {
            return;
        }
        let offline_increased = {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let inc = match st.last_observed_offline_nodes {
                // First tick establishes startup baseline without firing noisy startup alerts.
                None => false,
                Some(prev) => offline_nodes > prev,
            };
            st.last_observed_offline_nodes = Some(offline_nodes);
            inc
        };

        if offline_increased {
            let payload = HubAlertPayload {
                schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                event_type: HubAlertEventType::NodeOffline,
                severity: "WARN".to_owned(),
                occurred_at_unix_ms: now_ms,
                online_nodes,
                stale_nodes,
                offline_nodes,
                warm_gap,
                summary: format!(
                    "Fleet offline node count increased (online={online_nodes}, stale={stale_nodes}, offline={offline_nodes})."
                ),
            };
            self.spawn_dispatch_if_due(payload, false);
        }

        if warm_gap > 0 {
            let payload = HubAlertPayload {
                schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                event_type: HubAlertEventType::WarmDeficit,
                severity: "WARN".to_owned(),
                occurred_at_unix_ms: now_ms,
                online_nodes,
                stale_nodes,
                offline_nodes,
                warm_gap,
                summary: format!(
                    "Fleet warm runner deficit detected (warm_gap={warm_gap}, online={online_nodes})."
                ),
            };
            self.spawn_dispatch_if_due(payload, false);
        }
    }

    /// Non-blocking dispatch for remote command failure/rejection (strictly redacted).
    pub fn notify_command_failed(self: &Arc<Self>, now_ms: u64) {
        if !self.is_enabled() {
            return;
        }
        let payload = HubAlertPayload {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            event_type: HubAlertEventType::CommandFailed,
            severity: "WARN".to_owned(),
            occurred_at_unix_ms: now_ms,
            online_nodes: 0,
            stale_nodes: 0,
            offline_nodes: 0,
            warm_gap: 0,
            summary: "A remote management command completed with FAILED or REJECTED status."
                .to_owned(),
        };
        self.spawn_dispatch_if_due(payload, false);
    }

    /// Synchronous bounded delivery for explicit `POST /api/v1/alerts/test` (`manager-control`).
    pub async fn send_test_alert(
        self: &Arc<Self>,
        online_nodes: usize,
        stale_nodes: usize,
        offline_nodes: usize,
        warm_gap: i64,
        now_ms: u64,
    ) -> Result<HubAlertStatusResponse, &'static str> {
        if !self.is_enabled() {
            return Err("hub-webhook-not-enabled");
        }
        let payload = HubAlertPayload {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            event_type: HubAlertEventType::Test,
            severity: "INFO".to_owned(),
            occurred_at_unix_ms: now_ms,
            online_nodes,
            stale_nodes,
            offline_nodes,
            warm_gap,
            summary: "RunnerMesh Hub redacted webhook test alert.".to_owned(),
        };
        let me = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || {
            me.deliver_sync(payload, true);
        })
        .await;
        Ok(self.status())
    }

    /// Synchronously checks cooldown and concurrency bounds before allocating a blocking task.
    fn try_reserve_delivery_slot(
        &self,
        event_type: HubAlertEventType,
        occurred_at_unix_ms: u64,
        bypass_cooldown: bool,
    ) -> bool {
        let cooldown_ms = self.config.cooldown_secs.saturating_mul(1_000);
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !bypass_cooldown {
            if let Some(&prev_ms) = st.last_sent_by_type_ms.get(&event_type) {
                if occurred_at_unix_ms.saturating_sub(prev_ms) < cooldown_ms {
                    st.suppressed_cooldown_total = st.suppressed_cooldown_total.saturating_add(1);
                    return false;
                }
            }
            if st.inflight_deliveries >= MAX_INFLIGHT_WEBHOOKS {
                st.suppressed_cooldown_total = st.suppressed_cooldown_total.saturating_add(1);
                return false;
            }
        }
        st.last_sent_by_type_ms
            .insert(event_type, occurred_at_unix_ms);
        st.inflight_deliveries = st.inflight_deliveries.saturating_add(1);
        true
    }

    fn spawn_dispatch_if_due(self: &Arc<Self>, payload: HubAlertPayload, bypass_cooldown: bool) {
        if self.endpoint.is_none() {
            return;
        }
        if !self.try_reserve_delivery_slot(
            payload.event_type,
            payload.occurred_at_unix_ms,
            bypass_cooldown,
        ) {
            return;
        }
        let me = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            me.deliver_reserved_sync(payload);
        });
    }

    fn deliver_sync(&self, payload: HubAlertPayload, bypass_cooldown: bool) {
        if self.endpoint.is_none() {
            return;
        }
        if !self.try_reserve_delivery_slot(
            payload.event_type,
            payload.occurred_at_unix_ms,
            bypass_cooldown,
        ) {
            return;
        }
        self.deliver_reserved_sync(payload);
    }

    fn deliver_reserved_sync(&self, payload: HubAlertPayload) {
        let _inflight = InflightGuard(&self.state);
        let Some(ref endpoint) = self.endpoint else {
            return;
        };

        let body = match serde_json::to_vec(&payload) {
            Ok(b) => b,
            Err(_) => {
                self.record_failure("webhook-serialize-error");
                return;
            }
        };
        let sig = self
            .signing_secret
            .as_deref()
            .map(|s| compute_webhook_signature(s, &body));

        match post_json_no_redirects(
            endpoint,
            &body,
            sig.as_deref(),
            Duration::from_secs(self.config.timeout_secs),
            self.config.allow_insecure_loopback,
        ) {
            Ok(status_code) if (200..300).contains(&status_code) => {
                let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
                st.sent_total = st.sent_total.saturating_add(1);
                st.last_event_type = Some(payload.event_type);
                st.last_sent_at_unix_ms = Some(payload.occurred_at_unix_ms);
                st.last_error_code = None;
            }
            Ok(status_code) => {
                self.record_failure(&format!("webhook-http-{status_code}"));
            }
            Err(code) => {
                self.record_failure(code);
            }
        }
    }

    fn record_failure(&self, code: &str) {
        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.failed_total = st.failed_total.saturating_add(1);
        st.last_error_code = Some(code.to_owned());
    }
}

fn read_http_status_line<R: Read>(reader: &mut R) -> Result<u16, &'static str> {
    let mut peek = [0u8; MAX_RESPONSE_PEEK_BYTES];
    let mut total = 0usize;
    while total < peek.len() {
        let n = reader
            .read(&mut peek[total..])
            .map_err(|_| "webhook-read-failed")?;
        if n == 0 {
            break;
        }
        total += n;
        if peek[..total].windows(2).any(|w| w == b"\r\n") {
            break;
        }
    }
    let head = std::str::from_utf8(&peek[..total]).map_err(|_| "webhook-invalid-http")?;
    let first_line = head.lines().next().ok_or("webhook-empty-response")?;
    let status_str = first_line
        .split_whitespace()
        .nth(1)
        .ok_or("webhook-invalid-status")?;
    status_str
        .parse::<u16>()
        .map_err(|_| "webhook-invalid-status")
}

fn post_json_no_redirects(
    endpoint: &ParsedWebhookEndpoint,
    body: &[u8],
    signature: Option<&str>,
    timeout: Duration,
    allow_loopback: bool,
) -> Result<u16, &'static str> {
    let addrs: Vec<SocketAddr> = (endpoint.host.as_str(), endpoint.port)
        .to_socket_addrs()
        .map_err(|_| "webhook-dns-failed")?
        .collect();
    let target_addr = select_validated_target_addr(&addrs, allow_loopback)?;

    let stream =
        TcpStream::connect_timeout(&target_addr, timeout).map_err(|_| "webhook-connect-failed")?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let host_header = if endpoint.host.contains(':') {
        format!("[{}]:{}", endpoint.host, endpoint.port)
    } else if (endpoint.is_https && endpoint.port == 443)
        || (!endpoint.is_https && endpoint.port == 80)
    {
        endpoint.host.clone()
    } else {
        format!("{}:{}", endpoint.host, endpoint.port)
    };

    let mut req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: runnermesh-hub/{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        endpoint.path_and_query,
        host_header,
        crate::HUB_VERSION,
        body.len()
    );
    if let Some(sig) = signature {
        req.push_str(&format!("X-RunnerMesh-Signature-256: {sig}\r\n"));
    }
    req.push_str("\r\n");

    if endpoint.is_https {
        let tls_cfg = shared_webhook_tls_config()?;
        let server_name = rustls::pki_types::ServerName::try_from(endpoint.host.clone())
            .map_err(|_| "webhook-tls-sni-invalid")?;
        let conn = rustls::ClientConnection::new(tls_cfg, server_name)
            .map_err(|_| "webhook-tls-init-failed")?;
        let mut tls_stream = rustls::StreamOwned::new(conn, stream);
        tls_stream
            .write_all(req.as_bytes())
            .and_then(|_| tls_stream.write_all(body))
            .and_then(|_| tls_stream.flush())
            .map_err(|_| "webhook-write-failed")?;
        read_http_status_line(&mut tls_stream)
    } else {
        let mut s = stream;
        s.write_all(req.as_bytes())
            .and_then(|_| s.write_all(body))
            .and_then(|_| s.flush())
            .map_err(|_| "webhook-write-failed")?;
        read_http_status_line(&mut s)
    }
}

static WEBHOOK_TLS_CONFIG: std::sync::OnceLock<Result<Arc<rustls::ClientConfig>, &'static str>> =
    std::sync::OnceLock::new();

fn shared_webhook_tls_config() -> Result<Arc<rustls::ClientConfig>, &'static str> {
    let cached = WEBHOOK_TLS_CONFIG.get_or_init(|| {
        let mut root_store = rustls::RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        let mut added = 0usize;
        for cert in native.certs {
            if root_store.add(cert).is_ok() {
                added += 1;
            }
        }
        if added == 0 {
            return Err("webhook-tls-no-native-roots");
        }
        // `ring` is intentionally retained for zero-OpenSSL / zero-cmake Linux x64+ARM64 portability.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| "webhook-tls-init-failed")?
            .with_root_certificates(root_store)
            .with_no_client_auth();
        Ok(Arc::new(cfg))
    });
    cached.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn webhook_url_validation_blocks_http_off_loopback_metadata_ips_and_userinfo() {
        assert!(parse_and_validate_webhook_url("http://example.com/hook", true).is_err());
        assert!(parse_and_validate_webhook_url("https://169.254.169.254/latest", false).is_err());
        assert!(
            parse_and_validate_webhook_url("https://[::ffff:169.254.169.254]/", false).is_err()
        );
        assert!(parse_and_validate_webhook_url("https://[::ffff:127.0.0.1]/", false).is_err());
        assert!(parse_and_validate_webhook_url("https://[fd00:ec2::254]/latest", false).is_err());
        assert!(parse_and_validate_webhook_url("https://[fe80::1]/hook", false).is_err());
        assert!(parse_and_validate_webhook_url("https://0.1.2.3/hook", false).is_err());
        assert!(parse_and_validate_webhook_url("https://100.100.100.200/latest", false).is_err());
        assert!(
            parse_and_validate_webhook_url("https://example.com/a\r\nX-Inject: 1", false).is_err()
        );
        assert!(
            parse_and_validate_webhook_url("https://user:pass@example.com/hook", false).is_err()
        );
        assert!(parse_and_validate_webhook_url("http://127.0.0.1:9999/hook", false).is_err());
        assert!(parse_and_validate_webhook_url("http://127.0.0.1:9999/hook", true).is_ok());
        assert!(parse_and_validate_webhook_url("https://hooks.example.com/v1/rm", false).is_ok());

        // Multi-record DNS fails closed if ANY resolved IP is forbidden.
        let mixed = vec![
            SocketAddr::from(([93, 184, 216, 34], 443)),
            SocketAddr::from(([169, 254, 169, 254], 443)),
        ];
        assert!(select_validated_target_addr(&mixed, false).is_err());
        let clean = vec![SocketAddr::from(([93, 184, 216, 34], 443))];
        assert_eq!(
            select_validated_target_addr(&clean, false).unwrap(),
            clean[0]
        );
    }

    #[test]
    fn webhook_signing_secret_rejects_parent_traversal_and_junctions() {
        let cfg = HubWebhookConfig {
            enabled: false,
            signing_secret_file: Some(PathBuf::from(if cfg!(windows) {
                r"C:\tmp\..\secret"
            } else {
                "/tmp/../secret"
            })),
            ..HubWebhookConfig::default()
        };
        assert!(cfg.validate().is_err());

        #[cfg(windows)]
        {
            let dir = std::env::temp_dir().join(format!("rm-webhook-junc-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let real = dir.join("real");
            let junc = dir.join("junc");
            fs::create_dir_all(&real).unwrap();
            fs::write(real.join("webhook.secret"), b"abc").unwrap();
            let st = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junc)
                .arg(&real)
                .status()
                .unwrap();
            if st.success() {
                assert!(load_signing_secret(&junc.join("webhook.secret")).is_err());
                let _ = std::process::Command::new("cmd")
                    .args(["/C", "rmdir"])
                    .arg(&junc)
                    .status();
            }
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn read_http_status_line_handles_chunked_status_reads() {
        struct SplitReader {
            chunks: Vec<&'static [u8]>,
            idx: usize,
        }
        impl Read for SplitReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.idx >= self.chunks.len() {
                    return Ok(0);
                }
                let c = self.chunks[self.idx];
                self.idx += 1;
                let n = c.len().min(buf.len());
                buf[..n].copy_from_slice(&c[..n]);
                Ok(n)
            }
        }
        let mut r = SplitReader {
            chunks: vec![b"HTTP/1.1 ", b"204 ", b"No Content\r\n\r\n"],
            idx: 0,
        };
        assert_eq!(read_http_status_line(&mut r).unwrap(), 204);
    }

    #[tokio::test]
    async fn webhook_dispatcher_delivers_signed_redacted_payload_and_enforces_cooldown() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let cap_bg = Arc::clone(&captured);

        let server_handle = std::thread::spawn(move || {
            for mut s in listener.incoming().take(2).flatten() {
                let mut req_buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
                while let Ok(n) = s.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    req_buf.extend_from_slice(&chunk[..n]);
                    if let Some(hdr_end) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hdr = String::from_utf8_lossy(&req_buf[..hdr_end]);
                        let content_len: usize = hdr
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                if k.eq_ignore_ascii_case("content-length") {
                                    v.trim().parse().ok()
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0);
                        if req_buf.len() >= hdr_end + 4 + content_len {
                            break;
                        }
                    }
                }
                cap_bg
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&req_buf).into_owned());
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                let _ = s.flush();
            }
        });

        let dir = std::env::temp_dir().join(format!("rm-webhook-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let secret_file = dir.join("webhook.secret");
        fs::write(&secret_file, b"test-signing-key\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&secret_file, fs::Permissions::from_mode(0o600)).unwrap();
        }

        let cfg = HubWebhookConfig {
            enabled: true,
            url: format!("http://{addr}/alerts"),
            allow_insecure_loopback: true,
            cooldown_secs: 300,
            timeout_secs: 3,
            signing_secret_file: Some(secret_file),
        };
        let dispatcher = Arc::new(WebhookDispatcher::from_config(cfg).unwrap());

        // 1. Send test alert -> 200 OK, signed with HMAC-SHA256.
        let status = dispatcher
            .send_test_alert(2, 0, 1, 1, 1_798_000_000_000)
            .await
            .unwrap();
        assert_eq!(status.sent_total, 1);
        assert!(status.signing_enabled);
        assert_eq!(status.last_event_type, Some(HubAlertEventType::Test));

        // 2. Two rapid NodeOffline alerts within 300s cooldown -> 1 sent, 1 suppressed.
        let p1 = HubAlertPayload {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            event_type: HubAlertEventType::NodeOffline,
            severity: "WARN".to_owned(),
            occurred_at_unix_ms: 1_798_000_001_000,
            online_nodes: 1,
            stale_nodes: 0,
            offline_nodes: 1,
            warm_gap: 0,
            summary: "offline".to_owned(),
        };
        dispatcher.deliver_sync(p1.clone(), false);
        let mut p2 = p1;
        p2.occurred_at_unix_ms = 1_798_000_010_000;
        dispatcher.deliver_sync(p2, false);

        let st2 = dispatcher.status();
        assert_eq!(st2.sent_total, 2);
        assert_eq!(st2.suppressed_cooldown_total, 1);

        server_handle.join().unwrap();
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        assert!(reqs[0].contains("X-RunnerMesh-Signature-256: sha256="));
        assert!(reqs[0].contains("\"event_type\":\"TEST\""));

        let _ = fs::remove_dir_all(&dir);
    }
}
