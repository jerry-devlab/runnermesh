import { invoke } from '@tauri-apps/api/core'

export type ResourcePriorityClass = 'normal' | 'below-normal' | 'idle'
export type ResourcePolicyProfileKey = 'idle' | 'force-ci' | 'work' | 'gaming' | 'battery' | 'zen' | 'maintenance'
export type ModeResourcePolicy = {
  cpu_max_percent: number | null
  priority_class: ResourcePriorityClass
  eco_qos: boolean
  memory_soft_budget_mib: number | null
}
export type ResourcePolicyConfig = {
  enabled: boolean
  idle: ModeResourcePolicy
  force_ci: ModeResourcePolicy
  work: ModeResourcePolicy
  gaming: ModeResourcePolicy
  battery: ModeResourcePolicy
  zen: ModeResourcePolicy
  maintenance: ModeResourcePolicy
}
export type CapabilitySupport = 'SUPPORTED' | 'UNSUPPORTED' | 'DEGRADED' | 'UNKNOWN'
export type ResourceControlCapabilities = {
  platform_is_windows: boolean
  windows_build: number
  logical_cpu_count: number
  job_object_cpu_rate: CapabilitySupport
  nested_job_objects: CapabilitySupport
  process_priority: CapabilitySupport
  eco_qos: CapabilitySupport
  memory_monitoring: CapabilitySupport
  memory_hard_limit_policy: string
  requires_elevation: boolean
  notes: string[]
}
export type ResourceEnforcementState =
  | 'DISABLED'
  | 'IDLE_NO_WORKER'
  | 'UNRESTRICTED'
  | 'ENFORCED'
  | 'PARTIALLY_ENFORCED'
  | 'OBSERVE_ONLY'
  | 'UNSUPPORTED'
  | 'REFUSED'
export type RunnerResourceControlStatus = {
  local_runner_key: string
  backend_kind: string
  target_profile: ResourcePolicyProfileKey
  target_policy: ModeResourcePolicy
  effective_state: ResourceEnforcementState
  effective_cpu_max_percent: number | null
  effective_priority_class: ResourcePriorityClass | null
  effective_eco_qos: boolean | null
  job_object_attached: boolean
  tracked_worker_pid: number | null
  tracked_process_count: number
  memory_working_set_bytes: number | null
  memory_peak_working_set_bytes: number | null
  memory_soft_budget_mib: number | null
  memory_soft_budget_exceeded: boolean | null
  reason_code: string | null
  last_verified_unix_ms: number
}

export type AutoEngineMode = 'auto-lite' | 'enhanced-auto'
export type EffectiveActivityContext = 'IDLE' | 'PRODUCTIVE' | 'GAMING' | 'HIGH_PERFORMANCE' | 'UNKNOWN'
export type PowerContextSummary = 'AC' | 'BATTERY' | 'LOW_BATTERY' | 'UNKNOWN' | 'UNAVAILABLE'
export type SessionContextSummary = 'UNLOCKED' | 'LOCKED' | 'RESUMING' | 'INACTIVE' | 'UNKNOWN' | 'UNAVAILABLE'
export type HighPerformanceTarget = 'gaming' | 'work'
export type AppRuleCategory = 'gaming' | 'productive' | 'high-performance'
export type AppMatchScope = 'foreground-only' | 'any-running'
export type HardSafetyState = 'CLEAR' | 'UNSAFE' | 'UNKNOWN'
export type PowerSourceState = 'AC' | 'BATTERY' | 'UNKNOWN' | 'UNAVAILABLE'
export type WorkstationSessionState = 'UNLOCKED' | 'LOCKED' | 'INACTIVE' | 'UNKNOWN' | 'UNAVAILABLE'

export type AppRule = {
  id: string
  executable_name: string
  category: AppRuleCategory
  match_scope: AppMatchScope
  enabled: boolean
}

export type BatteryPolicyConfig = {
  block_admission_on_battery: boolean
  low_battery_threshold_percent: number
  throttle_active_work_on_battery: boolean
  allow_manual_force_ci_override: boolean
}

export type PressurePolicyConfig = {
  enabled: boolean
  non_runner_cpu_protect_percent: number
  gpu_protect_percent: number | null
  pressure_exit_cooldown_seconds: number
}

export type QuietHoursRule = {
  id: string
  enabled: boolean
  days_of_week: number[]
  start_hhmm: string
  end_hhmm: string
  utc: boolean
  local_utc_offset_minutes: number
  weight_multiplier_percent: number
  prefer_work_profile: boolean
}

export type AutoPolicyConfig = {
  enhanced_enabled: boolean
  protect_debounce_seconds: number
  idle_admission_seconds: number
  game_exit_cooldown_seconds: number
  resume_reverify_seconds: number
  evidence_stale_after_seconds: number
  battery_policy: BatteryPolicyConfig
  high_performance_maps_to: HighPerformanceTarget
  app_rules: AppRule[]
  pressure_policy?: PressurePolicyConfig
  quiet_hours?: QuietHoursRule[]
}

export type AutoPolicyStatus = {
  engine_mode: AutoEngineMode
  effective_activity: EffectiveActivityContext
  power_context: PowerContextSummary
  battery_percent: number | null
  session_context: SessionContextSummary
  evidence_fresh: boolean
  matched_rule_id: string | null
  cooldown_remaining_seconds: number | null
  debounce_remaining_seconds: number | null
  reason_code: string | null
  non_runner_cpu_percent?: number | null
  gpu_utilization_percent?: number | null
  pressure_attributed?: boolean | null
  active_quiet_hours_rule_id?: string | null
  quiet_hours_weight_multiplier_percent?: number | null
}

export type PolicyDecisionEvent = {
  timestamp_unix_ms: number
  user_mode: string
  engine_mode: AutoEngineMode
  effective_activity: EffectiveActivityContext
  power_context: PowerContextSummary
  desired_node_state: string
  allow_new_work: boolean
  active_resource_profile: ResourcePolicyProfileKey
  reason_code: string
}

export type AdmissionSyncState = 'UNKNOWN' | 'PENDING' | 'APPLIED' | 'FAILED' | 'STALE'
export type DesiredSelectorIntent = 'observe-only' | 'advertise' | 'withdraw'
export type RunnerAdmissionSyncStatus = {
  runner_id: number
  scope_fingerprint?: string | null
  local_runner_key?: string | null
  desired_revision: number
  applied_revision: number
  desired_intent: DesiredSelectorIntent
  sync_state: AdmissionSyncState
  selector_present: boolean | null
  runner_busy: boolean | null
  last_observed_unix_ms: number
  reason_code: string | null
}

export type MeshConnectorConfig = {
  enabled: boolean
  hub_url: string | null
  node_id: string | null
  node_salt?: string | null
  display_alias: string | null
  credential_key: string | null
  session_epoch: number
  heartbeat_interval_secs: number
  allow_insecure_loopback: boolean
  remote_control_enabled?: boolean
  coordination_enabled?: boolean
  max_admitted_runners?: number
  battery_contribution_allowed?: boolean
  priority_weight?: number
  capability_tags?: string[]
}

export type MeshConnectorState =
  | 'DISABLED'
  | 'CONNECTING'
  | 'CONNECTED'
  | 'DISCONNECTED'
  | 'AUTH_FAILED'
  | 'SESSION_SUPERSEDED'
  | 'CONFIG_INVALID'

export type MeshConnectorStatus = {
  enabled: boolean
  state: MeshConnectorState
  node_id: string | null
  session_epoch: number
  last_published_sequence: number
  last_published_unix_ms: number | null
  last_hub_received_unix_ms: number | null
  consecutive_failures: number
  reason_code: string | null
  remote_control_enabled?: boolean
  last_remote_command_id?: string | null
}

export type MeshViewerConfig = {
  hub_url: string
  credential_key: string
  allow_insecure_loopback: boolean
  manager_credential_key?: string | null
}

export type MeshCommandStatus = 'PENDING' | 'ACCEPTED' | 'APPLIED' | 'REJECTED' | 'EXPIRED' | 'FAILED'

export type MeshRemoteCommandKind =
  | { action: 'set-mode'; mode: string }
  | { action: 'set-zen'; enabled: boolean }
  | { action: 'set-resource-control'; enabled: boolean }
  | { action: 'suspend-admission'; reason_code: string }
  | { action: 'request-natural-drain' }
  | { action: 'coordination-hint'; admit_preferred: boolean; lease_ttl_secs: number; reason_code: string }

export type CoordinationPolicy = {
  enabled: boolean
  target_warm_admitted_runners: number
  min_switch_cooldown_secs: number
  lease_ttl_secs: number
  max_commands_per_hour: number
  prefer_ac_power: boolean
  max_host_cpu_percent: number
  required_capability_tags: string[]
  demand_elasticity_enabled?: boolean
  min_warm_admitted_runners?: number
  max_warm_admitted_runners?: number
  demand_scale_up_cooldown_secs?: number
  demand_scale_down_cooldown_secs?: number
  quiet_hours?: QuietHoursRule[]
}

export type CoordinationActionPlan = {
  target_node_id: string
  admit_preferred: boolean
  lease_ttl_secs: number
  expected_policy_revision: number | null
  reason_code: string
}

export type CoordinationNodeSkip = {
  node_id: string
  reason_code: string
}

export type CoordinationEvaluationSummary = {
  evaluated_at_unix_ms: number
  policy_enabled: boolean
  dry_run: boolean
  target_warm_admitted_runners: number
  eligible_nodes: number
  admitted_idle_runners: number
  busy_runners: number
  warm_gap: number
  commands_emitted_last_hour: number
  rate_limited: boolean
  summary_reason: string
  planned_actions: CoordinationActionPlan[]
  skipped_nodes: CoordinationNodeSkip[]
  effective_queued_jobs?: number
  active_demand_signals?: number
  active_quiet_hours_rule_id?: string | null
}

export type CoordinationDecisionRecord = {
  decision_id: string
  evaluated_at_unix_ms: number
  actor_token_id: string
  dry_run: boolean
  target_warm_admitted_runners: number
  eligible_nodes: number
  admitted_idle_runners: number
  busy_runners: number
  planned_count: number
  emitted_count: number
  rate_limited: boolean
  summary_reason: string
}

export type CoordinationStatusResponse = {
  schema_version: number
  server_time_unix_ms: number
  policy: CoordinationPolicy
  evaluation: CoordinationEvaluationSummary
  recent_decisions: CoordinationDecisionRecord[]
}

export type EvaluateCoordinationResponse = {
  schema_version: number
  server_time_unix_ms: number
  evaluation: CoordinationEvaluationSummary
  emitted_command_ids: string[]
}

export type MeshRemoteCommandRecord = {
  command_id: string
  target_node_id: string
  issued_by_token_id: string
  idempotency_key: string | null
  kind: MeshRemoteCommandKind
  expected_policy_revision: number | null
  status: MeshCommandStatus
  issued_at_unix_ms: number
  expires_at_unix_ms: number
  acknowledged_at_unix_ms: number | null
  completed_at_unix_ms: number | null
  result_reason_code: string | null
  observed_policy_revision: number | null
  observed_user_mode: string | null
  observed_allow_new_work: boolean | null
}

export type NodeCommandsListResponse = {
  schema_version: number
  node_id: string
  server_time_unix_ms: number
  commands: MeshRemoteCommandRecord[]
  total: number
}

export type MeshPresenceState = 'ONLINE' | 'STALE' | 'OFFLINE' | 'UNKNOWN'
export type MeshHealthState = 'STARTING' | 'HEALTHY' | 'DEGRADED' | 'UNHEALTHY' | 'UNKNOWN'
export type MeshRunnerReachability = 'LISTENING' | 'BUSY' | 'STOPPED' | 'UNAVAILABLE' | 'UNKNOWN'

export type MeshRunnerSummary = {
  runner_key: string
  backend_kind: string
  desired_enabled: boolean
  managed_admission: boolean
  reachability: MeshRunnerReachability
  worker_busy: boolean | null
  admission_sync_state: string
  selector_present: boolean | null
  resource_target_profile: string | null
  resource_effective_state: string | null
  effective_cpu_max_percent: number | null
  memory_working_set_mib: number | null
  reason_code: string | null
}

export type MeshNodeSnapshotUpload = {
  schema_version: number
  node_id: string
  display_alias: string | null
  session_epoch: number
  sequence: number
  agent_version: string
  agent_commit: string
  observed_at_unix_ms: number
  health: MeshHealthState
  health_reason_code: string | null
  host: {
    os: string
    arch: string
    logical_cpu_count: number
    windows_build: number | null
    cpu_utilization_percent: number | null
    memory_total_mib: number | null
    memory_available_mib: number | null
    environment?: string | null
    load_avg_1m_x100?: number | null
    parent_node_id?: string | null
    gpu_utilization_percent?: number | null
    non_runner_cpu_percent?: number | null
  }
  activity: {
    engine_mode: string
    effective_activity: string
    power_context: string
    battery_percent: number | null
    session_context: string
    evidence_fresh: boolean
  }
  policy: {
    user_mode: string
    zen: string
    desired_node_state: string
    achieved_node_state: string | null
    allow_new_work: boolean
    active_resource_profile: string
    resource_control_enabled: boolean
    reason_code: string
    policy_revision?: number
    remote_control_enabled?: boolean
  }
  resource_capabilities: {
    job_object_cpu_rate: string
    process_priority: string
    eco_qos: string
    memory_monitoring: string
    requires_elevation: boolean
    cgroup_v2_cpu_max?: string | null
    cgroup_v2_memory_current?: string | null
    cgroup_v2_memory_high?: string | null
    cgroup_v2_delegation?: string | null
  }
  runners: MeshRunnerSummary[]
  supply_profile?: {
    coordination_enabled: boolean
    max_admitted_runners: number
    battery_contribution_allowed: boolean
    priority_weight: number
    capability_tags: string[]
    active_coordination_lease?: {
      admit_preferred: boolean
      remaining_secs: number
      reason_code: string
    } | null
  } | null
}

export type FleetSummary = {
  total_nodes: number
  online_nodes: number
  stale_nodes: number
  offline_nodes: number
  unknown_nodes: number
  fresh_total_runners: number
  fresh_admitted_idle_runners: number
  fresh_busy_runners: number
  fresh_unknown_runners: number
  fresh_online_logical_cpus: number
}

export type MeshNodeView = {
  node_id: string
  display_alias: string | null
  presence: MeshPresenceState
  revoked: boolean
  registered_at_unix_ms: number
  current_session_epoch: number
  last_sequence: number
  received_at_unix_ms: number | null
  age_seconds: number | null
  latest_snapshot: MeshNodeSnapshotUpload | null
}

export type MeshNodesListResponse = {
  schema_version: number
  server_time_unix_ms: number
  summary: FleetSummary
  nodes: MeshNodeView[]
  total: number
  limit: number
  offset: number
}

export type MeshHistoryPoint = {
  received_at_unix_ms: number
  session_epoch: number
  sequence: number
  health: MeshHealthState
  user_mode: string
  effective_activity: string
  power_context: string
  allow_new_work: boolean
  active_resource_profile: string
  resource_control_enabled: boolean
  runners_total: number
  runners_busy: number
  runners_admitted_idle: number
  runners_unknown: number
}

export type MeshNodeHistoryResponse = {
  schema_version: number
  node_id: string
  server_time_unix_ms: number
  retention_hours?: number | null
  max_history_per_node?: number | null
  history_sample_interval_secs?: number | null
  points: MeshHistoryPoint[]
}

export type ViewerConnectionCheck = {
  health_status: string
  hub_version: string
  hub_commit: string
  protocol_schema_version: number
  total_nodes: number
}

export type ViewerImportReceipt = {
  hub_url: string
  credential_key: string
  hub_version: string
  hub_commit: string
  protocol_schema_version: number
  total_nodes: number
}

export type ViewerDisconnectReceipt = {
  disconnected_local: boolean
  deleted_local_credential: boolean
  remote_revoked: boolean
}

export type PreparedNodeIdentity = {
  node_id: string
  node_salt: string
  default_credential_key: string
  reused_existing: boolean
  admin_provision_hint: string
}

export type NodeEnrollmentReceipt = {
  node_id: string
  display_alias: string | null
  hub_url: string
  credential_key: string
  session_epoch: number
  heartbeat_interval_secs: number
  enabled: boolean
  hub_version: string
  hub_commit: string
}

export type HubHealthResponse = {
  status: string
  schema_version: number
}

export type AutoPolicySimulationInput = {
  user_mode: string
  zen: string
  hard_safety: HardSafetyState
  idle_seconds: number | null
  foreground_executable: string | null
  running_executables: string[]
  steam_app_active: boolean | null
  power_source: PowerSourceState
  battery_percent: number | null
  session_state: WorkstationSessionState
  recently_resumed: boolean
  evidence_stale: boolean
  draft_auto_policy: AutoPolicyConfig | null
  simulated_unix_ms?: number | null
}

export type UpdateCheckStatus =
  | 'up-to-date'
  | 'update-available'
  | 'channel-not-configured'
  | 'malformed-manifest'
  | 'invalid-sha256'
  | 'tls-or-network-error'
  | 'unsupported-target'

export type UpdateCheckResult = {
  status: UpdateCheckStatus
  current_version: string
  current_commit: string
  current_target: string
  latest_version?: string | null
  latest_commit?: string | null
  published_at?: string | null
  artifact_name?: string | null
  artifact_sha256?: string | null
  provenance_verified: boolean
  release_notes_url?: string | null
  guided_upgrade_command?: string | null
  reason_code: string
}

export type AutoPolicySimulationResult = {
  dry_run: boolean
  admission: {
    allow_new_work: boolean
    desired_node_state: string
    reason_code: string
    drain_requested: boolean
  }
  active_resource_profile: ResourcePolicyProfileKey
  active_resource_reason_code: string
  status: AutoPolicyStatus
}

export type NodeSnapshot = {
  schema_version: number
  agent_version: string
  agent_commit: string
  observed_at_unix_ms: number
  health: string
  health_reason_code: string | null
  host: { os: string; arch: string; logical_cpu_count: number; windows_build: number | null }
  activity: {
    engine_mode: AutoEngineMode
    effective_activity: EffectiveActivityContext
    power_context: PowerContextSummary
    battery_percent: number | null
    session_context: SessionContextSummary
    evidence_fresh: boolean
  }
  policy: {
    user_mode: string
    zen: string
    desired_node_state: string
    achieved_node_state: string | null
    allow_new_work: boolean
    active_resource_profile: ResourcePolicyProfileKey
    resource_control_enabled: boolean
    reason_code: string
  }
  runners: {
    runner_id: number
    backend_kind: string
    desired_enabled: boolean
    managed_admission: boolean
    admission_sync_state: AdmissionSyncState
    selector_present: boolean | null
    resource_effective_state: ResourceEnforcementState | null
    effective_cpu_max_percent: number | null
    reason_code: string | null
  }[]
}

export type SupplyBudgetState = 'DISABLED' | 'WITHIN_BUDGET' | 'THERMAL_COOLDOWN' | 'BUDGET_EXHAUSTED'

export type SupplyBudgetConfig = {
  enabled: boolean
  daily_ci_minutes_budget: number
  max_continuous_busy_minutes: number
  cooldown_minutes: number
  reset_utc_offset_minutes: number
}

export type SupplyBudgetStatus = {
  enabled: boolean
  state: SupplyBudgetState
  protecting: boolean
  daily_used_secs: number
  daily_budget_secs: number
  continuous_busy_secs: number
  max_continuous_busy_secs: number
  cooldown_remaining_secs: number
  day_key: number
  reason_code?: string | null
}

export type UiPreferences = { theme: 'system' | 'light' | 'dark'; language: 'system' | 'zh-CN' | 'en-US'; menu_hints_enabled: boolean }
export type Snapshot = {
  build: { version: string; commit: string }
  health: string
  user_mode: string
  zen: string
  runner_phase: string
  desired_node_state: string
  achieved_node_state: string | null
  admission: { allow_new_work: boolean; desired_node_state?: string; reason_code?: string; drain_requested?: boolean }
  links: { kind: string; state: string; reason_code: string | null }[]
  probes: { id: string; enabled: boolean; runtime_state: string; health: string; reason_code: string | null }[]
  ui_preferences: UiPreferences
  effective_ui_preferences: { theme: string; locale: string }
  start_on_login_preference: boolean
  auto_idle_threshold_seconds: number
  update_checks_enabled: boolean
  resource_policy?: ResourcePolicyConfig
  resource_capabilities?: ResourceControlCapabilities
  active_resource_profile?: ResourcePolicyProfileKey
  active_resource_reason_code?: string | null
  runner_resource_controls?: RunnerResourceControlStatus[]
  auto_policy?: AutoPolicyConfig
  auto_policy_status?: AutoPolicyStatus
  policy_history?: PolicyDecisionEvent[]
  admission_sync_statuses?: RunnerAdmissionSyncStatus[]
  mesh_config?: MeshConnectorConfig
  mesh_status?: MeshConnectorStatus
  policy_revision?: number
  supply_budget?: SupplyBudgetConfig
  supply_budget_status?: SupplyBudgetStatus
}

export type ResourceSample = {
  role: string
  pid: number | null
  working_set_bytes: number | null
  sampled_at_unix_ms: number
  ttl_ms: number
  attribution: string
  confidence: string
}

export type RunnerObservation = {
  scm_state?: string | null
  listener_state?: string | null
  worker_present: boolean
  ownership_verified: boolean
  selector_present?: boolean | null
  selector_observation_unknown: boolean
  reason_code?: string | null
  observed_at_unix_ms: number
}

export type Runner = {
  local_runner_key: string
  expected_runner_name: string
  runner_id: number
  desired_enabled: boolean
  enrollment_state: 'enrolled' | 'forgotten'
  managed_admission: boolean
  backend_kind: string
  presentation_status: string
  resource_samples: ResourceSample[]
  item_applied: boolean | null
  item_reason_code: string | null
  observation?: RunnerObservation | null
  /** Opaque Windows Credential Manager key name only — never a secret. */
  credential_ref_key?: string | null
}

export type Candidate = {
  local_discovery_key: string
  backend_kind: string
  disposition: string
  refusal_reason: string | null
  enrollment_eligible: boolean
  same_scope_collision: boolean
}

export type Report = {
  applied: boolean
  prepare_only: boolean
  reason_code: string | null
  partial_failure: boolean
  records: Runner[]
  discovered_candidates: Candidate[]
}

export type Locations = {
  runner_name: string | null
  runner_home: string
  work_root: string | null
  entrypoint: string | null
  service_name: string | null
}

export type SourceStatus = 'ok' | 'incomplete' | 'unavailable'
export type InventorySource = 'services' | 'sessions' | 'processes'
export type ProcessRetryEvidence = {
  candidates: number
  verified: number
  reason_counts: Record<string, number>
}
export type InventoryRetryResult = { status: SourceStatus; process_evidence: ProcessRetryEvidence | null }
export type Inventory = {
  scanned_at_unix_ms: number | null
  service_enumeration: SourceStatus
  session_enumeration: SourceStatus
  process_observation: SourceStatus
  cache_write_failed: boolean
  full_scan_statuses?: Partial<Record<InventorySource, SourceStatus>>
  full_scan_process_evidence?: ProcessRetryEvidence
  retried_sources: Partial<Record<InventorySource, number>>
  retry_results?: Partial<Record<InventorySource, InventoryRetryResult>>
  entries: { candidate: Candidate; locations: Locations; last_seen_unix_ms: number; stale: boolean }[]
}
export type InventoryStatus = {
  key: string
  lifecycle: 'stopped' | 'listening' | 'busy' | 'unknown'
  checked_at_unix_ms: number
  reason: string | null
  service_state: 'running' | 'stopped' | 'transitioning' | null
  resources: { role: 'LISTENER' | 'WORKER'; pid: number; working_set_bytes: number; cpu_basis_points: number | null }[]
}

export type OnboardingReadiness =
  | 'READY_USER_SESSION'
  | 'NEEDS_USER_SESSION_RUNNER'
  | 'EXTERNAL_SERVICE_OBSERVE_ONLY'
  | 'MIXED_OBSERVE_ONLY_AND_MANAGED'

export type OnboardingStep = {
  step_id: string
  title_en: string
  title_zh: string
  description_en: string
  description_zh: string
  command?: string | null
  reversible_note_en?: string | null
  reversible_note_zh?: string | null
}

export type RunnerOnboardingReport = {
  schema_version: number
  host_os: string
  host_environment?: string | null
  readiness: OnboardingReadiness
  managed_user_session_count: number
  external_service_count: number
  observe_only_runner_count: number
  observe_only_reason_codes: string[]
  suggested_runner_root: string
  suggested_credential_key: string
  steps: OnboardingStep[]
}

export type RunnerSetupMode = 'DRY_RUN' | 'APPLIED'

export type RunnerSetupReport = {
  schema_version: number
  mode: RunnerSetupMode
  host_os: string
  target_dir_valid: boolean
  existing_registration_detected: boolean
  archive_verified?: boolean | null
  archive_sha256?: string | null
  planned_actions: string[]
  created_items: string[]
  warnings: string[]
  next_steps: string[]
}

export type DailyContributionRecord = {
  day_key: number
  ci_busy_secs: number
  protected_events: number
  cooldown_triggers: number
  budget_exhausted_events: number
}

export type LocalInsightsSummary = {
  schema_version: number
  supply_budget_enabled: boolean
  supply_budget_state: SupplyBudgetState
  daily_ci_used_secs: number
  daily_ci_budget_secs: number
  daily_budget_utilization_percent?: number | null
  continuous_busy_secs: number
  cooldown_remaining_secs: number
  currently_admitting: boolean
  recent_policy_events_count: number
  admitting_events_count: number
  protected_events_count: number
  protection_reason_counts: Record<string, number>
  active_resource_profile: ResourcePolicyProfileKey
  enforced_runner_count: number
  observe_only_runner_count: number
  host_cpu_percent?: number | null
  non_runner_cpu_percent?: number | null
  host_gpu_percent?: number | null
  total_7d_ci_secs?: number
  daily_history?: DailyContributionRecord[]
}

export type WorkflowAuditSeverity = 'CRITICAL' | 'HIGH' | 'MEDIUM' | 'LOW'

export type WorkflowAuditFinding = {
  rule_id: string
  severity: WorkflowAuditSeverity
  file: string
  job?: string | null
  line?: number | null
  message: string
  remediation: string
  fix_hint?: string | null
}

export type WorkflowAuditReport = {
  schema_version: number
  scanned_files: number
  passed: boolean
  critical_count: number
  high_count: number
  medium_count: number
  low_count: number
  findings: WorkflowAuditFinding[]
}

export type WorkflowInitFileResult = {
  file_name: string
  status: 'CREATED' | 'OVERWRITTEN' | 'SKIPPED_EXISTING'
  bytes: number
}

export type WorkflowInitReport = {
  schema_version: number
  preset: string
  files: WorkflowInitFileResult[]
}

export type HubAlertStatusResponse = {
  schema_version: number
  enabled: boolean
  endpoint_configured: boolean
  signing_enabled: boolean
  cooldown_secs: number
  sent_total: number
  failed_total: number
  suppressed_cooldown_total: number
  last_event_type?: string | null
  last_sent_at_unix_ms?: number | null
  last_error_code?: string | null
}

export type FleetInsightsWindow = {
  snapshot_samples: number
  unique_reporting_nodes: number
  busy_runner_samples: number
  admitted_idle_runner_samples: number
  busy_sample_ratio_percent?: number | null
  avg_admitted_idle_x100: number
  avg_busy_x100: number
}

export type FleetCoordinationInsights = {
  evaluations_total: number
  warm_deficit_evaluations: number
  warm_deficit_ratio_percent?: number | null
  commands_emitted_total: number
  rate_limited_evaluations: number
}

export type FleetInsightsResponse = {
  schema_version: number
  server_time_unix_ms: number
  total_registered_nodes: number
  online_nodes: number
  stale_nodes: number
  offline_nodes: number
  nodes_by_environment: Record<string, number>
  window_24h: FleetInsightsWindow
  window_7d: FleetInsightsWindow
  coordination_24h: FleetCoordinationInsights
  coordination_7d: FleetCoordinationInsights
}

export type Doctor = { checks: { id: string; status: string; reason_code: string | null }[] }
export type HostMetrics = { cpu_percent: number | null; memory_available_bytes: number | null; memory_total_bytes: number | null }
type Replies = {
  snapshot: Snapshot
  runners: Report
  'runner-locations': Locations
  'runner-inventory': Inventory
  'inventory-statuses': InventoryStatus[]
  doctor: Doctor
  accepted: { snapshot: Snapshot }
  'auto-policy-simulation': AutoPolicySimulationResult
  'node-snapshot': NodeSnapshot
  'runner-onboarding': RunnerOnboardingReport
  'local-insights': LocalInsightsSummary
}
type Reply = { [Key in keyof Replies]: { type: Key; payload: Replies[Key] } }[keyof Replies] | { type: 'rejected'; payload: { reason_code: string } }

export type UserModeKey = 'auto' | 'work' | 'gaming' | 'idle' | 'maintenance' | 'force-ci'
export type ZenState = 'enabled' | 'disabled'

export type Action =
  | { action: 'snapshot' | 'doctor' | 'registry' | 'runners' | 'disable-all' | 'check-updates' | 'open-config' | 'open-data' | 'open-logs' | 'exit-after-drain' }
  | { action: 'discover'; runner_home: string | null }
  | { action: 'inventory' | 'inventory-statuses'; directory: boolean }
  | { action: 'registered-service-statuses' }
  | { action: 'retry-inventory-source'; source: InventorySource }
  | { action: 'locations' | 'enable' | 'disable' | 'reconcile' | 'forget'; key: string }
  | { action: 'enroll'; key: string; prepare: boolean }
  | {
      action: 'configure-admission'
      key: string
      managed_admission: boolean
      credential_key: string | null
      credential_provider: string | null
      prepare: boolean
    }
  | { action: 'mode'; mode: UserModeKey }
  | { action: 'zen'; zen: ZenState }
  | { action: 'probe'; probe_id: string; enabled: boolean }
  | { action: 'preferences'; ui_preferences: UiPreferences }
  | { action: 'start-on-login' | 'update-checks'; enabled: boolean }
  | { action: 'idle-threshold'; seconds: number }
  | { action: 'set-resource-policy'; policy: ResourcePolicyConfig }
  | { action: 'reset-resource-policy' | 'reverify-resource-control' }
  | { action: 'set-auto-policy'; policy: AutoPolicyConfig }
  | { action: 'reset-auto-policy' | 'node-snapshot' | 'reset-mesh-config' }
  | { action: 'simulate-auto-policy'; input: AutoPolicySimulationInput }
  | { action: 'set-mesh-config'; config: MeshConnectorConfig }
  | { action: 'set-supply-budget'; budget: SupplyBudgetConfig }
  | { action: 'reset-supply-budget-counters' | 'runner-onboarding' | 'local-insights' }

export async function call<Key extends keyof Replies>(action: Action, expected: Key): Promise<Replies[Key]> {
  const reply = await invoke<Reply>('agent', { action })
  if (reply.type === 'rejected') throw new Error(reply.payload.reason_code)
  if (reply.type !== expected) throw new Error(`Unexpected Agent reply: ${reply.type}`)
  return reply.payload as Replies[Key]
}

export const isSandbox = () => invoke<boolean>('is_sandbox')
export const cachedInventory = () => invoke<Inventory>('cached_inventory')

export type FleetBucket = 'listening' | 'busy' | 'draining' | 'attention' | 'stopped'
export type TrayDestination = {
  page: 'overview' | 'runners' | 'discover' | 'connection' | 'settings'
  bucket?: FleetBucket | 'all'
  runner_key?: string
}

export type TraySnapshot = {
  connected: boolean
  observed_at_ms: number | null
  snapshot: Snapshot | null
  records: Runner[]
  services: InventoryStatus[]
  inventory: Inventory | null
}

export const traySnapshot = () => invoke<TraySnapshot>('tray_snapshot')
export const openTrayDestination = (destination?: TrayDestination) => invoke<void>('open_tray_destination', { destination })
export const takeTrayNavigation = () => invoke<TrayDestination | null>('take_navigation')
export const closeTray = () => invoke<void>('close_tray')
export const trayBounds = () => invoke<{ width: number; max_height: number }>('tray_bounds')
export const fitTray = (height: number) => invoke<void>('fit_tray', { height })
export const hostMetrics = () => invoke<HostMetrics | null>('host_metrics')

export const meshViewerConfig = () => invoke<MeshViewerConfig>('mesh_viewer_config')
export const saveMeshViewerConfig = (config: MeshViewerConfig) => invoke<MeshViewerConfig>('save_mesh_viewer_config', { config })
export const meshHealth = (hubUrl: string, allowInsecureLoopback: boolean) =>
  invoke<HubHealthResponse>('mesh_health', { hubUrl, allowInsecureLoopback })
export const meshTestConnection = (hubUrl: string, credentialKey: string, allowInsecureLoopback: boolean) =>
  invoke<ViewerConnectionCheck>('mesh_test_connection', { hubUrl, credentialKey, allowInsecureLoopback })
export const meshPromptImportViewer = (hubUrl: string, credentialKey: string | null, allowInsecureLoopback: boolean) =>
  invoke<ViewerImportReceipt>('mesh_prompt_import_viewer', { hubUrl, credentialKey, allowInsecureLoopback })
export const meshPromptImportManager = (hubUrl: string, managerCredentialKey: string | null, allowInsecureLoopback: boolean) =>
  invoke<ViewerImportReceipt>('mesh_prompt_import_manager', { hubUrl, managerCredentialKey, allowInsecureLoopback })
export const meshDisconnectViewer = (credentialKey: string | null, deleteLocalCredential: boolean) =>
  invoke<ViewerDisconnectReceipt>('mesh_disconnect_viewer', { credentialKey, deleteLocalCredential })
export const meshPrepareNodeIdentity = (existingNodeId: string | null, existingNodeSalt: string | null, displayAlias: string | null) =>
  invoke<PreparedNodeIdentity>('mesh_prepare_node_identity', { existingNodeId, existingNodeSalt, displayAlias })
export const meshPromptRegisterNode = (
  hubUrl: string,
  nodeId: string,
  nodeSalt: string,
  displayAlias: string | null,
  credentialKey: string | null,
  allowInsecureLoopback: boolean,
) =>
  invoke<NodeEnrollmentReceipt>('mesh_prompt_register_node', {
    hubUrl,
    nodeId,
    nodeSalt,
    displayAlias,
    credentialKey,
    allowInsecureLoopback,
  })
export const meshNodes = (hubUrl: string, credentialKey: string, allowInsecureLoopback: boolean, limit = 100, offset = 0) =>
  invoke<MeshNodesListResponse>('mesh_nodes', { hubUrl, credentialKey, allowInsecureLoopback, limit, offset })
export const meshNodeDetail = (hubUrl: string, credentialKey: string, allowInsecureLoopback: boolean, nodeId: string) =>
  invoke<MeshNodeView>('mesh_node_detail', { hubUrl, credentialKey, allowInsecureLoopback, nodeId })
export const meshNodeHistory = (hubUrl: string, credentialKey: string, allowInsecureLoopback: boolean, nodeId: string, limit = 100) =>
  invoke<MeshNodeHistoryResponse>('mesh_node_history', { hubUrl, credentialKey, allowInsecureLoopback, nodeId, limit })
export const meshNodeCommands = (hubUrl: string, credentialKey: string, allowInsecureLoopback: boolean, nodeId: string, limit = 50) =>
  invoke<NodeCommandsListResponse>('mesh_node_commands', { hubUrl, credentialKey, allowInsecureLoopback, nodeId, limit })
export const meshSendRemoteCommand = (
  hubUrl: string,
  managerCredentialKey: string,
  allowInsecureLoopback: boolean,
  nodeId: string,
  kind: MeshRemoteCommandKind,
  ttlSecs = 120,
  expectedPolicyRevision: number | null = null,
  idempotencyKey: string | null = null,
) =>
  invoke<MeshRemoteCommandRecord>('mesh_send_remote_command', {
    hubUrl,
    managerCredentialKey,
    allowInsecureLoopback,
    nodeId,
    kind,
    ttlSecs,
    expectedPolicyRevision,
    idempotencyKey,
  })
export const meshCoordinationStatus = (hubUrl: string, credentialKey: string, allowInsecureLoopback: boolean, limit = 20) =>
  invoke<CoordinationStatusResponse>('mesh_coordination_status', { hubUrl, credentialKey, allowInsecureLoopback, limit })
export const meshUpdateCoordinationPolicy = (
  hubUrl: string,
  managerCredentialKey: string,
  allowInsecureLoopback: boolean,
  policy: CoordinationPolicy,
) =>
  invoke<CoordinationPolicy>('mesh_update_coordination_policy', {
    hubUrl,
    managerCredentialKey,
    allowInsecureLoopback,
    policy,
  })
export const meshEvaluateCoordination = (
  hubUrl: string,
  managerCredentialKey: string,
  allowInsecureLoopback: boolean,
  dryRun = true,
) =>
  invoke<EvaluateCoordinationResponse>('mesh_evaluate_coordination', {
    hubUrl,
    managerCredentialKey,
    allowInsecureLoopback,
    dryRun,
  })

export const meshInsights = (
  hubUrl: string,
  credentialKey: string,
  allowInsecureLoopback: boolean,
) =>
  invoke<FleetInsightsResponse>('mesh_insights', {
    hubUrl,
    credentialKey,
    allowInsecureLoopback,
  })

export const meshAlertsStatus = (
  hubUrl: string,
  credentialKey: string,
  allowInsecureLoopback: boolean,
) =>
  invoke<HubAlertStatusResponse>('mesh_alerts_status', {
    hubUrl,
    credentialKey,
    allowInsecureLoopback,
  })

export const runnerSetupScaffold = (
  targetDir: string,
  apply: boolean,
) =>
  invoke<RunnerSetupReport>('runner_setup_scaffold', {
    targetDir,
    apply,
  })

export const workflowAuditPath = (path: string) =>
  invoke<WorkflowAuditReport>('workflow_audit_path', { path })

export const workflowInitTemplates = (
  outputDir: string,
  preset: string,
  force: boolean,
) =>
  invoke<WorkflowInitReport>('workflow_init_templates', {
    outputDir,
    preset,
    force,
  })

export const checkForUpdates = (
  channelUrl: string | null,
  allowInsecureLoopback = false,
) =>
  invoke<UpdateCheckResult>('check_for_updates', {
    channelUrl,
    allowInsecureLoopback,
  })
