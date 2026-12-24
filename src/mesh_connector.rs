//! Opt-in outbound background Mesh observation connector for RunnerMesh Agent (v0.4-A G03).
//!
//! Safety & concurrency invariants:
//! - Default `enabled = false` for fresh installs and migrated `0.3.0-rc.1` / `0.2.0-rc.7` configs.
//! - Zero inbound listening ports added on the node; strictly outbound HTTP(S) to Hub.
//! - Runs on its own dedicated background thread strictly OUTSIDE `Mutex<AgentCore>` so Hub
//!   latency or outage NEVER stalls local IPC, local admission, or Windows resource control.
//! - Bounded 1-slot coalescing queue + monotonic `sequence` + exponential backoff with jitter.
//! - Non-blocking `Drop` signals shutdown and detaches cleanly without blocking callers.
//! - Stores only an opaque `credential_key` in `agent.json` — never a plaintext token.

use std::{
    collections::{HashSet, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use runnermesh_protocol::{
    looks_like_secret, validate_capability_tags, validate_display_alias, validate_hub_endpoint_url,
    validate_node_id, CommandReceiptRequest, MeshCoordinationLeaseView, MeshNodeSnapshotUpload,
    MeshRemoteCommandRecord, DEFAULT_HEARTBEAT_INTERVAL_SECS, DEFAULT_NODE_PRIORITY_WEIGHT,
    MAX_HEARTBEAT_INTERVAL_SECS, MAX_NODE_ADMITTED_RUNNERS_BUDGET, MAX_NODE_PRIORITY_WEIGHT,
    MAX_PENDING_COMMANDS_PER_NODE, MIN_HEARTBEAT_INTERVAL_SECS, MIN_NODE_PRIORITY_WEIGHT,
};
use serde::{Deserialize, Serialize};

use crate::{
    looks_like_secret_token, MeshClientError, MeshHttpClient, MeshTokenSource, ReasonCode,
};

/// Persistent opt-in configuration for outbound Mesh observation (stored in `agent.json`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MeshConnectorConfig {
    /// Opt-in master switch (ALWAYS defaults to `false`).
    pub enabled: bool,
    /// Validated Hub base URL (`https://...` off-loopback; `http://127.0.0.1` only if `allow_insecure_loopback`).
    #[serde(default)]
    pub hub_url: Option<String>,
    /// Stable random opaque node ID (`node-<32 hex>`), independent of hostname/session/Runner IDs.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Local-only opaque salt used to derive deterministic node-scoped `runner_key`s (never sent to Hub).
    #[serde(default)]
    pub node_salt: Option<String>,
    /// Optional non-sensitive display alias (never populated from OS hostname automatically).
    #[serde(default)]
    pub display_alias: Option<String>,
    /// Opaque OS Credential Manager target key name holding the `node-write` token (NEVER raw secret).
    #[serde(default)]
    pub credential_key: Option<String>,
    /// Hub-issued monotonic session epoch bound to the active `node-write` token.
    #[serde(default)]
    pub session_epoch: u64,
    /// Heartbeat publish interval in seconds (`5..=120`, default `15`).
    #[serde(default = "default_heartbeat_secs")]
    pub heartbeat_interval_secs: u64,
    /// Explicit isolated loopback test opt-in for plain `http://127.0.0.1` / `localhost` / `[::1]`.
    #[serde(default)]
    pub allow_insecure_loopback: bool,
    /// Explicit local opt-in consent for authorized v0.4-B remote management commands (ALWAYS defaults to `false`).
    #[serde(default)]
    pub remote_control_enabled: bool,
    /// Explicit local opt-in to participate in v0.5 Hub dynamic capacity coordination (ALWAYS defaults to `false`).
    #[serde(default)]
    pub coordination_enabled: bool,
    /// Per-node v0.5 contribution cap for concurrently admitted runners (`0..=16`, default `1`).
    #[serde(default = "default_max_admitted_runners")]
    pub max_admitted_runners: u8,
    /// Whether Hub coordination may select this node while running on battery power (default `false`).
    #[serde(default)]
    pub battery_contribution_allowed: bool,
    /// Relative v0.5 selection preference weight (`1..=1000`, default `100`).
    #[serde(default = "default_priority_weight")]
    pub priority_weight: u16,
    /// Bounded user-declared workstation capability tags (lowercase `[a-z0-9][a-z0-9_-]{0,31}`).
    #[serde(default)]
    pub capability_tags: Vec<String>,
}

const fn default_heartbeat_secs() -> u64 {
    DEFAULT_HEARTBEAT_INTERVAL_SECS
}

const fn default_max_admitted_runners() -> u8 {
    1
}

const fn default_priority_weight() -> u16 {
    DEFAULT_NODE_PRIORITY_WEIGHT
}

impl Default for MeshConnectorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            hub_url: None,
            node_id: None,
            node_salt: None,
            display_alias: None,
            credential_key: None,
            session_epoch: 0,
            heartbeat_interval_secs: DEFAULT_HEARTBEAT_INTERVAL_SECS,
            allow_insecure_loopback: false,
            remote_control_enabled: false,
            coordination_enabled: false,
            max_admitted_runners: 1,
            battery_contribution_allowed: false,
            priority_weight: DEFAULT_NODE_PRIORITY_WEIGHT,
            capability_tags: Vec::new(),
        }
    }
}

impl MeshConnectorConfig {
    pub fn validate(&self) -> Result<(), ReasonCode> {
        if !(MIN_HEARTBEAT_INTERVAL_SECS..=MAX_HEARTBEAT_INTERVAL_SECS)
            .contains(&self.heartbeat_interval_secs)
        {
            return Err(static_reason("mesh-heartbeat-out-of-range"));
        }
        validate_display_alias(&self.display_alias).map_err(static_reason)?;
        if let Some(id) = self.node_id.as_deref() {
            validate_node_id(id).map_err(static_reason)?;
        }
        if let Some(key) = self.credential_key.as_deref() {
            let trimmed = key.trim();
            if trimmed.is_empty()
                || trimmed.len() > 128
                || looks_like_secret_token(trimmed)
                || looks_like_secret(trimmed)
            {
                return Err(static_reason("mesh-credential-key-invalid"));
            }
        }
        if let Some(url) = self.hub_url.as_deref() {
            validate_hub_endpoint_url(url, self.allow_insecure_loopback).map_err(static_reason)?;
        }
        if self.max_admitted_runners > MAX_NODE_ADMITTED_RUNNERS_BUDGET {
            return Err(static_reason("mesh-supply-budget-invalid"));
        }
        if !(MIN_NODE_PRIORITY_WEIGHT..=MAX_NODE_PRIORITY_WEIGHT).contains(&self.priority_weight) {
            return Err(static_reason("mesh-supply-weight-invalid"));
        }
        validate_capability_tags(&self.capability_tags).map_err(static_reason)?;
        if self.enabled {
            if self.hub_url.as_deref().is_none_or(|s| s.trim().is_empty()) {
                return Err(static_reason("mesh-hub-url-required"));
            }
            if self.node_id.as_deref().is_none_or(|s| s.trim().is_empty()) {
                return Err(static_reason("mesh-node-id-required"));
            }
            if self
                .credential_key
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            {
                return Err(static_reason("mesh-credential-key-required"));
            }
            if self.session_epoch == 0 {
                return Err(static_reason("mesh-session-epoch-required"));
            }
        }
        Ok(())
    }

    /// Generates a fresh stable random opaque `node_id` (`node-<32 hex>`) using OS CSPRNG.
    pub fn generate_random_node_id() -> Result<String, ReasonCode> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| static_reason("mesh-entropy-unavailable"))?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(format!("node-{hex}"))
    }

    /// Generates a fresh random local salt for deriving node-scoped opaque `runner_key`s.
    pub fn generate_random_node_salt() -> Result<String, ReasonCode> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| static_reason("mesh-entropy-unavailable"))?;
        Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// Truthful connection state of the outbound Mesh connector exposed in `AgentSnapshot`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MeshConnectorState {
    #[default]
    Disabled,
    Connecting,
    Connected,
    Disconnected,
    AuthFailed,
    SessionSuperseded,
    ConfigInvalid,
}

/// Privacy-safe runtime status of the outbound Mesh connector (never exposes secrets).
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct MeshConnectorStatus {
    pub enabled: bool,
    pub state: MeshConnectorState,
    pub node_id: Option<String>,
    pub session_epoch: u64,
    pub last_published_sequence: u64,
    pub last_published_unix_ms: Option<u64>,
    pub last_hub_received_unix_ms: Option<u64>,
    pub consecutive_failures: u32,
    pub reason_code: Option<ReasonCode>,
    #[serde(default)]
    pub remote_control_enabled: bool,
    #[serde(default)]
    pub last_remote_command_id: Option<String>,
    #[serde(default)]
    pub coordination_enabled: bool,
    #[serde(default)]
    pub active_coordination_lease: Option<MeshCoordinationLeaseView>,
}

/// One polled inbound v0.4-B command anchored to a local monotonic deadline derived from
/// Hub's own `server_time_unix_ms` so Hub-vs-Node wall-clock skew cannot falsely expire
/// or over-extend commands.
#[derive(Clone, Debug)]
pub struct InboundRemoteCommand {
    pub record: MeshRemoteCommandRecord,
    pub deadline: Instant,
}

struct ConnectorShared {
    pending_snapshot: Option<MeshNodeSnapshotUpload>,
    last_published_semantic: Option<MeshNodeSnapshotUpload>,
    force_send: bool,
    status: MeshConnectorStatus,
    next_sequence: u64,
    inbound_commands: VecDeque<InboundRemoteCommand>,
    seen_command_ids: HashSet<String>,
    seen_command_order: VecDeque<String>,
    outbound_receipts: VecDeque<(CommandReceiptRequest, u32)>,
}

fn normalized_semantic_snapshot(snapshot: &MeshNodeSnapshotUpload) -> MeshNodeSnapshotUpload {
    let mut normalized = snapshot.clone();
    normalized.sequence = 0;
    normalized.observed_at_unix_ms = 0;
    if let Some(supply) = normalized.supply_profile.as_mut() {
        if let Some(lease) = supply.active_coordination_lease.as_mut() {
            // Remaining seconds tick down continuously; keep semantic diff focused on lease presence/polarity.
            lease.remaining_secs = 0;
        }
    }
    normalized
}

fn monotonic_initial_sequence(min_sequence: u64) -> u64 {
    let wall_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1);
    wall_ms.max(min_sequence).max(1).min(i64::MAX as u64)
}

/// Non-blocking, bounded-coalescing background publisher for v0.4-A Mesh observation.
pub struct BackgroundMeshConnector {
    shared: Arc<(Mutex<ConnectorShared>, Condvar)>,
    shutdown: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl BackgroundMeshConnector {
    /// Spawns one background outbound publisher thread strictly outside `Mutex<AgentCore>`.
    pub fn spawn(
        config: MeshConnectorConfig,
        token_source: Arc<dyn MeshTokenSource>,
    ) -> Result<Self, ReasonCode> {
        Self::spawn_with_initial_sequence(config, token_source, 1)
    }

    /// Spawns one background outbound publisher thread seeded with a monotonic sequence floor
    /// so Agent restarts and live `SetMeshConfig` edits never replay prior sequence numbers.
    pub fn spawn_with_initial_sequence(
        config: MeshConnectorConfig,
        token_source: Arc<dyn MeshTokenSource>,
        min_sequence: u64,
    ) -> Result<Self, ReasonCode> {
        config.validate()?;
        if !config.enabled {
            return Err(static_reason("mesh-connector-disabled"));
        }
        let hub_url = config
            .hub_url
            .clone()
            .ok_or_else(|| static_reason("mesh-hub-url-required"))?;
        let client = MeshHttpClient::new(&hub_url, config.allow_insecure_loopback)
            .map_err(|_| static_reason("mesh-hub-url-invalid"))?;

        let initial_sequence = monotonic_initial_sequence(min_sequence);
        let initial_status = MeshConnectorStatus {
            enabled: true,
            state: MeshConnectorState::Connecting,
            node_id: config.node_id.clone(),
            session_epoch: config.session_epoch,
            last_published_sequence: 0,
            last_published_unix_ms: None,
            last_hub_received_unix_ms: None,
            consecutive_failures: 0,
            reason_code: Some(static_reason("mesh-connector-starting")),
            remote_control_enabled: config.remote_control_enabled,
            last_remote_command_id: None,
            coordination_enabled: config.coordination_enabled,
            active_coordination_lease: None,
        };
        let shared = Arc::new((
            Mutex::new(ConnectorShared {
                pending_snapshot: None,
                last_published_semantic: None,
                force_send: false,
                status: initial_status,
                next_sequence: initial_sequence,
                inbound_commands: VecDeque::new(),
                seen_command_ids: HashSet::new(),
                seen_command_order: VecDeque::new(),
                outbound_receipts: VecDeque::new(),
            }),
            Condvar::new(),
        ));
        let shutdown = Arc::new(AtomicBool::new(false));

        let w_shared = Arc::clone(&shared);
        let w_shutdown = Arc::clone(&shutdown);
        let cred_key = config.credential_key.clone().unwrap_or_default();
        let node_id = config.node_id.clone().unwrap_or_default();
        let remote_control_enabled = config.remote_control_enabled;
        let heartbeat = Duration::from_secs(config.heartbeat_interval_secs);

        let handle = thread::Builder::new()
            .name("runnermesh-mesh-publisher".to_owned())
            .spawn(move || {
                publisher_loop(
                    client,
                    token_source,
                    cred_key,
                    node_id,
                    remote_control_enabled,
                    heartbeat,
                    w_shared,
                    w_shutdown,
                );
            })
            .map_err(|_| static_reason("mesh-publisher-spawn-failed"))?;

        Ok(Self {
            shared,
            shutdown,
            worker: Mutex::new(Some(handle)),
        })
    }

    /// Coalesces the latest sanitized node snapshot into the 1-slot buffer (non-blocking, <1ms).
    /// Only wakes immediate publishing when `urgent` is true or semantic node/policy/runner state
    /// changed since the last published upload; steady-state ticks honor `heartbeat_interval_secs`.
    pub fn submit_snapshot(&self, mut snapshot: MeshNodeSnapshotUpload, urgent: bool) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let semantic_changed = guard
            .last_published_semantic
            .as_ref()
            .map(|prev| prev != &normalized_semantic_snapshot(&snapshot))
            .unwrap_or(true);
        snapshot.sequence = guard.next_sequence;
        guard.pending_snapshot = Some(snapshot);
        if urgent || semantic_changed {
            guard.force_send = true;
            cv.notify_one();
        }
    }

    /// Returns a safe monotonic sequence floor to seed a replacement connector after live reconfigure.
    pub fn next_sequence_floor(&self) -> u64 {
        let guard = self.shared.0.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .next_sequence
            .max(guard.status.last_published_sequence.saturating_add(1))
            .min(i64::MAX as u64)
    }

    /// Triggers an immediate publish attempt on the latest buffered snapshot (non-blocking).
    pub fn notify_publish(&self) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        guard.force_send = true;
        drop(guard);
        cv.notify_one();
    }

    /// Returns current truthful status without blocking on network I/O.
    pub fn status(&self) -> MeshConnectorStatus {
        let guard = self.shared.0.lock().unwrap_or_else(|p| p.into_inner());
        guard.status.clone()
    }

    /// Drains any polled inbound v0.4-B remote commands for `AgentCore` execution (non-blocking, <1ms).
    pub fn take_pending_commands(&self) -> Vec<InboundRemoteCommand> {
        let mut guard = self.shared.0.lock().unwrap_or_else(|p| p.into_inner());
        guard.inbound_commands.drain(..).collect()
    }

    /// Queues one redacted v0.4-B command execution receipt and wakes the background loop immediately.
    pub fn submit_receipt(&self, receipt: CommandReceiptRequest) {
        let (lock, cv) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        guard.status.last_remote_command_id = Some(receipt.command_id.clone());
        if guard.outbound_receipts.len() >= 32 {
            guard.outbound_receipts.pop_front();
        }
        guard.outbound_receipts.push_back((receipt, 0));
        guard.force_send = true;
        drop(guard);
        cv.notify_one();
    }
}

impl Drop for BackgroundMeshConnector {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.shared.1.notify_all();
        // Detach rather than blocking synchronously in join() so slow network I/O never stalls AgentCore/IPC.
        if let Ok(mut guard) = self.worker.lock() {
            let _ = guard.take();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn publisher_loop(
    client: MeshHttpClient,
    token_source: Arc<dyn MeshTokenSource>,
    credential_key: String,
    node_id: String,
    remote_control_enabled: bool,
    heartbeat: Duration,
    shared: Arc<(Mutex<ConnectorShared>, Condvar)>,
    shutdown: Arc<AtomicBool>,
) {
    const MAX_RECEIPT_RETRIES: u32 = 8;
    let mut next_attempt_at = Instant::now();
    let mut next_receipt_attempt_at = Instant::now();
    let mut next_poll_at = Instant::now();
    let mut backoff_secs: u64 = 2;
    let poll_interval = heartbeat.min(Duration::from_secs(10));

    while !shutdown.load(Ordering::Acquire) {
        let (candidate, receipt_to_send, should_poll_only) = {
            let (lock, cv) = &*shared;
            let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if shutdown.load(Ordering::Acquire) {
                    return;
                }
                let now = Instant::now();
                let has_receipt = !guard.outbound_receipts.is_empty();
                if has_receipt && now >= next_receipt_attempt_at {
                    if let Some(entry) = guard.outbound_receipts.pop_front() {
                        break (None, Some(entry), false);
                    }
                }
                let due = now >= next_attempt_at;
                let has_snap = guard.pending_snapshot.is_some();
                if has_snap && (due || (guard.force_send && guard.status.consecutive_failures == 0))
                {
                    guard.force_send = false;
                    let mut snap = guard.pending_snapshot.clone().unwrap();
                    snap.sequence = guard.next_sequence;
                    break (Some(snap), None, false);
                }
                if remote_control_enabled
                    && guard.status.state == MeshConnectorState::Connected
                    && now >= next_poll_at
                {
                    break (None, None, true);
                }
                let mut wait = Duration::from_millis(250);
                if has_receipt && next_receipt_attempt_at > now {
                    wait = wait.min(next_receipt_attempt_at - now);
                }
                if has_snap && next_attempt_at > now {
                    wait = wait.min(next_attempt_at - now);
                }
                if remote_control_enabled
                    && guard.status.state == MeshConnectorState::Connected
                    && next_poll_at > now
                {
                    wait = wait.min(next_poll_at - now);
                }
                let (g, _) = cv
                    .wait_timeout(guard, wait)
                    .unwrap_or_else(|p| p.into_inner());
                guard = g;
            }
        };

        if shutdown.load(Ordering::Acquire) {
            return;
        }

        if let Some((receipt, attempts)) = receipt_to_send {
            let send_res = match token_source.resolve_token(&credential_key) {
                Ok(lease) => client.submit_command_receipt(&lease, &node_id, &receipt),
                Err(err) => Err(err),
            };
            match send_res {
                Ok(_) => {
                    next_receipt_attempt_at = Instant::now();
                }
                Err(MeshClientError::HttpStatus {
                    status: 401 | 403, ..
                }) => {
                    let mut guard = shared.0.lock().unwrap_or_else(|p| p.into_inner());
                    guard.status.state = MeshConnectorState::AuthFailed;
                    guard.status.reason_code = Some(static_reason("mesh-auth-rejected"));
                    // Drop receipt on permanent auth/scope denial rather than spinning.
                }
                Err(
                    MeshClientError::TransportUnavailable(_)
                    | MeshClientError::CredentialUnavailable(_)
                    | MeshClientError::HttpStatus {
                        status: 429 | 500..=599,
                        ..
                    },
                ) => {
                    let next_attempts = attempts.saturating_add(1);
                    let mut guard = shared.0.lock().unwrap_or_else(|p| p.into_inner());
                    guard.status.state = MeshConnectorState::Disconnected;
                    guard.status.reason_code = Some(static_reason("mesh-hub-unreachable"));
                    if next_attempts < MAX_RECEIPT_RETRIES && guard.outbound_receipts.len() < 32 {
                        guard.outbound_receipts.push_front((receipt, next_attempts));
                    }
                    let delay_secs = (1u64 << next_attempts.min(5)).min(30);
                    next_receipt_attempt_at = Instant::now() + Duration::from_secs(delay_secs);
                }
                Err(_) => {
                    // Permanent 4xx (e.g., 400/404/409 already terminal/expired): drop cleanly.
                    next_receipt_attempt_at = Instant::now();
                }
            }
            continue;
        }

        if should_poll_only {
            next_poll_at = Instant::now() + poll_interval;
            if let Ok(lease) = token_source.resolve_token(&credential_key) {
                if let Ok(pending) = client.get_pending_commands(&lease, &node_id) {
                    enqueue_polled_commands(&shared, pending.server_time_unix_ms, pending.commands);
                }
            }
            continue;
        }

        let Some(candidate) = candidate else {
            continue;
        };

        let lease_res = token_source.resolve_token(&credential_key);
        let publish_result = match &lease_res {
            Ok(lease) => client.publish_snapshot(lease, &candidate),
            Err(err) => Err(err.clone()),
        };

        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let mut poll_after_publish = false;
        {
            let (lock, _) = &*shared;
            let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
            match publish_result {
                Ok(accepted) => {
                    guard.next_sequence = accepted.sequence.saturating_add(1).min(i64::MAX as u64);
                    guard.last_published_semantic = Some(normalized_semantic_snapshot(&candidate));
                    guard.status.state = MeshConnectorState::Connected;
                    guard.status.last_published_sequence = accepted.sequence;
                    guard.status.last_published_unix_ms = Some(now_unix);
                    guard.status.last_hub_received_unix_ms = Some(accepted.received_at_unix_ms);
                    guard.status.consecutive_failures = 0;
                    guard.status.reason_code = Some(static_reason("mesh-snapshot-published"));
                    backoff_secs = 2;
                    next_attempt_at = Instant::now() + heartbeat;
                    poll_after_publish = remote_control_enabled;
                }
                Err(MeshClientError::HttpStatus {
                    status: 401 | 403, ..
                }) => {
                    guard.status.state = MeshConnectorState::AuthFailed;
                    guard.status.consecutive_failures =
                        guard.status.consecutive_failures.saturating_add(1);
                    guard.status.reason_code = Some(static_reason("mesh-auth-rejected"));
                    let jitter_ms = (now_unix % 750) + 100;
                    next_attempt_at = Instant::now()
                        + Duration::from_secs(backoff_secs.max(15))
                        + Duration::from_millis(jitter_ms);
                    backoff_secs = (backoff_secs * 2).min(60);
                }
                Err(MeshClientError::HttpStatus {
                    status: 409,
                    ref code,
                }) => {
                    if code == "hub-sequence-replay-or-stale" {
                        guard.next_sequence = guard
                            .next_sequence
                            .max(now_unix)
                            .saturating_add(1_000)
                            .min(i64::MAX as u64);
                        guard.status.state = MeshConnectorState::Disconnected;
                        guard.status.consecutive_failures =
                            guard.status.consecutive_failures.saturating_add(1);
                        guard.status.reason_code = Some(static_reason("mesh-sequence-resyncing"));
                        next_attempt_at = Instant::now() + Duration::from_secs(backoff_secs);
                        backoff_secs = (backoff_secs * 2).min(30);
                    } else {
                        guard.status.state = MeshConnectorState::SessionSuperseded;
                        guard.status.consecutive_failures =
                            guard.status.consecutive_failures.saturating_add(1);
                        guard.status.reason_code = Some(static_reason("mesh-session-superseded"));
                        next_attempt_at = Instant::now() + Duration::from_secs(60);
                    }
                }
                Err(MeshClientError::CredentialUnavailable(_)) => {
                    guard.status.state = MeshConnectorState::AuthFailed;
                    guard.status.consecutive_failures =
                        guard.status.consecutive_failures.saturating_add(1);
                    guard.status.reason_code = Some(static_reason("mesh-credential-unavailable"));
                    next_attempt_at = Instant::now() + Duration::from_secs(30);
                }
                Err(_) => {
                    guard.status.state = MeshConnectorState::Disconnected;
                    guard.status.consecutive_failures =
                        guard.status.consecutive_failures.saturating_add(1);
                    guard.status.reason_code = Some(static_reason("mesh-hub-unreachable"));
                    let jitter_ms = (now_unix % 500) + 50;
                    next_attempt_at = Instant::now()
                        + Duration::from_secs(backoff_secs)
                        + Duration::from_millis(jitter_ms);
                    backoff_secs = (backoff_secs * 2).min(60);
                }
            }
        }

        if poll_after_publish && !shutdown.load(Ordering::Acquire) {
            next_poll_at = Instant::now() + poll_interval;
            if let Ok(lease) = lease_res {
                if let Ok(pending) = client.get_pending_commands(&lease, &node_id) {
                    enqueue_polled_commands(&shared, pending.server_time_unix_ms, pending.commands);
                }
            }
        }
    }
}

fn enqueue_polled_commands(
    shared: &Arc<(Mutex<ConnectorShared>, Condvar)>,
    server_time_unix_ms: u64,
    commands: Vec<MeshRemoteCommandRecord>,
) {
    const MAX_SEEN_COMMAND_IDS: usize = 256;
    if commands.is_empty() {
        return;
    }
    let received_instant = Instant::now();
    let mut guard = shared.0.lock().unwrap_or_else(|p| p.into_inner());
    for cmd in commands {
        if guard.inbound_commands.len() >= MAX_PENDING_COMMANDS_PER_NODE {
            break;
        }
        if guard.seen_command_ids.insert(cmd.command_id.clone()) {
            guard.seen_command_order.push_back(cmd.command_id.clone());
            while guard.seen_command_order.len() > MAX_SEEN_COMMAND_IDS {
                if let Some(evicted) = guard.seen_command_order.pop_front() {
                    guard.seen_command_ids.remove(&evicted);
                }
            }
            let remaining_ms = cmd.expires_at_unix_ms.saturating_sub(server_time_unix_ms);
            let deadline = received_instant + Duration::from_millis(remaining_ms);
            guard.inbound_commands.push_back(InboundRemoteCommand {
                record: cmd,
                deadline,
            });
        }
    }
}

fn static_reason(code: &'static str) -> ReasonCode {
    ReasonCode::new(code).expect("static mesh reason code must be valid")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_mesh_config_is_disabled_and_validates_tls_and_secret_hygiene() {
        let def = MeshConnectorConfig::default();
        assert!(!def.enabled);
        assert!(!def.allow_insecure_loopback);
        assert!(def.validate().is_ok());

        // Off-loopback http:// MUST be rejected even if allow_insecure_loopback is true.
        let bad_tls = MeshConnectorConfig {
            enabled: true,
            hub_url: Some("http://hub.internal.example:8787".to_owned()),
            node_id: Some("node-1234abcd5678ef90".to_owned()),
            credential_key: Some("runnermesh-mesh-node".to_owned()),
            session_epoch: 1,
            allow_insecure_loopback: true,
            ..MeshConnectorConfig::default()
        };
        assert_eq!(
            bad_tls.validate().unwrap_err().as_str(),
            "mesh-hub-tls-required"
        );

        // Raw secret in credential_key MUST be rejected.
        let raw_tok = MeshConnectorConfig {
            enabled: true,
            hub_url: Some("https://hub.internal.example:8443".to_owned()),
            node_id: Some("node-1234abcd5678ef90".to_owned()),
            credential_key: Some(format!("rmn_{}", "a".repeat(64))),
            session_epoch: 1,
            ..MeshConnectorConfig::default()
        };
        assert_eq!(
            raw_tok.validate().unwrap_err().as_str(),
            "mesh-credential-key-invalid"
        );
    }
}
