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
  desired_revision: number
  applied_revision: number
  desired_intent: DesiredSelectorIntent
  sync_state: AdmissionSyncState
  selector_present: boolean | null
  runner_busy: boolean | null
  last_observed_unix_ms: number
  reason_code: string | null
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
}
type Reply = { [Key in keyof Replies]: { type: Key; payload: Replies[Key] } }[keyof Replies] | { type: 'rejected'; payload: { reason_code: string } }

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
  | { action: 'mode'; mode: string }
  | { action: 'zen'; zen: string }
  | { action: 'probe'; probe_id: string; enabled: boolean }
  | { action: 'preferences'; ui_preferences: UiPreferences }
  | { action: 'start-on-login' | 'update-checks'; enabled: boolean }
  | { action: 'idle-threshold'; seconds: number }
  | { action: 'set-resource-policy'; policy: ResourcePolicyConfig }
  | { action: 'reset-resource-policy' | 'reverify-resource-control' }
  | { action: 'set-auto-policy'; policy: AutoPolicyConfig }
  | { action: 'reset-auto-policy' | 'node-snapshot' }
  | { action: 'simulate-auto-policy'; input: AutoPolicySimulationInput }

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
