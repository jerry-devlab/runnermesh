//! Pure deterministic v0.5 dynamic capacity coordination engine (`ADR 0009`).
//!
//! Architecture & safety invariants:
//! - Pure function over Hub-computed fresh `ONLINE` nodes and persisted `CoordinationPolicy`.
//! - Zero I/O, zero wall-clock calls, zero GitHub queue parsing, zero job migration.
//! - Excludes `STALE`, `OFFLINE`, `UNKNOWN`, revoked, unconsented, unhealthy, Zen, manual-mode,
//!   battery-disallowed, CPU-over-cap, capability-mismatched, cooldown, and in-flight nodes.
//! - NEVER trims a node that currently has busy Workers.
//! - Enforces per-node switch cooldown (`min_switch_cooldown_secs`) and global hourly rate cap.
//! - Deterministic ranking: `(priority_weight DESC, ac_power DESC, cpu_headroom DESC, node_id ASC)`
//!   for filling deficits; exact reverse when trimming surplus idle capacity.

use std::collections::{BTreeMap, BTreeSet};

use runnermesh_protocol::{
    evaluate_quiet_hours, CoordinationActionPlan, CoordinationEvaluationSummary,
    CoordinationNodeSkip, CoordinationPolicy, DemandSignalRecord, MeshHealthState, MeshNodeView,
    MeshPresenceState, MeshRunnerReachability, MAX_DEMAND_QUEUED_JOBS, MAX_NODE_PRIORITY_WEIGHT,
    MIN_NODE_PRIORITY_WEIGHT,
};

/// Pure demand-elasticity inputs loaded by the Hub store from SQLite.
#[derive(Clone, Debug, Default)]
pub struct DemandElasticityInput {
    pub active_signals: Vec<DemandSignalRecord>,
    pub previous_effective_target: Option<u32>,
    pub last_target_change_unix_ms: Option<u64>,
}

#[derive(Clone, Debug)]
struct CandidateNode {
    node_id: String,
    physical_host_key: String,
    parent_host_not_idle: bool,
    priority_weight: u16,
    on_ac_power: bool,
    cpu_headroom: u8,
    policy_revision: u64,
    currently_admitted_idle: usize,
    currently_busy: usize,
    currently_paused_by_coord: bool,
    locally_idle: bool,
    potential_runners: usize,
}

fn is_parent_host_idle(parent: &MeshNodeView) -> bool {
    if parent.revoked || parent.presence != MeshPresenceState::Online {
        return false;
    }
    let Some(snap) = parent.latest_snapshot.as_ref() else {
        return false;
    };
    if snap.policy.zen.eq_ignore_ascii_case("enabled") {
        return false;
    }
    if !snap.policy.user_mode.eq_ignore_ascii_case("auto") {
        return false;
    }
    if !snap
        .activity
        .effective_activity
        .eq_ignore_ascii_case("idle")
    {
        return false;
    }
    let on_low_battery = snap
        .activity
        .power_context
        .eq_ignore_ascii_case("low_battery")
        || snap
            .activity
            .power_context
            .eq_ignore_ascii_case("low-battery");
    !on_low_battery && snap.policy.allow_new_work
}

/// Evaluates current fleet supply against `policy` (without external demand signals) and produces
/// bounded, deterministic `CoordinationActionPlan` hints without mutating any state.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_fleet_coordination(
    now_unix_ms: u64,
    policy: &CoordinationPolicy,
    dry_run: bool,
    nodes: &[MeshNodeView],
    last_coord_command_ms_by_node: &BTreeMap<String, u64>,
    in_flight_coord_nodes: &BTreeSet<String>,
    in_flight_coord_hints: &BTreeMap<String, bool>,
    commands_emitted_last_hour: u32,
) -> CoordinationEvaluationSummary {
    evaluate_fleet_coordination_with_demand(
        now_unix_ms,
        policy,
        dry_run,
        nodes,
        last_coord_command_ms_by_node,
        in_flight_coord_nodes,
        in_flight_coord_hints,
        commands_emitted_last_hour,
        &DemandElasticityInput::default(),
    )
}

/// Evaluates current fleet supply against `policy` and bounded `DemandElasticityInput`, producing
/// deterministic `CoordinationActionPlan` hints without mutating any state.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_fleet_coordination_with_demand(
    now_unix_ms: u64,
    policy: &CoordinationPolicy,
    dry_run: bool,
    nodes: &[MeshNodeView],
    last_coord_command_ms_by_node: &BTreeMap<String, u64>,
    in_flight_coord_nodes: &BTreeSet<String>,
    in_flight_coord_hints: &BTreeMap<String, bool>,
    commands_emitted_last_hour: u32,
    demand: &DemandElasticityInput,
) -> CoordinationEvaluationSummary {
    let mut skipped_nodes = Vec::new();
    let mut candidates = Vec::new();
    let mut total_admitted_idle: usize = 0;
    let mut total_busy: usize = 0;
    let mut in_flight_fills: usize = 0;
    let mut in_flight_trims: usize = 0;
    let mut admitted_idle_physical_hosts: BTreeSet<String> = BTreeSet::new();
    let nodes_by_id: BTreeMap<&str, &MeshNodeView> =
        nodes.iter().map(|n| (n.node_id.as_str(), n)).collect();
    let active_quiet_hours = evaluate_quiet_hours(&policy.quiet_hours, now_unix_ms);

    let mut active_demand_signals = 0usize;
    let mut effective_queued_jobs = 0u32;
    for sig in &demand.active_signals {
        if sig.expires_at_unix_ms <= now_unix_ms {
            continue;
        }
        let signal_matches_policy = policy.required_capability_tags.is_empty()
            || sig.capability_tags.is_empty()
            || policy
                .required_capability_tags
                .iter()
                .all(|req| sig.capability_tags.iter().any(|t| t == req));
        if signal_matches_policy {
            active_demand_signals += 1;
            effective_queued_jobs = effective_queued_jobs
                .saturating_add(sig.queued_jobs)
                .min(MAX_DEMAND_QUEUED_JOBS);
        }
    }

    let effective_target_warm = if !policy.demand_elasticity_enabled {
        policy.target_warm_admitted_runners
    } else {
        let min_w = policy.min_warm_admitted_runners;
        let max_w = policy.max_warm_admitted_runners.max(min_w);
        let raw_desired = min_w
            .saturating_add(effective_queued_jobs)
            .clamp(min_w, max_w);
        let prev = demand
            .previous_effective_target
            .unwrap_or(min_w)
            .clamp(min_w, max_w);
        if raw_desired > prev {
            let up_ms = policy.demand_scale_up_cooldown_secs.saturating_mul(1_000);
            if demand
                .last_target_change_unix_ms
                .is_some_and(|ts| now_unix_ms.saturating_sub(ts) < up_ms)
            {
                prev
            } else {
                raw_desired
            }
        } else if raw_desired < prev {
            let down_ms = policy.demand_scale_down_cooldown_secs.saturating_mul(1_000);
            if demand
                .last_target_change_unix_ms
                .is_some_and(|ts| now_unix_ms.saturating_sub(ts) < down_ms)
            {
                prev
            } else {
                raw_desired
            }
        } else {
            raw_desired
        }
    };

    for node in nodes {
        if node.revoked {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "revoked".to_owned(),
            });
            continue;
        }
        if node.presence != MeshPresenceState::Online {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "presence-not-online".to_owned(),
            });
            continue;
        }
        let Some(snap) = node.latest_snapshot.as_ref() else {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "snapshot-missing".to_owned(),
            });
            continue;
        };

        // Count truthful fresh fleet admitted-idle & busy capacity across fresh Online nodes
        // matching the policy's required_capability_tags scope (when tags are configured).
        let matches_required_tags = policy.required_capability_tags.is_empty()
            || snap.supply_profile.as_ref().is_some_and(|supply| {
                policy
                    .required_capability_tags
                    .iter()
                    .all(|req| supply.capability_tags.iter().any(|t| t == req))
            });
        let mut node_admitted_idle = 0usize;
        let mut node_busy = 0usize;
        let mut node_controllable_runners = 0usize;
        for r in &snap.runners {
            if r.worker_busy == Some(true) || r.reachability == MeshRunnerReachability::Busy {
                node_busy += 1;
            } else if r.reachability == MeshRunnerReachability::Listening
                && r.worker_busy == Some(false)
                && r.selector_present == Some(true)
                && r.desired_enabled
                && snap.policy.allow_new_work
            {
                node_admitted_idle += 1;
            }
            if r.desired_enabled && r.managed_admission {
                node_controllable_runners += 1;
            }
        }
        let physical_host_key = snap
            .host
            .parent_node_id
            .clone()
            .unwrap_or_else(|| node.node_id.clone());
        let parent_host_not_idle = snap
            .host
            .parent_node_id
            .as_deref()
            .and_then(|pid| nodes_by_id.get(pid))
            .is_some_and(|parent_node| !is_parent_host_idle(parent_node));
        if matches_required_tags {
            if !parent_host_not_idle {
                total_admitted_idle += node_admitted_idle;
                if node_admitted_idle > 0 {
                    admitted_idle_physical_hosts.insert(physical_host_key.clone());
                }
            }
            total_busy += node_busy;
        }

        // Eligibility gates (strict triple opt-in + local sovereignty + freshness/health/budget).
        if !snap.policy.remote_control_enabled {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "remote-control-not-consented".to_owned(),
            });
            continue;
        }
        let Some(supply) = snap.supply_profile.as_ref() else {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "coordination-not-opted-in".to_owned(),
            });
            continue;
        };
        if !supply.coordination_enabled {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "coordination-not-opted-in".to_owned(),
            });
            continue;
        }
        if supply.max_admitted_runners == 0 || node_controllable_runners == 0 {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "no-eligible-runners".to_owned(),
            });
            continue;
        }
        if snap.health != MeshHealthState::Healthy {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "health-not-healthy".to_owned(),
            });
            continue;
        }
        if snap.policy.zen.eq_ignore_ascii_case("enabled") {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "local-zen-active".to_owned(),
            });
            continue;
        }
        if !snap.policy.user_mode.eq_ignore_ascii_case("auto") {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "manual-mode-active".to_owned(),
            });
            continue;
        }
        if !snap.activity.evidence_fresh {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "local-evidence-stale".to_owned(),
            });
            continue;
        }
        let on_ac_power = snap.activity.power_context.eq_ignore_ascii_case("ac");
        let on_low_battery = snap
            .activity
            .power_context
            .eq_ignore_ascii_case("low_battery")
            || snap
                .activity
                .power_context
                .eq_ignore_ascii_case("low-battery");
        if on_low_battery {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "low-battery".to_owned(),
            });
            continue;
        }
        let on_battery = snap.activity.power_context.eq_ignore_ascii_case("battery");
        if on_battery && !supply.battery_contribution_allowed {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "battery-disallowed".to_owned(),
            });
            continue;
        }
        // v0.6-B shared-physical-host guard: when a WSL2 child declares `parent_node_id`
        // present in the Hub fleet and its parent workstation is non-idle/offline/Zen:
        // - Always exclude from deficit fill (`parent-host-not-idle`).
        // - If the child is currently admitted idle with 0 busy workers (bridge off/lagging),
        //   keep it eligible for safe parent-busy pause instead of masking capacity!
        if parent_host_not_idle {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "parent-host-not-idle".to_owned(),
            });
            if node_admitted_idle == 0 || node_busy > 0 {
                continue;
            }
        }
        let effective_cpu_pct = snap
            .host
            .non_runner_cpu_percent
            .or(snap.host.cpu_utilization_percent);
        if let Some(cpu_pct) = effective_cpu_pct {
            if cpu_pct > policy.max_host_cpu_percent {
                skipped_nodes.push(CoordinationNodeSkip {
                    node_id: node.node_id.clone(),
                    reason_code: "cpu-pressure-above-cap".to_owned(),
                });
                continue;
            }
        }
        if !matches_required_tags {
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "missing-capability-tag".to_owned(),
            });
            continue;
        }

        let currently_paused_by_coord = supply
            .active_coordination_lease
            .as_ref()
            .is_some_and(|l| !l.admit_preferred && l.remaining_secs > 0)
            || snap.policy.reason_code == "coordination-surplus-paused";
        let locally_idle = snap
            .activity
            .effective_activity
            .eq_ignore_ascii_case("idle");
        let potential_runners = usize::from(supply.max_admitted_runners)
            .min(node_controllable_runners)
            .max(1);

        if in_flight_coord_nodes.contains(&node.node_id) {
            // Only count in-flight CoordinationHints for fresh, non-revoked, tag-matching,
            // eligible Online nodes whose parent host is idle, weighted by their actual runner
            // contribution so stale/offline/busy-parent nodes never inflate supply or create phantom deficits.
            if !parent_host_not_idle {
                if let Some(&admit_preferred) = in_flight_coord_hints.get(&node.node_id) {
                    if admit_preferred {
                        if currently_paused_by_coord && node_busy == 0 && locally_idle {
                            in_flight_fills = in_flight_fills.saturating_add(potential_runners);
                        }
                    } else if node_busy == 0 && node_admitted_idle > 0 {
                        in_flight_trims = in_flight_trims.saturating_add(node_admitted_idle);
                    }
                }
            }
            skipped_nodes.push(CoordinationNodeSkip {
                node_id: node.node_id.clone(),
                reason_code: "pending-command-inflight".to_owned(),
            });
            continue;
        }
        if let Some(&last_ms) = last_coord_command_ms_by_node.get(&node.node_id) {
            let cooldown_ms = policy.min_switch_cooldown_secs.saturating_mul(1_000);
            if now_unix_ms.saturating_sub(last_ms) < cooldown_ms {
                skipped_nodes.push(CoordinationNodeSkip {
                    node_id: node.node_id.clone(),
                    reason_code: "cooldown-active".to_owned(),
                });
                continue;
            }
        }

        let cpu_headroom = effective_cpu_pct
            .map(|p| 100u8.saturating_sub(p))
            .unwrap_or(50);

        let is_dedicated_linux_server = snap.host.environment.as_deref() == Some("linux-server");
        let effective_priority_weight = match (&active_quiet_hours, is_dedicated_linux_server) {
            (Some(qh), false) if qh.weight_multiplier_percent != 100 => {
                let scaled = (u32::from(supply.priority_weight)
                    * u32::from(qh.weight_multiplier_percent))
                    / 100;
                scaled.clamp(
                    u32::from(MIN_NODE_PRIORITY_WEIGHT),
                    u32::from(MAX_NODE_PRIORITY_WEIGHT),
                ) as u16
            }
            _ => supply.priority_weight,
        };

        candidates.push(CandidateNode {
            node_id: node.node_id.clone(),
            physical_host_key,
            parent_host_not_idle,
            priority_weight: effective_priority_weight,
            on_ac_power,
            cpu_headroom,
            policy_revision: snap.policy.policy_revision,
            currently_admitted_idle: node_admitted_idle,
            currently_busy: node_busy,
            currently_paused_by_coord,
            locally_idle,
            potential_runners,
        });
    }

    let eligible_nodes = candidates
        .iter()
        .filter(|c| !c.parent_host_not_idle)
        .count();
    let effective_admitted_idle = total_admitted_idle
        .saturating_add(in_flight_fills)
        .saturating_sub(in_flight_trims);
    let warm_gap = i64::from(effective_target_warm) - (effective_admitted_idle as i64);
    let remaining_budget = policy
        .max_commands_per_hour
        .saturating_sub(commands_emitted_last_hour);
    let mut rate_limited = false;
    let mut planned_actions = Vec::new();

    if !policy.enabled && !dry_run {
        return CoordinationEvaluationSummary {
            evaluated_at_unix_ms: now_unix_ms,
            policy_enabled: policy.enabled,
            dry_run,
            target_warm_admitted_runners: effective_target_warm,
            eligible_nodes,
            admitted_idle_runners: total_admitted_idle,
            busy_runners: total_busy,
            warm_gap,
            commands_emitted_last_hour,
            rate_limited: false,
            summary_reason: "coordination-policy-disabled".to_owned(),
            planned_actions,
            skipped_nodes,
            effective_queued_jobs,
            active_demand_signals,
            active_quiet_hours_rule_id: active_quiet_hours.map(|q| q.rule_id),
        };
    }

    // Proactively pause any admitted-idle WSL2 child whose parent host is busy/offline
    // (never touching nodes with busy Workers).
    let mut busy_parent_admitted: Vec<CandidateNode> = candidates
        .iter()
        .filter(|c| {
            c.parent_host_not_idle
                && c.currently_admitted_idle > 0
                && c.currently_busy == 0
                && !c.currently_paused_by_coord
        })
        .cloned()
        .collect();
    busy_parent_admitted.sort_by(|a, b| a.node_id.cmp(&b.node_id));
    for cand in busy_parent_admitted {
        if (planned_actions.len() as u32) >= remaining_budget {
            rate_limited = true;
            break;
        }
        planned_actions.push(CoordinationActionPlan {
            target_node_id: cand.node_id,
            admit_preferred: false,
            lease_ttl_secs: policy.lease_ttl_secs,
            expected_policy_revision: Some(cand.policy_revision),
            reason_code: "parent-host-not-idle".to_owned(),
        });
    }

    if warm_gap > 0 {
        // Deficit: release coordination pause on highest-priority locally-idle paused candidates,
        // strictly excluding `parent_host_not_idle` children and preferring distinct physical hosts first.
        let mut paused: Vec<CandidateNode> = candidates
            .into_iter()
            .filter(|c| {
                !c.parent_host_not_idle
                    && c.currently_paused_by_coord
                    && c.currently_busy == 0
                    && c.locally_idle
            })
            .collect();
        paused.sort_by(|a, b| {
            let a_already_active = admitted_idle_physical_hosts.contains(&a.physical_host_key);
            let b_already_active = admitted_idle_physical_hosts.contains(&b.physical_host_key);
            let ac_ord = if policy.prefer_ac_power {
                b.on_ac_power.cmp(&a.on_ac_power)
            } else {
                std::cmp::Ordering::Equal
            };
            a_already_active
                .cmp(&b_already_active)
                .then_with(|| b.priority_weight.cmp(&a.priority_weight))
                .then(ac_ord)
                .then_with(|| b.cpu_headroom.cmp(&a.cpu_headroom))
                .then_with(|| a.node_id.cmp(&b.node_id))
        });

        let mut remaining_deficit = warm_gap as usize;
        let mut selected_physical_hosts = admitted_idle_physical_hosts;
        let mut deferred_shared_host = Vec::new();
        for cand in paused {
            if remaining_deficit == 0 {
                break;
            }
            if selected_physical_hosts.contains(&cand.physical_host_key) {
                deferred_shared_host.push(cand);
                continue;
            }
            if (planned_actions.len() as u32) >= remaining_budget {
                rate_limited = true;
                break;
            }
            selected_physical_hosts.insert(cand.physical_host_key.clone());
            planned_actions.push(CoordinationActionPlan {
                target_node_id: cand.node_id,
                admit_preferred: true,
                lease_ttl_secs: policy.lease_ttl_secs,
                expected_policy_revision: Some(cand.policy_revision),
                reason_code: "coord-fill-warm-target".to_owned(),
            });
            remaining_deficit = remaining_deficit.saturating_sub(cand.potential_runners);
        }
        // Only fall back to a sibling node on an already-active physical host if no other
        // distinct physical host can satisfy the remaining warm target.
        for cand in deferred_shared_host {
            if remaining_deficit == 0 {
                break;
            }
            if (planned_actions.len() as u32) >= remaining_budget {
                rate_limited = true;
                break;
            }
            planned_actions.push(CoordinationActionPlan {
                target_node_id: cand.node_id,
                admit_preferred: true,
                lease_ttl_secs: policy.lease_ttl_secs,
                expected_policy_revision: Some(cand.policy_revision),
                reason_code: "coord-fill-warm-target".to_owned(),
            });
            remaining_deficit = remaining_deficit.saturating_sub(cand.potential_runners);
        }
    } else if warm_gap < 0 {
        // Surplus: softly pause lowest-priority idle admitted nodes (NEVER trim nodes with busy workers).
        let mut surplus: Vec<CandidateNode> = candidates
            .into_iter()
            .filter(|c| {
                !c.parent_host_not_idle
                    && c.currently_admitted_idle > 0
                    && c.currently_busy == 0
                    && !c.currently_paused_by_coord
            })
            .collect();
        surplus.sort_by(|a, b| {
            let ac_ord = if policy.prefer_ac_power {
                a.on_ac_power.cmp(&b.on_ac_power)
            } else {
                std::cmp::Ordering::Equal
            };
            a.priority_weight
                .cmp(&b.priority_weight)
                .then(ac_ord)
                .then_with(|| a.cpu_headroom.cmp(&b.cpu_headroom))
                .then_with(|| b.node_id.cmp(&a.node_id))
        });

        let mut excess = (-warm_gap) as usize;
        for cand in surplus {
            if excess == 0 {
                break;
            }
            // Only trim if removing this node's idle runners does not push us below target.
            if cand.currently_admitted_idle > excess {
                continue;
            }
            if (planned_actions.len() as u32) >= remaining_budget {
                rate_limited = true;
                break;
            }
            planned_actions.push(CoordinationActionPlan {
                target_node_id: cand.node_id,
                admit_preferred: false,
                lease_ttl_secs: policy.lease_ttl_secs,
                expected_policy_revision: Some(cand.policy_revision),
                reason_code: "coord-trim-surplus-warm".to_owned(),
            });
            excess = excess.saturating_sub(cand.currently_admitted_idle);
        }
    }

    let summary_reason = if rate_limited && planned_actions.is_empty() {
        "coord-rate-limited".to_owned()
    } else if !planned_actions.is_empty() {
        if warm_gap > 0 {
            "coord-fill-warm-target".to_owned()
        } else {
            "coord-trim-surplus-warm".to_owned()
        }
    } else if warm_gap == 0 {
        "coord-target-satisfied".to_owned()
    } else if warm_gap > 0 {
        "coord-deficit-no-paused-candidates".to_owned()
    } else {
        "coord-surplus-no-trimmable-candidates".to_owned()
    };

    CoordinationEvaluationSummary {
        evaluated_at_unix_ms: now_unix_ms,
        policy_enabled: policy.enabled,
        dry_run,
        target_warm_admitted_runners: effective_target_warm,
        eligible_nodes,
        admitted_idle_runners: total_admitted_idle,
        busy_runners: total_busy,
        warm_gap,
        commands_emitted_last_hour,
        rate_limited,
        summary_reason,
        planned_actions,
        skipped_nodes,
        effective_queued_jobs,
        active_demand_signals,
        active_quiet_hours_rule_id: active_quiet_hours.map(|q| q.rule_id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runnermesh_protocol::{
        MeshActivitySummary, MeshCoordinationLeaseView, MeshHostSummary, MeshNodeSnapshotUpload,
        MeshNodeSupplyProfile, MeshPolicySummary, MeshResourceCapabilitiesSummary,
        MeshRunnerSummary, MESH_PROTOCOL_SCHEMA_VERSION,
    };

    struct NodeFixture {
        id: &'static str,
        presence: MeshPresenceState,
        revoked: bool,
        health: MeshHealthState,
        remote_consent: bool,
        coord_enabled: bool,
        user_mode: &'static str,
        zen: &'static str,
        power: &'static str,
        battery_allowed: bool,
        cpu_pct: Option<u8>,
        weight: u16,
        tags: Vec<&'static str>,
        admitted_idle: bool,
        busy: bool,
        paused_by_coord: bool,
        rev: u64,
    }

    impl Default for NodeFixture {
        fn default() -> Self {
            Self {
                id: "node-aaaa000011112222",
                presence: MeshPresenceState::Online,
                revoked: false,
                health: MeshHealthState::Healthy,
                remote_consent: true,
                coord_enabled: true,
                user_mode: "auto",
                zen: "disabled",
                power: "AC",
                battery_allowed: false,
                cpu_pct: Some(15),
                weight: 100,
                tags: vec!["windows"],
                admitted_idle: true,
                busy: false,
                paused_by_coord: false,
                rev: 5,
            }
        }
    }

    fn build_node(f: NodeFixture) -> MeshNodeView {
        let snap = MeshNodeSnapshotUpload {
            schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
            node_id: f.id.to_owned(),
            display_alias: Some(f.id.to_owned()),
            session_epoch: 1,
            sequence: 10,
            agent_version: "0.5.0-rc.1".to_owned(),
            agent_commit: "0000000000000000000000000000000000000000".to_owned(),
            observed_at_unix_ms: 10_000,
            health: f.health,
            health_reason_code: None,
            host: MeshHostSummary {
                os: "windows".to_owned(),
                arch: "x86_64".to_owned(),
                logical_cpu_count: 8,
                windows_build: Some(26100),
                cpu_utilization_percent: f.cpu_pct,
                memory_total_mib: Some(32768),
                memory_available_mib: Some(20000),
                ..MeshHostSummary::default()
            },
            activity: MeshActivitySummary {
                engine_mode: "enhanced".to_owned(),
                effective_activity: "IDLE".to_owned(),
                power_context: f.power.to_owned(),
                battery_percent: Some(85),
                session_context: "UNLOCKED".to_owned(),
                evidence_fresh: true,
            },
            policy: MeshPolicySummary {
                user_mode: f.user_mode.to_owned(),
                zen: f.zen.to_owned(),
                desired_node_state: if f.paused_by_coord { "DRAINED" } else { "FULL" }.to_owned(),
                achieved_node_state: None,
                allow_new_work: !f.paused_by_coord,
                active_resource_profile: "idle".to_owned(),
                resource_control_enabled: false,
                reason_code: if f.paused_by_coord {
                    "coordination-surplus-paused"
                } else {
                    "auto-idle-permits"
                }
                .to_owned(),
                policy_revision: f.rev,
                remote_control_enabled: f.remote_consent,
            },
            resource_capabilities: MeshResourceCapabilitiesSummary::default(),
            runners: vec![MeshRunnerSummary {
                runner_key: "rn-0123456789abcdef01234567".to_owned(),
                backend_kind: "user-session".to_owned(),
                desired_enabled: true,
                managed_admission: true,
                reachability: if f.busy {
                    MeshRunnerReachability::Busy
                } else {
                    MeshRunnerReachability::Listening
                },
                worker_busy: Some(f.busy),
                admission_sync_state: "IN_SYNC".to_owned(),
                selector_present: Some(f.admitted_idle && !f.paused_by_coord),
                resource_target_profile: Some("idle".to_owned()),
                resource_effective_state: Some("OBSERVE_ONLY".to_owned()),
                effective_cpu_max_percent: None,
                memory_working_set_mib: None,
                reason_code: None,
            }],
            supply_profile: Some(MeshNodeSupplyProfile {
                coordination_enabled: f.coord_enabled,
                max_admitted_runners: 1,
                battery_contribution_allowed: f.battery_allowed,
                priority_weight: f.weight,
                capability_tags: f.tags.into_iter().map(str::to_owned).collect(),
                active_coordination_lease: if f.paused_by_coord {
                    Some(MeshCoordinationLeaseView {
                        admit_preferred: false,
                        remaining_secs: 120,
                        reason_code: "coord-trim-surplus-warm".to_owned(),
                    })
                } else {
                    None
                },
            }),
        };
        MeshNodeView {
            node_id: f.id.to_owned(),
            display_alias: Some(f.id.to_owned()),
            presence: f.presence,
            revoked: f.revoked,
            registered_at_unix_ms: 1_000,
            current_session_epoch: 1,
            last_sequence: 10,
            received_at_unix_ms: Some(10_000),
            age_seconds: Some(5),
            latest_snapshot: Some(snap),
        }
    }

    #[test]
    fn surplus_trims_lowest_priority_battery_node_and_preserves_busy_workers() {
        let policy = CoordinationPolicy {
            enabled: true,
            target_warm_admitted_runners: 1,
            ..CoordinationPolicy::default()
        };
        let nodes = vec![
            build_node(NodeFixture {
                id: "node-high-ac-0001",
                weight: 200,
                power: "AC",
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-low-bat-0002",
                weight: 50,
                power: "BATTERY",
                battery_allowed: true,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-busy-0003",
                weight: 10,
                busy: true,
                admitted_idle: false,
                ..Default::default()
            }),
        ];
        let eval = evaluate_fleet_coordination(
            500_000,
            &policy,
            false,
            &nodes,
            &BTreeMap::new(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            0,
        );
        assert_eq!(eval.admitted_idle_runners, 2);
        assert_eq!(eval.busy_runners, 1);
        assert_eq!(eval.warm_gap, -1);
        assert_eq!(eval.planned_actions.len(), 1);
        assert_eq!(eval.planned_actions[0].target_node_id, "node-low-bat-0002");
        assert!(!eval.planned_actions[0].admit_preferred);
        assert_eq!(
            eval.planned_actions[0].reason_code,
            "coord-trim-surplus-warm"
        );
    }

    #[test]
    fn deficit_fills_highest_priority_paused_node_and_excludes_stale_zen_manual_and_cpu_cap() {
        let policy = CoordinationPolicy {
            enabled: true,
            target_warm_admitted_runners: 1,
            max_host_cpu_percent: 70,
            required_capability_tags: vec!["windows".to_owned()],
            ..CoordinationPolicy::default()
        };
        let nodes = vec![
            build_node(NodeFixture {
                id: "node-stale-0001",
                presence: MeshPresenceState::Stale,
                paused_by_coord: true,
                weight: 900,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-zen-0002",
                zen: "enabled",
                paused_by_coord: true,
                weight: 800,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-manual-0003",
                user_mode: "work",
                paused_by_coord: true,
                weight: 700,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-hotcpu-0004",
                cpu_pct: Some(85),
                paused_by_coord: true,
                weight: 600,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-notag-0005",
                tags: vec!["linux"],
                paused_by_coord: true,
                weight: 500,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-good-low-0006",
                paused_by_coord: true,
                weight: 100,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-good-high-0007",
                paused_by_coord: true,
                weight: 300,
                ..Default::default()
            }),
        ];
        let eval = evaluate_fleet_coordination(
            500_000,
            &policy,
            false,
            &nodes,
            &BTreeMap::new(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            0,
        );
        assert_eq!(eval.eligible_nodes, 2);
        assert_eq!(eval.warm_gap, 1);
        assert_eq!(eval.planned_actions.len(), 1);
        assert_eq!(
            eval.planned_actions[0].target_node_id,
            "node-good-high-0007"
        );
        assert!(eval.planned_actions[0].admit_preferred);
        assert_eq!(
            eval.planned_actions[0].reason_code,
            "coord-fill-warm-target"
        );
        assert!(eval
            .skipped_nodes
            .iter()
            .any(|s| s.node_id == "node-stale-0001" && s.reason_code == "presence-not-online"));
        assert!(eval
            .skipped_nodes
            .iter()
            .any(|s| s.node_id == "node-zen-0002" && s.reason_code == "local-zen-active"));
        assert!(eval
            .skipped_nodes
            .iter()
            .any(|s| s.node_id == "node-manual-0003" && s.reason_code == "manual-mode-active"));
        assert!(eval
            .skipped_nodes
            .iter()
            .any(|s| s.node_id == "node-hotcpu-0004" && s.reason_code == "cpu-pressure-above-cap"));
        assert!(eval
            .skipped_nodes
            .iter()
            .any(|s| s.node_id == "node-notag-0005" && s.reason_code == "missing-capability-tag"));
    }

    #[test]
    fn cooldown_inflight_and_hourly_rate_limit_prevent_flapping() {
        let policy = CoordinationPolicy {
            enabled: true,
            target_warm_admitted_runners: 0,
            min_switch_cooldown_secs: 120,
            max_commands_per_hour: 1,
            ..CoordinationPolicy::default()
        };
        let nodes = vec![
            build_node(NodeFixture {
                id: "node-cool-0001",
                weight: 10,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-inflight-0002",
                weight: 20,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-ready-0003",
                weight: 30,
                ..Default::default()
            }),
        ];
        let mut last_switch = BTreeMap::new();
        last_switch.insert("node-cool-0001".to_owned(), 450_000);
        let mut inflight = BTreeSet::new();
        inflight.insert("node-inflight-0002".to_owned());

        // Under hourly cap = 1 with 1 already emitted -> rate-limited, 0 actions.
        let limited = evaluate_fleet_coordination(
            500_000,
            &policy,
            false,
            &nodes,
            &last_switch,
            &inflight,
            &BTreeMap::new(),
            1,
        );
        assert!(limited.rate_limited);
        assert!(limited.planned_actions.is_empty());
        assert_eq!(limited.summary_reason, "coord-rate-limited");

        // With budget available -> skips cooldown & inflight, selects only node-ready-0003.
        let allowed = evaluate_fleet_coordination(
            500_000,
            &policy,
            false,
            &nodes,
            &last_switch,
            &inflight,
            &BTreeMap::new(),
            0,
        );
        assert!(!allowed.rate_limited);
        assert_eq!(allowed.planned_actions.len(), 1);
        assert_eq!(allowed.planned_actions[0].target_node_id, "node-ready-0003");
    }

    #[test]
    fn stale_inflight_hints_tag_scoping_low_battery_and_active_paused_nodes_are_handled_safely() {
        // 1. Stale node with in-flight fill hint MUST NOT count as positive supply!
        let policy = CoordinationPolicy {
            enabled: true,
            target_warm_admitted_runners: 1,
            required_capability_tags: vec!["gpu".to_owned()],
            ..CoordinationPolicy::default()
        };
        let mut stale_inflight_fill = build_node(NodeFixture {
            id: "node-stale-fill-0001",
            presence: MeshPresenceState::Stale,
            weight: 300,
            tags: vec!["gpu"],
            admitted_idle: false,
            paused_by_coord: true,
            ..Default::default()
        });
        stale_inflight_fill.presence = MeshPresenceState::Stale;

        // Non-GPU idle node MUST NOT inflate total_admitted_idle for `required_capability_tags=["gpu"]`.
        let cpu_only_idle = build_node(NodeFixture {
            id: "node-cpu-only-0002",
            weight: 200,
            tags: vec!["cpu"],
            admitted_idle: true,
            ..Default::default()
        });

        // Low-battery GPU node MUST be excluded unconditionally.
        let low_batt_gpu = build_node(NodeFixture {
            id: "node-lowbatt-0003",
            weight: 250,
            power: "LOW_BATTERY",
            battery_allowed: true,
            tags: vec!["gpu"],
            admitted_idle: false,
            paused_by_coord: true,
            ..Default::default()
        });

        // Gaming GPU paused node MUST NOT consume deficit budget.
        let mut gaming_gpu = build_node(NodeFixture {
            id: "node-gaming-0004",
            weight: 240,
            tags: vec!["gpu"],
            admitted_idle: false,
            paused_by_coord: true,
            ..Default::default()
        });
        gaming_gpu
            .latest_snapshot
            .as_mut()
            .unwrap()
            .activity
            .effective_activity = "GAMING".to_owned();

        // Healthy IDLE paused GPU node MUST be selected to fill the deficit!
        let healthy_idle_gpu = build_node(NodeFixture {
            id: "node-gpu-ready-0005",
            weight: 100,
            tags: vec!["gpu"],
            admitted_idle: false,
            paused_by_coord: true,
            ..Default::default()
        });

        let mut inflight_nodes = BTreeSet::new();
        inflight_nodes.insert("node-stale-fill-0001".to_owned());
        let mut inflight_hints = BTreeMap::new();
        inflight_hints.insert("node-stale-fill-0001".to_owned(), true);

        let eval = evaluate_fleet_coordination(
            500_000,
            &policy,
            false,
            &[
                stale_inflight_fill,
                cpu_only_idle,
                low_batt_gpu,
                gaming_gpu,
                healthy_idle_gpu,
            ],
            &BTreeMap::new(),
            &inflight_nodes,
            &inflight_hints,
            0,
        );
        assert_eq!(eval.admitted_idle_runners, 0);
        assert_eq!(eval.warm_gap, 1);
        assert_eq!(eval.planned_actions.len(), 1);
        assert_eq!(
            eval.planned_actions[0].target_node_id,
            "node-gpu-ready-0005"
        );
        assert!(eval.planned_actions[0].admit_preferred);
        assert!(eval
            .skipped_nodes
            .iter()
            .any(|s| s.node_id == "node-lowbatt-0003" && s.reason_code == "low-battery"));
    }

    #[test]
    fn shared_physical_host_excludes_wsl2_when_parent_busy_and_prefers_distinct_hosts() {
        let policy = CoordinationPolicy {
            enabled: true,
            target_warm_admitted_runners: 2,
            ..CoordinationPolicy::default()
        };

        // 1. Parent Windows workstation is active (PRODUCTIVE, allow_new_work=false) ->
        //    its child WSL2 node MUST be excluded with `parent-host-not-idle`.
        let mut parent_busy = build_node(NodeFixture {
            id: "node-parent-00000001",
            weight: 100,
            admitted_idle: false,
            ..Default::default()
        });
        parent_busy
            .latest_snapshot
            .as_mut()
            .unwrap()
            .activity
            .effective_activity = "PRODUCTIVE".to_owned();
        parent_busy
            .latest_snapshot
            .as_mut()
            .unwrap()
            .policy
            .allow_new_work = false;

        let mut wsl_child_blocked = build_node(NodeFixture {
            id: "node-wsl-child-0002",
            weight: 900,
            admitted_idle: false,
            paused_by_coord: true,
            ..Default::default()
        });
        wsl_child_blocked
            .latest_snapshot
            .as_mut()
            .unwrap()
            .host
            .parent_node_id = Some("node-parent-00000001".to_owned());

        // 2. Second physical host is IDLE and admitted; its WSL2 sibling has higher weight (500)
        //    than an independent third host (100), yet distinct physical host MUST be selected first!
        let parent_idle = build_node(NodeFixture {
            id: "node-parent-00000003",
            weight: 150,
            admitted_idle: true,
            ..Default::default()
        });
        let mut wsl_sibling = build_node(NodeFixture {
            id: "node-wsl-sibling-0004",
            weight: 500,
            admitted_idle: false,
            paused_by_coord: true,
            ..Default::default()
        });
        wsl_sibling
            .latest_snapshot
            .as_mut()
            .unwrap()
            .host
            .parent_node_id = Some("node-parent-00000003".to_owned());

        let distinct_linux = build_node(NodeFixture {
            id: "node-linux-host-0005",
            weight: 100,
            admitted_idle: false,
            paused_by_coord: true,
            ..Default::default()
        });

        let eval = evaluate_fleet_coordination(
            600_000,
            &policy,
            false,
            &[
                parent_busy,
                wsl_child_blocked,
                parent_idle,
                wsl_sibling,
                distinct_linux,
            ],
            &BTreeMap::new(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            0,
        );
        assert!(
            eval.skipped_nodes
                .iter()
                .any(|s| s.node_id == "node-wsl-child-0002"
                    && s.reason_code == "parent-host-not-idle")
        );
        assert_eq!(eval.planned_actions.len(), 1);
        assert_eq!(
            eval.planned_actions[0].target_node_id, "node-linux-host-0005",
            "distinct physical host must be preferred over sibling on already-active physical host"
        );

        // 3. Admitted-idle WSL2 child on a busy parent MUST NOT mask a deficit and MUST be paused.
        let mut wsl_admitted_on_busy = build_node(NodeFixture {
            id: "node-wsl-leak-0006",
            weight: 900,
            admitted_idle: true,
            paused_by_coord: false,
            ..Default::default()
        });
        wsl_admitted_on_busy
            .latest_snapshot
            .as_mut()
            .unwrap()
            .host
            .parent_node_id = Some("node-parent-00000001".to_owned());
        let mut parent_busy_2 = build_node(NodeFixture {
            id: "node-parent-00000001",
            weight: 100,
            admitted_idle: false,
            ..Default::default()
        });
        parent_busy_2
            .latest_snapshot
            .as_mut()
            .unwrap()
            .activity
            .effective_activity = "GAMING".to_owned();
        parent_busy_2
            .latest_snapshot
            .as_mut()
            .unwrap()
            .policy
            .allow_new_work = false;
        let eval2 = evaluate_fleet_coordination(
            610_000,
            &CoordinationPolicy {
                enabled: true,
                target_warm_admitted_runners: 1,
                ..CoordinationPolicy::default()
            },
            false,
            &[parent_busy_2, wsl_admitted_on_busy],
            &BTreeMap::new(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            0,
        );
        assert_eq!(eval2.admitted_idle_runners, 0);
        assert_eq!(eval2.warm_gap, 1);
        assert!(eval2.planned_actions.iter().any(|a| {
            a.target_node_id == "node-wsl-leak-0006"
                && !a.admit_preferred
                && a.reason_code == "parent-host-not-idle"
        }));
    }

    #[test]
    fn demand_elasticity_surge_cooldown_and_expiry_preserve_busy_workers() {
        let policy = CoordinationPolicy {
            enabled: true,
            demand_elasticity_enabled: true,
            min_warm_admitted_runners: 1,
            max_warm_admitted_runners: 3,
            demand_scale_up_cooldown_secs: 30,
            demand_scale_down_cooldown_secs: 180,
            ..CoordinationPolicy::default()
        };
        let nodes = vec![
            build_node(NodeFixture {
                id: "node-server-0001",
                weight: 200,
                admitted_idle: true,
                paused_by_coord: false,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-standby-0002",
                weight: 150,
                admitted_idle: false,
                paused_by_coord: true,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-standby-0003",
                weight: 120,
                admitted_idle: false,
                paused_by_coord: true,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-busy-0004",
                weight: 50,
                admitted_idle: false,
                busy: true,
                ..Default::default()
            }),
        ];

        let t0: u64 = 1_780_000_000_000;
        let surge_input = DemandElasticityInput {
            active_signals: vec![DemandSignalRecord {
                source_id: "webhook-ci-01".to_owned(),
                queued_jobs: 5,
                capability_tags: Vec::new(),
                received_at_unix_ms: t0,
                expires_at_unix_ms: t0 + 60_000,
                submitted_by_token_id: "tok-mgr".to_owned(),
            }],
            previous_effective_target: Some(1),
            last_target_change_unix_ms: Some(t0 - 60_000),
        };
        let surge = evaluate_fleet_coordination_with_demand(
            t0,
            &policy,
            false,
            &nodes,
            &BTreeMap::new(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            0,
            &surge_input,
        );
        assert_eq!(surge.target_warm_admitted_runners, 3);
        assert_eq!(surge.effective_queued_jobs, 5);
        assert_eq!(surge.active_demand_signals, 1);
        assert_eq!(surge.planned_actions.len(), 2);
        assert!(surge.planned_actions.iter().all(|a| a.admit_preferred));

        let during_cooldown = DemandElasticityInput {
            active_signals: vec![DemandSignalRecord {
                source_id: "webhook-ci-01".to_owned(),
                queued_jobs: 5,
                capability_tags: Vec::new(),
                received_at_unix_ms: t0,
                expires_at_unix_ms: t0 + 5_000,
                submitted_by_token_id: "tok-mgr".to_owned(),
            }],
            previous_effective_target: Some(3),
            last_target_change_unix_ms: Some(t0),
        };
        let damped = evaluate_fleet_coordination_with_demand(
            t0 + 10_000,
            &policy,
            false,
            &nodes,
            &BTreeMap::new(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            0,
            &during_cooldown,
        );
        assert_eq!(damped.active_demand_signals, 0);
        assert_eq!(damped.effective_queued_jobs, 0);
        assert_eq!(
            damped.target_warm_admitted_runners, 3,
            "scale-down cooldown must damp premature flapping"
        );

        let active_nodes = vec![
            build_node(NodeFixture {
                id: "node-server-0001",
                weight: 200,
                admitted_idle: true,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-standby-0002",
                weight: 150,
                admitted_idle: true,
                ..Default::default()
            }),
            build_node(NodeFixture {
                id: "node-busy-0004",
                weight: 50,
                admitted_idle: false,
                busy: true,
                ..Default::default()
            }),
        ];
        let cooled = evaluate_fleet_coordination_with_demand(
            t0 + 200_000,
            &policy,
            false,
            &active_nodes,
            &BTreeMap::new(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            0,
            &during_cooldown,
        );
        assert_eq!(cooled.target_warm_admitted_runners, 1);
        assert_eq!(cooled.planned_actions.len(), 1);
        assert_eq!(
            cooled.planned_actions[0].target_node_id,
            "node-standby-0002"
        );
        assert!(!cooled.planned_actions[0].admit_preferred);
        assert!(
            !cooled
                .planned_actions
                .iter()
                .any(|a| a.target_node_id == "node-busy-0004"),
            "busy workers must never be trimmed"
        );
    }

    #[test]
    fn hub_quiet_hours_reweights_workstations_without_penalizing_linux_servers() {
        let mon_1000_utc_ms = (4 * 86_400 + 10 * 3_600) * 1_000;
        let policy = CoordinationPolicy {
            enabled: true,
            target_warm_admitted_runners: 1,
            quiet_hours: vec![runnermesh_protocol::QuietHoursRule {
                id: "daytime-workstations-quiet".to_owned(),
                enabled: true,
                days_of_week: vec![1, 2, 3, 4, 5],
                start_hhmm: "09:00".to_owned(),
                end_hhmm: "18:00".to_owned(),
                utc: true,
                local_utc_offset_minutes: 0,
                weight_multiplier_percent: 30,
                prefer_work_profile: false,
            }],
            ..CoordinationPolicy::default()
        };

        let mut server = build_node(NodeFixture {
            id: "node-linux-srv-0001",
            weight: 100,
            admitted_idle: false,
            paused_by_coord: true,
            ..Default::default()
        });
        server.latest_snapshot.as_mut().unwrap().host.environment = Some("linux-server".to_owned());

        let mut workstation = build_node(NodeFixture {
            id: "node-workstation-0002",
            weight: 200,
            admitted_idle: false,
            paused_by_coord: true,
            ..Default::default()
        });
        workstation
            .latest_snapshot
            .as_mut()
            .unwrap()
            .host
            .environment = Some("windows-workstation".to_owned());

        let summary = evaluate_fleet_coordination_with_demand(
            mon_1000_utc_ms,
            &policy,
            false,
            &[server, workstation],
            &BTreeMap::new(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            0,
            &DemandElasticityInput::default(),
        );
        assert_eq!(
            summary.active_quiet_hours_rule_id.as_deref(),
            Some("daytime-workstations-quiet")
        );
        assert_eq!(summary.planned_actions.len(), 1);
        assert_eq!(
            summary.planned_actions[0].target_node_id,
            "node-linux-srv-0001"
        );
    }
}
