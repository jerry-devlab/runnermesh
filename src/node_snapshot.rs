//! Portable, sanitized local `NodeSnapshot` DTO boundary for future v0.4 Headless Hub (G04).
//!
//! Privacy & architecture invariants (per ADR 0008):
//! - Zero remote networking, sockets, Hub routes, or credential provisioning in v0.3.
//! - Contains ONLY sanitized summaries: schema/Agent version, non-sensitive host summary
//!   (OS/arch/logical CPU count), normalized activity/power/session context, desired vs
//!   observed admission & resource summaries, and health/observation timestamps.
//! - NEVER includes raw hostnames, usernames, local file paths (`runner_home`, `work_root`),
//!   window titles, full process lists, Windows service names, or credential references/secrets.

use runnermesh_protocol::{
    derive_opaque_runner_key, MeshActivitySummary, MeshHealthState, MeshHostSummary,
    MeshNodeSnapshotUpload, MeshPolicySummary, MeshResourceCapabilitiesSummary,
    MeshRunnerReachability, MeshRunnerSummary, MESH_PROTOCOL_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};

use crate::{
    scope_fingerprint, AdmissionSyncState, AgentHealth, AgentSnapshot, AutoEngineMode,
    EffectiveActivityContext, NodeState, PowerContextSummary, ReasonCode, ResourceEnforcementState,
    ResourcePolicyProfileKey, RunnerAdmissionSyncStatus, RunnerRecord, SessionContextSummary,
    UserMode, ZenOverride,
};

/// Versioned wire schema for portable `NodeSnapshot` DTOs.
pub const NODE_SNAPSHOT_SCHEMA_VERSION: u32 = 1;

/// Non-sensitive static/runtime host summary (no raw hostname, username, or paths).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NodeHostSummary {
    pub os: String,
    pub arch: String,
    pub logical_cpu_count: u32,
    pub windows_build: Option<u32>,
    #[serde(default)]
    pub cpu_utilization_percent: Option<u8>,
    #[serde(default)]
    pub memory_total_mib: Option<u64>,
    #[serde(default)]
    pub memory_available_mib: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_avg_1m_x100: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_utilization_percent: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_runner_cpu_percent: Option<u8>,
}

/// Normalized workstation activity, power, and session freshness summary.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NodeActivitySummary {
    pub engine_mode: AutoEngineMode,
    pub effective_activity: EffectiveActivityContext,
    pub power_context: PowerContextSummary,
    pub battery_percent: Option<u8>,
    pub session_context: SessionContextSummary,
    pub evidence_fresh: bool,
}

/// Selected mode and resolved desired policy summary (distinct from achieved state).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NodePolicySummary {
    pub user_mode: UserMode,
    pub zen: ZenOverride,
    pub desired_node_state: NodeState,
    pub achieved_node_state: Option<NodeState>,
    pub allow_new_work: bool,
    pub active_resource_profile: ResourcePolicyProfileKey,
    pub resource_control_enabled: bool,
    pub reason_code: ReasonCode,
}

/// Sanitized per-runner summary (deliberately omits paths, service names, and credential keys).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NodeRunnerSummary {
    pub runner_id: u64,
    /// Opaque scope-disambiguated fingerprint (`rn-<24 hex>` when node salt is bound).
    #[serde(default)]
    pub runner_key: Option<String>,
    pub backend_kind: String,
    pub desired_enabled: bool,
    pub managed_admission: bool,
    pub admission_sync_state: AdmissionSyncState,
    pub selector_present: Option<bool>,
    pub resource_effective_state: Option<ResourceEnforcementState>,
    pub effective_cpu_max_percent: Option<u8>,
    pub reason_code: Option<ReasonCode>,
}

/// Portable, redacted local node snapshot ready for future v0.4 Hub export.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct NodeSnapshot {
    pub schema_version: u32,
    pub agent_version: String,
    pub agent_commit: String,
    pub observed_at_unix_ms: u64,
    pub health: AgentHealth,
    pub health_reason_code: Option<ReasonCode>,
    pub host: NodeHostSummary,
    pub activity: NodeActivitySummary,
    pub policy: NodePolicySummary,
    pub runners: Vec<NodeRunnerSummary>,
}

impl NodeSnapshot {
    /// Builds a sanitized `NodeSnapshot` from the authoritative local `AgentSnapshot`,
    /// enrolled runner records, and optional background admission sync statuses.
    pub fn from_agent_snapshot(
        snapshot: &AgentSnapshot,
        records: &[RunnerRecord],
        sync_statuses: &[RunnerAdmissionSyncStatus],
        observed_at_unix_ms: u64,
    ) -> Self {
        let host = NodeHostSummary {
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            logical_cpu_count: snapshot.resource_capabilities.logical_cpu_count,
            windows_build: if snapshot.resource_capabilities.platform_is_windows {
                Some(snapshot.resource_capabilities.windows_build)
            } else {
                None
            },
            cpu_utilization_percent: snapshot
                .host_metrics
                .and_then(|m| m.cpu_utilization_percent),
            memory_total_mib: snapshot.host_metrics.and_then(|m| m.memory_total_mib),
            memory_available_mib: snapshot.host_metrics.and_then(|m| m.memory_available_mib),
            environment: snapshot.host_environment.clone(),
            load_avg_1m_x100: snapshot.host_metrics.and_then(|m| m.load_avg_1m_x100),
            parent_node_id: snapshot.parent_node_id.clone(),
            gpu_utilization_percent: snapshot
                .host_metrics
                .and_then(|m| m.gpu_utilization_percent)
                .or(snapshot.auto_policy_status.gpu_utilization_percent),
            non_runner_cpu_percent: snapshot
                .host_metrics
                .and_then(|m| m.non_runner_cpu_percent)
                .or(snapshot.auto_policy_status.non_runner_cpu_percent),
        };

        let activity = NodeActivitySummary {
            engine_mode: snapshot.auto_policy_status.engine_mode,
            effective_activity: snapshot.auto_policy_status.effective_activity,
            power_context: snapshot.auto_policy_status.power_context,
            battery_percent: snapshot.auto_policy_status.battery_percent,
            session_context: snapshot.auto_policy_status.session_context,
            evidence_fresh: snapshot.auto_policy_status.evidence_fresh,
        };

        let policy = NodePolicySummary {
            user_mode: snapshot.user_mode,
            zen: snapshot.zen,
            desired_node_state: snapshot.desired_node_state,
            achieved_node_state: snapshot.achieved_node_state,
            allow_new_work: snapshot.admission.allow_new_work,
            active_resource_profile: snapshot.active_resource_profile,
            resource_control_enabled: snapshot.resource_policy.enabled,
            reason_code: snapshot.admission.reason_code.clone(),
        };

        let runners = records
            .iter()
            .filter(|r| r.is_active_enrollment())
            .map(|record| {
                let backend_kind = match &record.backend {
                    crate::RegistryBackendBinding::WindowsService { .. } => {
                        "windows-service".to_owned()
                    }
                    crate::RegistryBackendBinding::UserSession => "user-session".to_owned(),
                };
                let fp = scope_fingerprint(&record.registration_scope);
                let sync = find_scoped_sync_status(sync_statuses, record, &fp);
                let res = snapshot
                    .runner_resource_controls
                    .iter()
                    .find(|c| c.local_runner_key == record.local_runner_key);
                let runner_key = Some(derive_opaque_runner_key(
                    "local-snapshot",
                    &fp,
                    record.runner_id,
                    &record.local_runner_key,
                ));
                NodeRunnerSummary {
                    runner_id: record.runner_id,
                    runner_key,
                    backend_kind,
                    desired_enabled: record.desired_enabled,
                    managed_admission: record.managed_admission,
                    admission_sync_state: sync
                        .map(|s| s.sync_state)
                        .unwrap_or(AdmissionSyncState::Unknown),
                    selector_present: sync.and_then(|s| s.selector_present),
                    resource_effective_state: res.map(|r| r.effective_state),
                    effective_cpu_max_percent: res.and_then(|r| r.effective_cpu_max_percent),
                    reason_code: res
                        .and_then(|r| r.reason_code.clone())
                        .or_else(|| sync.and_then(|s| s.reason_code.clone())),
                }
            })
            .collect();

        Self {
            schema_version: NODE_SNAPSHOT_SCHEMA_VERSION,
            agent_version: snapshot.build.version.clone(),
            agent_commit: snapshot.build.commit.clone(),
            observed_at_unix_ms,
            health: snapshot.health,
            health_reason_code: snapshot.health_reason_code.clone(),
            host,
            activity,
            policy,
            runners,
        }
    }
}

/// Finds the exact scoped `RunnerAdmissionSyncStatus` for `record`, preventing same-numeric
/// `runner_id` cross-association across distinct registration scopes.
pub fn find_scoped_sync_status<'a>(
    sync_statuses: &'a [RunnerAdmissionSyncStatus],
    record: &RunnerRecord,
    record_scope_fp: &str,
) -> Option<&'a RunnerAdmissionSyncStatus> {
    // 1. Exact local_runner_key match (strongest local binding).
    if let Some(exact) = sync_statuses
        .iter()
        .find(|s| s.local_runner_key.as_deref() == Some(record.local_runner_key.as_str()))
    {
        return Some(exact);
    }
    // 2. Exact (scope_fingerprint, runner_id) match.
    if let Some(scoped) = sync_statuses.iter().find(|s| {
        s.runner_id == record.runner_id && s.scope_fingerprint.as_deref() == Some(record_scope_fp)
    }) {
        return Some(scoped);
    }
    // 3. Only fall back to unscoped legacy mock rows when scope_fingerprint is explicitly None.
    sync_statuses
        .iter()
        .find(|s| s.runner_id == record.runner_id && s.scope_fingerprint.is_none())
}

/// Converts the authoritative local `AgentSnapshot` and enrolled runner registry into a
/// bounded, privacy-safe v0.4-A `MeshNodeSnapshotUpload` using node-scoped opaque runner keys.
#[allow(clippy::too_many_arguments)]
pub fn build_mesh_snapshot_upload(
    snapshot: &AgentSnapshot,
    records: &[RunnerRecord],
    sync_statuses: &[RunnerAdmissionSyncStatus],
    node_id: &str,
    node_salt: &str,
    display_alias: Option<String>,
    session_epoch: u64,
    sequence: u64,
    observed_at_unix_ms: u64,
) -> MeshNodeSnapshotUpload {
    let health = match snapshot.health {
        AgentHealth::Starting => MeshHealthState::Starting,
        AgentHealth::Healthy => MeshHealthState::Healthy,
        AgentHealth::Degraded => MeshHealthState::Degraded,
        AgentHealth::Unhealthy => MeshHealthState::Unhealthy,
    };

    let host = MeshHostSummary {
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        logical_cpu_count: snapshot.resource_capabilities.logical_cpu_count,
        windows_build: if snapshot.resource_capabilities.platform_is_windows {
            Some(snapshot.resource_capabilities.windows_build)
        } else {
            None
        },
        cpu_utilization_percent: snapshot
            .host_metrics
            .and_then(|m| m.cpu_utilization_percent),
        memory_total_mib: snapshot.host_metrics.and_then(|m| m.memory_total_mib),
        memory_available_mib: snapshot.host_metrics.and_then(|m| m.memory_available_mib),
        environment: snapshot.host_environment.clone(),
        load_avg_1m_x100: snapshot.host_metrics.and_then(|m| m.load_avg_1m_x100),
        parent_node_id: snapshot.parent_node_id.clone().filter(|pid| pid != node_id),
        gpu_utilization_percent: snapshot
            .host_metrics
            .and_then(|m| m.gpu_utilization_percent)
            .or(snapshot.auto_policy_status.gpu_utilization_percent),
        non_runner_cpu_percent: snapshot
            .host_metrics
            .and_then(|m| m.non_runner_cpu_percent)
            .or(snapshot.auto_policy_status.non_runner_cpu_percent),
    };

    let activity = MeshActivitySummary {
        engine_mode: serialize_enum_token(&snapshot.auto_policy_status.engine_mode),
        effective_activity: serialize_enum_token(&snapshot.auto_policy_status.effective_activity),
        power_context: serialize_enum_token(&snapshot.auto_policy_status.power_context),
        battery_percent: snapshot.auto_policy_status.battery_percent,
        session_context: serialize_enum_token(&snapshot.auto_policy_status.session_context),
        evidence_fresh: snapshot.auto_policy_status.evidence_fresh,
    };

    let policy = MeshPolicySummary {
        user_mode: serialize_enum_token(&snapshot.user_mode),
        zen: serialize_enum_token(&snapshot.zen),
        desired_node_state: serialize_enum_token(&snapshot.desired_node_state),
        achieved_node_state: snapshot
            .achieved_node_state
            .map(|s| serialize_enum_token(&s)),
        allow_new_work: snapshot.admission.allow_new_work,
        active_resource_profile: serialize_enum_token(&snapshot.active_resource_profile),
        resource_control_enabled: snapshot.resource_policy.enabled,
        reason_code: snapshot.admission.reason_code.as_str().to_owned(),
        policy_revision: snapshot.policy_revision,
        remote_control_enabled: snapshot.mesh_config.remote_control_enabled,
    };

    let resource_capabilities = MeshResourceCapabilitiesSummary {
        job_object_cpu_rate: serialize_enum_token(
            &snapshot.resource_capabilities.job_object_cpu_rate,
        ),
        process_priority: serialize_enum_token(&snapshot.resource_capabilities.process_priority),
        eco_qos: serialize_enum_token(&snapshot.resource_capabilities.eco_qos),
        memory_monitoring: serialize_enum_token(&snapshot.resource_capabilities.memory_monitoring),
        requires_elevation: snapshot.resource_capabilities.requires_elevation,
        cgroup_v2_cpu_max: snapshot
            .resource_capabilities
            .cgroup_v2_cpu_max
            .map(|c| serialize_enum_token(&c)),
        cgroup_v2_memory_current: snapshot
            .resource_capabilities
            .cgroup_v2_memory_current
            .map(|c| serialize_enum_token(&c)),
        cgroup_v2_memory_high: snapshot
            .resource_capabilities
            .cgroup_v2_memory_high
            .map(|c| serialize_enum_token(&c)),
        cgroup_v2_delegation: snapshot
            .resource_capabilities
            .cgroup_v2_delegation
            .map(|c| serialize_enum_token(&c)),
    };

    let runners = records
        .iter()
        .filter(|r| r.is_active_enrollment())
        .take(runnermesh_protocol::MAX_RUNNERS_PER_NODE)
        .map(|record| {
            let backend_kind = match &record.backend {
                crate::RegistryBackendBinding::WindowsService { .. } => {
                    "windows-service".to_owned()
                }
                crate::RegistryBackendBinding::UserSession => "user-session".to_owned(),
            };
            let fp = scope_fingerprint(&record.registration_scope);
            let sync = find_scoped_sync_status(sync_statuses, record, &fp);
            let res = snapshot
                .runner_resource_controls
                .iter()
                .find(|c| c.local_runner_key == record.local_runner_key);
            let runner_key = derive_opaque_runner_key(
                node_salt,
                &fp,
                record.runner_id,
                &record.local_runner_key,
            );
            let worker_busy = sync
                .and_then(|s| s.runner_busy)
                .or_else(|| res.map(|r| r.tracked_worker_pid.is_some()));
            let reachability = match worker_busy {
                Some(true) => MeshRunnerReachability::Busy,
                Some(false) => {
                    if sync.is_some() || res.is_some() {
                        MeshRunnerReachability::Listening
                    } else {
                        MeshRunnerReachability::Unknown
                    }
                }
                None => MeshRunnerReachability::Unknown,
            };
            MeshRunnerSummary {
                runner_key,
                backend_kind,
                desired_enabled: record.desired_enabled,
                managed_admission: record.managed_admission,
                reachability,
                worker_busy,
                admission_sync_state: serialize_enum_token(
                    &sync
                        .map(|s| s.sync_state)
                        .unwrap_or(AdmissionSyncState::Unknown),
                ),
                selector_present: sync.and_then(|s| s.selector_present),
                resource_target_profile: res.map(|r| serialize_enum_token(&r.target_profile)),
                resource_effective_state: res.map(|r| serialize_enum_token(&r.effective_state)),
                effective_cpu_max_percent: res.and_then(|r| r.effective_cpu_max_percent),
                memory_working_set_mib: res
                    .and_then(|r| r.memory_working_set_bytes)
                    .map(|bytes| bytes / (1024 * 1024)),
                reason_code: res
                    .and_then(|r| r.reason_code.as_ref().map(|c| c.as_str().to_owned()))
                    .or_else(|| {
                        sync.and_then(|s| s.reason_code.as_ref().map(|c| c.as_str().to_owned()))
                    }),
            }
        })
        .collect();

    let effective_priority_weight = match snapshot
        .auto_policy_status
        .quiet_hours_weight_multiplier_percent
    {
        Some(mult) if mult != 100 => {
            let scaled = (u32::from(snapshot.mesh_config.priority_weight) * u32::from(mult)) / 100;
            scaled.clamp(
                u32::from(runnermesh_protocol::MIN_NODE_PRIORITY_WEIGHT),
                u32::from(runnermesh_protocol::MAX_NODE_PRIORITY_WEIGHT),
            ) as u16
        }
        _ => snapshot.mesh_config.priority_weight,
    };

    let supply_profile = Some(runnermesh_protocol::MeshNodeSupplyProfile {
        coordination_enabled: snapshot.mesh_config.coordination_enabled,
        max_admitted_runners: snapshot.mesh_config.max_admitted_runners,
        battery_contribution_allowed: snapshot.mesh_config.battery_contribution_allowed,
        priority_weight: effective_priority_weight,
        capability_tags: snapshot.mesh_config.capability_tags.clone(),
        active_coordination_lease: snapshot.mesh_status.active_coordination_lease.clone(),
    });

    MeshNodeSnapshotUpload {
        schema_version: MESH_PROTOCOL_SCHEMA_VERSION,
        node_id: node_id.to_owned(),
        display_alias,
        session_epoch,
        sequence,
        agent_version: snapshot.build.version.clone(),
        agent_commit: snapshot.build.commit.clone(),
        observed_at_unix_ms,
        health,
        health_reason_code: snapshot
            .health_reason_code
            .as_ref()
            .map(|r| r.as_str().to_owned()),
        host,
        activity,
        policy,
        resource_capabilities,
        runners,
        supply_profile,
    }
}

fn serialize_enum_token<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value)
        .map(|s| s.trim_matches('"').to_owned())
        .unwrap_or_else(|_| "UNKNOWN".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AdmissionControlSnapshot, AdmissionDecision, AutoPolicyConfig, AutoPolicyStatus,
        BuildProvenance, CredentialReference, DesiredAdmissionState, EffectiveLocale,
        EffectiveTheme, EffectiveUiPreferences, EnrollmentState, OpaqueIdentityReference,
        RegistrationScope, RegistryBackendBinding, ResourceControlCapabilities,
        ResourcePolicyConfig, RunnerPhase, UiPreferences, WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
    };

    #[test]
    fn node_snapshot_redacts_paths_credentials_and_service_names() {
        let snapshot = AgentSnapshot {
            schema_version: 1,
            build: BuildProvenance {
                version: "0.3.0-rc.1".to_owned(),
                commit: "a".repeat(40),
                channel: "rc".to_owned(),
                target: "x86_64-pc-windows-msvc".to_owned(),
            },
            health: AgentHealth::Healthy,
            health_reason_code: None,
            zen: ZenOverride::Disabled,
            user_mode: UserMode::Auto,
            desired_node_state: NodeState::Drained,
            achieved_node_state: None,
            admission: AdmissionDecision {
                allow_new_work: false,
                desired_node_state: NodeState::Drained,
                reason_code: ReasonCode::new("auto-battery-protection").unwrap(),
                drain_requested: true,
            },
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            runner_phase: RunnerPhase::Listening,
            links: Vec::new(),
            probes: Vec::new(),
            ui_preferences: UiPreferences::default(),
            effective_ui_preferences: EffectiveUiPreferences {
                theme: EffectiveTheme::Dark,
                locale: EffectiveLocale::EnUs,
            },
            start_on_login_preference: false,
            auto_idle_threshold_seconds: 300,
            update_checks_enabled: true,
            resource_policy: ResourcePolicyConfig::default(),
            resource_capabilities: ResourceControlCapabilities {
                platform_is_windows: true,
                windows_build: 26100,
                logical_cpu_count: 8,
                ..Default::default()
            },
            active_resource_profile: ResourcePolicyProfileKey::Battery,
            active_resource_reason_code: Some(
                ReasonCode::new("resource-battery-protection").unwrap(),
            ),
            runner_resource_controls: Vec::new(),
            auto_policy: AutoPolicyConfig::default(),
            auto_policy_status: AutoPolicyStatus {
                engine_mode: AutoEngineMode::EnhancedAuto,
                effective_activity: EffectiveActivityContext::Idle,
                power_context: PowerContextSummary::Battery,
                battery_percent: Some(55),
                session_context: SessionContextSummary::Unlocked,
                evidence_fresh: true,
                matched_rule_id: None,
                cooldown_remaining_seconds: None,
                debounce_remaining_seconds: None,
                reason_code: Some(ReasonCode::new("auto-battery-protection").unwrap()),
                non_runner_cpu_percent: None,
                gpu_utilization_percent: None,
                pressure_attributed: None,
                active_quiet_hours_rule_id: None,
                quiet_hours_weight_multiplier_percent: None,
            },
            policy_history: Vec::new(),
            admission_sync_statuses: Vec::new(),
            mesh_config: crate::MeshConnectorConfig::default(),
            mesh_status: crate::MeshConnectorStatus::default(),
            policy_revision: 1,
            host_metrics: None,
            host_environment: Some("windows-workstation".to_owned()),
            parent_node_id: None,
            wsl_bridge_status: None,
            supply_budget: crate::SupplyBudgetConfig::default(),
            supply_budget_status: crate::SupplyBudgetStatus::default(),
        };

        let record = RunnerRecord {
            local_runner_key: "private-key-with-secret-name".to_owned(),
            registration_scope: RegistrationScope::Repository {
                owner: "private-owner".to_owned(),
                repository: "private-repo".to_owned(),
            },
            runner_id: 77,
            expected_runner_name: "private-host-runner".to_owned(),
            runner_home: r"C:\runners\sample-runner".into(),
            work_root: r"C:\runners\sample-runner\_work".into(),
            execution_identity_ref: OpaqueIdentityReference::new(
                WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
                "c".repeat(64),
            )
            .unwrap(),
            backend: RegistryBackendBinding::WindowsService {
                service_name: "private-windows-service-name".to_owned(),
            },
            desired_enabled: true,
            enrollment_state: EnrollmentState::Enrolled,
            managed_admission: true,
            credential_ref: Some(
                CredentialReference::new("windows-credential-manager", "secret-cred-key").unwrap(),
            ),
        };

        let dto = NodeSnapshot::from_agent_snapshot(&snapshot, &[record], &[], 1_700_000_000_000);
        let json = serde_json::to_string(&dto).unwrap();

        assert_eq!(dto.schema_version, NODE_SNAPSHOT_SCHEMA_VERSION);
        assert_eq!(dto.runners.len(), 1);
        assert_eq!(dto.runners[0].runner_id, 77);
        assert!(
            !json.contains("sample-runner"),
            "private user path must be redacted: {json}"
        );
        assert!(
            !json.contains("PrivateRunner"),
            "runner_home must be redacted: {json}"
        );
        assert!(
            !json.contains("secret-cred-key"),
            "credential ref must be redacted: {json}"
        );
        assert!(
            !json.contains("private-windows-service-name"),
            "service name must be redacted: {json}"
        );
        assert!(
            !json.contains("private-host-runner"),
            "private runner alias must be redacted: {json}"
        );

        let decoded: NodeSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, dto);
    }
}
