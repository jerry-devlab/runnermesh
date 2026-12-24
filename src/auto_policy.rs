//! Pure deterministic Intelligent Auto policy engine for v0.3 (G02).
//!
//! Architecture & safety invariants:
//! - Consumes ONLY normalized `WorkstationEvidence` + `ProbeSnapshot` + explicit monotonic
//!   clock `now_ms`. Zero Win32 calls or network I/O inside policy evaluation.
//! - Opt-in by default (`AutoPolicyConfig::default().enhanced_enabled == false`): existing
//!   `0.2.0-rc.7` configurations keep legacy Auto Lite semantics until the user explicitly
//!   enables Enhanced Auto, and can revert to Auto Lite at any time.
//! - Preserves frozen precedence: HardSafety > Zen > explicit manual modes > Auto.
//!   ForceCI NEVER overrides HardSafety; battery override behavior is explicit and configured.
//! - Desired admission (`AdmissionDecision`) and desired resource profile (`ResolvedResourceTarget`)
//!   are strictly decoupled: enabling resource throttling NEVER grants new GitHub admission.
//! - Lock alone is NEVER proof of Idle; post-resume requires fresh evidence; Unknown/Stale
//!   evidence fails closed (no new work admitted).
//! - Fast protection debounce (default 3s), slower verified Idle admission (default 300s),
//!   and game-exit cooldown (default 45s) prevent policy flapping.

use std::collections::{BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::{
    decide_admission, evaluate_app_rules, resolve_resource_policy, validate_app_rules,
    AdmissionDecision, AppRule, AppRuleCategory, ForegroundAppEvidence, HardSafetyState, NodeState,
    ObservationValidity, PowerEvidence, PowerSourceState, PressureEvidence, ProbeSnapshot,
    ReasonCode, ResolvedResourceTarget, ResourcePolicyConfig, ResourcePolicyProfileKey,
    SessionEvidence, SteamEvidence, UserInputEvidence, UserMode, WorkstationEvidence,
    WorkstationSessionState, ZenOverride,
};

/// Bounded redacted transition history capacity kept in memory by the Agent.
pub const MAX_POLICY_HISTORY_EVENTS: usize = 100;

/// Bounds for user-configurable timing parameters.
pub const MIN_PROTECT_DEBOUNCE_SECONDS: u64 = 0;
pub const MAX_PROTECT_DEBOUNCE_SECONDS: u64 = 60;
pub const MIN_IDLE_ADMISSION_SECONDS: u64 = 30;
pub const MAX_IDLE_ADMISSION_SECONDS: u64 = 3_600;
pub const MIN_GAME_EXIT_COOLDOWN_SECONDS: u64 = 0;
pub const MAX_GAME_EXIT_COOLDOWN_SECONDS: u64 = 600;
pub const MIN_RESUME_REVERIFY_SECONDS: u64 = 5;
pub const MAX_RESUME_REVERIFY_SECONDS: u64 = 120;
pub const MIN_EVIDENCE_STALE_SECONDS: u64 = 5;
pub const MAX_EVIDENCE_STALE_SECONDS: u64 = 300;
pub const MIN_LOW_BATTERY_PERCENT: u8 = 5;
pub const MAX_LOW_BATTERY_PERCENT: u8 = 95;
pub const MIN_PRESSURE_THRESHOLD_PERCENT: u8 = 30;
pub const MAX_PRESSURE_THRESHOLD_PERCENT: u8 = 98;
pub const MAX_PRESSURE_COOLDOWN_SECONDS: u64 = 600;

/// Active Auto evaluation engine mode.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutoEngineMode {
    #[default]
    AutoLite,
    EnhancedAuto,
}

/// High-level activity context classified by Enhanced Auto while `user_mode == Auto`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EffectiveActivityContext {
    Idle,
    Productive,
    Gaming,
    HighPerformance,
    #[default]
    Unknown,
}

/// Independent power context summary exposed to UI and `NodeSnapshot`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PowerContextSummary {
    Ac,
    Battery,
    LowBattery,
    #[default]
    Unknown,
    Unavailable,
}

/// Independent interactive session context summary.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SessionContextSummary {
    Unlocked,
    Locked,
    Resuming,
    Inactive,
    #[default]
    Unknown,
    Unavailable,
}

/// Resource profile target for matched `HighPerformance` application rules.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HighPerformanceTarget {
    #[default]
    Gaming,
    Work,
}

/// Configurable AC / battery protection behavior.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BatteryPolicyConfig {
    /// Deny new GitHub admission while running on battery power in Enhanced Auto.
    pub block_admission_on_battery: bool,
    /// Battery charge percentage at or below which low-battery protection applies (`5..=95`).
    pub low_battery_threshold_percent: u8,
    /// Apply the configurable `Battery` resource profile to active work when on battery.
    pub throttle_active_work_on_battery: bool,
    /// Whether manual `ForceCi` mode may override ordinary battery admission blocking.
    /// Hard safety (`Unsafe`/`Unknown`) can NEVER be overridden.
    pub allow_manual_force_ci_override: bool,
}

impl Default for BatteryPolicyConfig {
    fn default() -> Self {
        Self {
            block_admission_on_battery: true,
            low_battery_threshold_percent: 30,
            throttle_active_work_on_battery: true,
            allow_manual_force_ci_override: true,
        }
    }
}

impl BatteryPolicyConfig {
    pub fn validate(&self) -> Result<(), ReasonCode> {
        if !(MIN_LOW_BATTERY_PERCENT..=MAX_LOW_BATTERY_PERCENT)
            .contains(&self.low_battery_threshold_percent)
        {
            return Err(static_reason("auto-policy-low-battery-out-of-range"));
        }
        Ok(())
    }
}

/// Opt-in P1 attribution-aware CPU & read-only GPU pressure policy configuration (v0.6-B G03).
///
/// Defaults to `enabled = false` so existing configurations preserve 100% legacy behavior on migration.
/// Strictly observational GPU trigger ONLY (ZERO GPU hard caps or driver hooks).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PressurePolicyConfig {
    /// Explicit opt-in switch for attributed non-Runner CPU & read-only GPU protection (default `false`).
    #[serde(default)]
    pub enabled: bool,
    /// Attributed non-Runner host CPU% threshold (`30..=98`, default `80`).
    #[serde(default = "default_non_runner_cpu_protect_percent")]
    pub non_runner_cpu_protect_percent: u8,
    /// Optional read-only GPU utilization% threshold (`30..=98`, default `None` / disabled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_protect_percent: Option<u8>,
    /// Cooldown after external CPU/GPU pressure clears before returning to Idle (`0..=600`s, default `30`s).
    #[serde(default = "default_pressure_exit_cooldown_seconds")]
    pub pressure_exit_cooldown_seconds: u64,
}

const fn default_non_runner_cpu_protect_percent() -> u8 {
    80
}

const fn default_pressure_exit_cooldown_seconds() -> u64 {
    30
}

impl Default for PressurePolicyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            non_runner_cpu_protect_percent: default_non_runner_cpu_protect_percent(),
            gpu_protect_percent: None,
            pressure_exit_cooldown_seconds: default_pressure_exit_cooldown_seconds(),
        }
    }
}

impl PressurePolicyConfig {
    pub fn validate(&self) -> Result<(), ReasonCode> {
        if !(MIN_PRESSURE_THRESHOLD_PERCENT..=MAX_PRESSURE_THRESHOLD_PERCENT)
            .contains(&self.non_runner_cpu_protect_percent)
        {
            return Err(static_reason("auto-policy-pressure-cpu-out-of-range"));
        }
        if let Some(gpu) = self.gpu_protect_percent {
            if !(MIN_PRESSURE_THRESHOLD_PERCENT..=MAX_PRESSURE_THRESHOLD_PERCENT).contains(&gpu) {
                return Err(static_reason("auto-policy-pressure-gpu-out-of-range"));
            }
        }
        if self.pressure_exit_cooldown_seconds > MAX_PRESSURE_COOLDOWN_SECONDS {
            return Err(static_reason("auto-policy-pressure-cooldown-out-of-range"));
        }
        Ok(())
    }
}

/// Persistent user configuration for v0.3 Intelligent Auto Policy.
///
/// Backward-compatible via `#[serde(default)]` on `AgentConfig`: fresh installs and
/// migrated `0.2.0-rc.7` configs default to `enhanced_enabled = false` (legacy Auto Lite)
/// until the user explicitly opts in.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AutoPolicyConfig {
    /// Opt-in switch for v0.3 Enhanced Auto (`false` = legacy Auto Lite).
    pub enhanced_enabled: bool,
    /// Fast protection debounce when leaving verified Idle (`0..=60`s, default `3`s).
    pub protect_debounce_seconds: u64,
    /// Verified sustained idle duration required before re-admitting (`30..=3600`s, default `300`s).
    pub idle_admission_seconds: u64,
    /// Cooldown after a game exits before returning to Idle (`0..=600`s, default `45`s).
    pub game_exit_cooldown_seconds: u64,
    /// Freshness settle window after sleep/resume (`5..=120`s, default `15`s).
    pub resume_reverify_seconds: u64,
    /// Maximum age of workstation evidence before treating as Stale (`5..=300`s, default `30`s).
    pub evidence_stale_after_seconds: u64,
    /// Independent AC / battery policy configuration.
    pub battery_policy: BatteryPolicyConfig,
    /// Resource profile mapped when a `HighPerformance` app rule matches.
    pub high_performance_maps_to: HighPerformanceTarget,
    /// User-configured exact non-Steam executable matching rules.
    pub app_rules: Vec<AppRule>,
    /// Opt-in P1 attribution-aware CPU & read-only GPU pressure policy (default disabled).
    #[serde(default)]
    pub pressure_policy: PressurePolicyConfig,
    /// Optional local quiet-hours / off-peak schedule windows (default empty / disabled).
    #[serde(default)]
    pub quiet_hours: Vec<runnermesh_protocol::QuietHoursRule>,
}

impl Default for AutoPolicyConfig {
    fn default() -> Self {
        Self {
            enhanced_enabled: false,
            protect_debounce_seconds: 3,
            idle_admission_seconds: 300,
            game_exit_cooldown_seconds: 45,
            resume_reverify_seconds: 15,
            evidence_stale_after_seconds: 30,
            battery_policy: BatteryPolicyConfig::default(),
            high_performance_maps_to: HighPerformanceTarget::Gaming,
            app_rules: Vec::new(),
            pressure_policy: PressurePolicyConfig::default(),
            quiet_hours: Vec::new(),
        }
    }
}

impl AutoPolicyConfig {
    pub fn validate(&self) -> Result<(), ReasonCode> {
        if !(MIN_PROTECT_DEBOUNCE_SECONDS..=MAX_PROTECT_DEBOUNCE_SECONDS)
            .contains(&self.protect_debounce_seconds)
        {
            return Err(static_reason("auto-policy-debounce-out-of-range"));
        }
        if !(MIN_IDLE_ADMISSION_SECONDS..=MAX_IDLE_ADMISSION_SECONDS)
            .contains(&self.idle_admission_seconds)
        {
            return Err(static_reason("auto-policy-idle-threshold-out-of-range"));
        }
        if !(MIN_GAME_EXIT_COOLDOWN_SECONDS..=MAX_GAME_EXIT_COOLDOWN_SECONDS)
            .contains(&self.game_exit_cooldown_seconds)
        {
            return Err(static_reason("auto-policy-cooldown-out-of-range"));
        }
        if !(MIN_RESUME_REVERIFY_SECONDS..=MAX_RESUME_REVERIFY_SECONDS)
            .contains(&self.resume_reverify_seconds)
        {
            return Err(static_reason("auto-policy-resume-window-out-of-range"));
        }
        if !(MIN_EVIDENCE_STALE_SECONDS..=MAX_EVIDENCE_STALE_SECONDS)
            .contains(&self.evidence_stale_after_seconds)
        {
            return Err(static_reason("auto-policy-stale-window-out-of-range"));
        }
        self.battery_policy.validate()?;
        validate_app_rules(&self.app_rules)?;
        self.pressure_policy.validate()?;
        runnermesh_protocol::validate_quiet_hours_rules(&self.quiet_hours)
            .map_err(static_reason)?;
        Ok(())
    }
}

/// Privacy-safe policy decision snapshot exposed in `AgentSnapshot`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct AutoPolicyStatus {
    pub engine_mode: AutoEngineMode,
    pub effective_activity: EffectiveActivityContext,
    pub power_context: PowerContextSummary,
    pub battery_percent: Option<u8>,
    pub session_context: SessionContextSummary,
    pub evidence_fresh: bool,
    pub matched_rule_id: Option<String>,
    pub cooldown_remaining_seconds: Option<u64>,
    pub debounce_remaining_seconds: Option<u64>,
    pub reason_code: Option<ReasonCode>,
    /// Attributed non-Runner host CPU% (`0..=100`, present only when attribution is complete).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_runner_cpu_percent: Option<u8>,
    /// Read-only GPU engine utilization% (`0..=100`, observational only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_utilization_percent: Option<u8>,
    /// Whether Runner CPU/memory attribution was provably complete on the latest sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure_attributed: Option<bool>,
    /// Active local quiet-hours / off-peak schedule rule ID when matched (v0.7 additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_quiet_hours_rule_id: Option<String>,
    /// Active local quiet-hours priority weight multiplier in percent (`10..=300`, v0.7 additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_hours_weight_multiplier_percent: Option<u16>,
}

/// One bounded, redacted policy transition entry (never stores window titles,
/// document paths, keystrokes, or full process lists).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PolicyDecisionEvent {
    pub timestamp_unix_ms: u64,
    pub user_mode: UserMode,
    pub engine_mode: AutoEngineMode,
    pub effective_activity: EffectiveActivityContext,
    pub power_context: PowerContextSummary,
    pub desired_node_state: NodeState,
    pub allow_new_work: bool,
    pub active_resource_profile: ResourcePolicyProfileKey,
    pub reason_code: ReasonCode,
}

/// Complete decoupled output of one policy evaluation tick.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PolicyEvaluation {
    pub admission: AdmissionDecision,
    pub resource_target: ResolvedResourceTarget,
    pub status: AutoPolicyStatus,
}

/// Synthetic input payload for local dry-run / simulation (`AgentCommand::SimulateAutoPolicy`).
/// Never mutates live Agent configuration, admission labels, or process controls.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AutoPolicySimulationInput {
    pub user_mode: UserMode,
    pub zen: ZenOverride,
    pub hard_safety: HardSafetyState,
    pub idle_seconds: Option<u64>,
    /// Optional same-user foreground executable basename (e.g. `blender.exe`).
    pub foreground_executable: Option<String>,
    /// Optional list of same-user running executable basenames for `any-running` rules.
    #[serde(default)]
    pub running_executables: Vec<String>,
    pub steam_app_active: Option<bool>,
    pub power_source: PowerSourceState,
    pub battery_percent: Option<u8>,
    pub session_state: WorkstationSessionState,
    #[serde(default)]
    pub recently_resumed: bool,
    #[serde(default)]
    pub evidence_stale: bool,
    /// Optional draft `AutoPolicyConfig` to preview before saving; uses persisted config if `None`.
    #[serde(default)]
    pub draft_auto_policy: Option<AutoPolicyConfig>,
    /// Optional wall-clock Unix timestamp (ms) for previewing `quiet_hours` schedule rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulated_unix_ms: Option<u64>,
}

/// Pure dry-run preview response returned to Desktop / CLI.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AutoPolicySimulationResult {
    pub dry_run: bool,
    pub admission: AdmissionDecision,
    pub active_resource_profile: ResourcePolicyProfileKey,
    pub active_resource_reason_code: ReasonCode,
    pub status: AutoPolicyStatus,
}

type PolicyTransitionKey = (
    UserMode,
    AutoEngineMode,
    EffectiveActivityContext,
    PowerContextSummary,
    NodeState,
    bool,
    ResourcePolicyProfileKey,
    String,
);

/// Stateful deterministic policy engine owned by `AgentCore` (and usable standalone
/// with a fake monotonic clock in deterministic tests).
#[derive(Clone, Debug, Default)]
pub struct IntelligentAutoEngine {
    last_activity: Option<EffectiveActivityContext>,
    pending_protect_since_ms: Option<u64>,
    last_gaming_active_at_ms: Option<u64>,
    last_pressure_active_at_ms: Option<u64>,
    last_transition_key: Option<PolicyTransitionKey>,
    history: VecDeque<PolicyDecisionEvent>,
}

impl IntelligentAutoEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn history(&self) -> Vec<PolicyDecisionEvent> {
        self.history.iter().cloned().collect()
    }

    /// Evaluates one tick deterministically using explicit monotonic `now_ms` and wall `wall_unix_ms`.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        &mut self,
        auto_cfg: &AutoPolicyConfig,
        res_cfg: &ResourcePolicyConfig,
        user_mode: UserMode,
        zen: ZenOverride,
        hard_safety: HardSafetyState,
        probes: &[ProbeSnapshot],
        evidence: &WorkstationEvidence,
        now_ms: u64,
        wall_unix_ms: u64,
    ) -> PolicyEvaluation {
        let power_context = classify_power_context(&evidence.power, &auto_cfg.battery_policy);
        let session_context =
            classify_session_context(&evidence.session, auto_cfg.resume_reverify_seconds, now_ms);
        let evidence_fresh =
            is_evidence_fresh(evidence, auto_cfg.evidence_stale_after_seconds, now_ms);

        let quiet_hours_match =
            runnermesh_protocol::evaluate_quiet_hours(&auto_cfg.quiet_hours, wall_unix_ms);

        let mut eval = if !auto_cfg.enhanced_enabled {
            // Legacy Auto Lite path: 100% preserved backward compatibility.
            self.pending_protect_since_ms = None;
            let admission = decide_admission(user_mode, zen, hard_safety, probes);
            let resource_target =
                resolve_resource_policy(res_cfg, user_mode, zen, hard_safety, probes);
            let effective_activity = derive_legacy_activity(
                user_mode,
                zen,
                hard_safety,
                &admission,
                resource_target.profile,
            );
            PolicyEvaluation {
                status: AutoPolicyStatus {
                    engine_mode: AutoEngineMode::AutoLite,
                    effective_activity,
                    power_context,
                    battery_percent: evidence.power.battery_percent,
                    session_context,
                    evidence_fresh,
                    matched_rule_id: None,
                    cooldown_remaining_seconds: None,
                    debounce_remaining_seconds: None,
                    reason_code: Some(admission.reason_code.clone()),
                    non_runner_cpu_percent: evidence.pressure.non_runner_cpu_percent,
                    gpu_utilization_percent: evidence.pressure.gpu_utilization_percent,
                    pressure_attributed: Some(evidence.pressure.attributed),
                    active_quiet_hours_rule_id: None,
                    quiet_hours_weight_multiplier_percent: None,
                },
                admission,
                resource_target,
            }
        } else {
            let mut enhanced = self.evaluate_enhanced(
                auto_cfg,
                res_cfg,
                user_mode,
                zen,
                hard_safety,
                evidence,
                power_context,
                session_context,
                evidence_fresh,
                now_ms,
            );
            enhanced.status.non_runner_cpu_percent = evidence.pressure.non_runner_cpu_percent;
            enhanced.status.gpu_utilization_percent = evidence.pressure.gpu_utilization_percent;
            enhanced.status.pressure_attributed = Some(evidence.pressure.attributed);
            enhanced
        };

        // v0.7 Quiet Hours / Off-Peak schedule evaluation:
        // Strictly subordinate to HardSafety > Zen > Manual > Auto; never overrides safety or
        // bypasses Zen/Manual modes. Only adjusts Idle resource profile conservatively when
        // `prefer_work_profile` is set in Auto mode, and reports schedule multiplier for Mesh ranking.
        if let Some(qh) = quiet_hours_match {
            eval.status.active_quiet_hours_rule_id = Some(qh.rule_id);
            eval.status.quiet_hours_weight_multiplier_percent = Some(qh.weight_multiplier_percent);
            if qh.prefer_work_profile
                && hard_safety == HardSafetyState::Clear
                && zen == ZenOverride::Disabled
                && user_mode == UserMode::Auto
                && eval.admission.allow_new_work
                && eval.resource_target.profile == ResourcePolicyProfileKey::Idle
            {
                eval.resource_target = profile_target(
                    res_cfg,
                    ResourcePolicyProfileKey::Work,
                    "resource-quiet-hours-work-profile",
                );
            }
        }

        self.record_transition_if_changed(user_mode, &eval, wall_unix_ms);
        eval
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_enhanced(
        &mut self,
        auto_cfg: &AutoPolicyConfig,
        res_cfg: &ResourcePolicyConfig,
        user_mode: UserMode,
        zen: ZenOverride,
        hard_safety: HardSafetyState,
        evidence: &WorkstationEvidence,
        power_context: PowerContextSummary,
        session_context: SessionContextSummary,
        evidence_fresh: bool,
        now_ms: u64,
    ) -> PolicyEvaluation {
        // 1. Hard safety ALWAYS takes highest precedence (even over ForceCi and Zen).
        match hard_safety {
            HardSafetyState::Unsafe => {
                self.pending_protect_since_ms = None;
                return make_eval(
                    denied(NodeState::Drained, "hard-safety-unsafe", true),
                    profile_target(
                        res_cfg,
                        ResourcePolicyProfileKey::Work,
                        "resource-hard-safety-unsafe",
                    ),
                    AutoEngineMode::EnhancedAuto,
                    EffectiveActivityContext::Unknown,
                    power_context,
                    evidence.power.battery_percent,
                    session_context,
                    evidence_fresh,
                    None,
                    None,
                    None,
                    "hard-safety-unsafe",
                );
            }
            HardSafetyState::Unknown => {
                self.pending_protect_since_ms = None;
                return make_eval(
                    denied(NodeState::Drained, "hard-safety-unknown", true),
                    profile_target(
                        res_cfg,
                        ResourcePolicyProfileKey::Work,
                        "resource-auto-hard-safety",
                    ),
                    AutoEngineMode::EnhancedAuto,
                    EffectiveActivityContext::Unknown,
                    power_context,
                    evidence.power.battery_percent,
                    session_context,
                    evidence_fresh,
                    None,
                    None,
                    None,
                    "hard-safety-unknown",
                );
            }
            HardSafetyState::Clear => {}
        }

        // 2. Zen override takes precedence over all user modes.
        if zen == ZenOverride::Enabled {
            self.pending_protect_since_ms = None;
            return make_eval(
                denied(NodeState::Offline, "zen-enabled", true),
                profile_target(
                    res_cfg,
                    ResourcePolicyProfileKey::Zen,
                    "resource-zen-override",
                ),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::Productive,
                power_context,
                evidence.power.battery_percent,
                session_context,
                evidence_fresh,
                None,
                None,
                None,
                "zen-enabled",
            );
        }

        // 3. Explicit manual modes preserve frozen v0.1/v0.2 contracts with explicit battery boundary.
        match user_mode {
            UserMode::Maintenance => {
                self.pending_protect_since_ms = None;
                return make_eval(
                    denied(NodeState::Offline, "manual-maintenance", true),
                    profile_target(
                        res_cfg,
                        ResourcePolicyProfileKey::Maintenance,
                        "resource-manual-maintenance",
                    ),
                    AutoEngineMode::EnhancedAuto,
                    EffectiveActivityContext::Productive,
                    power_context,
                    evidence.power.battery_percent,
                    session_context,
                    evidence_fresh,
                    None,
                    None,
                    None,
                    "manual-maintenance",
                );
            }
            UserMode::Work => {
                self.pending_protect_since_ms = None;
                let (profile, res_reason) = apply_battery_resource_profile(
                    ResourcePolicyProfileKey::Work,
                    "resource-manual-work",
                    power_context,
                    &auto_cfg.battery_policy,
                );
                return make_eval(
                    denied(NodeState::Drained, "manual-work", true),
                    profile_target(res_cfg, profile, res_reason),
                    AutoEngineMode::EnhancedAuto,
                    EffectiveActivityContext::Productive,
                    power_context,
                    evidence.power.battery_percent,
                    session_context,
                    evidence_fresh,
                    None,
                    None,
                    None,
                    "manual-work",
                );
            }
            UserMode::Gaming => {
                self.pending_protect_since_ms = None;
                return make_eval(
                    denied(NodeState::Drained, "manual-gaming", true),
                    profile_target(
                        res_cfg,
                        ResourcePolicyProfileKey::Gaming,
                        "resource-manual-gaming",
                    ),
                    AutoEngineMode::EnhancedAuto,
                    EffectiveActivityContext::Gaming,
                    power_context,
                    evidence.power.battery_percent,
                    session_context,
                    evidence_fresh,
                    None,
                    None,
                    None,
                    "manual-gaming",
                );
            }
            UserMode::Idle => {
                self.pending_protect_since_ms = None;
                return make_eval(
                    allowed("manual-idle"),
                    profile_target(
                        res_cfg,
                        ResourcePolicyProfileKey::Idle,
                        "resource-manual-idle",
                    ),
                    AutoEngineMode::EnhancedAuto,
                    EffectiveActivityContext::Idle,
                    power_context,
                    evidence.power.battery_percent,
                    session_context,
                    evidence_fresh,
                    None,
                    None,
                    None,
                    "manual-idle",
                );
            }
            UserMode::ForceCi => {
                self.pending_protect_since_ms = None;
                let battery_blocks_force_ci =
                    matches!(
                        power_context,
                        PowerContextSummary::Battery | PowerContextSummary::LowBattery
                    ) && !auto_cfg.battery_policy.allow_manual_force_ci_override;
                if battery_blocks_force_ci {
                    return make_eval(
                        denied(NodeState::Drained, "auto-battery-blocks-force-ci", true),
                        profile_target(
                            res_cfg,
                            ResourcePolicyProfileKey::Battery,
                            "resource-battery-protection",
                        ),
                        AutoEngineMode::EnhancedAuto,
                        EffectiveActivityContext::Productive,
                        power_context,
                        evidence.power.battery_percent,
                        session_context,
                        evidence_fresh,
                        None,
                        None,
                        None,
                        "auto-battery-blocks-force-ci",
                    );
                }
                return make_eval(
                    allowed("manual-force-ci"),
                    profile_target(
                        res_cfg,
                        ResourcePolicyProfileKey::ForceCi,
                        "resource-manual-force-ci",
                    ),
                    AutoEngineMode::EnhancedAuto,
                    EffectiveActivityContext::Idle,
                    power_context,
                    evidence.power.battery_percent,
                    session_context,
                    evidence_fresh,
                    None,
                    None,
                    None,
                    "manual-force-ci",
                );
            }
            UserMode::Auto => {}
        }

        // 4. Enhanced Auto evaluation.
        // 4a. Clock rollback / stale evidence -> immediate fail-closed.
        if evidence.user_input.clock_wrap_or_rollback || now_ms < evidence.observed_at_ms {
            self.pending_protect_since_ms = None;
            self.last_activity = Some(EffectiveActivityContext::Unknown);
            return make_eval(
                denied(NodeState::Drained, "auto-clock-rollback", true),
                profile_target(
                    res_cfg,
                    ResourcePolicyProfileKey::Work,
                    "resource-auto-probe-unknown",
                ),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::Unknown,
                power_context,
                evidence.power.battery_percent,
                session_context,
                false,
                None,
                None,
                None,
                "auto-clock-rollback",
            );
        }
        if !evidence_fresh {
            self.pending_protect_since_ms = None;
            self.last_activity = Some(EffectiveActivityContext::Unknown);
            return make_eval(
                denied(NodeState::Drained, "auto-evidence-stale", true),
                profile_target(
                    res_cfg,
                    ResourcePolicyProfileKey::Work,
                    "resource-auto-probe-unknown",
                ),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::Unknown,
                power_context,
                evidence.power.battery_percent,
                session_context,
                false,
                None,
                None,
                None,
                "auto-evidence-stale",
            );
        }

        // 4b. Post-resume reverify settle window -> immediate fail-closed until fresh evidence settles.
        if session_context == SessionContextSummary::Resuming {
            self.pending_protect_since_ms = None;
            self.last_activity = Some(EffectiveActivityContext::Unknown);
            return make_eval(
                denied(NodeState::Drained, "auto-post-resume-reverifying", true),
                profile_target(
                    res_cfg,
                    ResourcePolicyProfileKey::Work,
                    "resource-auto-awaiting-idle",
                ),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::Unknown,
                power_context,
                evidence.power.battery_percent,
                session_context,
                evidence_fresh,
                None,
                None,
                None,
                "auto-post-resume-reverifying",
            );
        }

        // Evaluate app rules & Steam first so active Gaming is detected even if session state is unusual.
        let rule_match = evaluate_app_rules(
            &auto_cfg.app_rules,
            &evidence.foreground_app,
            &evidence.same_user_running_exes,
            evidence.process_snapshot_validity,
            now_ms,
        );
        let steam_active = evidence.steam.validity == ObservationValidity::Valid
            && evidence.steam.app_active == Some(true);
        let steam_unknown = evidence.steam.validity == ObservationValidity::Unknown;

        // P1 opt-in attribution-aware external CPU & read-only GPU pressure signals:
        // Own CI Worker load is subtracted before comparison when `pressure.attributed == true`,
        // preventing self-inflicted oscillation.
        let attributed_cpu_pressure = auto_cfg.pressure_policy.enabled
            && evidence.pressure.validity == ObservationValidity::Valid
            && evidence.pressure.attributed
            && evidence
                .pressure
                .non_runner_cpu_percent
                .is_some_and(|pct| pct >= auto_cfg.pressure_policy.non_runner_cpu_protect_percent);
        let readonly_gpu_pressure = auto_cfg.pressure_policy.enabled
            && evidence.pressure.gpu_validity == ObservationValidity::Valid
            && auto_cfg
                .pressure_policy
                .gpu_protect_percent
                .is_some_and(|thr| {
                    evidence
                        .pressure
                        .gpu_utilization_percent
                        .is_some_and(|pct| pct >= thr)
                });
        let external_pressure_active = attributed_cpu_pressure || readonly_gpu_pressure;

        let (raw_activity, raw_reason, matched_rule_id) = if steam_active {
            (
                EffectiveActivityContext::Gaming,
                "auto-steam-game-active",
                None,
            )
        } else if rule_match.matched_category == Some(AppRuleCategory::Gaming) {
            (
                EffectiveActivityContext::Gaming,
                "auto-app-rule-gaming",
                rule_match.matched_rule_id.clone(),
            )
        } else if rule_match.matched_category == Some(AppRuleCategory::HighPerformance) {
            (
                EffectiveActivityContext::HighPerformance,
                "auto-app-rule-high-performance",
                rule_match.matched_rule_id.clone(),
            )
        } else if readonly_gpu_pressure {
            (
                EffectiveActivityContext::HighPerformance,
                "auto-gpu-pressure",
                None,
            )
        } else if attributed_cpu_pressure {
            (
                EffectiveActivityContext::HighPerformance,
                "auto-non-runner-cpu-pressure",
                None,
            )
        } else if rule_match.matched_category == Some(AppRuleCategory::Productive) {
            (
                EffectiveActivityContext::Productive,
                "auto-app-rule-productive",
                rule_match.matched_rule_id.clone(),
            )
        } else if evidence.session.state == WorkstationSessionState::Locked {
            // Lock alone is NEVER proof of Idle.
            (
                EffectiveActivityContext::Unknown,
                "auto-session-locked-not-idle",
                None,
            )
        } else if !matches!(evidence.session.state, WorkstationSessionState::Unlocked) {
            (
                EffectiveActivityContext::Unknown,
                "auto-session-unavailable-or-unknown",
                None,
            )
        } else if steam_unknown
            || rule_match.validity == ObservationValidity::Unknown
            || evidence.user_input.validity != ObservationValidity::Valid
        {
            (
                EffectiveActivityContext::Unknown,
                "auto-evidence-unknown",
                None,
            )
        } else {
            let idle_secs = evidence.user_input.idle_seconds.unwrap_or(0);
            if idle_secs >= auto_cfg.idle_admission_seconds {
                (EffectiveActivityContext::Idle, "auto-verified-idle", None)
            } else {
                (
                    EffectiveActivityContext::Productive,
                    "auto-user-input-recent",
                    None,
                )
            }
        };

        // 4c. Track gaming & external pressure timestamps for anti-oscillation cooldown.
        if raw_activity == EffectiveActivityContext::Gaming {
            self.last_gaming_active_at_ms = Some(now_ms);
        }
        if external_pressure_active {
            self.last_pressure_active_at_ms = Some(now_ms);
        }

        // 4d. Fast protection debounce ONLY when leaving verified Idle due to ordinary active signals
        // (Productive / Gaming / HighPerformance). Safety/Unknown/Lock never wait for debounce.
        let protect_debounce_ms = auto_cfg.protect_debounce_seconds.saturating_mul(1_000);
        let mut debounce_remaining_seconds = None;
        let effective_activity = if matches!(
            raw_activity,
            EffectiveActivityContext::Productive
                | EffectiveActivityContext::Gaming
                | EffectiveActivityContext::HighPerformance
        ) && self.last_activity == Some(EffectiveActivityContext::Idle)
            && protect_debounce_ms > 0
        {
            let since = *self.pending_protect_since_ms.get_or_insert(now_ms);
            let elapsed = now_ms.saturating_sub(since);
            if elapsed < protect_debounce_ms {
                debounce_remaining_seconds =
                    Some(protect_debounce_ms.saturating_sub(elapsed).div_ceil(1_000));
                EffectiveActivityContext::Idle
            } else {
                self.pending_protect_since_ms = None;
                raw_activity
            }
        } else {
            self.pending_protect_since_ms = None;
            raw_activity
        };

        // 4e. Game-exit & pressure-exit cooldown prevent flapping back into Idle admission.
        let cooldown_ms = auto_cfg.game_exit_cooldown_seconds.saturating_mul(1_000);
        let cooldown_remaining_seconds = if raw_activity != EffectiveActivityContext::Gaming {
            self.last_gaming_active_at_ms.and_then(|last_game_ms| {
                let elapsed = now_ms.saturating_sub(last_game_ms);
                if elapsed < cooldown_ms {
                    Some(cooldown_ms.saturating_sub(elapsed).div_ceil(1_000))
                } else {
                    None
                }
            })
        } else {
            None
        };
        let pressure_cooldown_ms = auto_cfg
            .pressure_policy
            .pressure_exit_cooldown_seconds
            .saturating_mul(1_000);
        let pressure_cooldown_remaining = if !external_pressure_active
            && auto_cfg.pressure_policy.enabled
            && pressure_cooldown_ms > 0
        {
            self.last_pressure_active_at_ms.and_then(|last_p_ms| {
                let elapsed = now_ms.saturating_sub(last_p_ms);
                if elapsed < pressure_cooldown_ms {
                    Some(pressure_cooldown_ms.saturating_sub(elapsed).div_ceil(1_000))
                } else {
                    None
                }
            })
        } else {
            None
        };

        if effective_activity != EffectiveActivityContext::Idle
            || debounce_remaining_seconds.is_none()
        {
            self.last_activity = Some(effective_activity);
        }

        // 4f. Resolve decoupled admission & resource profile with independent battery context.
        let on_battery = matches!(
            power_context,
            PowerContextSummary::Battery | PowerContextSummary::LowBattery
        );
        let power_unknown_blocks = power_context == PowerContextSummary::Unknown
            && auto_cfg.battery_policy.block_admission_on_battery;

        if effective_activity == EffectiveActivityContext::Gaming {
            return make_eval(
                denied(NodeState::Drained, raw_reason, true),
                profile_target(
                    res_cfg,
                    ResourcePolicyProfileKey::Gaming,
                    "resource-auto-gaming-active",
                ),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::Gaming,
                power_context,
                evidence.power.battery_percent,
                session_context,
                evidence_fresh,
                matched_rule_id,
                None,
                None,
                raw_reason,
            );
        }

        if cooldown_remaining_seconds.is_some()
            && effective_activity == EffectiveActivityContext::Idle
        {
            self.last_activity = Some(EffectiveActivityContext::Gaming);
            return make_eval(
                denied(NodeState::Drained, "auto-game-exit-cooldown", true),
                profile_target(
                    res_cfg,
                    ResourcePolicyProfileKey::Gaming,
                    "resource-auto-game-exit-cooldown",
                ),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::Gaming,
                power_context,
                evidence.power.battery_percent,
                session_context,
                evidence_fresh,
                None,
                cooldown_remaining_seconds,
                None,
                "auto-game-exit-cooldown",
            );
        }

        if pressure_cooldown_remaining.is_some()
            && effective_activity == EffectiveActivityContext::Idle
        {
            self.last_activity = Some(EffectiveActivityContext::HighPerformance);
            let hp_profile = match auto_cfg.high_performance_maps_to {
                HighPerformanceTarget::Gaming => ResourcePolicyProfileKey::Gaming,
                HighPerformanceTarget::Work => ResourcePolicyProfileKey::Work,
            };
            return make_eval(
                denied(NodeState::Drained, "auto-pressure-exit-cooldown", true),
                profile_target(res_cfg, hp_profile, "resource-auto-pressure-exit-cooldown"),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::HighPerformance,
                power_context,
                evidence.power.battery_percent,
                session_context,
                evidence_fresh,
                None,
                pressure_cooldown_remaining,
                None,
                "auto-pressure-exit-cooldown",
            );
        }

        if effective_activity == EffectiveActivityContext::HighPerformance {
            let hp_profile = match auto_cfg.high_performance_maps_to {
                HighPerformanceTarget::Gaming => ResourcePolicyProfileKey::Gaming,
                HighPerformanceTarget::Work => ResourcePolicyProfileKey::Work,
            };
            let (profile, res_reason) = apply_battery_resource_profile(
                hp_profile,
                "resource-auto-high-performance",
                power_context,
                &auto_cfg.battery_policy,
            );
            return make_eval(
                denied(NodeState::Drained, raw_reason, true),
                profile_target(res_cfg, profile, res_reason),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::HighPerformance,
                power_context,
                evidence.power.battery_percent,
                session_context,
                evidence_fresh,
                matched_rule_id,
                cooldown_remaining_seconds,
                None,
                raw_reason,
            );
        }

        if effective_activity == EffectiveActivityContext::Productive {
            let (profile, res_reason) = apply_battery_resource_profile(
                ResourcePolicyProfileKey::Work,
                "resource-auto-activity-active",
                power_context,
                &auto_cfg.battery_policy,
            );
            return make_eval(
                denied(NodeState::Drained, raw_reason, true),
                profile_target(res_cfg, profile, res_reason),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::Productive,
                power_context,
                evidence.power.battery_percent,
                session_context,
                evidence_fresh,
                matched_rule_id,
                cooldown_remaining_seconds,
                None,
                raw_reason,
            );
        }

        if effective_activity == EffectiveActivityContext::Unknown {
            let (profile, res_reason) = apply_battery_resource_profile(
                ResourcePolicyProfileKey::Work,
                "resource-auto-probe-unknown",
                power_context,
                &auto_cfg.battery_policy,
            );
            return make_eval(
                denied(NodeState::Drained, raw_reason, true),
                profile_target(res_cfg, profile, res_reason),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::Unknown,
                power_context,
                evidence.power.battery_percent,
                session_context,
                evidence_fresh,
                None,
                cooldown_remaining_seconds,
                None,
                raw_reason,
            );
        }

        // Verified Idle activity: still check independent battery context before permitting admission.
        if on_battery
            && (auto_cfg.battery_policy.block_admission_on_battery
                || power_context == PowerContextSummary::LowBattery)
        {
            let reason = if power_context == PowerContextSummary::LowBattery {
                "auto-low-battery-protection"
            } else {
                "auto-battery-protection"
            };
            let (profile, res_reason) = if auto_cfg.battery_policy.throttle_active_work_on_battery {
                (
                    ResourcePolicyProfileKey::Battery,
                    "resource-battery-protection",
                )
            } else {
                (ResourcePolicyProfileKey::Idle, "resource-auto-idle")
            };
            return make_eval(
                denied(NodeState::Drained, reason, true),
                profile_target(res_cfg, profile, res_reason),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::Idle,
                power_context,
                evidence.power.battery_percent,
                session_context,
                evidence_fresh,
                None,
                None,
                debounce_remaining_seconds,
                reason,
            );
        }

        if power_unknown_blocks {
            return make_eval(
                denied(NodeState::Drained, "auto-power-unknown", true),
                profile_target(
                    res_cfg,
                    ResourcePolicyProfileKey::Work,
                    "resource-auto-probe-unknown",
                ),
                AutoEngineMode::EnhancedAuto,
                EffectiveActivityContext::Unknown,
                power_context,
                evidence.power.battery_percent,
                session_context,
                evidence_fresh,
                None,
                None,
                None,
                "auto-power-unknown",
            );
        }

        // All gates verified: Idle permits new admission and unrestricted Idle resource profile.
        let (profile, res_reason) =
            if on_battery && auto_cfg.battery_policy.throttle_active_work_on_battery {
                (
                    ResourcePolicyProfileKey::Battery,
                    "resource-battery-protection",
                )
            } else {
                (ResourcePolicyProfileKey::Idle, "resource-auto-idle")
            };
        let reason = if debounce_remaining_seconds.is_some() {
            "auto-protect-debounce-pending"
        } else {
            "auto-verified-idle"
        };
        make_eval(
            allowed(reason),
            profile_target(res_cfg, profile, res_reason),
            AutoEngineMode::EnhancedAuto,
            EffectiveActivityContext::Idle,
            power_context,
            evidence.power.battery_percent,
            session_context,
            evidence_fresh,
            None,
            None,
            debounce_remaining_seconds,
            reason,
        )
    }

    fn record_transition_if_changed(
        &mut self,
        user_mode: UserMode,
        eval: &PolicyEvaluation,
        wall_unix_ms: u64,
    ) {
        let key = (
            user_mode,
            eval.status.engine_mode,
            eval.status.effective_activity,
            eval.status.power_context,
            eval.admission.desired_node_state,
            eval.admission.allow_new_work,
            eval.resource_target.profile,
            eval.admission.reason_code.as_str().to_owned(),
        );
        if self.last_transition_key.as_ref() == Some(&key) {
            return;
        }
        self.last_transition_key = Some(key);
        if self.history.len() >= MAX_POLICY_HISTORY_EVENTS {
            self.history.pop_front();
        }
        self.history.push_back(PolicyDecisionEvent {
            timestamp_unix_ms: wall_unix_ms,
            user_mode,
            engine_mode: eval.status.engine_mode,
            effective_activity: eval.status.effective_activity,
            power_context: eval.status.power_context,
            desired_node_state: eval.admission.desired_node_state,
            allow_new_work: eval.admission.allow_new_work,
            active_resource_profile: eval.resource_target.profile,
            reason_code: eval.admission.reason_code.clone(),
        });
    }
}

/// Runs a pure local dry-run simulation of Enhanced/Lite Auto Policy with zero side effects.
pub fn simulate_auto_policy(
    base_auto_cfg: &AutoPolicyConfig,
    res_cfg: &ResourcePolicyConfig,
    input: &AutoPolicySimulationInput,
) -> Result<AutoPolicySimulationResult, ReasonCode> {
    let mut cfg = input
        .draft_auto_policy
        .clone()
        .unwrap_or_else(|| base_auto_cfg.clone());
    cfg.validate()?;
    // Dry-run evaluates the settled state directly without requiring multi-tick debounce waiting.
    cfg.protect_debounce_seconds = 0;

    let now_ms: u64 = 120_000;
    let observed_at_ms = if input.evidence_stale {
        now_ms.saturating_sub(cfg.evidence_stale_after_seconds.saturating_mul(1_000) + 5_000)
    } else {
        now_ms
    };
    let resumed_at_ms = if input.recently_resumed {
        Some(now_ms.saturating_sub(1_000))
    } else {
        None
    };

    let mut running_exes: BTreeSet<String> = input
        .running_executables
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let fg_exe = input
        .foreground_executable
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    if let Some(ref fg) = fg_exe {
        running_exes.insert(fg.clone());
    }

    let evidence = WorkstationEvidence {
        observed_at_ms,
        user_input: UserInputEvidence {
            validity: if input.idle_seconds.is_some() {
                ObservationValidity::Valid
            } else {
                ObservationValidity::Unknown
            },
            idle_seconds: input.idle_seconds,
            clock_wrap_or_rollback: false,
            observed_at_ms,
            reason_code: None,
        },
        session: SessionEvidence {
            validity: match input.session_state {
                WorkstationSessionState::Unavailable => ObservationValidity::Unavailable,
                WorkstationSessionState::Unknown => ObservationValidity::Unknown,
                _ => ObservationValidity::Valid,
            },
            state: input.session_state,
            resumed_at_ms,
            observed_at_ms,
            reason_code: None,
        },
        foreground_app: ForegroundAppEvidence {
            validity: if fg_exe.is_some() {
                ObservationValidity::Valid
            } else {
                ObservationValidity::Unavailable
            },
            executable_name: fg_exe,
            same_user: Some(true),
            observed_at_ms,
            reason_code: None,
        },
        steam: SteamEvidence {
            validity: if input.steam_app_active.is_some() {
                ObservationValidity::Valid
            } else {
                ObservationValidity::Unavailable
            },
            app_active: input.steam_app_active,
            observed_at_ms,
            reason_code: None,
        },
        same_user_running_exes: running_exes,
        process_snapshot_validity: ObservationValidity::Valid,
        power: PowerEvidence {
            validity: match input.power_source {
                PowerSourceState::Unavailable => ObservationValidity::Unavailable,
                PowerSourceState::Unknown => ObservationValidity::Unknown,
                _ => ObservationValidity::Valid,
            },
            source: input.power_source,
            battery_percent: input.battery_percent,
            observed_at_ms,
            reason_code: None,
        },
        pressure: PressureEvidence::default(),
    };

    // Synthesize equivalent legacy probes when simulating with `enhanced_enabled == false`.
    let probes = synthesize_probes_for_simulation(input, cfg.idle_admission_seconds);

    let mut engine = IntelligentAutoEngine::new();
    let eval = engine.evaluate(
        &cfg,
        res_cfg,
        input.user_mode,
        input.zen,
        input.hard_safety,
        &probes,
        &evidence,
        now_ms,
        input.simulated_unix_ms.unwrap_or(0),
    );

    Ok(AutoPolicySimulationResult {
        dry_run: true,
        admission: eval.admission,
        active_resource_profile: eval.resource_target.profile,
        active_resource_reason_code: eval.resource_target.reason_code,
        status: eval.status,
    })
}

fn synthesize_probes_for_simulation(
    input: &AutoPolicySimulationInput,
    idle_threshold: u64,
) -> Vec<ProbeSnapshot> {
    use crate::{ProbeHealth, ProbeId, ProbeRuntimeState};

    let ua_state = match input.idle_seconds {
        Some(s) if s >= idle_threshold => ProbeRuntimeState::Inactive,
        Some(_) => ProbeRuntimeState::Active,
        None => ProbeRuntimeState::Unknown,
    };
    let steam_state = match input.steam_app_active {
        Some(true) => ProbeRuntimeState::Active,
        Some(false) => ProbeRuntimeState::Inactive,
        None => ProbeRuntimeState::Unavailable,
    };
    vec![
        ProbeSnapshot {
            id: ProbeId::new("user-activity").unwrap(),
            enabled: true,
            health: if ua_state == ProbeRuntimeState::Unknown {
                ProbeHealth::Degraded
            } else {
                ProbeHealth::Healthy
            },
            runtime_state: ua_state,
            reason_code: None,
        },
        ProbeSnapshot {
            id: ProbeId::new("steam-game").unwrap(),
            enabled: true,
            health: if steam_state == ProbeRuntimeState::Unavailable {
                ProbeHealth::Unavailable
            } else {
                ProbeHealth::Healthy
            },
            runtime_state: steam_state,
            reason_code: None,
        },
    ]
}

fn classify_power_context(
    power: &PowerEvidence,
    battery_cfg: &BatteryPolicyConfig,
) -> PowerContextSummary {
    match power.validity {
        ObservationValidity::Unavailable | ObservationValidity::Disabled => {
            PowerContextSummary::Unavailable
        }
        ObservationValidity::Unknown | ObservationValidity::Stale => PowerContextSummary::Unknown,
        ObservationValidity::Valid => match power.source {
            PowerSourceState::Ac => PowerContextSummary::Ac,
            PowerSourceState::Battery => {
                if power
                    .battery_percent
                    .is_some_and(|pct| pct <= battery_cfg.low_battery_threshold_percent)
                {
                    PowerContextSummary::LowBattery
                } else {
                    PowerContextSummary::Battery
                }
            }
            PowerSourceState::Unknown => PowerContextSummary::Unknown,
            PowerSourceState::Unavailable => PowerContextSummary::Unavailable,
        },
    }
}

fn classify_session_context(
    session: &SessionEvidence,
    resume_reverify_seconds: u64,
    now_ms: u64,
) -> SessionContextSummary {
    let resume_ms = resume_reverify_seconds.saturating_mul(1_000);
    if let Some(resumed_at) = session.resumed_at_ms {
        if now_ms >= resumed_at && now_ms.saturating_sub(resumed_at) < resume_ms {
            return SessionContextSummary::Resuming;
        }
    }
    match session.state {
        WorkstationSessionState::Unlocked => SessionContextSummary::Unlocked,
        WorkstationSessionState::Locked => SessionContextSummary::Locked,
        WorkstationSessionState::Inactive => SessionContextSummary::Inactive,
        WorkstationSessionState::Unknown => SessionContextSummary::Unknown,
        WorkstationSessionState::Unavailable => SessionContextSummary::Unavailable,
    }
}

fn is_evidence_fresh(
    evidence: &WorkstationEvidence,
    stale_after_seconds: u64,
    now_ms: u64,
) -> bool {
    if now_ms < evidence.observed_at_ms {
        return false;
    }
    now_ms.saturating_sub(evidence.observed_at_ms) <= stale_after_seconds.saturating_mul(1_000)
}

fn apply_battery_resource_profile(
    base_profile: ResourcePolicyProfileKey,
    base_reason: &'static str,
    power_context: PowerContextSummary,
    battery_cfg: &BatteryPolicyConfig,
) -> (ResourcePolicyProfileKey, &'static str) {
    let on_battery = matches!(
        power_context,
        PowerContextSummary::Battery | PowerContextSummary::LowBattery
    );
    if on_battery
        && battery_cfg.throttle_active_work_on_battery
        && base_profile != ResourcePolicyProfileKey::Gaming
    {
        (
            ResourcePolicyProfileKey::Battery,
            "resource-battery-protection",
        )
    } else {
        (base_profile, base_reason)
    }
}

fn derive_legacy_activity(
    user_mode: UserMode,
    zen: ZenOverride,
    hard_safety: HardSafetyState,
    admission: &AdmissionDecision,
    profile: ResourcePolicyProfileKey,
) -> EffectiveActivityContext {
    if hard_safety != HardSafetyState::Clear {
        return EffectiveActivityContext::Unknown;
    }
    if zen == ZenOverride::Enabled {
        return EffectiveActivityContext::Productive;
    }
    match user_mode {
        UserMode::Gaming => EffectiveActivityContext::Gaming,
        UserMode::Idle | UserMode::ForceCi => EffectiveActivityContext::Idle,
        UserMode::Work | UserMode::Maintenance => EffectiveActivityContext::Productive,
        UserMode::Auto => {
            if admission.allow_new_work {
                EffectiveActivityContext::Idle
            } else if profile == ResourcePolicyProfileKey::Gaming {
                EffectiveActivityContext::Gaming
            } else if admission.reason_code.as_str().contains("unknown") {
                EffectiveActivityContext::Unknown
            } else {
                EffectiveActivityContext::Productive
            }
        }
    }
}

fn profile_target(
    res_cfg: &ResourcePolicyConfig,
    profile: ResourcePolicyProfileKey,
    reason: &'static str,
) -> ResolvedResourceTarget {
    ResolvedResourceTarget {
        profile,
        policy: res_cfg.profile(profile).clone(),
        reason_code: static_reason(reason),
    }
}

#[allow(clippy::too_many_arguments)]
fn make_eval(
    admission: AdmissionDecision,
    resource_target: ResolvedResourceTarget,
    engine_mode: AutoEngineMode,
    effective_activity: EffectiveActivityContext,
    power_context: PowerContextSummary,
    battery_percent: Option<u8>,
    session_context: SessionContextSummary,
    evidence_fresh: bool,
    matched_rule_id: Option<String>,
    cooldown_remaining_seconds: Option<u64>,
    debounce_remaining_seconds: Option<u64>,
    reason: &'static str,
) -> PolicyEvaluation {
    PolicyEvaluation {
        admission,
        resource_target,
        status: AutoPolicyStatus {
            engine_mode,
            effective_activity,
            power_context,
            battery_percent,
            session_context,
            evidence_fresh,
            matched_rule_id,
            cooldown_remaining_seconds,
            debounce_remaining_seconds,
            reason_code: Some(static_reason(reason)),
            non_runner_cpu_percent: None,
            gpu_utilization_percent: None,
            pressure_attributed: None,
            active_quiet_hours_rule_id: None,
            quiet_hours_weight_multiplier_percent: None,
        },
    }
}

fn allowed(reason: &'static str) -> AdmissionDecision {
    AdmissionDecision {
        allow_new_work: true,
        desired_node_state: NodeState::Full,
        reason_code: static_reason(reason),
        drain_requested: false,
    }
}

fn denied(node_state: NodeState, reason: &'static str, drain_requested: bool) -> AdmissionDecision {
    AdmissionDecision {
        allow_new_work: false,
        desired_node_state: node_state,
        reason_code: static_reason(reason),
        drain_requested,
    }
}

fn static_reason(value: &'static str) -> ReasonCode {
    ReasonCode::new(value).expect("static auto policy reason code must be valid kebab-case")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppMatchScope, ProbeHealth, ProbeId, ProbeRuntimeState};

    fn fresh_idle_evidence(now_ms: u64, idle_secs: u64) -> WorkstationEvidence {
        WorkstationEvidence {
            observed_at_ms: now_ms,
            user_input: UserInputEvidence {
                validity: ObservationValidity::Valid,
                idle_seconds: Some(idle_secs),
                clock_wrap_or_rollback: false,
                observed_at_ms: now_ms,
                reason_code: None,
            },
            session: SessionEvidence {
                validity: ObservationValidity::Valid,
                state: WorkstationSessionState::Unlocked,
                resumed_at_ms: None,
                observed_at_ms: now_ms,
                reason_code: None,
            },
            foreground_app: ForegroundAppEvidence {
                validity: ObservationValidity::Valid,
                executable_name: Some("explorer.exe".to_owned()),
                same_user: Some(true),
                observed_at_ms: now_ms,
                reason_code: None,
            },
            steam: SteamEvidence {
                validity: ObservationValidity::Valid,
                app_active: Some(false),
                observed_at_ms: now_ms,
                reason_code: None,
            },
            same_user_running_exes: BTreeSet::new(),
            process_snapshot_validity: ObservationValidity::Valid,
            power: PowerEvidence {
                validity: ObservationValidity::Valid,
                source: PowerSourceState::Ac,
                battery_percent: Some(100),
                observed_at_ms: now_ms,
                reason_code: None,
            },
            pressure: PressureEvidence::default(),
        }
    }

    fn enhanced_cfg() -> AutoPolicyConfig {
        AutoPolicyConfig {
            enhanced_enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn default_auto_policy_is_opt_in_auto_lite_and_reversible() {
        let auto_cfg = AutoPolicyConfig::default();
        assert!(!auto_cfg.enhanced_enabled, "enhanced Auto must be opt-in");
        assert!(auto_cfg.validate().is_ok());

        let res_cfg = ResourcePolicyConfig::default();
        assert!(!res_cfg.enabled, "resource control must remain opt-in");

        let mut engine = IntelligentAutoEngine::new();
        let ev = fresh_idle_evidence(10_000, 600);
        let probes = vec![ProbeSnapshot {
            id: ProbeId::new("user-activity").unwrap(),
            enabled: true,
            health: ProbeHealth::Healthy,
            runtime_state: ProbeRuntimeState::Active,
            reason_code: None,
        }];
        let out = engine.evaluate(
            &auto_cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &probes,
            &ev,
            10_000,
            10_000,
        );
        assert_eq!(out.status.engine_mode, AutoEngineMode::AutoLite);
        assert!(!out.admission.allow_new_work);
        assert_eq!(out.admission.reason_code.as_str(), "auto-probe-active");
    }

    #[test]
    fn precedence_hard_safety_zen_manual_and_battery_force_ci_boundary() {
        let mut cfg = enhanced_cfg();
        let res_cfg = ResourcePolicyConfig::default();
        let mut engine = IntelligentAutoEngine::new();
        let mut bat_ev = fresh_idle_evidence(10_000, 600);
        bat_ev.power.source = PowerSourceState::Battery;
        bat_ev.power.battery_percent = Some(60);

        // HardSafety Unsafe ALWAYS outranks ForceCi
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::ForceCi,
            ZenOverride::Disabled,
            HardSafetyState::Unsafe,
            &[],
            &bat_ev,
            10_000,
            10_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(out.admission.reason_code.as_str(), "hard-safety-unsafe");

        // Zen outranks ForceCi
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::ForceCi,
            ZenOverride::Enabled,
            HardSafetyState::Clear,
            &[],
            &bat_ev,
            11_000,
            11_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(out.resource_target.profile, ResourcePolicyProfileKey::Zen);

        // ForceCi overrides battery when allow_manual_force_ci_override == true
        cfg.battery_policy.allow_manual_force_ci_override = true;
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::ForceCi,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &bat_ev,
            12_000,
            12_000,
        );
        assert!(out.admission.allow_new_work);
        assert_eq!(out.admission.reason_code.as_str(), "manual-force-ci");

        // ForceCi respects battery protection when allow_manual_force_ci_override == false
        cfg.battery_policy.allow_manual_force_ci_override = false;
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::ForceCi,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &bat_ev,
            13_000,
            13_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(
            out.admission.reason_code.as_str(),
            "auto-battery-blocks-force-ci"
        );
        assert_eq!(
            out.resource_target.profile,
            ResourcePolicyProfileKey::Battery
        );
    }

    #[test]
    fn fake_clock_hysteresis_debounce_cooldown_lock_resume_and_stale_evidence() {
        let cfg = enhanced_cfg(); // debounce=3s, idle=300s, game_exit_cooldown=45s, resume=15s, stale=30s
        let res_cfg = ResourcePolicyConfig::default();
        let mut engine = IntelligentAutoEngine::new();

        // 1. t=100s: verified idle -> Full admission
        let ev = fresh_idle_evidence(100_000, 400);
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev,
            100_000,
            100_000,
        );
        assert!(out.admission.allow_new_work);
        assert_eq!(
            out.status.effective_activity,
            EffectiveActivityContext::Idle
        );

        // 2. t=101s: brief 1s input blip -> still inside 3s debounce (no flap!)
        let ev_blip = fresh_idle_evidence(101_000, 0);
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev_blip,
            101_000,
            101_000,
        );
        assert!(out.admission.allow_new_work, "1s blip must be debounced");
        assert!(out.status.debounce_remaining_seconds.is_some());

        // 3. t=104s (3s continuous active): debounce completes -> immediately protects!
        let ev_work = fresh_idle_evidence(104_000, 0);
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev_work,
            104_000,
            104_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(
            out.status.effective_activity,
            EffectiveActivityContext::Productive
        );
        assert_eq!(out.resource_target.profile, ResourcePolicyProfileKey::Work);

        // 4. t=110s: Steam game starts -> immediate Gaming (no debounce when already protected)
        let mut ev_game = fresh_idle_evidence(110_000, 0);
        ev_game.steam.app_active = Some(true);
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev_game,
            110_000,
            110_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(
            out.status.effective_activity,
            EffectiveActivityContext::Gaming
        );
        assert_eq!(
            out.resource_target.profile,
            ResourcePolicyProfileKey::Gaming
        );

        // 5. t=130s: Game exits and user idle >= 300s, but inside 45s cooldown -> stays drained!
        let ev_post_game = fresh_idle_evidence(130_000, 400);
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev_post_game,
            130_000,
            130_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(
            out.admission.reason_code.as_str(),
            "auto-game-exit-cooldown"
        );
        assert!(out.status.cooldown_remaining_seconds.is_some());

        // 6. t=160s (50s > 45s cooldown): verified Idle resumes admission!
        let ev_idle_again = fresh_idle_evidence(160_000, 400);
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev_idle_again,
            160_000,
            160_000,
        );
        assert!(out.admission.allow_new_work);
        assert_eq!(
            out.status.effective_activity,
            EffectiveActivityContext::Idle
        );

        // 7. t=170s: Session locked with idle=400s -> lock is NOT proof of idle!
        let mut ev_locked = fresh_idle_evidence(170_000, 400);
        ev_locked.session.state = WorkstationSessionState::Locked;
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev_locked,
            170_000,
            170_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(
            out.admission.reason_code.as_str(),
            "auto-session-locked-not-idle"
        );

        // 8. t=180s: Just resumed from sleep (resumed_at=175s < 15s window) -> fail-closed!
        let mut ev_resuming = fresh_idle_evidence(180_000, 400);
        ev_resuming.session.resumed_at_ms = Some(175_000);
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev_resuming,
            180_000,
            180_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(
            out.admission.reason_code.as_str(),
            "auto-post-resume-reverifying"
        );

        // 9. t=230s: Stale evidence (observed_at=180s -> 50s > 30s stale window) -> fail-closed!
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev_idle_again,
            230_000,
            230_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(out.admission.reason_code.as_str(), "auto-evidence-stale");
        assert!(!out.status.evidence_fresh);
    }

    #[test]
    fn battery_protection_and_high_performance_app_rule_decouple_admission_and_resources() {
        let mut cfg = enhanced_cfg();
        cfg.protect_debounce_seconds = 0;
        cfg.high_performance_maps_to = HighPerformanceTarget::Gaming;
        cfg.app_rules.push(AppRule {
            id: "blender-hp".to_owned(),
            executable_name: "blender.exe".to_owned(),
            category: AppRuleCategory::HighPerformance,
            match_scope: AppMatchScope::AnyRunning,
            enabled: true,
        });
        let res_cfg = ResourcePolicyConfig::default();
        let mut engine = IntelligentAutoEngine::new();

        // Battery blocks admission even when user is idle, and selects Battery 30% profile.
        let mut ev_bat = fresh_idle_evidence(50_000, 500);
        ev_bat.power.source = PowerSourceState::Battery;
        ev_bat.power.battery_percent = Some(25);
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev_bat,
            50_000,
            50_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(out.status.power_context, PowerContextSummary::LowBattery);
        assert_eq!(
            out.resource_target.profile,
            ResourcePolicyProfileKey::Battery
        );
        assert_eq!(out.resource_target.policy.cpu_max_percent, Some(30));

        // HighPerformance app rule on AC denies admission & maps to Gaming profile.
        let mut ev_hp = fresh_idle_evidence(60_000, 500);
        ev_hp
            .same_user_running_exes
            .insert("blender.exe".to_owned());
        let out = engine.evaluate(
            &cfg,
            &res_cfg,
            UserMode::Auto,
            ZenOverride::Disabled,
            HardSafetyState::Clear,
            &[],
            &ev_hp,
            60_000,
            60_000,
        );
        assert!(!out.admission.allow_new_work);
        assert_eq!(
            out.status.effective_activity,
            EffectiveActivityContext::HighPerformance
        );
        assert_eq!(
            out.resource_target.profile,
            ResourcePolicyProfileKey::Gaming
        );
        assert_eq!(out.status.matched_rule_id.as_deref(), Some("blender-hp"));
    }

    #[test]
    fn event_ring_is_bounded_and_simulation_has_no_side_effects() {
        let mut cfg = enhanced_cfg();
        cfg.protect_debounce_seconds = 0;
        let res_cfg = ResourcePolicyConfig::default();
        let mut engine = IntelligentAutoEngine::new();

        for i in 0..140u64 {
            let idle = if i % 2 == 0 { 500 } else { 0 };
            let ev = fresh_idle_evidence((i + 1) * 1_000, idle);
            engine.evaluate(
                &cfg,
                &res_cfg,
                UserMode::Auto,
                ZenOverride::Disabled,
                HardSafetyState::Clear,
                &[],
                &ev,
                (i + 1) * 1_000,
                (i + 1) * 1_000,
            );
        }
        assert_eq!(engine.history().len(), MAX_POLICY_HISTORY_EVENTS);

        let sim = simulate_auto_policy(
            &cfg,
            &res_cfg,
            &AutoPolicySimulationInput {
                user_mode: UserMode::Auto,
                zen: ZenOverride::Disabled,
                hard_safety: HardSafetyState::Clear,
                idle_seconds: Some(600),
                foreground_executable: None,
                running_executables: Vec::new(),
                steam_app_active: Some(false),
                power_source: PowerSourceState::Battery,
                battery_percent: Some(50),
                session_state: WorkstationSessionState::Unlocked,
                recently_resumed: false,
                evidence_stale: false,
                draft_auto_policy: None,
                simulated_unix_ms: None,
            },
        )
        .unwrap();
        assert!(sim.dry_run);
        assert!(!sim.admission.allow_new_work);
        assert_eq!(
            sim.active_resource_profile,
            ResourcePolicyProfileKey::Battery
        );
    }

    #[test]
    fn quiet_hours_conservatively_applies_work_profile_without_overriding_zen_or_hard_safety() {
        let mut cfg = enhanced_cfg();
        cfg.quiet_hours.push(runnermesh_protocol::QuietHoursRule {
            id: "workday-quiet".to_owned(),
            enabled: true,
            days_of_week: vec![1, 2, 3, 4, 5],
            start_hhmm: "09:00".to_owned(),
            end_hhmm: "18:00".to_owned(),
            utc: true,
            local_utc_offset_minutes: 0,
            weight_multiplier_percent: 40,
            prefer_work_profile: true,
        });
        assert!(cfg.validate().is_ok());

        let res_cfg = ResourcePolicyConfig::default();
        // Monday 11:00 UTC -> inside workday-quiet.
        let mon_1100_utc_ms = (4 * 86_400 + 11 * 3_600) * 1_000;
        let sim_idle = simulate_auto_policy(
            &cfg,
            &res_cfg,
            &AutoPolicySimulationInput {
                user_mode: UserMode::Auto,
                zen: ZenOverride::Disabled,
                hard_safety: HardSafetyState::Clear,
                idle_seconds: Some(600),
                foreground_executable: None,
                running_executables: Vec::new(),
                steam_app_active: Some(false),
                power_source: PowerSourceState::Ac,
                battery_percent: Some(100),
                session_state: WorkstationSessionState::Unlocked,
                recently_resumed: false,
                evidence_stale: false,
                draft_auto_policy: None,
                simulated_unix_ms: Some(mon_1100_utc_ms),
            },
        )
        .unwrap();
        assert!(sim_idle.admission.allow_new_work);
        assert_eq!(
            sim_idle.active_resource_profile,
            ResourcePolicyProfileKey::Work
        );
        assert_eq!(
            sim_idle.status.active_quiet_hours_rule_id.as_deref(),
            Some("workday-quiet")
        );
        assert_eq!(
            sim_idle.status.quiet_hours_weight_multiplier_percent,
            Some(40)
        );

        // Zen override MUST still dominate over quiet hours.
        let sim_zen = simulate_auto_policy(
            &cfg,
            &res_cfg,
            &AutoPolicySimulationInput {
                user_mode: UserMode::Auto,
                zen: ZenOverride::Enabled,
                hard_safety: HardSafetyState::Clear,
                idle_seconds: Some(600),
                foreground_executable: None,
                running_executables: Vec::new(),
                steam_app_active: Some(false),
                power_source: PowerSourceState::Ac,
                battery_percent: Some(100),
                session_state: WorkstationSessionState::Unlocked,
                recently_resumed: false,
                evidence_stale: false,
                draft_auto_policy: None,
                simulated_unix_ms: Some(mon_1100_utc_ms),
            },
        )
        .unwrap();
        assert!(!sim_zen.admission.allow_new_work);
        assert_eq!(
            sim_zen.active_resource_profile,
            ResourcePolicyProfileKey::Zen
        );
    }
}
