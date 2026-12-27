//! Privacy-safe local capacity & protection insights summary (v1.3).
//!
//! Aggregates strictly sanitized counters from the live `AgentSnapshot`
//! (`supply_budget_status`, bounded `policy_history`, `runner_resource_controls`,
//! and `host_metrics`) with ZERO usernames, hostnames, filesystem paths,
//! repository scopes, or secret material.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    AgentSnapshot, DailyContributionRecord, LocalContributionLedger, ResourceEnforcementState,
    ResourcePolicyProfileKey, SupplyBudgetState,
};

pub const LOCAL_INSIGHTS_SCHEMA_VERSION: u32 = 1;

/// Privacy-safe local capacity & protection insights returned by `AgentCommand::GetLocalInsights`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalInsightsSummary {
    pub schema_version: u32,
    pub supply_budget_enabled: bool,
    pub supply_budget_state: SupplyBudgetState,
    pub daily_ci_used_secs: u64,
    pub daily_ci_budget_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_budget_utilization_percent: Option<u8>,
    pub continuous_busy_secs: u64,
    pub cooldown_remaining_secs: u64,
    pub currently_admitting: bool,
    pub recent_policy_events_count: usize,
    pub admitting_events_count: usize,
    pub protected_events_count: usize,
    #[serde(default)]
    pub protection_reason_counts: BTreeMap<String, usize>,
    pub active_resource_profile: ResourcePolicyProfileKey,
    pub enforced_runner_count: usize,
    pub observe_only_runner_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_cpu_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_runner_cpu_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_gpu_percent: Option<u8>,
    #[serde(default)]
    pub total_7d_ci_secs: u64,
    #[serde(default)]
    pub daily_history: Vec<DailyContributionRecord>,
}

/// Computes a deterministic, strictly redacted `LocalInsightsSummary` from `AgentSnapshot`.
pub fn build_local_insights(snapshot: &AgentSnapshot) -> LocalInsightsSummary {
    build_local_insights_with_ledger(snapshot, &LocalContributionLedger::default())
}

/// Computes `LocalInsightsSummary` enriched with the persisted 7-day contribution ledger.
pub fn build_local_insights_with_ledger(
    snapshot: &AgentSnapshot,
    ledger: &LocalContributionLedger,
) -> LocalInsightsSummary {
    let budget = &snapshot.supply_budget_status;
    let daily_budget_utilization_percent = budget
        .daily_used_secs
        .saturating_mul(100)
        .saturating_add(budget.daily_budget_secs / 2)
        .checked_div(budget.daily_budget_secs)
        .map(|pct| pct.min(100) as u8);

    let mut admitting_events_count = 0usize;
    let mut protected_events_count = 0usize;
    let mut protection_reason_counts: BTreeMap<String, usize> = BTreeMap::new();

    for ev in &snapshot.policy_history {
        if ev.allow_new_work {
            admitting_events_count += 1;
        } else {
            protected_events_count += 1;
            *protection_reason_counts
                .entry(ev.reason_code.as_str().to_owned())
                .or_insert(0) += 1;
        }
    }

    let mut enforced_runner_count = 0usize;
    let mut observe_only_runner_count = 0usize;
    for rc in &snapshot.runner_resource_controls {
        match rc.effective_state {
            ResourceEnforcementState::Enforced | ResourceEnforcementState::PartiallyEnforced => {
                enforced_runner_count += 1;
            }
            ResourceEnforcementState::ObserveOnly => {
                observe_only_runner_count += 1;
            }
            _ => {}
        }
    }

    LocalInsightsSummary {
        schema_version: LOCAL_INSIGHTS_SCHEMA_VERSION,
        supply_budget_enabled: budget.enabled,
        supply_budget_state: budget.state,
        daily_ci_used_secs: budget.daily_used_secs,
        daily_ci_budget_secs: budget.daily_budget_secs,
        daily_budget_utilization_percent,
        continuous_busy_secs: budget.continuous_busy_secs,
        cooldown_remaining_secs: budget.cooldown_remaining_secs,
        currently_admitting: snapshot.admission.allow_new_work,
        recent_policy_events_count: snapshot.policy_history.len(),
        admitting_events_count,
        protected_events_count,
        protection_reason_counts,
        active_resource_profile: snapshot.active_resource_profile,
        enforced_runner_count,
        observe_only_runner_count,
        host_cpu_percent: snapshot
            .host_metrics
            .as_ref()
            .and_then(|m| m.cpu_utilization_percent),
        non_runner_cpu_percent: snapshot
            .host_metrics
            .as_ref()
            .and_then(|m| m.non_runner_cpu_percent),
        host_gpu_percent: snapshot
            .host_metrics
            .as_ref()
            .and_then(|m| m.gpu_utilization_percent),
        total_7d_ci_secs: ledger.total_ci_secs(),
        daily_history: ledger.days.clone(),
    }
}

/// Renders a concise human-readable text summary for `runnermesh insights`.
pub fn render_local_insights_text(summary: &LocalInsightsSummary) -> String {
    let used_min = summary.daily_ci_used_secs / 60;
    let budget_min = summary.daily_ci_budget_secs / 60;
    let util = summary
        .daily_budget_utilization_percent
        .map(|p| format!("{p}%"))
        .unwrap_or_else(|| "n/a".to_owned());
    let mut lines = vec![
        format!(
            "local insights admitting={} budget_enabled={} budget_state={} daily_ci={}m/{}m ({util})",
            summary.currently_admitting,
            summary.supply_budget_enabled,
            summary.supply_budget_state.as_protocol_str(),
            used_min,
            budget_min
        ),
        format!(
            "cooldown continuous_busy={}s cooldown_remaining={}s resource_profile={:?} enforced={} observe_only={}",
            summary.continuous_busy_secs,
            summary.cooldown_remaining_secs,
            summary.active_resource_profile,
            summary.enforced_runner_count,
            summary.observe_only_runner_count
        ),
        format!(
            "recent_policy_events total={} admitting={} protected={}",
            summary.recent_policy_events_count,
            summary.admitting_events_count,
            summary.protected_events_count
        ),
    ];
    if !summary.protection_reason_counts.is_empty() {
        let reasons: Vec<String> = summary
            .protection_reason_counts
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        lines.push(format!("protection_reasons {}", reasons.join(", ")));
    }
    if summary.host_cpu_percent.is_some()
        || summary.non_runner_cpu_percent.is_some()
        || summary.host_gpu_percent.is_some()
    {
        lines.push(format!(
            "host_metrics cpu={}% non_runner_cpu={}% gpu={}%",
            summary
                .host_cpu_percent
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_owned()),
            summary
                .non_runner_cpu_percent
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_owned()),
            summary
                .host_gpu_percent
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_owned()),
        ));
    }
    if !summary.daily_history.is_empty() {
        lines.push(format!(
            "history_7d days={} total_ci={}m",
            summary.daily_history.len(),
            summary.total_7d_ci_secs / 60
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AdmissionControlSnapshot, AdmissionDecision, AgentHealth, AutoEngineMode, BuildProvenance,
        DesiredAdmissionState, EffectiveActivityContext, NodeState, PolicyDecisionEvent,
        PowerContextSummary, ReasonCode, RunnerPhase, SupplyBudgetStatus, SystemPreferences,
        UiPreferences, UserMode, ZenOverride,
    };

    #[test]
    fn aggregates_budget_utilization_and_protection_reasons_without_pii() {
        let snap = AgentSnapshot {
            schema_version: 1,
            build: BuildProvenance {
                version: "1.3.0".to_owned(),
                commit: "0000000000000000000000000000000000000000".to_owned(),
                channel: "ci".to_owned(),
                target: "x86_64-pc-windows-msvc".to_owned(),
            },
            health: AgentHealth::Healthy,
            health_reason_code: None,
            zen: ZenOverride::Disabled,
            user_mode: UserMode::Auto,
            desired_node_state: NodeState::Full,
            achieved_node_state: Some(NodeState::Full),
            admission: AdmissionDecision {
                allow_new_work: true,
                drain_requested: false,
                desired_node_state: NodeState::Full,
                reason_code: ReasonCode::new("auto-idle-admitting").unwrap(),
            },
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            runner_phase: RunnerPhase::Listening,
            links: Vec::new(),
            probes: Vec::new(),
            ui_preferences: UiPreferences::default(),
            effective_ui_preferences: UiPreferences::default()
                .resolve(SystemPreferences::default()),
            start_on_login_preference: false,
            auto_idle_threshold_seconds: 300,
            update_checks_enabled: false,
            resource_policy: Default::default(),
            resource_capabilities: Default::default(),
            active_resource_profile: ResourcePolicyProfileKey::Idle,
            active_resource_reason_code: None,
            runner_resource_controls: Vec::new(),
            auto_policy: Default::default(),
            auto_policy_status: Default::default(),
            policy_history: vec![
                PolicyDecisionEvent {
                    timestamp_unix_ms: 1_000,
                    user_mode: UserMode::Auto,
                    engine_mode: AutoEngineMode::EnhancedAuto,
                    effective_activity: EffectiveActivityContext::Gaming,
                    power_context: PowerContextSummary::Ac,
                    desired_node_state: NodeState::Drained,
                    allow_new_work: false,
                    active_resource_profile: ResourcePolicyProfileKey::Gaming,
                    reason_code: ReasonCode::new("gaming-active").unwrap(),
                },
                PolicyDecisionEvent {
                    timestamp_unix_ms: 2_000,
                    user_mode: UserMode::Auto,
                    engine_mode: AutoEngineMode::EnhancedAuto,
                    effective_activity: EffectiveActivityContext::Idle,
                    power_context: PowerContextSummary::Ac,
                    desired_node_state: NodeState::Full,
                    allow_new_work: true,
                    active_resource_profile: ResourcePolicyProfileKey::Idle,
                    reason_code: ReasonCode::new("auto-idle-admitting").unwrap(),
                },
            ],
            admission_sync_statuses: Vec::new(),
            mesh_config: Default::default(),
            mesh_status: Default::default(),
            policy_revision: 1,
            host_metrics: None,
            host_environment: Some("windows-workstation".to_owned()),
            parent_node_id: None,
            wsl_bridge_status: None,
            supply_budget: Default::default(),
            supply_budget_status: SupplyBudgetStatus {
                enabled: true,
                state: SupplyBudgetState::WithinBudget,
                protecting: false,
                daily_used_secs: 5_400,    // 90m
                daily_budget_secs: 10_800, // 180m
                continuous_busy_secs: 600,
                max_continuous_busy_secs: 2_700,
                cooldown_remaining_secs: 0,
                day_key: 20_000,
                reason_code: None,
            },
        };

        let summary = build_local_insights(&snap);
        assert_eq!(summary.daily_budget_utilization_percent, Some(50));
        assert_eq!(summary.recent_policy_events_count, 2);
        assert_eq!(summary.admitting_events_count, 1);
        assert_eq!(summary.protected_events_count, 1);
        assert_eq!(
            summary.protection_reason_counts.get("gaming-active"),
            Some(&1)
        );

        let text = render_local_insights_text(&summary);
        assert!(text.contains("daily_ci=90m/180m (50%)"));
        assert!(text.contains("gaming-active=1"));
    }
}
