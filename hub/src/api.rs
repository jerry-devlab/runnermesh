//! Pure headless HTTP JSON router for `runnermesh-hub` (v0.4-A / v0.4-B).
//!
//! Security boundaries:
//! - Minimal non-identifying `GET /api/v1/health` only; all other routes require `Authorization: Bearer`.
//! - Rejects query-string credential attempts (`?token=`, `?access_token=`, etc.).
//! - Strict 128 KiB body limit (`MAX_SNAPSHOT_PAYLOAD_BYTES`) and bounded per-principal rate limiter.
//! - Zero HTML routes, zero browser assets; bounded opt-in remote commands require `manager-control` scope + node consent.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Instant,
};

use axum::{
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use runnermesh_protocol::{
    CommandReceiptRequest, CreateRemoteCommandRequest, EvaluateCoordinationRequest,
    HubHealthResponse, HubVersionResponse, MeshNodeSnapshotUpload, NodeRegisterRequest,
    UpdateCoordinationPolicyRequest, MAX_COMMANDS_HISTORY_LIMIT, MAX_COORDINATION_DECISIONS_LIMIT,
    MAX_HISTORY_LIMIT, MAX_NODES_PAGE_LIMIT, MAX_SNAPSHOT_PAYLOAD_BYTES,
    MESH_PROTOCOL_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};

use crate::{
    db::{now_unix_ms, HubStore, HubStoreError},
    webhook::WebhookDispatcher,
    HUB_COMMIT, HUB_VERSION,
};

const MAX_RATE_BUCKETS: usize = 1024;

#[derive(Clone, Debug)]
struct RateBucket {
    tokens: f64,
    last_refill: Instant,
}

/// Bounded in-memory token bucket rate limiter keyed by hashed token prefix or route class.
pub struct RateLimiter {
    capacity: f64,
    refill_per_sec: f64,
    buckets: Mutex<HashMap<String, RateBucket>>,
}

impl RateLimiter {
    pub fn new(capacity: u32, refill_per_sec: f64) -> Self {
        Self {
            capacity: f64::from(capacity.max(1)),
            refill_per_sec: refill_per_sec.max(0.1),
            buckets: Mutex::new(HashMap::new()),
        }
    }

    pub fn allow(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut map = self.buckets.lock().unwrap_or_else(|p| p.into_inner());
        if map.len() >= MAX_RATE_BUCKETS && !map.contains_key(key) {
            // Evict oldest-refilled half to guarantee bounded memory under key churn.
            let mut entries: Vec<(String, Instant)> = map
                .iter()
                .map(|(k, v)| (k.clone(), v.last_refill))
                .collect();
            entries.sort_by_key(|(_, ts)| *ts);
            for (old_k, _) in entries.into_iter().take(MAX_RATE_BUCKETS / 2) {
                map.remove(&old_k);
            }
        }
        let bucket = map.entry(key.to_owned()).or_insert(RateBucket {
            tokens: self.capacity,
            last_refill: now,
        });
        let elapsed = now
            .saturating_duration_since(bucket.last_refill)
            .as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.refill_per_sec).min(self.capacity);
        bucket.last_refill = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

pub struct HubAppState {
    pub store: Arc<HubStore>,
    pub webhook: Arc<WebhookDispatcher>,
    pub rate_limiter: RateLimiter,
    pub clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    pub started_at_unix_ms: u64,
}

impl HubAppState {
    pub fn new(store: Arc<HubStore>) -> Arc<Self> {
        Self::with_webhook(store, Arc::new(WebhookDispatcher::disabled()))
    }

    pub fn with_webhook(store: Arc<HubStore>, webhook: Arc<WebhookDispatcher>) -> Arc<Self> {
        let started_at_unix_ms = now_unix_ms();
        Arc::new(Self {
            store,
            webhook,
            rate_limiter: RateLimiter::new(60, 4.0),
            clock: Arc::new(now_unix_ms),
            started_at_unix_ms,
        })
    }

    pub fn with_clock(
        store: Arc<HubStore>,
        clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    ) -> Arc<Self> {
        let started_at_unix_ms = (clock)();
        Arc::new(Self {
            store,
            webhook: Arc::new(WebhookDispatcher::disabled()),
            rate_limiter: RateLimiter::new(120, 20.0),
            clock,
            started_at_unix_ms,
        })
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
}

struct ApiError {
    status: StatusCode,
    code: &'static str,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(ErrorBody { error: self.code })).into_response()
    }
}

impl From<HubStoreError> for ApiError {
    fn from(value: HubStoreError) -> Self {
        match value {
            HubStoreError::BadRequest(code) => Self {
                status: StatusCode::BAD_REQUEST,
                code,
            },
            HubStoreError::Unauthorized(code) => Self {
                status: StatusCode::UNAUTHORIZED,
                code,
            },
            HubStoreError::Forbidden(code) => Self {
                status: StatusCode::FORBIDDEN,
                code,
            },
            HubStoreError::NotFound(code) => Self {
                status: StatusCode::NOT_FOUND,
                code,
            },
            HubStoreError::Conflict(code) => Self {
                status: StatusCode::CONFLICT,
                code,
            },
            HubStoreError::Internal(_) => Self {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                code: "hub-internal-error",
            },
        }
    }
}

pub fn build_router(state: Arc<HubAppState>) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/version", get(version))
        .route("/api/v1/nodes/register", post(register_node))
        .route("/api/v1/nodes/{id}/snapshot", post(post_snapshot))
        .route("/api/v1/nodes", get(list_nodes))
        .route("/api/v1/nodes/{id}", get(get_node))
        .route("/api/v1/nodes/{id}/history", get(get_node_history))
        .route(
            "/api/v1/nodes/{id}/commands",
            get(list_node_commands).post(create_remote_command),
        )
        .route(
            "/api/v1/nodes/{id}/commands/pending",
            get(get_pending_commands),
        )
        .route("/api/v1/nodes/{id}/receipts", post(post_command_receipt))
        .route("/api/v1/coordination/status", get(get_coordination_status))
        .route("/api/v1/coordination/policy", put(put_coordination_policy))
        .route(
            "/api/v1/coordination/evaluate",
            post(post_evaluate_coordination),
        )
        .route(
            "/api/v1/coordination/demand-signal",
            post(post_demand_signal),
        )
        .route("/api/v1/metrics", get(get_metrics))
        .route("/api/v1/insights", get(get_insights))
        .route("/api/v1/alerts/status", get(get_alerts_status))
        .route("/api/v1/alerts/test", post(post_alerts_test))
        .layer(DefaultBodyLimit::max(MAX_SNAPSHOT_PAYLOAD_BYTES))
        .with_state(state)
}

fn looks_like_secret_value(val: &str) -> bool {
    let trimmed = val.trim();
    [
        "rmb_",
        "rmn_",
        "rmv_",
        "rmm_",
        "ghp_",
        "github_pat_",
        "gho_",
        "ghs_",
        "ghu_",
    ]
    .iter()
    .any(|prefix| trimmed.starts_with(prefix))
}

fn reject_query_secrets(query: &HashMap<String, String>) -> Result<(), ApiError> {
    for (k, v) in query {
        let lower = k.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "token" | "access_token" | "auth" | "bearer" | "key" | "secret"
        ) || looks_like_secret_value(v)
        {
            return Err(ApiError {
                status: StatusCode::BAD_REQUEST,
                code: "hub-query-string-credentials-forbidden",
            });
        }
    }
    Ok(())
}

fn extract_bearer(headers: &HeaderMap) -> Result<&str, ApiError> {
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or(ApiError {
            status: StatusCode::UNAUTHORIZED,
            code: "hub-authorization-required",
        })?;
    let token = raw.strip_prefix("Bearer ").map(str::trim).ok_or(ApiError {
        status: StatusCode::UNAUTHORIZED,
        code: "hub-bearer-scheme-required",
    })?;
    if token.is_empty() {
        return Err(ApiError {
            status: StatusCode::UNAUTHORIZED,
            code: "hub-authorization-required",
        });
    }
    Ok(token)
}

fn check_rate(state: &HubAppState, bucket_key: &str) -> Result<(), ApiError> {
    if state.rate_limiter.allow(bucket_key) {
        Ok(())
    } else {
        Err(ApiError {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "hub-rate-limit-exceeded",
        })
    }
}

fn authenticate_with_rate_limit(
    state: &HubAppState,
    token: &str,
    now: u64,
) -> Result<crate::db::AuthenticatedPrincipal, ApiError> {
    // Rate-limit per hashed token prefix BEFORE hitting SQLite so floods of fake or
    // repeated tokens cannot saturate the global SQLite mutex.
    let pre_key = {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(token.as_bytes());
        format!(
            "pre:{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            digest[0], digest[1], digest[2], digest[3], digest[4], digest[5]
        )
    };
    check_rate(state, &pre_key)?;
    match state.store.authenticate(token, now) {
        Ok(principal) => {
            check_rate(state, &principal.token_id)?;
            Ok(principal)
        }
        Err(err) => {
            check_rate(state, "unauth-failures")?;
            Err(ApiError::from(err))
        }
    }
}

/// Minimal non-identifying health probe.
async fn health() -> Json<HubHealthResponse> {
    Json(HubHealthResponse {
        status: "ok".to_owned(),
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
    })
}

/// Authenticated Hub build/protocol version endpoint.
async fn version(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
) -> Result<Json<HubVersionResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let _principal = authenticate_with_rate_limit(&state, token, now)?;
    Ok(Json(HubVersionResponse {
        version: HUB_VERSION.to_owned(),
        commit: HUB_COMMIT.to_owned(),
        protocol_schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
    }))
}

/// Single-node authorized enrollment using a one-time expiring bootstrap credential.
async fn register_node(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Json(req): Json<NodeRegisterRequest>,
) -> Result<Json<runnermesh_protocol::NodeRegisterResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    check_rate(&state, "register-endpoint")?;
    let bootstrap_token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let resp = state.store.register_node(bootstrap_token, &req, now)?;
    Ok(Json(resp))
}

/// Authenticated node-write snapshot ingestion.
async fn post_snapshot(
    State(state): State<Arc<HubAppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Json(snapshot): Json<MeshNodeSnapshotUpload>,
) -> Result<Json<runnermesh_protocol::SnapshotAcceptedResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let resp = state
        .store
        .ingest_snapshot(&principal, &id, &snapshot, now)?;
    Ok(Json(resp))
}

#[derive(Deserialize)]
struct ListNodesQuery {
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn list_nodes(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Query(q): Query<ListNodesQuery>,
) -> Result<Json<runnermesh_protocol::MeshNodesListResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let limit = q.limit.unwrap_or(100).min(MAX_NODES_PAGE_LIMIT);
    let offset = q.offset.unwrap_or(0);
    let resp = state.store.list_nodes(&principal, limit, offset, now)?;
    Ok(Json(resp))
}

async fn get_node(
    State(state): State<Arc<HubAppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
) -> Result<Json<runnermesh_protocol::MeshNodeView>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let resp = state.store.get_node(&principal, &id, now)?;
    Ok(Json(resp))
}

#[derive(Deserialize)]
struct HistoryQuery {
    limit: Option<usize>,
    since_ms: Option<u64>,
}

async fn get_node_history(
    State(state): State<Arc<HubAppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Query(q): Query<HistoryQuery>,
) -> Result<Json<runnermesh_protocol::MeshNodeHistoryResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let limit = q.limit.unwrap_or(100).min(MAX_HISTORY_LIMIT);
    let resp = state
        .store
        .get_node_history(&principal, &id, limit, q.since_ms, now)?;
    Ok(Json(resp))
}

#[derive(Deserialize)]
struct CommandsQuery {
    limit: Option<usize>,
}

/// Issues a bounded, typed v0.4-B remote management command (`manager-control` scope ONLY).
async fn create_remote_command(
    State(state): State<Arc<HubAppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Json(req): Json<CreateRemoteCommandRequest>,
) -> Result<Json<runnermesh_protocol::MeshRemoteCommandRecord>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let rec = state
        .store
        .create_remote_command(&principal, &id, &req, now)?;
    Ok(Json(rec))
}

/// Lists recent remote commands and redacted receipts for one node (`viewer-read` or `manager-control`).
async fn list_node_commands(
    State(state): State<Arc<HubAppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Query(q): Query<CommandsQuery>,
) -> Result<Json<runnermesh_protocol::NodeCommandsListResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let limit = q.limit.unwrap_or(50).min(MAX_COMMANDS_HISTORY_LIMIT);
    let resp = state
        .store
        .list_node_commands(&principal, &id, limit, now)?;
    Ok(Json(resp))
}

/// Polls active non-expired `PENDING` commands for the bound node (`node-write` for `{id}` ONLY).
async fn get_pending_commands(
    State(state): State<Arc<HubAppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
) -> Result<Json<runnermesh_protocol::PendingCommandsResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let resp = state.store.get_pending_commands(&principal, &id, now)?;
    Ok(Json(resp))
}

/// Submits a redacted execution receipt for a command targeting `{id}` (`node-write` for `{id}` ONLY).
async fn post_command_receipt(
    State(state): State<Arc<HubAppState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Json(receipt): Json<CommandReceiptRequest>,
) -> Result<Json<runnermesh_protocol::MeshRemoteCommandRecord>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let rec = state
        .store
        .submit_command_receipt(&principal, &id, &receipt, now)?;
    if matches!(
        rec.status,
        runnermesh_protocol::MeshCommandStatus::Failed
            | runnermesh_protocol::MeshCommandStatus::Rejected
    ) {
        state.webhook.notify_command_failed(now);
    }
    Ok(Json(rec))
}

#[derive(Deserialize)]
struct CoordinationStatusQuery {
    limit: Option<usize>,
}

/// Returns current v0.5 coordination policy, live dry-run evaluation, and recent redacted decisions.
async fn get_coordination_status(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Query(q): Query<CoordinationStatusQuery>,
) -> Result<Json<runnermesh_protocol::CoordinationStatusResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let limit = q.limit.unwrap_or(20).min(MAX_COORDINATION_DECISIONS_LIMIT);
    let resp = state
        .store
        .get_coordination_status(&principal, limit, now)?;
    Ok(Json(resp))
}

/// Updates persisted fleet-wide v0.5 coordination policy (`manager-control` scope ONLY).
async fn put_coordination_policy(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Json(req): Json<UpdateCoordinationPolicyRequest>,
) -> Result<Json<runnermesh_protocol::CoordinationPolicy>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    req.validate().map_err(HubStoreError::BadRequest)?;
    let saved = state
        .store
        .update_coordination_policy(&principal, &req.policy, now)?;
    Ok(Json(saved))
}

/// Evaluates v0.5 coordination (`dry_run: true` simulates without writes; `dry_run: false` reconciles if enabled).
async fn post_evaluate_coordination(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Json(req): Json<EvaluateCoordinationRequest>,
) -> Result<Json<runnermesh_protocol::EvaluateCoordinationResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    req.validate().map_err(HubStoreError::BadRequest)?;
    let resp = state
        .store
        .evaluate_coordination(&principal, req.dry_run, now)?;
    Ok(Json(resp))
}

/// Accepts a bounded, redacted queue-depth demand hint (`manager-control` scope ONLY).
async fn post_demand_signal(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
    Json(req): Json<runnermesh_protocol::DemandSignalRequest>,
) -> Result<Json<runnermesh_protocol::DemandSignalResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    req.validate().map_err(HubStoreError::BadRequest)?;
    let resp = state.store.record_demand_signal(&principal, &req, now)?;
    Ok(Json(resp))
}

/// Authenticated redacted Prometheus exposition (`viewer-read` or `manager-control` ONLY).
/// Exports strictly sanitized operational gauges/counters with ZERO hostnames, node IDs,
/// aliases, paths, repo scopes, tokens, or numeric GitHub runner IDs.
async fn get_metrics(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let snap = state.store.collect_metrics_snapshot(&principal, now)?;
    let uptime_seconds = now.saturating_sub(state.started_at_unix_ms) / 1_000;

    let mut out = String::with_capacity(1024);
    out.push_str("# HELP runnermesh_hub_nodes_total Registered nodes grouped by presence and sanitized environment.\n");
    out.push_str("# TYPE runnermesh_hub_nodes_total gauge\n");
    for ((presence, env), count) in &snap.nodes_by_presence_env {
        out.push_str(&format!(
            "runnermesh_hub_nodes_total{{presence=\"{presence}\",environment=\"{env}\"}} {count}\n"
        ));
    }
    out.push_str("# HELP runnermesh_hub_runners_total Fresh online runners grouped by sanitized admission state.\n");
    out.push_str("# TYPE runnermesh_hub_runners_total gauge\n");
    out.push_str(&format!(
        "runnermesh_hub_runners_total{{state=\"admitted_idle\"}} {}\n",
        snap.runners_admitted_idle
    ));
    out.push_str(&format!(
        "runnermesh_hub_runners_total{{state=\"busy\"}} {}\n",
        snap.runners_busy
    ));
    out.push_str(&format!(
        "runnermesh_hub_runners_total{{state=\"unknown\"}} {}\n",
        snap.runners_unknown
    ));
    out.push_str("# HELP runnermesh_hub_coordination_warm_gap Current deficit (+) or surplus (-) vs effective warm target.\n");
    out.push_str("# TYPE runnermesh_hub_coordination_warm_gap gauge\n");
    out.push_str(&format!(
        "runnermesh_hub_coordination_warm_gap {}\n",
        snap.coordination_warm_gap
    ));
    out.push_str("# HELP runnermesh_hub_coordination_commands_emitted_total Total coordination hints emitted across recorded decisions.\n");
    out.push_str("# TYPE runnermesh_hub_coordination_commands_emitted_total counter\n");
    out.push_str(&format!(
        "runnermesh_hub_coordination_commands_emitted_total {}\n",
        snap.coordination_commands_emitted_total
    ));
    out.push_str("# HELP runnermesh_hub_coordination_rate_limited_total Total coordination evaluations constrained by hourly rate limit.\n");
    out.push_str("# TYPE runnermesh_hub_coordination_rate_limited_total counter\n");
    out.push_str(&format!(
        "runnermesh_hub_coordination_rate_limited_total {}\n",
        snap.coordination_rate_limited_total
    ));
    out.push_str(
        "# HELP runnermesh_hub_sqlite_schema_version Current SQLite schema migration version.\n",
    );
    out.push_str("# TYPE runnermesh_hub_sqlite_schema_version gauge\n");
    out.push_str(&format!(
        "runnermesh_hub_sqlite_schema_version {}\n",
        snap.sqlite_schema_version
    ));
    out.push_str(
        "# HELP runnermesh_hub_db_history_rows Retained snapshot history rows in Hub SQLite.\n",
    );
    out.push_str("# TYPE runnermesh_hub_db_history_rows gauge\n");
    out.push_str(&format!(
        "runnermesh_hub_db_history_rows {}\n",
        snap.db_history_rows
    ));
    out.push_str("# HELP runnermesh_hub_uptime_seconds Hub server uptime in seconds.\n");
    out.push_str("# TYPE runnermesh_hub_uptime_seconds counter\n");
    out.push_str(&format!("runnermesh_hub_uptime_seconds {uptime_seconds}\n"));

    let resp = (
        StatusCode::OK,
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        out,
    )
        .into_response();
    Ok(resp)
}

/// Authenticated redacted 24h & 7d fleet capacity insights (`viewer-read` or `manager-control`).
async fn get_insights(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
) -> Result<Json<runnermesh_protocol::FleetInsightsResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    let insights = state.store.collect_fleet_insights(&principal, now)?;
    Ok(Json(insights))
}

/// Authenticated redacted webhook alert status (`viewer-read` or `manager-control`).
async fn get_alerts_status(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
) -> Result<Json<runnermesh_protocol::HubAlertStatusResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    if !principal.scope.can_read_fleet() {
        return Err(ApiError {
            status: StatusCode::FORBIDDEN,
            code: "hub-viewer-read-scope-required",
        });
    }
    Ok(Json(state.webhook.status()))
}

/// Explicit manager-triggered redacted webhook test alert (`manager-control` scope ONLY).
async fn post_alerts_test(
    State(state): State<Arc<HubAppState>>,
    headers: HeaderMap,
    Query(raw_q): Query<HashMap<String, String>>,
) -> Result<Json<runnermesh_protocol::HubAlertStatusResponse>, ApiError> {
    reject_query_secrets(&raw_q)?;
    let token = extract_bearer(&headers)?;
    let now = (state.clock)();
    let principal = authenticate_with_rate_limit(&state, token, now)?;
    if principal.scope != crate::db::CredentialScope::ManagerControl {
        return Err(ApiError {
            status: StatusCode::FORBIDDEN,
            code: "hub-manager-control-scope-required",
        });
    }
    let (online, stale, offline, warm_gap) = state.store.collect_alert_counters(now)?;
    let status = state
        .webhook
        .send_test_alert(online, stale, offline, warm_gap, now)
        .await
        .map_err(|code| ApiError {
            status: StatusCode::CONFLICT,
            code,
        })?;
    Ok(Json(status))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use axum::{
        body::Body,
        http::{Method, Request, StatusCode},
    };
    use http_body_util::BodyExt;
    use runnermesh_protocol::{
        derive_opaque_runner_key, opaque_sha256_prefix, MeshActivitySummary, MeshHealthState,
        MeshHostSummary, MeshNodesListResponse, MeshPolicySummary, MeshPresenceState,
        MeshResourceCapabilitiesSummary, MeshRunnerReachability, MeshRunnerSummary,
        NodeRegisterResponse, MESH_PROTOCOL_SCHEMA_VERSION,
    };
    use tower::ServiceExt;

    use super::*;
    use crate::db::HubPolicyBounds;

    fn temp_hub_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rm-hub-test-{label}-{}-{}",
            std::process::id(),
            now_unix_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_snapshot(
        node_id: &str,
        epoch: u64,
        seq: u64,
        scope_tag: &str,
        numeric_id: u64,
    ) -> MeshNodeSnapshotUpload {
        let fp = opaque_sha256_prefix("scope", &[scope_tag], 32);
        MeshNodeSnapshotUpload {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: node_id.to_owned(),
            display_alias: Some(format!("alias-{node_id}")),
            session_epoch: epoch,
            sequence: seq,
            agent_version: "0.4.0-rc.1".to_owned(),
            agent_commit: "a".repeat(40),
            observed_at_unix_ms: 1_700_000_000_000,
            health: MeshHealthState::Healthy,
            health_reason_code: None,
            host: MeshHostSummary {
                os: "windows".to_owned(),
                arch: "x86_64".to_owned(),
                logical_cpu_count: 8,
                windows_build: Some(29728),
                cpu_utilization_percent: Some(15),
                memory_total_mib: Some(32768),
                memory_available_mib: Some(16384),
                ..MeshHostSummary::default()
            },
            activity: MeshActivitySummary {
                engine_mode: "enhanced-auto".to_owned(),
                effective_activity: "IDLE".to_owned(),
                power_context: "AC".to_owned(),
                battery_percent: Some(100),
                session_context: "UNLOCKED".to_owned(),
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
                reason_code: "auto-verified-idle".to_owned(),
                policy_revision: 1,
                remote_control_enabled: false,
            },
            resource_capabilities: MeshResourceCapabilitiesSummary::default(),
            runners: vec![MeshRunnerSummary {
                runner_key: derive_opaque_runner_key(node_id, &fp, numeric_id, "local-1"),
                backend_kind: "user-session".to_owned(),
                desired_enabled: true,
                managed_admission: true,
                reachability: MeshRunnerReachability::Listening,
                worker_busy: Some(false),
                admission_sync_state: "APPLIED".to_owned(),
                selector_present: Some(true),
                resource_target_profile: Some("idle".to_owned()),
                resource_effective_state: Some("UNRESTRICTED".to_owned()),
                effective_cpu_max_percent: None,
                memory_working_set_mib: Some(64),
                reason_code: None,
            }],
            supply_profile: None,
        }
    }

    async fn send_json(
        app: &Router,
        method: Method,
        uri: &str,
        bearer: Option<&str>,
        body: Option<String>,
    ) -> (StatusCode, String) {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(tok) = bearer {
            builder = builder.header("authorization", format!("Bearer {tok}"));
        }
        let req = if let Some(b) = body {
            builder
                .header("content-type", "application/json")
                .body(Body::from(b))
                .unwrap()
        } else {
            builder.body(Body::empty()).unwrap()
        };
        let resp = app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn full_negative_auth_matrix_replay_stale_and_restart_recovery() {
        let dir = temp_hub_dir("auth-matrix");
        let clock_ms = Arc::new(AtomicU64::new(1_700_000_000_000));
        let clock_fn = {
            let c = Arc::clone(&clock_ms);
            Arc::new(move || c.load(Ordering::SeqCst))
        };

        let store = Arc::new(HubStore::open(&dir, HubPolicyBounds::default()).unwrap());
        let state = HubAppState::with_clock(Arc::clone(&store), clock_fn.clone());
        let app = build_router(state);

        // 1. Health is minimal and non-identifying without auth.
        let (st, body) = send_json(&app, Method::GET, "/api/v1/health", None, None).await;
        assert_eq!(st, StatusCode::OK);
        assert!(body.contains("\"status\":\"ok\""));
        assert!(!body.contains("node-"));

        // 2. Unauthenticated access to /api/v1/nodes and /api/v1/version MUST be 401.
        let (st, _) = send_json(&app, Method::GET, "/api/v1/nodes", None, None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        let (st, _) = send_json(&app, Method::GET, "/api/v1/version", None, None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        // 3. Provision bootstrap tokens for node-alpha & node-beta + viewer token.
        let now = clock_ms.load(Ordering::SeqCst);
        let boot_a = store
            .provision_node_bootstrap("node-alpha-0001", Some("ws-a".to_owned()), 300, now)
            .unwrap();
        let boot_b = store
            .provision_node_bootstrap("node-beta-0002", Some("ws-b".to_owned()), 300, now)
            .unwrap();
        let viewer = store
            .provision_viewer("operator-viewer", Some(3600), now)
            .unwrap();

        // 4. Query-string credentials MUST be rejected (400).
        let (st, _) = send_json(
            &app,
            Method::GET,
            &format!("/api/v1/nodes?token={}", viewer.viewer_token),
            Some(&viewer.viewer_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // 5. Cross-node bootstrap takeover attempt MUST be 403.
        let wrong_reg = NodeRegisterRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: "node-beta-0002".to_owned(),
            display_alias: None,
            agent_version: "0.4.0-rc.1".to_owned(),
        };
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/register",
            Some(&boot_a.bootstrap_token),
            Some(serde_json::to_string(&wrong_reg).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // 6. Valid node-alpha & node-beta registration succeeds; replaying boot_a fails (409).
        let reg_a = NodeRegisterRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: "node-alpha-0001".to_owned(),
            display_alias: Some("ws-alpha".to_owned()),
            agent_version: "0.4.0-rc.1".to_owned(),
        };
        let (st, body) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/register",
            Some(&boot_a.bootstrap_token),
            Some(serde_json::to_string(&reg_a).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let reg_a_resp: NodeRegisterResponse = serde_json::from_str(&body).unwrap();
        assert_eq!(reg_a_resp.session_epoch, 1);

        // Bootstrap replay rejected!
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/register",
            Some(&boot_a.bootstrap_token),
            Some(serde_json::to_string(&reg_a).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        let reg_b = NodeRegisterRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: "node-beta-0002".to_owned(),
            display_alias: Some("ws-beta".to_owned()),
            agent_version: "0.4.0-rc.1".to_owned(),
        };
        let (st, body) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/register",
            Some(&boot_b.bootstrap_token),
            Some(serde_json::to_string(&reg_b).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let reg_b_resp: NodeRegisterResponse = serde_json::from_str(&body).unwrap();

        // 7. Authorization isolation:
        //    - node-alpha CANNOT read /api/v1/nodes (403)
        //    - node-alpha CANNOT write /api/v1/nodes/node-beta-0002/snapshot (403)
        //    - viewer CANNOT write /api/v1/nodes/node-alpha-0001/snapshot (403)
        let (st, _) = send_json(
            &app,
            Method::GET,
            "/api/v1/nodes",
            Some(&reg_a_resp.node_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let snap_b = sample_snapshot("node-beta-0002", 1, 1, "scope-b", 2);
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-beta-0002/snapshot",
            Some(&reg_a_resp.node_token),
            Some(serde_json::to_string(&snap_b).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let snap_a1 = sample_snapshot("node-alpha-0001", 1, 1, "scope-a", 2);
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&viewer.viewer_token),
            Some(serde_json::to_string(&snap_a1).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // 8. Oversized payload (>128 KiB) rejected (413) & unsupported schema version rejected (400).
        let huge = "x".repeat(MAX_SNAPSHOT_PAYLOAD_BYTES + 1024);
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&reg_a_resp.node_token),
            Some(huge),
        )
        .await;
        assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

        let mut bad_schema = snap_a1.clone();
        bad_schema.schema_version = 99;
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&reg_a_resp.node_token),
            Some(serde_json::to_string(&bad_schema).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        // 9. Valid snapshots for node-alpha & node-beta (same numeric runner_id=2, distinct opaque keys!).
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&reg_a_resp.node_token),
            Some(serde_json::to_string(&snap_a1).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-beta-0002/snapshot",
            Some(&reg_b_resp.node_token),
            Some(serde_json::to_string(&snap_b).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // Replay of sequence 1 MUST fail (409).
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&reg_a_resp.node_token),
            Some(serde_json::to_string(&snap_a1).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // 10. Advance Hub clock 100s -> node-beta becomes STALE (>90s) while node-alpha refreshes (seq 2 -> ONLINE).
        clock_ms.fetch_add(100_000, Ordering::SeqCst);
        let snap_a2 = sample_snapshot("node-alpha-0001", 1, 2, "scope-a", 2);
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&reg_a_resp.node_token),
            Some(serde_json::to_string(&snap_a2).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let (st, body) = send_json(
            &app,
            Method::GET,
            "/api/v1/nodes",
            Some(&viewer.viewer_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let list: MeshNodesListResponse = serde_json::from_str(&body).unwrap();
        assert_eq!(list.summary.total_nodes, 2);
        assert_eq!(list.summary.online_nodes, 1);
        assert_eq!(list.summary.stale_nodes, 1);
        assert_eq!(list.summary.fresh_admitted_idle_runners, 1);
        let a_view = list
            .nodes
            .iter()
            .find(|n| n.node_id == "node-alpha-0001")
            .unwrap();
        let b_view = list
            .nodes
            .iter()
            .find(|n| n.node_id == "node-beta-0002")
            .unwrap();
        assert_eq!(a_view.presence, MeshPresenceState::Online);
        assert_eq!(b_view.presence, MeshPresenceState::Stale);
        assert_ne!(
            a_view.latest_snapshot.as_ref().unwrap().runners[0].runner_key,
            b_view.latest_snapshot.as_ref().unwrap().runners[0].runner_key
        );

        // 11. Revoke node-beta -> its token immediately receives 401.
        assert!(store
            .revoke_node("node-beta-0002", clock_ms.load(Ordering::SeqCst))
            .unwrap());
        let snap_b2 = sample_snapshot("node-beta-0002", 1, 2, "scope-b", 2);
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-beta-0002/snapshot",
            Some(&reg_b_resp.node_token),
            Some(serde_json::to_string(&snap_b2).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        // 12. Simulate Hub restart (drop store & reopen same SQLite file) -> state & doctor intact!
        drop(app);
        drop(store);
        let reopened = Arc::new(HubStore::open(&dir, HubPolicyBounds::default()).unwrap());
        let doc = reopened.doctor().unwrap();
        assert!(doc.ok);
        assert_eq!(doc.registered_nodes, 2);
        assert!(doc.history_rows >= 2);
        let reopened_app = build_router(HubAppState::with_clock(reopened, clock_fn));
        let (st, body) = send_json(
            &reopened_app,
            Method::GET,
            "/api/v1/nodes/node-alpha-0001/history?limit=10",
            Some(&viewer.viewer_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(body.contains("node-alpha-0001"));

        // 13. M2/B2: case-insensitive query secrets, secret-shaped values, and i64::MAX+1 sequence rejected.
        let (st, _) = send_json(
            &reopened_app,
            Method::GET,
            &format!("/api/v1/nodes?TOKEN={}", viewer.viewer_token),
            Some(&viewer.viewer_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let (st, _) = send_json(
            &reopened_app,
            Method::GET,
            &format!("/api/v1/nodes?foo={}", viewer.viewer_token),
            Some(&viewer.viewer_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let wrap_snap = sample_snapshot("node-alpha-0001", 1, (i64::MAX as u64) + 1, "scope-a", 2);
        let (st, _) = send_json(
            &reopened_app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&reg_a_resp.node_token),
            Some(serde_json::to_string(&wrap_snap).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn v04b_remote_commands_enforce_scope_consent_expiry_idempotency_and_receipts() {
        use runnermesh_protocol::{
            MeshCommandStatus, MeshRemoteCommandKind, MeshRemoteCommandRecord,
            NodeCommandsListResponse, PendingCommandsResponse,
        };

        let dir = temp_hub_dir("v04b-commands");
        let clock_ms = Arc::new(AtomicU64::new(1_700_000_000_000));
        let clock_fn = {
            let c = Arc::clone(&clock_ms);
            Arc::new(move || c.load(Ordering::SeqCst))
        };

        let store = Arc::new(HubStore::open(&dir, HubPolicyBounds::default()).unwrap());
        let app = build_router(HubAppState::with_clock(Arc::clone(&store), clock_fn));

        let now = clock_ms.load(Ordering::SeqCst);
        let boot_a = store
            .provision_node_bootstrap("node-alpha-0001", Some("ws-a".to_owned()), 300, now)
            .unwrap();
        let boot_b = store
            .provision_node_bootstrap("node-beta-0002", Some("ws-b".to_owned()), 300, now)
            .unwrap();
        let viewer = store
            .provision_viewer("readonly-viewer", None, now)
            .unwrap();
        let manager = store
            .provision_manager("operator-manager", None, now)
            .unwrap();

        let (_, body_a) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/register",
            Some(&boot_a.bootstrap_token),
            Some(
                serde_json::to_string(&NodeRegisterRequest {
                    schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                    node_id: "node-alpha-0001".to_owned(),
                    display_alias: Some("ws-a".to_owned()),
                    agent_version: "0.4.0-rc.3".to_owned(),
                })
                .unwrap(),
            ),
        )
        .await;
        let reg_a: NodeRegisterResponse = serde_json::from_str(&body_a).unwrap();

        let (_, body_b) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/register",
            Some(&boot_b.bootstrap_token),
            Some(
                serde_json::to_string(&NodeRegisterRequest {
                    schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
                    node_id: "node-beta-0002".to_owned(),
                    display_alias: Some("ws-b".to_owned()),
                    agent_version: "0.4.0-rc.3".to_owned(),
                })
                .unwrap(),
            ),
        )
        .await;
        let reg_b: NodeRegisterResponse = serde_json::from_str(&body_b).unwrap();

        let snap_no_consent = sample_snapshot("node-alpha-0001", 1, 1, "scope-a", 1);
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&reg_a.node_token),
            Some(serde_json::to_string(&snap_no_consent).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        let cmd_req = CreateRemoteCommandRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            idempotency_key: Some("idem-1".to_owned()),
            ttl_secs: 60,
            expected_policy_revision: Some(1),
            kind: MeshRemoteCommandKind::SetMode {
                mode: "work".to_owned(),
            },
        };

        // 1. Viewer CANNOT issue commands (403).
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/commands",
            Some(&viewer.viewer_token),
            Some(serde_json::to_string(&cmd_req).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // 2. Manager CANNOT command a node without local consent (403).
        let (st, body) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/commands",
            Some(&manager.manager_token),
            Some(serde_json::to_string(&cmd_req).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert!(body.contains("hub-node-remote-control-not-consented"));

        // 3. Node A explicitly opts in.
        let mut snap_consent = sample_snapshot("node-alpha-0001", 1, 2, "scope-a", 1);
        snap_consent.policy.remote_control_enabled = true;
        snap_consent.policy.policy_revision = 2;
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&reg_a.node_token),
            Some(serde_json::to_string(&snap_consent).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 4. Manager enqueues command; identical idempotency_key returns same record.
        let (st, body1) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/commands",
            Some(&manager.manager_token),
            Some(serde_json::to_string(&cmd_req).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let rec1: MeshRemoteCommandRecord = serde_json::from_str(&body1).unwrap();
        assert_eq!(rec1.status, MeshCommandStatus::Pending);

        let (st, body2) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/commands",
            Some(&manager.manager_token),
            Some(serde_json::to_string(&cmd_req).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let rec2: MeshRemoteCommandRecord = serde_json::from_str(&body2).unwrap();
        assert_eq!(rec1.command_id, rec2.command_id);

        // Reusing the same idempotency_key with a DIFFERENT payload MUST fail with 409 Conflict!
        let mut conflicting_req = cmd_req.clone();
        conflicting_req.kind = MeshRemoteCommandKind::SetMode {
            mode: "gaming".to_owned(),
        };
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/commands",
            Some(&manager.manager_token),
            Some(serde_json::to_string(&conflicting_req).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // 5. Cross-node polling and manager receipt forgery MUST fail (403).
        let (st, _) = send_json(
            &app,
            Method::GET,
            "/api/v1/nodes/node-alpha-0001/commands/pending",
            Some(&reg_b.node_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let receipt = CommandReceiptRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            command_id: rec1.command_id.clone(),
            status: MeshCommandStatus::Applied,
            reason_code: "remote-mode-applied".to_owned(),
            observed_policy_revision: Some(3),
            observed_user_mode: Some("work".to_owned()),
            observed_allow_new_work: Some(true),
            executed_at_unix_ms: now + 1000,
        };
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/receipts",
            Some(&manager.manager_token),
            Some(serde_json::to_string(&receipt).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // 6. Node A polls pending and posts Applied receipt.
        let (st, pend_body) = send_json(
            &app,
            Method::GET,
            "/api/v1/nodes/node-alpha-0001/commands/pending",
            Some(&reg_a.node_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let pend: PendingCommandsResponse = serde_json::from_str(&pend_body).unwrap();
        assert_eq!(pend.commands.len(), 1);

        let (st, done_body) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/receipts",
            Some(&reg_a.node_token),
            Some(serde_json::to_string(&receipt).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let done: MeshRemoteCommandRecord = serde_json::from_str(&done_body).unwrap();
        assert_eq!(done.status, MeshCommandStatus::Applied);

        // 7. Expired command is never delivered after reconnect.
        let exp_req = CreateRemoteCommandRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            idempotency_key: Some("idem-expire".to_owned()),
            ttl_secs: 30,
            expected_policy_revision: None,
            kind: MeshRemoteCommandKind::RequestNaturalDrain,
        };
        let (st, exp_body) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/commands",
            Some(&manager.manager_token),
            Some(serde_json::to_string(&exp_req).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let exp_rec: MeshRemoteCommandRecord = serde_json::from_str(&exp_body).unwrap();

        clock_ms.fetch_add(35_000, Ordering::SeqCst);
        let (st, pend_after) = send_json(
            &app,
            Method::GET,
            "/api/v1/nodes/node-alpha-0001/commands/pending",
            Some(&reg_a.node_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let pend_after: PendingCommandsResponse = serde_json::from_str(&pend_after).unwrap();
        assert!(pend_after.commands.is_empty());

        let (st, list_body) = send_json(
            &app,
            Method::GET,
            "/api/v1/nodes/node-alpha-0001/commands?limit=10",
            Some(&viewer.viewer_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let list: NodeCommandsListResponse = serde_json::from_str(&list_body).unwrap();
        assert_eq!(list.total, 2);
        let expired_row = list
            .commands
            .iter()
            .find(|c| c.command_id == exp_rec.command_id)
            .unwrap();
        assert_eq!(expired_row.status, MeshCommandStatus::Expired);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn insights_endpoint_enforces_auth_and_aggregates_24h_7d_without_pii() {
        let dir = temp_hub_dir("insights");
        let db_path = dir.join("hub.sqlite");
        let store = Arc::new(HubStore::open(&db_path, HubPolicyBounds::default()).unwrap());
        let now = 1_798_000_000_000u64;
        let clock_ms = Arc::new(AtomicU64::new(now));
        let clk = Arc::clone(&clock_ms);
        let state = HubAppState::with_clock(
            Arc::clone(&store),
            Arc::new(move || clk.load(Ordering::SeqCst)),
        );
        let app = build_router(state);

        // Create bootstrap + register one node + create viewer token.
        let boot = store
            .provision_node_bootstrap(
                "node-alpha-0001",
                Some("SecretAliasShouldNotLeak".to_owned()),
                3600,
                now,
            )
            .unwrap();
        let viewer = store.provision_viewer("v1", None, now).unwrap();
        let reg_req = NodeRegisterRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: "node-alpha-0001".to_owned(),
            display_alias: Some("SecretAliasShouldNotLeak".to_owned()),
            agent_version: "1.3.0".to_owned(),
        };
        let (st, reg_body) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/register",
            Some(&boot.bootstrap_token),
            Some(serde_json::to_string(&reg_req).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let reg: NodeRegisterResponse = serde_json::from_str(&reg_body).unwrap();

        // 1. Unauthenticated -> 401; query secret -> 400; node-write token -> 403.
        let (st, _) = send_json(&app, Method::GET, "/api/v1/insights", None, None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);

        let (st, _) = send_json(
            &app,
            Method::GET,
            "/api/v1/insights?token=rmv_fake",
            Some(&viewer.viewer_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);

        let (st, _) = send_json(
            &app,
            Method::GET,
            "/api/v1/insights",
            Some(&reg.node_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        // 2. Upload 1 busy snapshot, advance 2 minutes, upload 1 idle snapshot.
        let mut s1 = sample_snapshot("node-alpha-0001", 1, 1, "scope-a", 1);
        s1.host.environment = Some("macos-workstation".to_owned());
        s1.runners[0].reachability = MeshRunnerReachability::Busy;
        s1.runners[0].worker_busy = Some(true);
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&reg.node_token),
            Some(serde_json::to_string(&s1).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        clock_ms.fetch_add(120_000, Ordering::SeqCst);
        let mut s2 = sample_snapshot("node-alpha-0001", 1, 2, "scope-a", 1);
        s2.host.environment = Some("macos-workstation".to_owned());
        s2.runners[0].reachability = MeshRunnerReachability::Listening;
        s2.runners[0].worker_busy = Some(false);
        s2.runners[0].selector_present = Some(true);
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/nodes/node-alpha-0001/snapshot",
            Some(&reg.node_token),
            Some(serde_json::to_string(&s2).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::OK);

        // 3. Viewer fetches GET /api/v1/insights -> 200 OK with exact redacted aggregates.
        let (st, body) = send_json(
            &app,
            Method::GET,
            "/api/v1/insights",
            Some(&viewer.viewer_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert!(
            !body.contains("node-alpha-0001"),
            "node_id must never leak in /insights"
        );
        assert!(
            !body.contains("SecretAliasShouldNotLeak"),
            "alias must never leak in /insights"
        );

        let insights: runnermesh_protocol::FleetInsightsResponse =
            serde_json::from_str(&body).unwrap();
        assert_eq!(insights.total_registered_nodes, 1);
        assert_eq!(insights.online_nodes, 1);
        assert_eq!(
            insights.nodes_by_environment.get("macos-workstation"),
            Some(&1)
        );
        assert_eq!(insights.window_24h.snapshot_samples, 2);
        assert_eq!(insights.window_24h.unique_reporting_nodes, 1);
        assert_eq!(insights.window_24h.busy_runner_samples, 1);
        assert_eq!(insights.window_24h.admitted_idle_runner_samples, 1);
        assert_eq!(insights.window_24h.busy_sample_ratio_percent, Some(50));

        // 4. Alerts endpoints: unauth -> 401; node-write -> 403; viewer -> 200 status, 403 test; manager -> 409 disabled test.
        let (st, _) = send_json(&app, Method::GET, "/api/v1/alerts/status", None, None).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        let (st, _) = send_json(
            &app,
            Method::GET,
            "/api/v1/alerts/status",
            Some(&reg.node_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, al_body) = send_json(
            &app,
            Method::GET,
            "/api/v1/alerts/status",
            Some(&viewer.viewer_token),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        let al: runnermesh_protocol::HubAlertStatusResponse =
            serde_json::from_str(&al_body).unwrap();
        assert!(!al.enabled);

        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/alerts/test",
            Some(&viewer.viewer_token),
            Some("{}".to_owned()),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let mgr = store.provision_manager("m1", None, now).unwrap();
        let (st, _) = send_json(
            &app,
            Method::POST,
            "/api/v1/alerts/test",
            Some(&mgr.manager_token),
            Some("{}".to_owned()),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);

        // Disabled coordination policy MUST NOT report a positive warm_gap for alerts.
        let (_online, _stale, _offline, warm_gap) = store.collect_alert_counters(now).unwrap();
        assert_eq!(warm_gap, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
