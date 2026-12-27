use std::fmt;

use serde::{de, Deserialize, Deserializer, Serialize};

use crate::{AdmissionControlSnapshot, NodeState, UserMode};

/// The observed lifecycle phase of the official runner.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RunnerPhase {
    Stopped,
    Starting,
    Listening,
    Busy,
    DrainPending,
    Stopping,
    Unknown,
}

impl fmt::Display for RunnerPhase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Stopped => "STOPPED",
            Self::Starting => "STARTING",
            Self::Listening => "LISTENING",
            Self::Busy => "BUSY",
            Self::DrainPending => "DRAIN_PENDING",
            Self::Stopping => "STOPPING",
            Self::Unknown => "UNKNOWN",
        };

        formatter.write_str(name)
    }
}

/// A normalized, non-localized policy reason code.
///
/// Reason codes are lowercase kebab-case tokens so that every frontend can
/// present its own localized explanation without changing machine semantics.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ReasonCode(String);

impl ReasonCode {
    pub fn new(value: impl Into<String>) -> Result<Self, &'static str> {
        let value = value.into();
        validate_kebab_token(&value).map(|()| Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ReasonCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ReasonCode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)
            .and_then(|value| Self::new(value).map_err(de::Error::custom))
    }
}

/// A stable identifier for a normalized probe.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ProbeId(String);

impl ProbeId {
    pub fn new(value: impl Into<String>) -> Result<Self, &'static str> {
        let value = value.into();
        validate_kebab_token(&value).map(|()| Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProbeId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ProbeId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)
            .and_then(|value| Self::new(value).map_err(de::Error::custom))
    }
}

fn validate_kebab_token(value: &str) -> Result<(), &'static str> {
    if value.is_empty() {
        return Err("must not be empty");
    }

    let mut previous_was_hyphen = false;
    for character in value.chars() {
        if character == '-' {
            if previous_was_hyphen {
                return Err("must not contain adjacent hyphens");
            }
            previous_was_hyphen = true;
        } else if character.is_ascii_lowercase() || character.is_ascii_digit() {
            previous_was_hyphen = false;
        } else {
            return Err("must use lowercase ASCII letters, digits, and hyphens only");
        }
    }

    if value.starts_with('-') || value.ends_with('-') {
        return Err("must not start or end with a hyphen");
    }

    Ok(())
}

/// The Agent's admission result. This is an intent-level contract; it does not
/// itself mutate the official runner.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AdmissionDecision {
    pub allow_new_work: bool,
    pub desired_node_state: NodeState,
    pub reason_code: ReasonCode,
    pub drain_requested: bool,
}

/// The persistent human-exclusive override layered above [`UserMode`].
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ZenOverride {
    Disabled,
    Enabled,
}

impl fmt::Display for ZenOverride {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Disabled => "disabled",
            Self::Enabled => "enabled",
        };

        formatter.write_str(name)
    }
}

/// Health of the Agent control plane, independent from runner connectivity.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AgentHealth {
    Starting,
    Healthy,
    Degraded,
    Unhealthy,
}

impl fmt::Display for AgentHealth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Starting => "STARTING",
            Self::Healthy => "HEALTHY",
            Self::Degraded => "DEGRADED",
            Self::Unhealthy => "UNHEALTHY",
        };

        formatter.write_str(name)
    }
}

/// Connection kinds exposed by the v0.1 control plane.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkKind {
    GithubActions,
}

impl fmt::Display for LinkKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("github-actions")
    }
}

/// Evidence-based state of a remote connection.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LinkState {
    Connected,
    Connecting,
    Disconnected,
    Unknown,
    NotConfigured,
}

impl fmt::Display for LinkState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Connected => "CONNECTED",
            Self::Connecting => "CONNECTING",
            Self::Disconnected => "DISCONNECTED",
            Self::Unknown => "UNKNOWN",
            Self::NotConfigured => "NOT_CONFIGURED",
        };

        formatter.write_str(name)
    }
}

/// Typed connection evidence. Details are represented by machine reason codes,
/// never frontend strings or a generic `remote_connected` boolean.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LinkSnapshot {
    pub kind: LinkKind,
    pub state: LinkState,
    pub reason_code: Option<ReasonCode>,
}

/// Runtime state of a configured probe. Disabled configuration is represented
/// separately by [`ProbeSnapshot::enabled`].
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProbeRuntimeState {
    Active,
    Inactive,
    Unknown,
    Unavailable,
    Suspended,
}

impl fmt::Display for ProbeRuntimeState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Active => "ACTIVE",
            Self::Inactive => "INACTIVE",
            Self::Unknown => "UNKNOWN",
            Self::Unavailable => "UNAVAILABLE",
            Self::Suspended => "SUSPENDED",
        };

        formatter.write_str(name)
    }
}

/// Health of a probe implementation, separate from its observation and
/// configured enablement.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProbeHealth {
    Healthy,
    Degraded,
    Unavailable,
}

impl fmt::Display for ProbeHealth {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Healthy => "HEALTHY",
            Self::Degraded => "DEGRADED",
            Self::Unavailable => "UNAVAILABLE",
        };

        formatter.write_str(name)
    }
}

/// Hard-safety evidence evaluated before Zen, manual modes, and Auto Lite.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HardSafetyState {
    Clear,
    Unsafe,
    Unknown,
}

/// Normalized probe evidence for policy, CLI, and Tray consumers.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProbeSnapshot {
    pub id: ProbeId,
    pub enabled: bool,
    pub health: ProbeHealth,
    pub runtime_state: ProbeRuntimeState,
    pub reason_code: Option<ReasonCode>,
}

/// The presentation theme selected by the user.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemePreference {
    System,
    Light,
    Dark,
}

/// The presentation language selected by the user.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum LanguagePreference {
    #[serde(rename = "system")]
    System,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

/// The actual palette selected for presentation after resolving a user
/// preference against the current user session. This is runtime observation,
/// never a replacement for the persisted [`ThemePreference`].
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum EffectiveTheme {
    Light,
    Dark,
    /// Windows high-contrast/accessibility colors take precedence over a
    /// requested custom palette.
    SystemAccessible,
}

/// The actual locale selected for presentation after resolving a user
/// preference against the current user's UI-language list.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum EffectiveLocale {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

/// Read-only current-user presentation facts supplied by a platform observer.
/// They are reconstructable observations, not user intent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SystemPreferences {
    pub theme: EffectiveTheme,
    pub locale: EffectiveLocale,
}

impl Default for SystemPreferences {
    fn default() -> Self {
        Self {
            theme: EffectiveTheme::Light,
            locale: EffectiveLocale::EnUs,
        }
    }
}

/// The resolved values frontends actually render. The accompanying
/// [`UiPreferences`] fields retain the user-selected machine contract.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct EffectiveUiPreferences {
    pub theme: EffectiveTheme,
    pub locale: EffectiveLocale,
}

/// Preferences that affect presentation only.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct UiPreferences {
    pub theme: ThemePreference,
    pub language: LanguagePreference,
    /// Whether the native tray may show localized contextual option hints.
    /// Missing values deserialize as enabled to preserve the v0.1 default for
    /// existing sandbox configuration files.
    #[serde(default = "menu_hints_default")]
    pub menu_hints_enabled: bool,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            language: LanguagePreference::System,
            menu_hints_enabled: true,
        }
    }
}

impl UiPreferences {
    /// Resolves presentation at runtime without rewriting the stored user
    /// choices (`system` remains `system` in JSON/configuration).
    pub fn resolve(&self, system: SystemPreferences) -> EffectiveUiPreferences {
        EffectiveUiPreferences {
            theme: match self.theme {
                ThemePreference::System => system.theme,
                ThemePreference::Light => EffectiveTheme::Light,
                ThemePreference::Dark => EffectiveTheme::Dark,
            },
            locale: match self.language {
                LanguagePreference::System => system.locale,
                LanguagePreference::ZhCn => EffectiveLocale::ZhCn,
                LanguagePreference::EnUs => EffectiveLocale::EnUs,
            },
        }
    }
}

const fn menu_hints_default() -> bool {
    true
}

/// Immutable build identity rendered by frontends without consulting their own
/// version state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BuildProvenance {
    pub version: String,
    pub commit: String,
    pub channel: String,
    pub target: String,
}

/// The authoritative machine snapshot consumed by every frontend.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentSnapshot {
    pub schema_version: u32,
    pub build: BuildProvenance,
    pub health: AgentHealth,
    /// Machine reason for the current control-plane health, including
    /// reconstructable host-observation evidence.
    pub health_reason_code: Option<ReasonCode>,
    pub zen: ZenOverride,
    pub user_mode: UserMode,
    /// Policy target. Transitional/achieved admission truth is separate.
    pub desired_node_state: NodeState,
    /// Present only when the composite remote/local evidence proves a stable
    /// v0.1 node state. Withdrawal transitions deliberately serialize `null`.
    pub achieved_node_state: Option<NodeState>,
    pub admission: AdmissionDecision,
    pub admission_control: AdmissionControlSnapshot,
    pub runner_phase: RunnerPhase,
    pub links: Vec<LinkSnapshot>,
    pub probes: Vec<ProbeSnapshot>,
    pub ui_preferences: UiPreferences,
    /// Runtime resolution of the persisted presentation preferences.
    pub effective_ui_preferences: EffectiveUiPreferences,
    pub start_on_login_preference: bool,
    pub auto_idle_threshold_seconds: u64,
    pub update_checks_enabled: bool,
    /// Persisted per-mode Windows native resource coexistence configuration.
    #[serde(default)]
    pub resource_policy: crate::ResourcePolicyConfig,
    /// Dynamically probed host capabilities for Windows native resource control.
    #[serde(default)]
    pub resource_capabilities: crate::ResourceControlCapabilities,
    /// Resolved active resource profile for the current workstation mode/Zen/probes.
    #[serde(default)]
    pub active_resource_profile: crate::ResourcePolicyProfileKey,
    /// Machine reason explaining how `active_resource_profile` was selected.
    #[serde(default)]
    pub active_resource_reason_code: Option<ReasonCode>,
    /// Per-runner target vs kernel-verified effective resource control statuses.
    #[serde(default)]
    pub runner_resource_controls: Vec<crate::RunnerResourceControlStatus>,
    /// Persisted v0.3 Intelligent Auto policy configuration (opt-in; defaults to legacy Auto Lite).
    #[serde(default)]
    pub auto_policy: crate::AutoPolicyConfig,
    /// Current normalized effective activity, power, session, and freshness status.
    #[serde(default)]
    pub auto_policy_status: crate::AutoPolicyStatus,
    /// Bounded redacted recent policy transition events (max 100 entries).
    #[serde(default)]
    pub policy_history: Vec<crate::PolicyDecisionEvent>,
    /// Non-blocking remote admission selector synchronization statuses.
    #[serde(default)]
    pub admission_sync_statuses: Vec<crate::RunnerAdmissionSyncStatus>,
    /// Opt-in v0.4-A outbound Mesh observation connector configuration (defaults to disabled).
    #[serde(default)]
    pub mesh_config: crate::MeshConnectorConfig,
    /// Truthful status of the outbound Mesh observation connector.
    #[serde(default)]
    pub mesh_status: crate::MeshConnectorStatus,
    /// Monotonic local policy revision bumped on every accepted policy mutation (v0.4-B optimistic concurrency).
    #[serde(default)]
    pub policy_revision: u64,
    /// Read-only host CPU utilization and memory availability summary (zero elevation).
    #[serde(default)]
    pub host_metrics: Option<crate::HostMetricsSample>,
    /// Normalized host environment (`windows-workstation`, `linux-server`, `linux-wsl2`, `linux-workstation`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_environment: Option<String>,
    /// Optional opaque parent node ID propagated from a fresh Windows <-> WSL2 host activity hint (v0.6-B).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_node_id: Option<String>,
    /// Optional sanitized WSL2 read-only host bridge status (v0.6-B).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wsl_bridge_status: Option<crate::WslHostBridgeStatus>,
    /// Opt-in local Supply Budget & Thermal Cooldown configuration (v1.1).
    #[serde(default)]
    pub supply_budget: crate::SupplyBudgetConfig,
    /// Current sanitized Supply Budget & Thermal Cooldown status (v1.1).
    #[serde(default)]
    pub supply_budget_status: crate::SupplyBudgetStatus,
}

/// A machine-readable doctor check result.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DoctorCheck {
    pub id: ReasonCode,
    pub status: DoctorStatus,
    pub reason_code: Option<ReasonCode>,
    /// Concrete, privacy-safe operator remediation guidance for non-PASS checks (v1.0 additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation_hint: Option<String>,
}

/// Returns a deterministic, privacy-safe remediation hint for any non-PASS `DoctorCheck`.
/// Contains zero hostnames, filesystem paths, tokens, or secret material.
pub fn doctor_remediation_hint(
    check_id: &str,
    status: DoctorStatus,
    reason_code: Option<&str>,
) -> Option<String> {
    if status == DoctorStatus::Pass {
        return None;
    }
    let hint = match (check_id, reason_code) {
        ("agent-health", Some("agent-starting")) => {
            "Agent is still initializing probes; wait a few seconds and re-run `runnermesh doctor`."
        }
        ("agent-health", _) => {
            "Inspect `runnermesh status --json` and verify workstation probes, runner connectivity, and local logs."
        }
        ("runner-registry", _) => {
            "Re-verify enrolled runners with `runnermesh runners list --json` and remove corrupted entries with `runnermesh runners forget <key>`."
        }
        ("host-observation", _) => {
            "Verify standard-user session access and probe configuration; enable required probes via `runnermesh probe list`."
        }
        ("runner-observation", _) | ("runner-observer", _) => {
            "Run `runnermesh runners discover` to detect official GitHub Actions runners and enroll desired instances."
        }
        ("work-root-safety", _) => {
            "Ensure each official GitHub Actions runner uses its own dedicated work directory owned by the active execution identity; never share an active work root across identities."
        }
        ("supervisor-adapter", _) => {
            "Confirm an official GitHub Actions runner installation is enrolled and owned by the current user session."
        }
        ("admission-control", _)
        | ("admission-local-binding", _)
        | ("runner-admission-control", _) => {
            "Attach a scoped GitHub credential reference via `runnermesh runners configure-admission <key> --managed-admission on --credential-key <key-name>` (never paste a raw PAT)."
        }
        ("resource-control", _) => {
            "On Linux, delegate CPU/memory cgroup v2 (`Delegate=cpu memory`) in systemd without setting `MemoryMax`; on Windows, ensure runners run in the same user session."
        }
        ("mesh-connector", _) => {
            "Verify the Hub HTTPS endpoint with `runnermesh mesh health --hub-url <url>` and re-enroll if the node session was revoked or superseded."
        }
        ("wsl-host-bridge", _) => {
            "Confirm Windows RunnerMesh Agent is running and writing fresh TTL hints, or disable `wsl_host_bridge.enabled` if running standalone."
        }
        _ => match status {
            DoctorStatus::Fail => {
                "Inspect `runnermesh status --diagnostic` and resolve the reported reason code before enabling production admission."
            }
            DoctorStatus::Warn => {
                "Review the reported reason code in `docs/v1.0-operator-guide.md`; safe read-only fallback remains active."
            }
            DoctorStatus::Unknown => {
                "Observation evidence is incomplete; verify service/session permissions and re-run `runnermesh doctor`."
            }
            DoctorStatus::Pass => unreachable!(),
        },
    };
    Some(hint.to_owned())
}

/// Outcome vocabulary for one doctor check.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DoctorStatus {
    Pass,
    Warn,
    Fail,
    Unknown,
}

impl fmt::Display for DoctorStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
            Self::Unknown => "UNKNOWN",
        };

        formatter.write_str(name)
    }
}

/// A presentation-independent diagnostic report.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct DoctorReport {
    pub checks: Vec<DoctorCheck>,
}

/// Commands submitted by every frontend to the single Agent authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum AgentCommand {
    GetSnapshot,
    GetOwnerAuthorizationSnapshot,
    RunDoctor,
    SetMode {
        mode: UserMode,
    },
    SetZen {
        zen: ZenOverride,
    },
    SetProbeEnabled {
        probe_id: ProbeId,
        enabled: bool,
    },
    SetUiPreferences {
        ui_preferences: UiPreferences,
    },
    SetStartOnLoginPreference {
        enabled: bool,
    },
    SetAutoIdleThreshold {
        seconds: u64,
    },
    SetUpdateChecksEnabled {
        enabled: bool,
    },
    /// Persist and apply updated Windows native resource coexistence policy.
    SetResourcePolicy {
        policy: crate::ResourcePolicyConfig,
    },
    /// Reset Windows native resource policy to recommended defaults and reconcile.
    ResetResourcePolicyDefaults,
    /// Re-probe host capabilities and force fresh kernel readback across enrolled runners.
    ReverifyResourceControl,
    /// Persist and apply updated v0.3 Intelligent Auto policy configuration.
    SetAutoPolicy {
        policy: crate::AutoPolicyConfig,
    },
    /// Reset v0.3 Intelligent Auto policy configuration back to safe defaults (Auto Lite).
    ResetAutoPolicyDefaults,
    /// Pure read-only local dry-run simulation of Auto policy rules (zero side effects).
    SimulateAutoPolicy {
        input: crate::AutoPolicySimulationInput,
    },
    /// Returns a portable, redacted `NodeSnapshot` DTO boundary for future v0.4 Hub export.
    GetNodeSnapshot,
    /// Updates opt-in v0.4-A outbound Mesh observation connector settings (never stores raw tokens).
    SetMeshConfig {
        config: crate::MeshConnectorConfig,
    },
    /// Resets outbound Mesh connector settings back to safe disabled defaults.
    ResetMeshConfig,
    /// Persists and applies opt-in local Supply Budget & Thermal Cooldown configuration (v1.1).
    SetSupplyBudget {
        budget: crate::SupplyBudgetConfig,
    },
    /// Manually resets daily usage, continuous busy streak, and active cool-down counters (v1.1).
    ResetSupplyBudgetCounters,
    CheckForUpdates,
    OpenConfig,
    OpenDataDirectory,
    OpenLogs,
    ExitAfterDrain,
    /// Graceful upgrade exit: still fails closed on active bound Workers, busy/draining
    /// runners, or unknown enabled runners, with explicit opt-in to ignore disabled
    /// external `windows-service` observe-only records verified to have zero active Workers.
    ExitForUpgrade {
        #[serde(default)]
        allow_observe_only_external_services: bool,
    },
    GetRunnerStatus,
    GetVersion,
    RunnersList,
    RunnersDiscover,
    RunnersDiscoverAt {
        runner_home: std::path::PathBuf,
    },
    GetRunnerInventory {
        directory: bool,
    },
    GetInventoryStatuses {
        directory: bool,
    },
    GetRegisteredServiceStatuses,
    RetryInventorySource {
        source: crate::InventorySource,
    },
    RunnersLocations {
        local_runner_key: String,
    },
    RunnersInspect {
        local_runner_key: String,
    },
    RunnersEnroll {
        local_runner_key: String,
        prepare_only: bool,
    },
    RunnersEnrollDisabled {
        local_runner_key: String,
        prepare_only: bool,
    },
    RunnersEnable {
        local_runner_key: String,
        prepare_only: bool,
    },
    RunnersDisable {
        local_runner_key: String,
        when_idle: bool,
        prepare_only: bool,
    },
    RunnersDisableAll {
        when_idle: bool,
        prepare_only: bool,
    },
    RunnersEnableAll {
        prepare_only: bool,
    },
    RunnersReconcile {
        local_runner_key: String,
        prepare_only: bool,
    },
    RunnersForget {
        local_runner_key: String,
        prepare_only: bool,
    },
    /// Attach or detach managed `runnermesh-admit` admission on an enrolled runner.
    /// Ordinary enroll never sets managed admission; this command is explicit.
    RunnersConfigureAdmission {
        local_runner_key: String,
        managed_admission: bool,
        /// Opaque credential reference only — never secret plaintext.
        credential_ref: Option<crate::CredentialReference>,
        prepare_only: bool,
    },
    RunnersStatus {
        local_runner_key: Option<String>,
    },
    /// Read-only clean user-session runner onboarding & preflight guidance (v1.2).
    GetRunnerOnboarding,
    /// Read-only privacy-safe local capacity & protection insights summary (v1.3).
    GetLocalInsights,
    AuthorizeOwnerMutation {
        request: crate::windows_scm_executor::TrustedOwnerAuthorizationRequest,
    },
}

/// Typed report of an applied or rejected Owner authorization request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct OwnerAuthorizationReport {
    pub authorized: bool,
    pub transaction_id: String,
    pub service_name: String,
    pub expires_at_epoch_seconds: u64,
    pub reason_code: Option<ReasonCode>,
}

/// Explicit same-user inspection. Paths are kept out of the ordinary runner
/// status and discovery reports, and no credentials are returned.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RunnerLocations {
    pub runner_name: Option<String>,
    pub runner_home: std::path::PathBuf,
    pub work_root: Option<std::path::PathBuf>,
    pub entrypoint: Option<std::path::PathBuf>,
    pub service_name: Option<String>,
}

/// Typed response from the Agent. Errors use stable machine reason codes so
/// that frontends retain presentation-only localization.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", content = "payload", rename_all = "kebab-case")]
pub enum AgentResponse {
    Snapshot(AgentSnapshot),
    Doctor(DoctorReport),
    Accepted { snapshot: AgentSnapshot },
    Rejected { reason_code: ReasonCode },
    Runners(crate::RunnerCommandReport),
    RunnerLocations(RunnerLocations),
    RunnerInventory(crate::RunnerInventory),
    InventoryStatuses(Vec<crate::InventoryStatus>),
    OwnerAuthorization(OwnerAuthorizationReport),
    AutoPolicySimulation(crate::AutoPolicySimulationResult),
    NodeSnapshot(crate::NodeSnapshot),
    RunnerOnboarding(crate::RunnerOnboardingReport),
    LocalInsights(crate::LocalInsightsSummary),
}

#[cfg(test)]
mod tests {
    use super::{
        AdmissionDecision, AgentCommand, AgentHealth, AgentResponse, AgentSnapshot,
        BuildProvenance, DoctorCheck, DoctorReport, DoctorStatus, EffectiveLocale, EffectiveTheme,
        HardSafetyState, LanguagePreference, LinkKind, LinkSnapshot, LinkState, ProbeHealth,
        ProbeId, ProbeRuntimeState, ProbeSnapshot, ReasonCode, RunnerPhase, SystemPreferences,
        ThemePreference, UiPreferences, ZenOverride,
    };
    use crate::{AdmissionControlSnapshot, DesiredAdmissionState, NodeState, UserMode};

    #[test]
    fn runtime_enum_json_contracts_are_exact() {
        let runner_phase_cases = [
            (RunnerPhase::Stopped, "STOPPED"),
            (RunnerPhase::Starting, "STARTING"),
            (RunnerPhase::Listening, "LISTENING"),
            (RunnerPhase::Busy, "BUSY"),
            (RunnerPhase::DrainPending, "DRAIN_PENDING"),
            (RunnerPhase::Stopping, "STOPPING"),
            (RunnerPhase::Unknown, "UNKNOWN"),
        ];
        for (value, expected) in runner_phase_cases {
            assert_round_trips(value, expected);
        }

        for (value, expected) in [
            (ZenOverride::Disabled, "disabled"),
            (ZenOverride::Enabled, "enabled"),
        ] {
            assert_round_trips(value, expected);
        }

        for (value, expected) in [
            (AgentHealth::Starting, "STARTING"),
            (AgentHealth::Healthy, "HEALTHY"),
            (AgentHealth::Degraded, "DEGRADED"),
            (AgentHealth::Unhealthy, "UNHEALTHY"),
        ] {
            assert_round_trips(value, expected);
        }

        assert_round_trips(LinkKind::GithubActions, "github-actions");
        assert_round_trips(LinkState::Connected, "CONNECTED");
        assert_round_trips(LinkState::Connecting, "CONNECTING");
        assert_round_trips(LinkState::Disconnected, "DISCONNECTED");
        assert_round_trips(LinkState::Unknown, "UNKNOWN");
        assert_round_trips(LinkState::NotConfigured, "NOT_CONFIGURED");
        assert_round_trips(ProbeRuntimeState::Active, "ACTIVE");
        assert_round_trips(ProbeRuntimeState::Inactive, "INACTIVE");
        assert_round_trips(ProbeRuntimeState::Unknown, "UNKNOWN");
        assert_round_trips(ProbeRuntimeState::Unavailable, "UNAVAILABLE");
        assert_round_trips(ProbeRuntimeState::Suspended, "SUSPENDED");
        assert_round_trips(ProbeHealth::Healthy, "HEALTHY");
        assert_round_trips(ProbeHealth::Degraded, "DEGRADED");
        assert_round_trips(ProbeHealth::Unavailable, "UNAVAILABLE");
        assert_round_trips(HardSafetyState::Clear, "CLEAR");
        assert_round_trips(HardSafetyState::Unsafe, "UNSAFE");
        assert_round_trips(HardSafetyState::Unknown, "UNKNOWN");
        assert_round_trips(ThemePreference::System, "system");
        assert_round_trips(ThemePreference::Light, "light");
        assert_round_trips(ThemePreference::Dark, "dark");
        assert_round_trips(LanguagePreference::System, "system");
        assert_round_trips(LanguagePreference::ZhCn, "zh-CN");
        assert_round_trips(LanguagePreference::EnUs, "en-US");
        assert_round_trips(EffectiveTheme::Light, "light");
        assert_round_trips(EffectiveTheme::Dark, "dark");
        assert_round_trips(EffectiveLocale::ZhCn, "zh-CN");
        assert_round_trips(EffectiveLocale::EnUs, "en-US");
        assert_round_trips(DoctorStatus::Pass, "PASS");
        assert_round_trips(DoctorStatus::Warn, "WARN");
        assert_round_trips(DoctorStatus::Fail, "FAIL");
        assert_round_trips(DoctorStatus::Unknown, "UNKNOWN");
    }

    #[test]
    fn missing_menu_hints_preference_defaults_to_enabled() {
        let preferences: UiPreferences =
            serde_json::from_str(r#"{"theme":"system","language":"system"}"#).unwrap();
        assert!(preferences.menu_hints_enabled);
        assert_eq!(
            serde_json::to_string(&preferences).unwrap(),
            r#"{"theme":"system","language":"system","menu_hints_enabled":true}"#
        );
    }

    #[test]
    fn invalid_runtime_enum_spellings_are_rejected() {
        for invalid in ["listening", "DRAIN-PENDING", "WAITING"] {
            assert!(serde_json::from_str::<RunnerPhase>(&format!("\"{invalid}\"")).is_err());
        }
        for invalid in ["active", "UNAVAILABLE ", "disabled"] {
            assert!(serde_json::from_str::<ProbeRuntimeState>(&format!("\"{invalid}\"")).is_err());
        }
        for invalid in ["zh-cn", "en-us", "English"] {
            assert!(serde_json::from_str::<LanguagePreference>(&format!("\"{invalid}\"")).is_err());
        }
    }

    #[test]
    fn reason_codes_and_probe_ids_accept_only_machine_tokens() {
        for valid in ["auto-idle-permits", "steam-app-42", "g02"] {
            assert_eq!(ReasonCode::new(valid).unwrap().as_str(), valid);
            assert_eq!(ProbeId::new(valid).unwrap().as_str(), valid);
        }

        for invalid in [
            "",
            "Auto",
            "with_space",
            "-start",
            "end-",
            "two--hyphens",
            "中文",
        ] {
            assert!(ReasonCode::new(invalid).is_err(), "{invalid}");
            assert!(ProbeId::new(invalid).is_err(), "{invalid}");
            assert!(serde_json::from_str::<ReasonCode>(&format!("\"{invalid}\"")).is_err());
            assert!(serde_json::from_str::<ProbeId>(&format!("\"{invalid}\"")).is_err());
        }
    }

    #[test]
    fn snapshot_command_and_response_round_trip_without_presentation_strings() {
        let snapshot = sample_snapshot();
        let response = AgentResponse::Accepted {
            snapshot: snapshot.clone(),
        };
        let encoded = serde_json::to_value(&response).unwrap();

        assert_eq!(encoded["type"], "accepted");
        assert_eq!(encoded["payload"]["snapshot"]["user_mode"], "auto");
        assert_eq!(
            encoded["payload"]["snapshot"]["desired_node_state"],
            "DRAINED"
        );
        assert!(encoded["payload"]["snapshot"]["achieved_node_state"].is_null());
        assert_eq!(
            encoded["payload"]["snapshot"]["admission_control"]["lifecycle"],
            "NOT_CONFIGURED"
        );
        assert_eq!(
            encoded["payload"]["snapshot"]["probes"][0]["runtime_state"],
            "UNKNOWN"
        );
        assert_eq!(
            serde_json::from_value::<AgentResponse>(encoded).unwrap(),
            response
        );

        let command = AgentCommand::SetProbeEnabled {
            probe_id: ProbeId::new("steam-game").unwrap(),
            enabled: false,
        };
        assert_eq!(
            serde_json::to_string(&command).unwrap(),
            "{\"type\":\"set-probe-enabled\",\"probe_id\":\"steam-game\",\"enabled\":false}"
        );
        assert_eq!(
            serde_json::from_str::<AgentCommand>("{\"type\":\"set-mode\",\"mode\":\"force-ci\"}")
                .unwrap(),
            AgentCommand::SetMode {
                mode: UserMode::ForceCi
            }
        );
        assert!(serde_json::from_str::<AgentCommand>(
            "{\"type\":\"set-mode\",\"mode\":\"ForceCi\"}"
        )
        .is_err());
    }

    #[test]
    fn doctor_response_round_trips() {
        let report = DoctorReport {
            checks: vec![DoctorCheck {
                id: ReasonCode::new("agent-state").unwrap(),
                status: DoctorStatus::Pass,
                reason_code: None,
                remediation_hint: None,
            }],
        };
        let response = AgentResponse::Doctor(report);
        assert_eq!(
            serde_json::from_str::<AgentResponse>(&serde_json::to_string(&response).unwrap())
                .unwrap(),
            response
        );
    }

    fn sample_snapshot() -> AgentSnapshot {
        AgentSnapshot {
            schema_version: 1,
            build: BuildProvenance {
                version: "0.1.0-dev".to_owned(),
                commit: "0123456789abcdef".to_owned(),
                channel: "dev".to_owned(),
                target: "x86_64-pc-windows-msvc".to_owned(),
            },
            health: AgentHealth::Healthy,
            health_reason_code: Some(ReasonCode::new("host-observed").unwrap()),
            zen: ZenOverride::Disabled,
            user_mode: UserMode::Auto,
            desired_node_state: NodeState::Drained,
            achieved_node_state: None,
            admission: AdmissionDecision {
                allow_new_work: false,
                desired_node_state: NodeState::Drained,
                reason_code: ReasonCode::new("awaiting-auto-evidence").unwrap(),
                drain_requested: false,
            },
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            runner_phase: RunnerPhase::Unknown,
            links: vec![LinkSnapshot {
                kind: LinkKind::GithubActions,
                state: LinkState::Unknown,
                reason_code: Some(ReasonCode::new("insufficient-link-evidence").unwrap()),
            }],
            probes: vec![ProbeSnapshot {
                id: ProbeId::new("user-activity").unwrap(),
                enabled: true,
                health: ProbeHealth::Healthy,
                runtime_state: ProbeRuntimeState::Unknown,
                reason_code: Some(ReasonCode::new("not-observed").unwrap()),
            }],
            ui_preferences: UiPreferences::default(),
            effective_ui_preferences: UiPreferences::default()
                .resolve(SystemPreferences::default()),
            start_on_login_preference: false,
            auto_idle_threshold_seconds: 300,
            update_checks_enabled: true,
            resource_policy: crate::ResourcePolicyConfig::default(),
            resource_capabilities: crate::ResourceControlCapabilities::default(),
            active_resource_profile: crate::ResourcePolicyProfileKey::Work,
            active_resource_reason_code: None,
            runner_resource_controls: Vec::new(),
            auto_policy: crate::AutoPolicyConfig::default(),
            auto_policy_status: crate::AutoPolicyStatus::default(),
            policy_history: Vec::new(),
            admission_sync_statuses: Vec::new(),
            mesh_config: crate::MeshConnectorConfig::default(),
            mesh_status: crate::MeshConnectorStatus::default(),
            policy_revision: 1,
            host_metrics: None,
            host_environment: None,
            parent_node_id: None,
            wsl_bridge_status: None,
            supply_budget: crate::SupplyBudgetConfig::default(),
            supply_budget_status: crate::SupplyBudgetStatus::default(),
        }
    }

    fn assert_round_trips<T>(value: T, expected: &str)
    where
        T: std::fmt::Debug + serde::de::DeserializeOwned + Eq + serde::Serialize,
    {
        let json = format!("\"{expected}\"");
        assert_eq!(serde_json::to_string(&value).unwrap(), json);
        assert_eq!(serde_json::from_str::<T>(&json).unwrap(), value);
    }
}
