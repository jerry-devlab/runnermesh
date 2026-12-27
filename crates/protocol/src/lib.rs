//! Portable, privacy-safe wire protocol contracts shared by RunnerMesh Nodes,
//! the Headless Hub (`hub/`), CLI, and Desktop Mesh viewer.
//!
//! Architecture & privacy invariants (ADR 0008 / v0.4-A):
//! - Zero Windows, Tauri, Axum, SQLite, or async runtime dependencies.
//! - Stable opaque `node_id` and node-scoped opaque `runner_key` prevent cross-scope
//!   numeric `runner_id` ambiguity and never export hostnames, usernames, repo/org
//!   names, absolute paths, Windows service names, credential keys, or secrets.
//! - `Unknown`, `Unavailable`, `Stale`, and numeric `0` are strictly distinct.
//! - Presence (`Online` / `Stale` / `Offline` / `Unknown`) is ALWAYS computed from
//!   Hub receipt time, never trusted from client wall clocks.
//! - Non-loopback endpoints MUST use `https://`; insecure HTTP is permitted ONLY on
//!   explicitly opted-in loopback test harnesses (`127.0.0.1`, `localhost`, `[::1]`).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Current supported wire protocol schema version.
pub const MESH_PROTOCOL_SCHEMA_VERSION: u32 = 1;

/// Maximum accepted JSON request body size on the Hub (128 KiB).
pub const MAX_SNAPSHOT_PAYLOAD_BYTES: usize = 128 * 1024;
/// Maximum number of enrolled runners reported in one node snapshot.
pub const MAX_RUNNERS_PER_NODE: usize = 64;
/// Maximum byte length of a display alias or reason code.
pub const MAX_ALIAS_LEN: usize = 64;
pub const MAX_REASON_CODE_LEN: usize = 64;
pub const MAX_IDENTIFIER_LEN: usize = 64;
/// Maximum number of history points returned in a single query.
pub const MAX_HISTORY_LIMIT: usize = 500;
/// Maximum number of nodes returned in a single paginated list query.
pub const MAX_NODES_PAGE_LIMIT: usize = 200;
/// Maximum number of concurrent pending remote commands per node (v0.4-B).
pub const MAX_PENDING_COMMANDS_PER_NODE: usize = 16;
/// Maximum number of remote command records returned in a single query (v0.4-B).
pub const MAX_COMMANDS_HISTORY_LIMIT: usize = 200;
/// Bounded TTL window for typed remote management commands in seconds (v0.4-B).
pub const MIN_COMMAND_TTL_SECS: u64 = 15;
pub const MAX_COMMAND_TTL_SECS: u64 = 3_600;
pub const DEFAULT_COMMAND_TTL_SECS: u64 = 120;

/// Bounded v0.5 dynamic capacity coordination constants.
pub const MAX_CAPABILITY_TAGS: usize = 8;
pub const MAX_CAPABILITY_TAG_LEN: usize = 32;
pub const MAX_NODE_ADMITTED_RUNNERS_BUDGET: u8 = 16;
pub const MIN_NODE_PRIORITY_WEIGHT: u16 = 1;
pub const MAX_NODE_PRIORITY_WEIGHT: u16 = 1_000;
pub const DEFAULT_NODE_PRIORITY_WEIGHT: u16 = 100;
pub const MAX_TARGET_WARM_RUNNERS: u32 = 64;
pub const MIN_COORDINATION_COOLDOWN_SECS: u64 = 30;
pub const MAX_COORDINATION_COOLDOWN_SECS: u64 = 3_600;
pub const DEFAULT_COORDINATION_COOLDOWN_SECS: u64 = 120;
pub const MIN_COORDINATION_LEASE_TTL_SECS: u64 = 60;
pub const MAX_COORDINATION_LEASE_TTL_SECS: u64 = 900;
pub const DEFAULT_COORDINATION_LEASE_TTL_SECS: u64 = 180;
pub const MIN_COORDINATION_MAX_COMMANDS_PER_HOUR: u32 = 1;
pub const MAX_COORDINATION_MAX_COMMANDS_PER_HOUR: u32 = 120;
pub const DEFAULT_COORDINATION_MAX_COMMANDS_PER_HOUR: u32 = 24;
pub const MIN_COORDINATION_MAX_HOST_CPU_PERCENT: u8 = 20;
pub const MAX_COORDINATION_MAX_HOST_CPU_PERCENT: u8 = 95;
pub const DEFAULT_COORDINATION_MAX_HOST_CPU_PERCENT: u8 = 80;
pub const MAX_COORDINATION_DECISIONS_LIMIT: usize = 100;

/// Bounded v0.7 demand-aware elasticity & quiet-hours schedule constants.
pub const DEFAULT_MIN_WARM_RUNNERS: u32 = 0;
pub const DEFAULT_MAX_WARM_RUNNERS: u32 = 4;
pub const DEFAULT_DEMAND_SCALE_UP_COOLDOWN_SECS: u64 = 30;
pub const DEFAULT_DEMAND_SCALE_DOWN_COOLDOWN_SECS: u64 = 180;
pub const MAX_DEMAND_COOLDOWN_SECS: u64 = 3_600;
pub const MIN_DEMAND_SIGNAL_TTL_SECS: u64 = 10;
pub const MAX_DEMAND_SIGNAL_TTL_SECS: u64 = 1_800;
pub const MAX_DEMAND_QUEUED_JOBS: u32 = 1_024;
pub const MAX_DEMAND_SOURCE_ID_LEN: usize = 64;
pub const MAX_ACTIVE_DEMAND_SIGNALS: usize = 64;
pub const MIN_QUIET_HOURS_WEIGHT_MULTIPLIER: u16 = 10;
pub const MAX_QUIET_HOURS_WEIGHT_MULTIPLIER: u16 = 300;
pub const DEFAULT_QUIET_HOURS_WEIGHT_MULTIPLIER: u16 = 100;
pub const MAX_QUIET_HOURS_RULES: usize = 16;
pub const MAX_QUIET_HOURS_RULE_ID_LEN: usize = 48;
pub const MIN_LOCAL_UTC_OFFSET_MINUTES: i16 = -720;
pub const MAX_LOCAL_UTC_OFFSET_MINUTES: i16 = 840;

/// Default timing & retention policy constants (seconds / hours).
pub const DEFAULT_HEARTBEAT_INTERVAL_SECS: u64 = 30;
pub const MIN_HEARTBEAT_INTERVAL_SECS: u64 = 5;
pub const MAX_HEARTBEAT_INTERVAL_SECS: u64 = 120;
/// Node becomes `Stale` after 3 missed default heartbeats (90s).
pub const DEFAULT_STALE_AFTER_SECS: u64 = 90;
/// Node becomes `Offline` after 300s without a verified receipt.
pub const DEFAULT_OFFLINE_AFTER_SECS: u64 = 300;
/// Minimum interval between persisted steady-state history samples per node (60s).
pub const DEFAULT_HISTORY_SAMPLE_INTERVAL_SECS: u64 = 60;
/// Default history retention window (7 days = 168h).
pub const DEFAULT_HISTORY_RETENTION_HOURS: u64 = 168;
/// Default maximum history samples retained per node.
/// Covers 7 days at 60s steady-state sampling (10,080 points) plus ~1,920 change-triggered bursts.
/// Material state changes can reach this cap earlier; pruning is logical (does not imply physical DB shrink).
pub const DEFAULT_MAX_HISTORY_PER_NODE: usize = 12_000;

/// Hub-computed presence classification driven exclusively by Hub receipt time.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MeshPresenceState {
    Online,
    Stale,
    Offline,
    #[default]
    Unknown,
}

/// Portable node health state.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MeshHealthState {
    Starting,
    Healthy,
    Degraded,
    Unhealthy,
    #[default]
    Unknown,
}

/// Portable runner reachability classification (distinct from host online).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MeshRunnerReachability {
    Listening,
    Busy,
    Stopped,
    Unavailable,
    #[default]
    Unknown,
}

/// Non-sensitive host hardware/OS summary.
/// Optional telemetry fields use `None` for unavailable/unknown — never fake `0`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct MeshHostSummary {
    pub os: String,
    pub arch: String,
    pub logical_cpu_count: u32,
    #[serde(default)]
    pub windows_build: Option<u32>,
    #[serde(default)]
    pub cpu_utilization_percent: Option<u8>,
    #[serde(default)]
    pub memory_total_mib: Option<u64>,
    #[serde(default)]
    pub memory_available_mib: Option<u64>,
    /// Normalized host runtime environment (`windows-workstation`, `linux-server`, `linux-wsl2`, `linux-workstation`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    /// 1-minute Linux load average scaled by 100 (e.g. `1.42` -> `142`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_avg_1m_x100: Option<u32>,
    /// Optional opaque parent node ID for WSL2 child nodes sharing a physical Windows host (v0.6-B).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_node_id: Option<String>,
    /// Optional read-only GPU engine utilization percentage (`0..=100`, observational only; v0.6-B).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_utilization_percent: Option<u8>,
    /// Optional attribution-aware non-Runner host CPU utilization percentage (`0..=100`, v0.6-B).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_runner_cpu_percent: Option<u8>,
}

/// Normalized workstation activity, power, and session freshness summary.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MeshActivitySummary {
    pub engine_mode: String,
    pub effective_activity: String,
    pub power_context: String,
    #[serde(default)]
    pub battery_percent: Option<u8>,
    pub session_context: String,
    pub evidence_fresh: bool,
}

/// Desired vs achieved node policy summary.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MeshPolicySummary {
    pub user_mode: String,
    pub zen: String,
    pub desired_node_state: String,
    #[serde(default)]
    pub achieved_node_state: Option<String>,
    pub allow_new_work: bool,
    pub active_resource_profile: String,
    pub resource_control_enabled: bool,
    pub reason_code: String,
    /// Monotonic local policy revision used for v0.4-B optimistic concurrency checks.
    #[serde(default)]
    pub policy_revision: u64,
    /// Explicit local opt-in consent for authorized v0.4-B remote management (default `false`).
    #[serde(default)]
    pub remote_control_enabled: bool,
}

/// Portable summary of host resource enforcement capabilities.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MeshResourceCapabilitiesSummary {
    pub job_object_cpu_rate: String,
    pub process_priority: String,
    pub eco_qos: String,
    pub memory_monitoring: String,
    pub requires_elevation: bool,
    /// Linux cgroup v2 `cpu.max` capability readback (optional, `None` on Windows or v0.5 payloads).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_v2_cpu_max: Option<String>,
    /// Linux cgroup v2 `memory.current` observation readback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_v2_memory_current: Option<String>,
    /// Linux cgroup v2 `memory.high` soft-throttle readback (never `memory.max`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_v2_memory_high: Option<String>,
    /// Linux cgroup v2 writable delegation status (`SUPPORTED` / `DEGRADED` / `UNSUPPORTED`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup_v2_delegation: Option<String>,
}

impl Default for MeshResourceCapabilitiesSummary {
    fn default() -> Self {
        Self {
            job_object_cpu_rate: "UNKNOWN".to_owned(),
            process_priority: "UNKNOWN".to_owned(),
            eco_qos: "UNKNOWN".to_owned(),
            memory_monitoring: "UNKNOWN".to_owned(),
            requires_elevation: false,
            cgroup_v2_cpu_max: None,
            cgroup_v2_memory_current: None,
            cgroup_v2_memory_high: None,
            cgroup_v2_delegation: None,
        }
    }
}

/// Sanitized per-runner summary identified strictly by node-scoped opaque `runner_key`.
///
/// Deliberately omits raw `registration_scope` (org/repo), `runner_home`, `work_root`,
/// Windows service names, raw `expected_runner_name`, and credential references.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MeshRunnerSummary {
    /// Node-scoped stable opaque key (`rn-<24 hex>`), derived privately from exact local identity.
    pub runner_key: String,
    pub backend_kind: String,
    pub desired_enabled: bool,
    pub managed_admission: bool,
    pub reachability: MeshRunnerReachability,
    #[serde(default)]
    pub worker_busy: Option<bool>,
    pub admission_sync_state: String,
    #[serde(default)]
    pub selector_present: Option<bool>,
    #[serde(default)]
    pub resource_target_profile: Option<String>,
    #[serde(default)]
    pub resource_effective_state: Option<String>,
    #[serde(default)]
    pub effective_cpu_max_percent: Option<u8>,
    #[serde(default)]
    pub memory_working_set_mib: Option<u64>,
    #[serde(default)]
    pub reason_code: Option<String>,
}

/// Authenticated outbound snapshot published by an opted-in Agent to `POST /api/v1/nodes/{id}/snapshot`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MeshNodeSnapshotUpload {
    pub schema_version: u32,
    pub node_id: String,
    #[serde(default)]
    pub display_alias: Option<String>,
    pub session_epoch: u64,
    pub sequence: u64,
    pub agent_version: String,
    pub agent_commit: String,
    /// Client-side observation timestamp (informational only; Hub uses its own receipt clock).
    pub observed_at_unix_ms: u64,
    pub health: MeshHealthState,
    #[serde(default)]
    pub health_reason_code: Option<String>,
    pub host: MeshHostSummary,
    pub activity: MeshActivitySummary,
    pub policy: MeshPolicySummary,
    pub resource_capabilities: MeshResourceCapabilitiesSummary,
    pub runners: Vec<MeshRunnerSummary>,
    /// Optional v0.5 supply & capability declaration (defaults to `None` / non-participating for v0.4 nodes).
    #[serde(default)]
    pub supply_profile: Option<MeshNodeSupplyProfile>,
}

/// Truthful node-side readback of an active v0.5 coordination lease.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MeshCoordinationLeaseView {
    pub admit_preferred: bool,
    pub remaining_secs: u64,
    pub reason_code: String,
}

/// Privacy-safe v0.5 supply, contribution budget, and capability declaration published by an opted-in node.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MeshNodeSupplyProfile {
    /// Explicit local opt-in to participate in Hub dynamic capacity coordination (default `false`).
    #[serde(default)]
    pub coordination_enabled: bool,
    /// Per-node contribution cap for concurrently admitted runners (`0..=16`).
    #[serde(default = "default_max_admitted_runners")]
    pub max_admitted_runners: u8,
    /// Whether the coordinator may select this node while running on battery power (default `false`).
    #[serde(default)]
    pub battery_contribution_allowed: bool,
    /// Relative selection preference weight (`1..=1000`, higher preferred when filling warm capacity).
    #[serde(default = "default_priority_weight")]
    pub priority_weight: u16,
    /// Bounded user-declared capability tags (lowercase `[a-z0-9][a-z0-9_-]{0,31}`, zero paths/secrets).
    #[serde(default)]
    pub capability_tags: Vec<String>,
    /// Active monotonic coordination lease currently enforced locally (if any).
    #[serde(default)]
    pub active_coordination_lease: Option<MeshCoordinationLeaseView>,
}

const fn default_max_admitted_runners() -> u8 {
    1
}

const fn default_priority_weight() -> u16 {
    DEFAULT_NODE_PRIORITY_WEIGHT
}

impl Default for MeshNodeSupplyProfile {
    fn default() -> Self {
        Self {
            coordination_enabled: false,
            max_admitted_runners: 1,
            battery_contribution_allowed: false,
            priority_weight: DEFAULT_NODE_PRIORITY_WEIGHT,
            capability_tags: Vec::new(),
            active_coordination_lease: None,
        }
    }
}

impl MeshNodeSupplyProfile {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.max_admitted_runners > MAX_NODE_ADMITTED_RUNNERS_BUDGET {
            return Err("mesh-supply-budget-invalid");
        }
        if !(MIN_NODE_PRIORITY_WEIGHT..=MAX_NODE_PRIORITY_WEIGHT).contains(&self.priority_weight) {
            return Err("mesh-supply-weight-invalid");
        }
        validate_capability_tags(&self.capability_tags)?;
        if let Some(lease) = &self.active_coordination_lease {
            if lease.remaining_secs > MAX_COORDINATION_LEASE_TTL_SECS {
                return Err("mesh-coordination-lease-invalid");
            }
            validate_short_token(
                &lease.reason_code,
                MAX_REASON_CODE_LEN,
                "mesh-reason-code-invalid",
            )?;
        }
        Ok(())
    }
}

/// Validates bounded lowercase capability tags (`^[a-z0-9][a-z0-9_-]{0,31}$`).
pub fn validate_capability_tags(tags: &[String]) -> Result<(), &'static str> {
    if tags.len() > MAX_CAPABILITY_TAGS {
        return Err("mesh-capability-tags-too-many");
    }
    let mut seen = BTreeSet::new();
    for tag in tags {
        if tag.is_empty() || tag.len() > MAX_CAPABILITY_TAG_LEN || looks_like_secret(tag) {
            return Err("mesh-capability-tag-invalid");
        }
        let bytes = tag.as_bytes();
        if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
            return Err("mesh-capability-tag-invalid");
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        {
            return Err("mesh-capability-tag-invalid");
        }
        if !seen.insert(tag.as_str()) {
            return Err("mesh-capability-tag-duplicate");
        }
    }
    Ok(())
}

/// Optional schedule window controlling conservative quiet-hours behavior or off-peak
/// priority boost (shared across local `AutoPolicyConfig` and Hub `CoordinationPolicy`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QuietHoursRule {
    pub id: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Days of week (`0 = Sunday ..= 6 = Saturday`; empty means every day).
    #[serde(default)]
    pub days_of_week: Vec<u8>,
    /// Inclusive window start (`"HH:MM"`, 24-hour clock `00:00..=23:59`).
    pub start_hhmm: String,
    /// Exclusive window end (`"HH:MM"`, 24-hour clock `00:00..=23:59`; `end < start` wraps overnight).
    pub end_hhmm: String,
    /// Interpret schedule in UTC (`true`, default) or fixed offset (`local_utc_offset_minutes`).
    #[serde(default = "default_true")]
    pub utc: bool,
    /// Fixed offset in minutes from UTC (`-720..=840`) used only when `utc == false`.
    #[serde(default)]
    pub local_utc_offset_minutes: i16,
    /// Relative priority multiplier in percent (`10..=300`; `<100` = quiet/deprioritized, `>100` = off-peak boost).
    #[serde(default = "default_quiet_hours_weight_multiplier")]
    pub weight_multiplier_percent: u16,
    /// Optional conservative local profile hint during this window (caps Idle work to Work profile;
    /// NEVER overrides HardSafety, Zen, or Manual modes).
    #[serde(default)]
    pub prefer_work_profile: bool,
}

const fn default_quiet_hours_weight_multiplier() -> u16 {
    DEFAULT_QUIET_HOURS_WEIGHT_MULTIPLIER
}

/// Pure deterministic result of evaluating `QuietHoursRule`s at a given Unix timestamp.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuietHoursMatch {
    pub rule_id: String,
    pub weight_multiplier_percent: u16,
    pub prefer_work_profile: bool,
}

fn parse_hhmm_minutes(raw: &str) -> Result<u16, &'static str> {
    let bytes = raw.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return Err("quiet-hours-time-invalid");
    }
    if !bytes[0].is_ascii_digit()
        || !bytes[1].is_ascii_digit()
        || !bytes[3].is_ascii_digit()
        || !bytes[4].is_ascii_digit()
    {
        return Err("quiet-hours-time-invalid");
    }
    let hh = u16::from((bytes[0] - b'0') * 10 + (bytes[1] - b'0'));
    let mm = u16::from((bytes[3] - b'0') * 10 + (bytes[4] - b'0'));
    if hh > 23 || mm > 59 {
        return Err("quiet-hours-time-invalid");
    }
    Ok(hh * 60 + mm)
}

impl QuietHoursRule {
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_short_token(
            &self.id,
            MAX_QUIET_HOURS_RULE_ID_LEN,
            "quiet-hours-rule-id-invalid",
        )?;
        let mut seen_days = BTreeSet::new();
        for &day in &self.days_of_week {
            if day > 6 {
                return Err("quiet-hours-day-invalid");
            }
            if !seen_days.insert(day) {
                return Err("quiet-hours-day-duplicate");
            }
        }
        let start = parse_hhmm_minutes(&self.start_hhmm)?;
        let end = parse_hhmm_minutes(&self.end_hhmm)?;
        if start == end {
            return Err("quiet-hours-window-empty");
        }
        if !(MIN_LOCAL_UTC_OFFSET_MINUTES..=MAX_LOCAL_UTC_OFFSET_MINUTES)
            .contains(&self.local_utc_offset_minutes)
        {
            return Err("quiet-hours-offset-invalid");
        }
        if !(MIN_QUIET_HOURS_WEIGHT_MULTIPLIER..=MAX_QUIET_HOURS_WEIGHT_MULTIPLIER)
            .contains(&self.weight_multiplier_percent)
        {
            return Err("quiet-hours-weight-out-of-range");
        }
        Ok(())
    }
}

/// Validates a list of `QuietHoursRule` entries (count, uniqueness, syntax, bounds).
pub fn validate_quiet_hours_rules(rules: &[QuietHoursRule]) -> Result<(), &'static str> {
    if rules.len() > MAX_QUIET_HOURS_RULES {
        return Err("quiet-hours-too-many-rules");
    }
    let mut seen_ids = BTreeSet::new();
    for rule in rules {
        rule.validate()?;
        if !seen_ids.insert(rule.id.as_str()) {
            return Err("quiet-hours-rule-id-duplicate");
        }
    }
    Ok(())
}

/// Evaluates `rules` deterministically at `now_unix_ms` (Unix epoch milliseconds).
/// Returns the first enabled rule matching `(weekday, minute_of_day)`, properly handling
/// overnight wrap-around windows (e.g., `22:00` -> `07:00`).
pub fn evaluate_quiet_hours(rules: &[QuietHoursRule], now_unix_ms: u64) -> Option<QuietHoursMatch> {
    if rules.is_empty() || now_unix_ms == 0 {
        return None;
    }
    let base_unix_secs = (now_unix_ms / 1_000) as i64;
    for rule in rules {
        if !rule.enabled {
            continue;
        }
        let Ok(start_min) = parse_hhmm_minutes(&rule.start_hhmm) else {
            continue;
        };
        let Ok(end_min) = parse_hhmm_minutes(&rule.end_hhmm) else {
            continue;
        };
        if start_min == end_min {
            continue;
        }
        let offset_secs = if rule.utc {
            0_i64
        } else {
            i64::from(rule.local_utc_offset_minutes) * 60
        };
        let adjusted_secs = base_unix_secs.saturating_add(offset_secs);
        let days_since_epoch = adjusted_secs.div_euclid(86_400);
        let secs_in_day = adjusted_secs.rem_euclid(86_400);
        let minute_of_day = (secs_in_day / 60) as u16;
        // 1970-01-01 was Thursday (weekday 4 where 0 = Sunday ..= 6 = Saturday).
        let weekday = (days_since_epoch + 4).rem_euclid(7) as u8;
        let prev_weekday = (weekday + 6) % 7;

        let day_matches = |d: u8| rule.days_of_week.is_empty() || rule.days_of_week.contains(&d);
        let active = if start_min < end_min {
            day_matches(weekday) && minute_of_day >= start_min && minute_of_day < end_min
        } else {
            // Overnight window: [start_min..24:00) on scheduled day OR [00:00..end_min) on next day.
            (day_matches(weekday) && minute_of_day >= start_min)
                || (day_matches(prev_weekday) && minute_of_day < end_min)
        };
        if active {
            return Some(QuietHoursMatch {
                rule_id: rule.id.clone(),
                weight_multiplier_percent: rule.weight_multiplier_percent,
                prefer_work_profile: rule.prefer_work_profile,
            });
        }
    }
    None
}

/// Fleet-wide v0.5+ dynamic capacity coordination policy persisted on the Hub (default disabled).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinationPolicy {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_target_warm_runners")]
    pub target_warm_admitted_runners: u32,
    #[serde(default = "default_coord_cooldown_secs")]
    pub min_switch_cooldown_secs: u64,
    #[serde(default = "default_coord_lease_ttl_secs")]
    pub lease_ttl_secs: u64,
    #[serde(default = "default_coord_max_per_hour")]
    pub max_commands_per_hour: u32,
    #[serde(default = "default_true")]
    pub prefer_ac_power: bool,
    #[serde(default = "default_coord_max_cpu")]
    pub max_host_cpu_percent: u8,
    #[serde(default)]
    pub required_capability_tags: Vec<String>,
    /// Opt-in v0.7 bounded demand-aware warm-target elasticity (default `false`).
    #[serde(default)]
    pub demand_elasticity_enabled: bool,
    /// Floor warm-admitted target when demand elasticity is enabled (`0..=64`).
    #[serde(default = "default_min_warm_runners")]
    pub min_warm_admitted_runners: u32,
    /// Ceiling warm-admitted target when demand elasticity is enabled (`0..=64`).
    #[serde(default = "default_max_warm_runners")]
    pub max_warm_admitted_runners: u32,
    /// Anti-flapping cooldown in seconds before raising the elastic warm target (`0..=3600`).
    #[serde(default = "default_demand_scale_up_cooldown_secs")]
    pub demand_scale_up_cooldown_secs: u64,
    /// Anti-flapping cooldown in seconds before lowering the elastic warm target (`0..=3600`).
    #[serde(default = "default_demand_scale_down_cooldown_secs")]
    pub demand_scale_down_cooldown_secs: u64,
    /// Optional Hub-side quiet-hours / off-peak schedule rules adjusting workstation ranking weights.
    #[serde(default)]
    pub quiet_hours: Vec<QuietHoursRule>,
}

const fn default_target_warm_runners() -> u32 {
    1
}
const fn default_min_warm_runners() -> u32 {
    DEFAULT_MIN_WARM_RUNNERS
}
const fn default_max_warm_runners() -> u32 {
    DEFAULT_MAX_WARM_RUNNERS
}
const fn default_demand_scale_up_cooldown_secs() -> u64 {
    DEFAULT_DEMAND_SCALE_UP_COOLDOWN_SECS
}
const fn default_demand_scale_down_cooldown_secs() -> u64 {
    DEFAULT_DEMAND_SCALE_DOWN_COOLDOWN_SECS
}
const fn default_coord_cooldown_secs() -> u64 {
    DEFAULT_COORDINATION_COOLDOWN_SECS
}
const fn default_coord_lease_ttl_secs() -> u64 {
    DEFAULT_COORDINATION_LEASE_TTL_SECS
}
const fn default_coord_max_per_hour() -> u32 {
    DEFAULT_COORDINATION_MAX_COMMANDS_PER_HOUR
}
const fn default_true() -> bool {
    true
}
const fn default_coord_max_cpu() -> u8 {
    DEFAULT_COORDINATION_MAX_HOST_CPU_PERCENT
}

impl Default for CoordinationPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            target_warm_admitted_runners: default_target_warm_runners(),
            min_switch_cooldown_secs: DEFAULT_COORDINATION_COOLDOWN_SECS,
            lease_ttl_secs: DEFAULT_COORDINATION_LEASE_TTL_SECS,
            max_commands_per_hour: DEFAULT_COORDINATION_MAX_COMMANDS_PER_HOUR,
            prefer_ac_power: true,
            max_host_cpu_percent: DEFAULT_COORDINATION_MAX_HOST_CPU_PERCENT,
            required_capability_tags: Vec::new(),
            demand_elasticity_enabled: false,
            min_warm_admitted_runners: DEFAULT_MIN_WARM_RUNNERS,
            max_warm_admitted_runners: DEFAULT_MAX_WARM_RUNNERS,
            demand_scale_up_cooldown_secs: DEFAULT_DEMAND_SCALE_UP_COOLDOWN_SECS,
            demand_scale_down_cooldown_secs: DEFAULT_DEMAND_SCALE_DOWN_COOLDOWN_SECS,
            quiet_hours: Vec::new(),
        }
    }
}

impl CoordinationPolicy {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.target_warm_admitted_runners > MAX_TARGET_WARM_RUNNERS {
            return Err("coord-target-warm-out-of-range");
        }
        if !(MIN_COORDINATION_COOLDOWN_SECS..=MAX_COORDINATION_COOLDOWN_SECS)
            .contains(&self.min_switch_cooldown_secs)
        {
            return Err("coord-cooldown-out-of-range");
        }
        if !(MIN_COORDINATION_LEASE_TTL_SECS..=MAX_COORDINATION_LEASE_TTL_SECS)
            .contains(&self.lease_ttl_secs)
        {
            return Err("coord-lease-ttl-out-of-range");
        }
        if !(MIN_COORDINATION_MAX_COMMANDS_PER_HOUR..=MAX_COORDINATION_MAX_COMMANDS_PER_HOUR)
            .contains(&self.max_commands_per_hour)
        {
            return Err("coord-max-commands-out-of-range");
        }
        if !(MIN_COORDINATION_MAX_HOST_CPU_PERCENT..=MAX_COORDINATION_MAX_HOST_CPU_PERCENT)
            .contains(&self.max_host_cpu_percent)
        {
            return Err("coord-max-cpu-out-of-range");
        }
        if self.min_warm_admitted_runners > MAX_TARGET_WARM_RUNNERS
            || self.max_warm_admitted_runners > MAX_TARGET_WARM_RUNNERS
            || self.min_warm_admitted_runners > self.max_warm_admitted_runners
        {
            return Err("coord-demand-bounds-invalid");
        }
        if self.demand_scale_up_cooldown_secs > MAX_DEMAND_COOLDOWN_SECS
            || self.demand_scale_down_cooldown_secs > MAX_DEMAND_COOLDOWN_SECS
        {
            return Err("coord-demand-cooldown-out-of-range");
        }
        validate_capability_tags(&self.required_capability_tags)?;
        validate_quiet_hours_rules(&self.quiet_hours)?;
        Ok(())
    }
}

/// Validates a bounded, opaque demand signal `source_id` (`^[a-z0-9][a-z0-9._-]{0,63}$`).
/// Rejects URLs, paths, whitespace, and secret-shaped tokens.
pub fn validate_demand_source_id(source_id: &str) -> Result<(), &'static str> {
    if source_id.is_empty()
        || source_id.len() > MAX_DEMAND_SOURCE_ID_LEN
        || looks_like_secret(source_id)
    {
        return Err("coord-demand-source-id-invalid");
    }
    let bytes = source_id.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return Err("coord-demand-source-id-invalid");
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("coord-demand-source-id-invalid");
    }
    Ok(())
}

/// Bounded, redacted external queue-depth hint (`POST /api/v1/coordination/demand-signal`,
/// `manager-control` scope ONLY). Zero workflow payloads, repo names, or GitHub PATs.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DemandSignalRequest {
    pub schema_version: u32,
    pub queued_jobs: u32,
    #[serde(default)]
    pub capability_tags: Vec<String>,
    pub ttl_secs: u64,
    pub source_id: String,
}

impl DemandSignalRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != MESH_PROTOCOL_SCHEMA_VERSION {
            return Err("mesh-schema-version-unsupported");
        }
        if self.queued_jobs > MAX_DEMAND_QUEUED_JOBS {
            return Err("coord-demand-queued-jobs-out-of-range");
        }
        if !(MIN_DEMAND_SIGNAL_TTL_SECS..=MAX_DEMAND_SIGNAL_TTL_SECS).contains(&self.ttl_secs) {
            return Err("coord-demand-ttl-out-of-range");
        }
        validate_demand_source_id(&self.source_id)?;
        validate_capability_tags(&self.capability_tags)?;
        Ok(())
    }
}

/// Persisted redacted demand signal entry on the Hub (expires automatically on Hub clock).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DemandSignalRecord {
    pub source_id: String,
    pub queued_jobs: u32,
    #[serde(default)]
    pub capability_tags: Vec<String>,
    pub received_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
    pub submitted_by_token_id: String,
}

/// Response body for `POST /api/v1/coordination/demand-signal`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DemandSignalResponse {
    pub schema_version: u32,
    pub server_time_unix_ms: u64,
    pub signal: DemandSignalRecord,
    pub active_signals: usize,
    pub effective_queued_jobs: u32,
}

/// Request body for `PUT /api/v1/coordination/policy` (`manager-control` scope ONLY).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateCoordinationPolicyRequest {
    pub schema_version: u32,
    pub policy: CoordinationPolicy,
}

impl UpdateCoordinationPolicyRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != MESH_PROTOCOL_SCHEMA_VERSION {
            return Err("mesh-schema-version-unsupported");
        }
        self.policy.validate()
    }
}

/// Request body for `POST /api/v1/coordination/evaluate` (`manager-control` scope ONLY).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EvaluateCoordinationRequest {
    pub schema_version: u32,
    #[serde(default = "default_true")]
    pub dry_run: bool,
}

impl EvaluateCoordinationRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != MESH_PROTOCOL_SCHEMA_VERSION {
            return Err("mesh-schema-version-unsupported");
        }
        Ok(())
    }
}

/// One planned bounded coordination hint emitted by the pure evaluator.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CoordinationActionPlan {
    pub target_node_id: String,
    pub admit_preferred: bool,
    pub lease_ttl_secs: u64,
    #[serde(default)]
    pub expected_policy_revision: Option<u64>,
    pub reason_code: String,
}

/// Explicit machine reason explaining why a registered node was skipped during evaluation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CoordinationNodeSkip {
    pub node_id: String,
    pub reason_code: String,
}

/// Deterministic output of evaluating fleet capacity against `CoordinationPolicy`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CoordinationEvaluationSummary {
    pub evaluated_at_unix_ms: u64,
    pub policy_enabled: bool,
    pub dry_run: bool,
    pub target_warm_admitted_runners: u32,
    pub eligible_nodes: usize,
    pub admitted_idle_runners: usize,
    pub busy_runners: usize,
    pub warm_gap: i64,
    pub commands_emitted_last_hour: u32,
    pub rate_limited: bool,
    pub summary_reason: String,
    pub planned_actions: Vec<CoordinationActionPlan>,
    pub skipped_nodes: Vec<CoordinationNodeSkip>,
    /// Fresh non-expired queued-job demand sum observed on the Hub clock (v0.7 additive).
    #[serde(default)]
    pub effective_queued_jobs: u32,
    /// Number of active non-expired demand signal sources (v0.7 additive).
    #[serde(default)]
    pub active_demand_signals: usize,
    /// Active Hub quiet-hours schedule rule ID when matched (v0.7 additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_quiet_hours_rule_id: Option<String>,
}

/// Persisted redacted audit row for one coordination evaluation/reconciliation tick.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CoordinationDecisionRecord {
    pub decision_id: String,
    pub evaluated_at_unix_ms: u64,
    pub actor_token_id: String,
    pub dry_run: bool,
    pub target_warm_admitted_runners: u32,
    pub eligible_nodes: usize,
    pub admitted_idle_runners: usize,
    pub busy_runners: usize,
    pub planned_count: usize,
    pub emitted_count: usize,
    pub rate_limited: bool,
    pub summary_reason: String,
}

/// Response body for `GET /api/v1/coordination/status` (`viewer-read` or `manager-control`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CoordinationStatusResponse {
    pub schema_version: u32,
    pub server_time_unix_ms: u64,
    pub policy: CoordinationPolicy,
    pub evaluation: CoordinationEvaluationSummary,
    pub recent_decisions: Vec<CoordinationDecisionRecord>,
}

/// Response body for `POST /api/v1/coordination/evaluate`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EvaluateCoordinationResponse {
    pub schema_version: u32,
    pub server_time_unix_ms: u64,
    pub evaluation: CoordinationEvaluationSummary,
    pub emitted_command_ids: Vec<String>,
}

/// Request body for `POST /api/v1/nodes/register` authenticated with a one-time bootstrap credential.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NodeRegisterRequest {
    pub schema_version: u32,
    pub node_id: String,
    #[serde(default)]
    pub display_alias: Option<String>,
    pub agent_version: String,
}

/// Response body for `POST /api/v1/nodes/register`.
/// `node_token` is returned once and stored only as a verification hash on the Hub.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NodeRegisterResponse {
    pub schema_version: u32,
    pub node_id: String,
    pub session_epoch: u64,
    pub node_token: String,
    pub heartbeat_interval_secs: u64,
}

/// Response body for `POST /api/v1/nodes/{id}/snapshot`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SnapshotAcceptedResponse {
    pub schema_version: u32,
    pub node_id: String,
    pub session_epoch: u64,
    pub sequence: u64,
    pub received_at_unix_ms: u64,
    pub history_recorded: bool,
}

/// Minimal non-identifying response for unauthenticated `GET /api/v1/health`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HubHealthResponse {
    pub status: String,
    pub schema_version: u32,
}

/// Authenticated response for `GET /api/v1/version`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HubVersionResponse {
    pub version: String,
    pub commit: String,
    pub protocol_schema_version: u32,
}

/// Truthful fleet aggregation computed strictly from fresh `Online` nodes.
/// Stale, offline, and unknown nodes are NEVER counted as eligible positive capacity.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct FleetSummary {
    pub total_nodes: usize,
    pub online_nodes: usize,
    pub stale_nodes: usize,
    pub offline_nodes: usize,
    pub unknown_nodes: usize,
    pub fresh_total_runners: usize,
    /// Runners on fresh `Online` nodes that are listening, not busy, and have observed `runnermesh-admit`.
    pub fresh_admitted_idle_runners: usize,
    pub fresh_busy_runners: usize,
    pub fresh_unknown_runners: usize,
    /// Sum of logical CPUs across fresh `Online` nodes only.
    pub fresh_online_logical_cpus: u64,
}

/// Viewer-facing representation of one registered node on the Hub.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MeshNodeView {
    pub node_id: String,
    pub display_alias: Option<String>,
    pub presence: MeshPresenceState,
    pub revoked: bool,
    pub registered_at_unix_ms: u64,
    pub current_session_epoch: u64,
    pub last_sequence: u64,
    pub received_at_unix_ms: Option<u64>,
    pub age_seconds: Option<u64>,
    pub latest_snapshot: Option<MeshNodeSnapshotUpload>,
}

/// Response body for `GET /api/v1/nodes`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MeshNodesListResponse {
    pub schema_version: u32,
    pub server_time_unix_ms: u64,
    pub summary: FleetSummary,
    pub nodes: Vec<MeshNodeView>,
    pub total: usize,
    pub limit: usize,
    pub offset: usize,
}

/// One bounded, coalesced history sample stored in Hub SQLite.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MeshHistoryPoint {
    pub received_at_unix_ms: u64,
    pub session_epoch: u64,
    pub sequence: u64,
    pub health: MeshHealthState,
    pub user_mode: String,
    pub effective_activity: String,
    pub power_context: String,
    pub allow_new_work: bool,
    pub active_resource_profile: String,
    pub resource_control_enabled: bool,
    pub runners_total: usize,
    pub runners_busy: usize,
    pub runners_admitted_idle: usize,
    pub runners_unknown: usize,
}

/// Response body for `GET /api/v1/nodes/{id}/history`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MeshNodeHistoryResponse {
    pub schema_version: u32,
    pub node_id: String,
    pub server_time_unix_ms: u64,
    #[serde(default)]
    pub retention_hours: Option<u64>,
    #[serde(default)]
    pub max_history_per_node: Option<usize>,
    #[serde(default)]
    pub history_sample_interval_secs: Option<u64>,
    pub points: Vec<MeshHistoryPoint>,
}

/// Strictly redacted fleet snapshot-history metrics for a rolling window (24h or 7d, v1.3).
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct FleetInsightsWindow {
    #[serde(default)]
    pub snapshot_samples: u64,
    #[serde(default)]
    pub unique_reporting_nodes: usize,
    #[serde(default)]
    pub busy_runner_samples: u64,
    #[serde(default)]
    pub admitted_idle_runner_samples: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy_sample_ratio_percent: Option<u8>,
    #[serde(default)]
    pub avg_admitted_idle_x100: u32,
    #[serde(default)]
    pub avg_busy_x100: u32,
}

/// Strictly redacted fleet coordination decision metrics for a rolling window (24h or 7d, v1.3).
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct FleetCoordinationInsights {
    #[serde(default)]
    pub evaluations_total: u64,
    #[serde(default)]
    pub warm_deficit_evaluations: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_deficit_ratio_percent: Option<u8>,
    #[serde(default)]
    pub commands_emitted_total: u64,
    #[serde(default)]
    pub rate_limited_evaluations: u64,
}

/// Authenticated read-only response for `GET /api/v1/insights` (`viewer-read` / `manager-control`).
/// Deliberately contains ZERO hostnames, node IDs, aliases, paths, repo scopes, or secrets.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FleetInsightsResponse {
    pub schema_version: u32,
    pub server_time_unix_ms: u64,
    #[serde(default)]
    pub total_registered_nodes: usize,
    #[serde(default)]
    pub online_nodes: usize,
    #[serde(default)]
    pub stale_nodes: usize,
    #[serde(default)]
    pub offline_nodes: usize,
    #[serde(default)]
    pub nodes_by_environment: BTreeMap<String, usize>,
    #[serde(default)]
    pub window_24h: FleetInsightsWindow,
    #[serde(default)]
    pub window_7d: FleetInsightsWindow,
    #[serde(default)]
    pub coordination_24h: FleetCoordinationInsights,
    #[serde(default)]
    pub coordination_7d: FleetCoordinationInsights,
}

/// Sanitized Hub outbound webhook alert event categories (v1.4).
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HubAlertEventType {
    NodeOffline,
    WarmDeficit,
    CommandFailed,
    Test,
}

/// Strictly redacted outbound webhook payload (ZERO hostnames, node IDs, aliases, paths, or secrets).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HubAlertPayload {
    pub schema_version: u32,
    pub event_type: HubAlertEventType,
    pub severity: String,
    pub occurred_at_unix_ms: u64,
    pub online_nodes: usize,
    pub stale_nodes: usize,
    pub offline_nodes: usize,
    pub warm_gap: i64,
    pub summary: String,
}

/// Authenticated redacted status response for `GET /api/v1/alerts/status` & `POST /api/v1/alerts/test`.
/// NEVER includes the raw webhook URL or signing secret.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HubAlertStatusResponse {
    pub schema_version: u32,
    pub enabled: bool,
    pub endpoint_configured: bool,
    pub signing_enabled: bool,
    pub cooldown_secs: u64,
    pub sent_total: u64,
    pub failed_total: u64,
    pub suppressed_cooldown_total: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_type: Option<HubAlertEventType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sent_at_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_code: Option<String>,
}

/// Lifecycle state of one typed v0.4-B remote management command.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MeshCommandStatus {
    Pending,
    Accepted,
    Applied,
    Rejected,
    Expired,
    Failed,
}

impl MeshCommandStatus {
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Applied | Self::Rejected | Self::Expired | Self::Failed
        )
    }

    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Accepted => "ACCEPTED",
            Self::Applied => "APPLIED",
            Self::Rejected => "REJECTED",
            Self::Expired => "EXPIRED",
            Self::Failed => "FAILED",
        }
    }

    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw {
            "PENDING" => Some(Self::Pending),
            "ACCEPTED" => Some(Self::Accepted),
            "APPLIED" => Some(Self::Applied),
            "REJECTED" => Some(Self::Rejected),
            "EXPIRED" => Some(Self::Expired),
            "FAILED" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Strictly bounded v0.4-B remote command allowlist.
///
/// Explicitly forbids arbitrary shell execution, PAT transport, Runner registration/install,
/// hard memory OOM limits, and forced Worker termination by type construction.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum MeshRemoteCommandKind {
    SetMode {
        mode: String,
    },
    SetZen {
        enabled: bool,
    },
    SetResourceControl {
        enabled: bool,
    },
    SuspendAdmission {
        reason_code: String,
    },
    RequestNaturalDrain,
    /// Bounded v0.5 supply-side coordination hint with monotonic local TTL lease.
    /// Never overrides local HardSafety, Zen, manual mode, or local Auto protection.
    CoordinationHint {
        admit_preferred: bool,
        lease_ttl_secs: u64,
        reason_code: String,
    },
}

impl MeshRemoteCommandKind {
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::SetMode { mode } => {
                if matches!(
                    mode.as_str(),
                    "auto" | "work" | "gaming" | "idle" | "force-ci" | "maintenance"
                ) {
                    Ok(())
                } else {
                    Err("mesh-command-mode-invalid")
                }
            }
            Self::SetZen { .. } | Self::SetResourceControl { .. } | Self::RequestNaturalDrain => {
                Ok(())
            }
            Self::SuspendAdmission { reason_code } => {
                validate_short_token(reason_code, MAX_REASON_CODE_LEN, "mesh-reason-code-invalid")
            }
            Self::CoordinationHint {
                lease_ttl_secs,
                reason_code,
                ..
            } => {
                if !(MIN_COORDINATION_LEASE_TTL_SECS..=MAX_COORDINATION_LEASE_TTL_SECS)
                    .contains(lease_ttl_secs)
                {
                    return Err("coord-lease-ttl-out-of-range");
                }
                validate_short_token(reason_code, MAX_REASON_CODE_LEN, "mesh-reason-code-invalid")
            }
        }
    }
}

const fn default_command_ttl_secs() -> u64 {
    DEFAULT_COMMAND_TTL_SECS
}

/// Request body for `POST /api/v1/nodes/{id}/commands` (`manager-control` scope ONLY).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRemoteCommandRequest {
    pub schema_version: u32,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default = "default_command_ttl_secs")]
    pub ttl_secs: u64,
    #[serde(default)]
    pub expected_policy_revision: Option<u64>,
    pub kind: MeshRemoteCommandKind,
}

impl CreateRemoteCommandRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != MESH_PROTOCOL_SCHEMA_VERSION {
            return Err("mesh-schema-version-unsupported");
        }
        if !(MIN_COMMAND_TTL_SECS..=MAX_COMMAND_TTL_SECS).contains(&self.ttl_secs) {
            return Err("mesh-command-ttl-out-of-range");
        }
        if let Some(key) = self.idempotency_key.as_deref() {
            validate_short_token(key, MAX_IDENTIFIER_LEN, "mesh-idempotency-key-invalid")?;
        }
        self.kind.validate()?;
        Ok(())
    }
}

/// Durable Hub record for one v0.4-B remote management command and its redacted receipt.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MeshRemoteCommandRecord {
    pub command_id: String,
    pub target_node_id: String,
    pub issued_by_token_id: String,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    pub kind: MeshRemoteCommandKind,
    #[serde(default)]
    pub expected_policy_revision: Option<u64>,
    pub status: MeshCommandStatus,
    pub issued_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
    #[serde(default)]
    pub acknowledged_at_unix_ms: Option<u64>,
    #[serde(default)]
    pub completed_at_unix_ms: Option<u64>,
    #[serde(default)]
    pub result_reason_code: Option<String>,
    #[serde(default)]
    pub observed_policy_revision: Option<u64>,
    #[serde(default)]
    pub observed_user_mode: Option<String>,
    #[serde(default)]
    pub observed_allow_new_work: Option<bool>,
}

/// Response body for `GET /api/v1/nodes/{id}/commands/pending` (`node-write` scope for `{id}` ONLY).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PendingCommandsResponse {
    pub schema_version: u32,
    pub node_id: String,
    pub server_time_unix_ms: u64,
    pub commands: Vec<MeshRemoteCommandRecord>,
}

/// Request body for `POST /api/v1/nodes/{id}/receipts` (`node-write` scope for `{id}` ONLY).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommandReceiptRequest {
    pub schema_version: u32,
    pub command_id: String,
    pub status: MeshCommandStatus,
    pub reason_code: String,
    #[serde(default)]
    pub observed_policy_revision: Option<u64>,
    #[serde(default)]
    pub observed_user_mode: Option<String>,
    #[serde(default)]
    pub observed_allow_new_work: Option<bool>,
    pub executed_at_unix_ms: u64,
}

impl CommandReceiptRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != MESH_PROTOCOL_SCHEMA_VERSION {
            return Err("mesh-schema-version-unsupported");
        }
        validate_command_id(&self.command_id)?;
        if self.status == MeshCommandStatus::Pending {
            return Err("mesh-receipt-status-invalid");
        }
        validate_short_token(
            &self.reason_code,
            MAX_REASON_CODE_LEN,
            "mesh-reason-code-invalid",
        )?;
        if let Some(mode) = self.observed_user_mode.as_deref() {
            validate_short_token(mode, 48, "mesh-policy-field-invalid")?;
        }
        Ok(())
    }
}

/// Response body for `GET /api/v1/nodes/{id}/commands` (`viewer-read` or `manager-control`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NodeCommandsListResponse {
    pub schema_version: u32,
    pub node_id: String,
    pub server_time_unix_ms: u64,
    pub commands: Vec<MeshRemoteCommandRecord>,
    pub total: usize,
}

/// Validates a Hub-issued opaque command identifier (`^cmd-[0-9a-f]{16,32}$`).
pub fn validate_command_id(id: &str) -> Result<(), &'static str> {
    let Some(hex) = id.strip_prefix("cmd-") else {
        return Err("mesh-command-id-invalid");
    };
    if hex.len() < 16
        || hex.len() > 32
        || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("mesh-command-id-invalid");
    }
    Ok(())
}

/// Computes a privacy-safe SHA-256 fingerprint for an arbitrary scope string.
pub fn opaque_sha256_prefix(domain_tag: &str, parts: &[&str], hex_len: usize) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain_tag.as_bytes());
    hasher.update([0u8]);
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    let digest = hasher.finalize();
    let full_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    full_hex[..hex_len.min(full_hex.len())].to_owned()
}

/// Derives a deterministic, privacy-safe, node-scoped opaque runner key (`rn-<24 hex>`).
///
/// Even when two runners share the same numeric `runner_id` across two registration scopes
/// or across two distinct nodes, their derived `runner_key`s are guaranteed distinct without
/// ever leaking raw scope/repo/org names or local filesystem paths to the Hub.
pub fn derive_opaque_runner_key(
    node_salt: &str,
    scope_fingerprint: &str,
    runner_id: u64,
    local_runner_key: &str,
) -> String {
    let id_str = runner_id.to_string();
    let hex = opaque_sha256_prefix(
        "runnermesh-v04a-runner-key-v1",
        &[node_salt, scope_fingerprint, &id_str, local_runner_key],
        24,
    );
    format!("rn-{hex}")
}

/// Computes Hub presence strictly from Hub receipt timestamp (`received_at_unix_ms`) vs Hub clock.
pub fn compute_presence(
    received_at_unix_ms: Option<u64>,
    server_now_unix_ms: u64,
    stale_after_secs: u64,
    offline_after_secs: u64,
) -> (MeshPresenceState, Option<u64>) {
    let Some(received) = received_at_unix_ms else {
        return (MeshPresenceState::Unknown, None);
    };
    let age_secs = server_now_unix_ms.saturating_sub(received) / 1_000;
    let state = if age_secs >= offline_after_secs {
        MeshPresenceState::Offline
    } else if age_secs >= stale_after_secs {
        MeshPresenceState::Stale
    } else {
        MeshPresenceState::Online
    };
    (state, Some(age_secs))
}

/// Computes a conservative `FleetSummary` counting positive runner capacity ONLY from fresh `Online` nodes.
pub fn summarize_fleet(nodes: &[MeshNodeView]) -> FleetSummary {
    let mut summary = FleetSummary {
        total_nodes: nodes.len(),
        ..FleetSummary::default()
    };
    for node in nodes {
        match node.presence {
            MeshPresenceState::Online => summary.online_nodes += 1,
            MeshPresenceState::Stale => summary.stale_nodes += 1,
            MeshPresenceState::Offline => summary.offline_nodes += 1,
            MeshPresenceState::Unknown => summary.unknown_nodes += 1,
        }
        // Only fresh Online non-revoked nodes contribute positive capacity metrics.
        if node.presence == MeshPresenceState::Online && !node.revoked {
            if let Some(snap) = &node.latest_snapshot {
                summary.fresh_online_logical_cpus = summary
                    .fresh_online_logical_cpus
                    .saturating_add(u64::from(snap.host.logical_cpu_count));
                summary.fresh_total_runners += snap.runners.len();
                for r in &snap.runners {
                    if r.worker_busy == Some(true) || r.reachability == MeshRunnerReachability::Busy
                    {
                        summary.fresh_busy_runners += 1;
                    } else if r.reachability == MeshRunnerReachability::Listening
                        && r.worker_busy == Some(false)
                        && r.selector_present == Some(true)
                        && r.desired_enabled
                        && snap.policy.allow_new_work
                    {
                        summary.fresh_admitted_idle_runners += 1;
                    } else if matches!(
                        r.reachability,
                        MeshRunnerReachability::Unknown | MeshRunnerReachability::Unavailable
                    ) || r.selector_present.is_none()
                    {
                        summary.fresh_unknown_runners += 1;
                    }
                }
            }
        }
    }
    summary
}

/// Summarizes a `MeshNodeSnapshotUpload` into one compact `MeshHistoryPoint`.
pub fn history_point_from_snapshot(
    snap: &MeshNodeSnapshotUpload,
    received_at_unix_ms: u64,
) -> MeshHistoryPoint {
    let mut runners_busy = 0usize;
    let mut runners_admitted_idle = 0usize;
    let mut runners_unknown = 0usize;
    for r in &snap.runners {
        if r.worker_busy == Some(true) || r.reachability == MeshRunnerReachability::Busy {
            runners_busy += 1;
        } else if r.reachability == MeshRunnerReachability::Listening
            && r.worker_busy == Some(false)
            && r.selector_present == Some(true)
            && r.desired_enabled
            && snap.policy.allow_new_work
        {
            runners_admitted_idle += 1;
        } else if matches!(
            r.reachability,
            MeshRunnerReachability::Unknown | MeshRunnerReachability::Unavailable
        ) || r.selector_present.is_none()
        {
            runners_unknown += 1;
        }
    }
    MeshHistoryPoint {
        received_at_unix_ms,
        session_epoch: snap.session_epoch,
        sequence: snap.sequence,
        health: snap.health,
        user_mode: snap.policy.user_mode.clone(),
        effective_activity: snap.activity.effective_activity.clone(),
        power_context: snap.activity.power_context.clone(),
        allow_new_work: snap.policy.allow_new_work,
        active_resource_profile: snap.policy.active_resource_profile.clone(),
        resource_control_enabled: snap.policy.resource_control_enabled,
        runners_total: snap.runners.len(),
        runners_busy,
        runners_admitted_idle,
        runners_unknown,
    }
}

/// Validates a stable opaque node identifier (`^[a-z0-9][a-z0-9_-]{3,63}$`).
pub fn validate_node_id(node_id: &str) -> Result<(), &'static str> {
    if node_id.len() < 4 || node_id.len() > MAX_IDENTIFIER_LEN {
        return Err("mesh-node-id-invalid");
    }
    let bytes = node_id.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return Err("mesh-node-id-invalid");
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err("mesh-node-id-invalid");
    }
    Ok(())
}

/// Validates an opaque runner key (`^rn-[0-9a-f]{16,48}$`).
pub fn validate_opaque_runner_key(key: &str) -> Result<(), &'static str> {
    let Some(hex) = key.strip_prefix("rn-") else {
        return Err("mesh-runner-key-invalid");
    };
    if hex.len() < 16
        || hex.len() > 48
        || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("mesh-runner-key-invalid");
    }
    Ok(())
}

/// Validates an optional user-chosen display alias (rejects paths, control chars, secret shapes).
pub fn validate_display_alias(alias: &Option<String>) -> Result<(), &'static str> {
    let Some(value) = alias.as_deref() else {
        return Ok(());
    };
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ALIAS_LEN {
        return Err("mesh-alias-invalid");
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.bytes().any(|b| b.is_ascii_control())
        || looks_like_secret(trimmed)
    {
        return Err("mesh-alias-invalid");
    }
    Ok(())
}

fn validate_short_token(
    value: &str,
    max_len: usize,
    err: &'static str,
) -> Result<(), &'static str> {
    if value.is_empty()
        || value.len() > max_len
        || value.contains('\\')
        || value.contains('/')
        || value.bytes().any(|b| b.is_ascii_control())
        || looks_like_secret(value)
    {
        return Err(err);
    }
    Ok(())
}

/// Conservative check preventing accidental secret tokens in metadata fields.
pub fn looks_like_secret(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.starts_with("ghp_")
        || lower.starts_with("github_pat_")
        || lower.starts_with("gho_")
        || lower.starts_with("rmn_")
        || lower.starts_with("rmb_")
        || lower.starts_with("rmv_")
        || lower.starts_with("rmm_")
        || lower.contains("bearer ")
}

/// Validates a Hub endpoint URL and enforces HTTPS for all non-loopback hosts.
///
/// Rejects query strings, fragments, embedded credentials (`user:pass@`), and non-loopback `http://`.
/// Plain `http://` is permitted ONLY for `127.0.0.1`, `localhost`, or `[::1]` when
/// `allow_insecure_loopback == true`.
pub fn validate_hub_endpoint_url(
    raw_url: &str,
    allow_insecure_loopback: bool,
) -> Result<String, &'static str> {
    let trimmed = raw_url.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.bytes().any(|b| b.is_ascii_control()) {
        return Err("mesh-hub-url-invalid");
    }
    if trimmed.contains('?') || trimmed.contains('#') || trimmed.contains('@') {
        return Err("mesh-hub-url-invalid");
    }
    let (is_https, rest) = if let Some(rest) = trimmed.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err("mesh-hub-url-scheme-unsupported");
    };
    if rest.is_empty() || rest.contains(char::is_whitespace) {
        return Err("mesh-hub-url-invalid");
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err("mesh-hub-url-invalid");
    }
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some(end) = bracketed.find(']') else {
            return Err("mesh-hub-url-invalid");
        };
        let after = &bracketed[end + 1..];
        if !after.is_empty() {
            let Some(port_str) = after.strip_prefix(':') else {
                return Err("mesh-hub-url-invalid");
            };
            if port_str.parse::<u16>().is_err() {
                return Err("mesh-hub-url-invalid");
            }
        }
        format!("[{}]", bracketed[..end].to_ascii_lowercase())
    } else {
        let mut parts = authority.split(':');
        let h = parts.next().unwrap_or("");
        if let Some(port_str) = parts.next() {
            if port_str.parse::<u16>().is_err() {
                return Err("mesh-hub-url-invalid");
            }
        }
        if parts.next().is_some() || h.is_empty() {
            return Err("mesh-hub-url-invalid");
        }
        h.to_ascii_lowercase()
    };

    let is_loopback = host == "127.0.0.1" || host == "localhost" || host == "[::1]";
    if !is_https {
        if !is_loopback {
            return Err("mesh-hub-tls-required");
        }
        if !allow_insecure_loopback {
            return Err("mesh-hub-loopback-http-not-enabled");
        }
    }
    Ok(trimmed.to_owned())
}

impl NodeRegisterRequest {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != MESH_PROTOCOL_SCHEMA_VERSION {
            return Err("mesh-schema-version-unsupported");
        }
        validate_node_id(&self.node_id)?;
        validate_display_alias(&self.display_alias)?;
        validate_short_token(&self.agent_version, 48, "mesh-agent-version-invalid")?;
        Ok(())
    }
}

impl MeshNodeSnapshotUpload {
    /// Returns `true` if any additive v0.6 optional fields are populated.
    pub fn has_v06_extensions(&self) -> bool {
        self.host.environment.is_some()
            || self.host.load_avg_1m_x100.is_some()
            || self.host.parent_node_id.is_some()
            || self.host.gpu_utilization_percent.is_some()
            || self.host.non_runner_cpu_percent.is_some()
            || self.resource_capabilities.cgroup_v2_cpu_max.is_some()
            || self
                .resource_capabilities
                .cgroup_v2_memory_current
                .is_some()
            || self.resource_capabilities.cgroup_v2_memory_high.is_some()
            || self.resource_capabilities.cgroup_v2_delegation.is_some()
    }

    /// Returns a backwards-compatible copy with v0.6 additive optional fields cleared
    /// so rolling-upgrade nodes can interoperate with strict `0.5.0-rc.1` Hubs.
    pub fn without_v06_extensions(&self) -> Self {
        let mut copy = self.clone();
        copy.host.environment = None;
        copy.host.load_avg_1m_x100 = None;
        copy.host.parent_node_id = None;
        copy.host.gpu_utilization_percent = None;
        copy.host.non_runner_cpu_percent = None;
        copy.resource_capabilities.cgroup_v2_cpu_max = None;
        copy.resource_capabilities.cgroup_v2_memory_current = None;
        copy.resource_capabilities.cgroup_v2_memory_high = None;
        copy.resource_capabilities.cgroup_v2_delegation = None;
        copy
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != MESH_PROTOCOL_SCHEMA_VERSION {
            return Err("mesh-schema-version-unsupported");
        }
        validate_node_id(&self.node_id)?;
        validate_display_alias(&self.display_alias)?;
        if self.session_epoch == 0
            || self.session_epoch > i64::MAX as u64
            || self.sequence == 0
            || self.sequence > i64::MAX as u64
        {
            return Err("mesh-sequence-invalid");
        }
        validate_short_token(&self.agent_version, 48, "mesh-agent-version-invalid")?;
        validate_short_token(&self.agent_commit, 64, "mesh-agent-commit-invalid")?;
        if let Some(code) = &self.health_reason_code {
            validate_short_token(code, MAX_REASON_CODE_LEN, "mesh-reason-code-invalid")?;
        }
        validate_short_token(&self.host.os, 32, "mesh-host-field-invalid")?;
        validate_short_token(&self.host.arch, 32, "mesh-host-field-invalid")?;
        if self.host.cpu_utilization_percent.is_some_and(|p| p > 100) {
            return Err("mesh-host-field-invalid");
        }
        if let Some(env) = self.host.environment.as_deref() {
            if !matches!(
                env,
                "windows-workstation"
                    | "linux-server"
                    | "linux-wsl2"
                    | "linux-workstation"
                    | "macos-workstation"
            ) {
                return Err("mesh-host-field-invalid");
            }
        }
        if self.host.load_avg_1m_x100.is_some_and(|v| v > 1_000_000) {
            return Err("mesh-host-field-invalid");
        }
        if let Some(parent_id) = self.host.parent_node_id.as_deref() {
            validate_node_id(parent_id).map_err(|_| "mesh-host-field-invalid")?;
            if parent_id == self.node_id {
                return Err("mesh-host-field-invalid");
            }
        }
        if self.host.gpu_utilization_percent.is_some_and(|p| p > 100) {
            return Err("mesh-host-field-invalid");
        }
        if self.host.non_runner_cpu_percent.is_some_and(|p| p > 100) {
            return Err("mesh-host-field-invalid");
        }
        validate_short_token(
            &self.activity.engine_mode,
            48,
            "mesh-activity-field-invalid",
        )?;
        validate_short_token(
            &self.activity.effective_activity,
            48,
            "mesh-activity-field-invalid",
        )?;
        validate_short_token(
            &self.activity.power_context,
            48,
            "mesh-activity-field-invalid",
        )?;
        validate_short_token(
            &self.activity.session_context,
            48,
            "mesh-activity-field-invalid",
        )?;
        if self.activity.battery_percent.is_some_and(|p| p > 100) {
            return Err("mesh-activity-field-invalid");
        }
        validate_short_token(&self.policy.user_mode, 48, "mesh-policy-field-invalid")?;
        validate_short_token(&self.policy.zen, 48, "mesh-policy-field-invalid")?;
        validate_short_token(
            &self.policy.desired_node_state,
            48,
            "mesh-policy-field-invalid",
        )?;
        if let Some(achieved) = &self.policy.achieved_node_state {
            validate_short_token(achieved, 48, "mesh-policy-field-invalid")?;
        }
        validate_short_token(
            &self.policy.active_resource_profile,
            48,
            "mesh-policy-field-invalid",
        )?;
        validate_short_token(
            &self.policy.reason_code,
            MAX_REASON_CODE_LEN,
            "mesh-reason-code-invalid",
        )?;
        validate_short_token(
            &self.resource_capabilities.job_object_cpu_rate,
            48,
            "mesh-capability-field-invalid",
        )?;
        validate_short_token(
            &self.resource_capabilities.process_priority,
            48,
            "mesh-capability-field-invalid",
        )?;
        validate_short_token(
            &self.resource_capabilities.eco_qos,
            48,
            "mesh-capability-field-invalid",
        )?;
        validate_short_token(
            &self.resource_capabilities.memory_monitoring,
            48,
            "mesh-capability-field-invalid",
        )?;
        for cap in [
            self.resource_capabilities.cgroup_v2_cpu_max.as_deref(),
            self.resource_capabilities
                .cgroup_v2_memory_current
                .as_deref(),
            self.resource_capabilities.cgroup_v2_memory_high.as_deref(),
            self.resource_capabilities.cgroup_v2_delegation.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            validate_short_token(cap, 48, "mesh-capability-field-invalid")?;
        }
        if let Some(supply) = &self.supply_profile {
            supply.validate()?;
        }
        if self.runners.len() > MAX_RUNNERS_PER_NODE {
            return Err("mesh-too-many-runners");
        }
        let mut seen_keys = BTreeSet::new();
        for runner in &self.runners {
            validate_opaque_runner_key(&runner.runner_key)?;
            if !seen_keys.insert(runner.runner_key.as_str()) {
                return Err("mesh-duplicate-runner-key");
            }
            validate_short_token(&runner.backend_kind, 32, "mesh-runner-field-invalid")?;
            validate_short_token(
                &runner.admission_sync_state,
                32,
                "mesh-runner-field-invalid",
            )?;
            if let Some(profile) = &runner.resource_target_profile {
                validate_short_token(profile, 48, "mesh-runner-field-invalid")?;
            }
            if let Some(state) = &runner.resource_effective_state {
                validate_short_token(state, 48, "mesh-runner-field-invalid")?;
            }
            if runner.effective_cpu_max_percent.is_some_and(|p| p > 100) {
                return Err("mesh-runner-field-invalid");
            }
            if let Some(code) = &runner.reason_code {
                validate_short_token(code, MAX_REASON_CODE_LEN, "mesh-reason-code-invalid")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_runner_key_prevents_same_numeric_id_collisions_across_scopes_and_nodes() {
        let scope_a = opaque_sha256_prefix("scope", &["org-a", "repo-a"], 32);
        let scope_b = opaque_sha256_prefix("scope", &["org-b", "repo-b"], 32);
        let key_a = derive_opaque_runner_key("salt-node-1", &scope_a, 2, "local-a");
        let key_b = derive_opaque_runner_key("salt-node-1", &scope_b, 2, "local-b");
        let key_node2 = derive_opaque_runner_key("salt-node-2", &scope_a, 2, "local-a");

        assert_ne!(key_a, key_b);
        assert_ne!(key_a, key_node2);
        assert!(validate_opaque_runner_key(&key_a).is_ok());
        assert!(!key_a.contains("org-a"));
        assert!(!key_a.contains("repo-a"));
    }

    #[test]
    fn hub_url_enforces_tls_off_loopback_and_rejects_query_credentials() {
        assert!(validate_hub_endpoint_url("https://hub.internal.example:8443", false).is_ok());
        assert_eq!(
            validate_hub_endpoint_url("http://hub.internal.example:8787", true),
            Err("mesh-hub-tls-required")
        );
        assert_eq!(
            validate_hub_endpoint_url("http://127.0.0.1:8787", false),
            Err("mesh-hub-loopback-http-not-enabled")
        );
        assert!(validate_hub_endpoint_url("http://127.0.0.1:8787", true).is_ok());
        assert!(validate_hub_endpoint_url("http://localhost:8787", true).is_ok());
        assert!(validate_hub_endpoint_url("http://[::1]:8787", true).is_ok());
        assert!(validate_hub_endpoint_url("https://hub.example/?token=abc", false).is_err());
        assert!(validate_hub_endpoint_url("https://user:pass@hub.example", false).is_err());
    }

    #[test]
    fn presence_uses_hub_receipt_clock_and_fleet_summary_excludes_stale_nodes() {
        assert_eq!(
            compute_presence(Some(100_000), 110_000, 45, 120),
            (MeshPresenceState::Online, Some(10))
        );
        assert_eq!(
            compute_presence(Some(100_000), 150_000, 45, 120),
            (MeshPresenceState::Stale, Some(50))
        );
        assert_eq!(
            compute_presence(Some(100_000), 230_000, 45, 120),
            (MeshPresenceState::Offline, Some(130))
        );
        assert_eq!(
            compute_presence(None, 230_000, 45, 120),
            (MeshPresenceState::Unknown, None)
        );
        // Client clock skew cannot fool compute_presence (monotonic saturating_sub on Hub timestamps).
        assert_eq!(
            compute_presence(Some(250_000), 230_000, 45, 120),
            (MeshPresenceState::Online, Some(0))
        );

        let runner = MeshRunnerSummary {
            runner_key: derive_opaque_runner_key("s", "f", 1, "k"),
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
            memory_working_set_mib: Some(128),
            reason_code: None,
        };
        let snap = MeshNodeSnapshotUpload {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: "node-aaaa1111bbbb2222".to_owned(),
            display_alias: Some("workstation-1".to_owned()),
            session_epoch: 1,
            sequence: 1,
            agent_version: "0.4.0-rc.1".to_owned(),
            agent_commit: "a".repeat(40),
            observed_at_unix_ms: 100_000,
            health: MeshHealthState::Healthy,
            health_reason_code: None,
            host: MeshHostSummary {
                os: "windows".to_owned(),
                arch: "x86_64".to_owned(),
                logical_cpu_count: 8,
                windows_build: Some(29728),
                cpu_utilization_percent: Some(12),
                memory_total_mib: Some(32768),
                memory_available_mib: Some(20000),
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
            runners: vec![runner],
            supply_profile: None,
        };
        assert!(snap.validate().is_ok());

        let stale_node = MeshNodeView {
            node_id: snap.node_id.clone(),
            display_alias: snap.display_alias.clone(),
            presence: MeshPresenceState::Stale,
            revoked: false,
            registered_at_unix_ms: 1000,
            current_session_epoch: 1,
            last_sequence: 1,
            received_at_unix_ms: Some(100_000),
            age_seconds: Some(60),
            latest_snapshot: Some(snap.clone()),
        };
        let online_node = MeshNodeView {
            presence: MeshPresenceState::Online,
            age_seconds: Some(5),
            ..stale_node.clone()
        };
        let summary = summarize_fleet(&[stale_node, online_node]);
        assert_eq!(summary.total_nodes, 2);
        assert_eq!(summary.online_nodes, 1);
        assert_eq!(summary.stale_nodes, 1);
        // Only the fresh Online node contributes positive runner & CPU capacity!
        assert_eq!(summary.fresh_admitted_idle_runners, 1);
        assert_eq!(summary.fresh_online_logical_cpus, 8);

        // B2: sequence/epoch exceeding i64::MAX must be rejected before SQLite wraparound.
        let mut wrap_seq = snap.clone();
        wrap_seq.sequence = (i64::MAX as u64) + 1;
        assert_eq!(wrap_seq.validate(), Err("mesh-sequence-invalid"));

        // M4: oversized enum/token string fields must be rejected to prevent history bloat.
        let mut bloated = snap.clone();
        bloated.activity.effective_activity = "A".repeat(128);
        assert_eq!(bloated.validate(), Err("mesh-activity-field-invalid"));
    }

    #[test]
    fn remote_command_allowlist_and_receipt_validation_enforce_bounds() {
        let valid_cmd = CreateRemoteCommandRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            idempotency_key: Some("op-1234".to_owned()),
            ttl_secs: 120,
            expected_policy_revision: Some(4),
            kind: MeshRemoteCommandKind::SetMode {
                mode: "work".to_owned(),
            },
        };
        assert!(valid_cmd.validate().is_ok());

        let bad_mode = CreateRemoteCommandRequest {
            kind: MeshRemoteCommandKind::SetMode {
                mode: "shell-exec".to_owned(),
            },
            ..valid_cmd.clone()
        };
        assert_eq!(bad_mode.validate(), Err("mesh-command-mode-invalid"));

        let bad_ttl = CreateRemoteCommandRequest {
            ttl_secs: 5,
            ..valid_cmd.clone()
        };
        assert_eq!(bad_ttl.validate(), Err("mesh-command-ttl-out-of-range"));

        let secret_reason = CreateRemoteCommandRequest {
            kind: MeshRemoteCommandKind::SuspendAdmission {
                reason_code: "rmm_secret_leak".to_owned(),
            },
            ..valid_cmd
        };
        assert_eq!(secret_reason.validate(), Err("mesh-reason-code-invalid"));

        let valid_receipt = CommandReceiptRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            command_id: "cmd-0123456789abcdef".to_owned(),
            status: MeshCommandStatus::Applied,
            reason_code: "remote-mode-applied".to_owned(),
            observed_policy_revision: Some(5),
            observed_user_mode: Some("work".to_owned()),
            observed_allow_new_work: Some(true),
            executed_at_unix_ms: 1_700_000_000_000,
        };
        assert!(valid_receipt.validate().is_ok());

        let pending_receipt = CommandReceiptRequest {
            status: MeshCommandStatus::Pending,
            ..valid_receipt
        };
        assert_eq!(
            pending_receipt.validate(),
            Err("mesh-receipt-status-invalid")
        );
        assert!(looks_like_secret("rmm_abcdef"));
    }

    #[test]
    fn v05_and_v06_snapshot_payloads_interoperate_bidirectionally() {
        // 1. A 0.5.0-rc.1 payload (lacking environment, load_avg_1m_x100, and cgroup_v2_* fields)
        //    MUST decode and validate cleanly on a 0.6.0-rc.1 Hub.
        let v05_json = r#"{
            "schema_version": 1,
            "node_id": "node-0500000000000001",
            "display_alias": "dev-node-a",
            "session_epoch": 1,
            "sequence": 42,
            "agent_version": "0.5.0-rc.1",
            "agent_commit": "0a20cc6d5ce023906b9f59177cdac7803b1822fd",
            "observed_at_unix_ms": 1700000000000,
            "health": "HEALTHY",
            "host": {
                "os": "windows",
                "arch": "x86_64",
                "logical_cpu_count": 8,
                "windows_build": 26100,
                "cpu_utilization_percent": 15,
                "memory_total_mib": 32768,
                "memory_available_mib": 24000
            },
            "activity": {
                "engine_mode": "enhanced-auto",
                "effective_activity": "IDLE",
                "power_context": "AC",
                "battery_percent": 100,
                "session_context": "UNLOCKED",
                "evidence_fresh": true
            },
            "policy": {
                "user_mode": "auto",
                "zen": "disabled",
                "desired_node_state": "FULL",
                "achieved_node_state": "FULL",
                "allow_new_work": true,
                "active_resource_profile": "idle",
                "resource_control_enabled": false,
                "reason_code": "auto-verified-idle",
                "policy_revision": 2,
                "remote_control_enabled": true
            },
            "resource_capabilities": {
                "job_object_cpu_rate": "SUPPORTED",
                "process_priority": "SUPPORTED",
                "eco_qos": "SUPPORTED",
                "memory_monitoring": "SUPPORTED",
                "requires_elevation": false
            },
            "runners": [],
            "supply_profile": {
                "coordination_enabled": true,
                "max_admitted_runners": 1,
                "battery_contribution_allowed": false,
                "priority_weight": 100,
                "capability_tags": ["windows-x64"]
            }
        }"#;
        let decoded_v05: MeshNodeSnapshotUpload = serde_json::from_str(v05_json).unwrap();
        assert!(decoded_v05.validate().is_ok());
        assert_eq!(decoded_v05.host.environment, None);
        assert_eq!(decoded_v05.host.load_avg_1m_x100, None);
        assert_eq!(decoded_v05.resource_capabilities.cgroup_v2_cpu_max, None);

        // 2. A 0.6.0-rc.1 Linux server payload populates additive fields and validates cleanly.
        let mut v06 = decoded_v05.clone();
        v06.agent_version = "0.6.0-rc.1".to_owned();
        v06.host.os = "linux".to_owned();
        v06.host.windows_build = None;
        v06.host.environment = Some("linux-server".to_owned());
        v06.host.load_avg_1m_x100 = Some(142);
        v06.resource_capabilities.cgroup_v2_cpu_max = Some("SUPPORTED".to_owned());
        v06.resource_capabilities.cgroup_v2_memory_current = Some("SUPPORTED".to_owned());
        v06.resource_capabilities.cgroup_v2_memory_high = Some("SUPPORTED".to_owned());
        v06.resource_capabilities.cgroup_v2_delegation = Some("SUPPORTED".to_owned());
        assert!(v06.validate().is_ok());

        // 2b. A 1.2.1 macOS Apple Silicon payload validates cleanly.
        let mut mac = v06.clone();
        mac.agent_version = "1.2.1".to_owned();
        mac.host.os = "macos".to_owned();
        mac.host.arch = "aarch64".to_owned();
        mac.host.environment = Some("macos-workstation".to_owned());
        assert!(mac.validate().is_ok());

        // Reject invalid environment token.
        let mut bad_env = v06.clone();
        bad_env.host.environment = Some("rmn_secret".to_owned());
        assert_eq!(bad_env.validate(), Err("mesh-host-field-invalid"));

        // 3. Simulated 0.5.0-rc.1 Hub decoder:
        //    - Lenient 0.5 decoder decodes full 0.6 payload directly.
        //    - Strict deny_unknown_fields 0.5 decoder decodes `without_v06_extensions()` cleanly.
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct StrictV05Host {
            os: String,
            arch: String,
            logical_cpu_count: u32,
            #[serde(default)]
            windows_build: Option<u32>,
            #[serde(default)]
            cpu_utilization_percent: Option<u8>,
            #[serde(default)]
            memory_total_mib: Option<u64>,
            #[serde(default)]
            memory_available_mib: Option<u64>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct StrictV05Caps {
            job_object_cpu_rate: String,
            process_priority: String,
            eco_qos: String,
            memory_monitoring: String,
            requires_elevation: bool,
        }
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct LenientV05Host {
            os: String,
            arch: String,
            logical_cpu_count: u32,
        }

        let v06_host_json = serde_json::to_string(&v06.host).unwrap();
        let lenient_host: LenientV05Host = serde_json::from_str(&v06_host_json).unwrap();
        assert_eq!(lenient_host.os, "linux");

        let compat = v06.without_v06_extensions();
        let compat_host_json = serde_json::to_string(&compat.host).unwrap();
        let compat_caps_json = serde_json::to_string(&compat.resource_capabilities).unwrap();
        let strict_host: StrictV05Host = serde_json::from_str(&compat_host_json).unwrap();
        let strict_caps: StrictV05Caps = serde_json::from_str(&compat_caps_json).unwrap();
        assert_eq!(strict_host.os, "linux");
        assert!(!strict_caps.requires_elevation);

        // 4. v0.6-B shared-host & perception extensions validate bounds and interoperate.
        let mut v06b = v06.clone();
        v06b.agent_version = "0.6.0-rc.2".to_owned();
        v06b.host.environment = Some("linux-wsl2".to_owned());
        v06b.host.parent_node_id = Some("node-0600000000000099".to_owned());
        v06b.host.gpu_utilization_percent = Some(37);
        v06b.host.non_runner_cpu_percent = Some(14);
        assert!(v06b.validate().is_ok());
        assert!(v06b.has_v06_extensions());
        let stripped = v06b.without_v06_extensions();
        assert!(!stripped.has_v06_extensions());
        let _: StrictV05Host =
            serde_json::from_str(&serde_json::to_string(&stripped.host).unwrap()).unwrap();

        let mut self_parent = v06b.clone();
        self_parent.host.parent_node_id = Some(self_parent.node_id.clone());
        assert_eq!(self_parent.validate(), Err("mesh-host-field-invalid"));

        let mut bad_parent = v06b.clone();
        bad_parent.host.parent_node_id = Some("../bad/path".to_owned());
        assert_eq!(bad_parent.validate(), Err("mesh-host-field-invalid"));

        let mut bad_gpu = v06b.clone();
        bad_gpu.host.gpu_utilization_percent = Some(101);
        assert_eq!(bad_gpu.validate(), Err("mesh-host-field-invalid"));

        let mut bad_non_runner = v06b;
        bad_non_runner.host.non_runner_cpu_percent = Some(105);
        assert_eq!(bad_non_runner.validate(), Err("mesh-host-field-invalid"));
    }

    #[test]
    fn v07_demand_elasticity_and_quiet_hours_contracts_validate_and_decode_legacy() {
        // Legacy v0.5/v0.6 CoordinationPolicy JSON without v0.7 fields decodes cleanly.
        let legacy_policy_json = r#"{
            "enabled": true,
            "target_warm_admitted_runners": 2,
            "min_switch_cooldown_secs": 120,
            "lease_ttl_secs": 180,
            "max_commands_per_hour": 24,
            "prefer_ac_power": true,
            "max_host_cpu_percent": 80,
            "required_capability_tags": ["linux-x64"]
        }"#;
        let policy: CoordinationPolicy = serde_json::from_str(legacy_policy_json).unwrap();
        assert!(policy.validate().is_ok());
        assert!(!policy.demand_elasticity_enabled);
        assert_eq!(policy.min_warm_admitted_runners, DEFAULT_MIN_WARM_RUNNERS);
        assert_eq!(policy.max_warm_admitted_runners, DEFAULT_MAX_WARM_RUNNERS);
        assert!(policy.quiet_hours.is_empty());

        // DemandSignalRequest rejects secret-like source IDs, excessive queued_jobs, and bad TTLs.
        let good_signal = DemandSignalRequest {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            queued_jobs: 3,
            capability_tags: vec!["linux-x64".to_owned()],
            ttl_secs: 60,
            source_id: "webhook-bridge-01".to_owned(),
        };
        assert!(good_signal.validate().is_ok());

        let mut bad_source = good_signal.clone();
        bad_source.source_id = "ghp_secretvalue".to_owned();
        assert_eq!(bad_source.validate(), Err("coord-demand-source-id-invalid"));

        let mut bad_ttl = good_signal.clone();
        bad_ttl.ttl_secs = 5;
        assert_eq!(bad_ttl.validate(), Err("coord-demand-ttl-out-of-range"));

        let mut bad_jobs = good_signal;
        bad_jobs.queued_jobs = MAX_DEMAND_QUEUED_JOBS + 1;
        assert_eq!(
            bad_jobs.validate(),
            Err("coord-demand-queued-jobs-out-of-range")
        );

        // QuietHoursRule overnight wrap-around & UTC offset evaluation.
        // 1970-01-05 is Monday (day 1): 4 days * 86400s = 345_600s.
        let mon_2300_utc_ms = (4 * 86_400 + 23 * 3_600) * 1_000;
        let tue_0300_utc_ms = (5 * 86_400 + 3 * 3_600) * 1_000;
        let tue_0800_utc_ms = (5 * 86_400 + 8 * 3_600) * 1_000;
        let overnight = QuietHoursRule {
            id: "overnight-boost".to_owned(),
            enabled: true,
            days_of_week: vec![1], // Monday night -> Tuesday morning
            start_hhmm: "22:00".to_owned(),
            end_hhmm: "07:00".to_owned(),
            utc: true,
            local_utc_offset_minutes: 0,
            weight_multiplier_percent: 150,
            prefer_work_profile: false,
        };
        assert!(overnight.validate().is_ok());
        assert_eq!(
            evaluate_quiet_hours(std::slice::from_ref(&overnight), mon_2300_utc_ms)
                .map(|m| (m.rule_id, m.weight_multiplier_percent)),
            Some(("overnight-boost".to_owned(), 150))
        );
        assert_eq!(
            evaluate_quiet_hours(std::slice::from_ref(&overnight), tue_0300_utc_ms)
                .map(|m| m.rule_id),
            Some("overnight-boost".to_owned())
        );
        assert!(evaluate_quiet_hours(&[overnight], tue_0800_utc_ms).is_none());

        // Daytime quiet hours with UTC+8 offset: 01:30 UTC == 09:30 UTC+8.
        let mon_0130_utc_ms = (4 * 86_400 + 3_600 + 1_800) * 1_000;
        let daytime = QuietHoursRule {
            id: "workday-quiet".to_owned(),
            enabled: true,
            days_of_week: vec![1, 2, 3, 4, 5],
            start_hhmm: "09:00".to_owned(),
            end_hhmm: "18:00".to_owned(),
            utc: false,
            local_utc_offset_minutes: 480,
            weight_multiplier_percent: 50,
            prefer_work_profile: true,
        };
        assert!(daytime.validate().is_ok());
        let matched = evaluate_quiet_hours(&[daytime], mon_0130_utc_ms).unwrap();
        assert_eq!(matched.rule_id, "workday-quiet");
        assert_eq!(matched.weight_multiplier_percent, 50);
        assert!(matched.prefer_work_profile);
    }
}
