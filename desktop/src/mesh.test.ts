import {
  classifyMeshError,
  environmentBadgeLabel,
  filterMeshNodes,
  formatOptionalMetric,
  formatRemoteCommandKind,
  groupMeshNodesByParent,
  looksLikeRawSecret,
  parseCapabilityTags,
  validateHubUrl,
  validatePublishConfig,
  validateSupplyProfile,
  validateViewerConfig,
} from './mesh'
import type { MeshConnectorConfig, MeshNodeView } from './bridge'
import { meshBranches, topologyPage } from './topology'

function assert(condition: unknown, message: string) {
  if (!condition) throw new Error(message)
}

assert(looksLikeRawSecret('rmv_' + 'a'.repeat(64)) === true, 'raw rmv_ token must be rejected')
assert(looksLikeRawSecret('rmm_' + 'b'.repeat(64)) === true, 'raw rmm_ token must be rejected')
assert(looksLikeRawSecret('ghp_secret') === true, 'raw ghp_ PAT must be rejected')
assert(looksLikeRawSecret('runnermesh-hub-viewer') === false, 'opaque credential key allowed')

assert(validateHubUrl('https://hub.internal.example:8443', false, 'en') === null, 'https hub url allowed')
assert(validateHubUrl('http://hub.internal.example:8787', true, 'en')?.includes('HTTPS'), 'off-loopback http rejected')
assert(validateHubUrl('http://127.0.0.1:8787', false, 'en') !== null, 'loopback http requires explicit opt-in')
assert(validateHubUrl('http://127.0.0.1:8787', true, 'en') === null, 'loopback http allowed when opted in')
assert(validateHubUrl('https://hub.example/?token=abc', false, 'en') !== null, 'query credentials rejected')

assert(
  validateViewerConfig({ hub_url: 'https://hub.example', credential_key: 'rmv_secret', allow_insecure_loopback: false }, 'en') !== null,
  'viewer config rejects raw token',
)
assert(
  validateViewerConfig({ hub_url: 'https://hub.example', credential_key: 'runnermesh-viewer', allow_insecure_loopback: false }, 'en') === null,
  'valid viewer config passes',
)

const disabledPublish: MeshConnectorConfig = {
  enabled: false,
  hub_url: null,
  node_id: null,
  display_alias: null,
  credential_key: null,
  session_epoch: 0,
  heartbeat_interval_secs: 15,
  allow_insecure_loopback: false,
}
assert(validatePublishConfig(disabledPublish, 'en') === null, 'disabled default publish config valid')
assert(
  validatePublishConfig({ ...disabledPublish, enabled: true }, 'en') !== null,
  'enabled publish config requires hub_url/node_id/credential_key/epoch',
)

assert(formatOptionalMetric(null, 'MiB', 'en') === 'Unavailable', 'null metric never fakes 0')
assert(formatOptionalMetric(0, 'MiB', 'en') === '0 MiB', 'real zero renders as 0')

const nodes: MeshNodeView[] = [
  {
    node_id: 'node-alpha-0001',
    display_alias: 'Studio-A',
    presence: 'ONLINE',
    revoked: false,
    registered_at_unix_ms: 1000,
    current_session_epoch: 1,
    last_sequence: 5,
    received_at_unix_ms: 2000,
    age_seconds: 3,
    latest_snapshot: null,
  },
  {
    node_id: 'node-beta-0002',
    display_alias: 'Lab-B',
    presence: 'STALE',
    revoked: false,
    registered_at_unix_ms: 1000,
    current_session_epoch: 1,
    last_sequence: 2,
    received_at_unix_ms: 1500,
    age_seconds: 60,
    latest_snapshot: null,
  },
]
assert(filterMeshNodes(nodes, 'ONLINE', '').length === 1, 'presence filter separates ONLINE from STALE')
assert(filterMeshNodes(nodes, 'ALL', 'lab-b').length === 1, 'alias search matches case-insensitively')

assert(classifyMeshError('http 401 hub-token-revoked', 'en').kind === 'auth-revoked-or-expired', '401 maps to revoked/expired')
assert(classifyMeshError('mesh-credential-not-found', 'zh').kind === 'credential-missing', 'missing vault key maps cleanly')
assert(classifyMeshError('mesh-winhttp-send-failed', 'en').kind === 'hub-offline', 'transport error maps to hub-offline')
assert(classifyMeshError('expected-viewer-read-token-rmv', 'en').kind === 'wrong-scope', 'wrong token prefix maps cleanly')
assert(classifyMeshError('expected-manager-control-token-rmm', 'en').kind === 'wrong-scope', 'wrong manager token prefix maps cleanly')
assert(classifyMeshError('http 403 hub-node-remote-control-not-consented', 'en').kind === 'auth-revoked-or-expired', 'missing node consent maps cleanly')
assert(
  validateViewerConfig({ hub_url: 'https://hub.example', credential_key: 'runnermesh-mesh-viewer', allow_insecure_loopback: false, manager_credential_key: 'rmm_' + 'c'.repeat(64) }, 'en') !== null,
  'viewer config rejects raw rmm_ in manager_credential_key',
)
assert(
  formatRemoteCommandKind({ action: 'set-mode', mode: 'work' }, 'en').includes('work'),
  'command kind formats cleanly',
)

assert(environmentBadgeLabel('linux-server', 'linux', 'en') === 'Linux Server', 'linux-server badge EN')
assert(environmentBadgeLabel('linux-server', 'linux', 'zh') === 'Linux 服务器', 'linux-server badge ZH')
assert(environmentBadgeLabel('linux-wsl2', 'linux', 'en') === 'WSL2', 'wsl2 badge')
assert(environmentBadgeLabel('windows-workstation', 'windows', 'en') === 'Windows', 'windows badge')
assert(parseCapabilityTags(' linux-x64, rust , , gpu-obs ').join('|') === 'linux-x64|rust|gpu-obs', 'capability tag parsing')
assert(
  validateSupplyProfile({ ...disabledPublish, priority_weight: 250, max_admitted_runners: 4, capability_tags: ['linux-x64', 'rust'] }, 'en') === null,
  'valid supply profile passes',
)

const wslChildNode: MeshNodeView = {
  ...nodes[0],
  node_id: 'node-wsl-child-0003',
  display_alias: 'Ubuntu-WSL2',
  latest_snapshot: {
    schema_version: 1,
    node_id: 'node-wsl-child-0003',
    display_alias: 'Ubuntu-WSL2',
    session_epoch: 1,
    sequence: 1,
    agent_version: '0.6.0-rc.2',
    agent_commit: 'b'.repeat(40),
    observed_at_unix_ms: 2000,
    health: 'HEALTHY',
    health_reason_code: null,
    host: {
      os: 'linux',
      arch: 'x86_64',
      logical_cpu_count: 8,
      windows_build: null,
      cpu_utilization_percent: 10,
      memory_total_mib: 16384,
      memory_available_mib: 12000,
      environment: 'linux-wsl2',
      parent_node_id: 'node-alpha-0001',
      non_runner_cpu_percent: 5,
      gpu_utilization_percent: null,
    },
    activity: {
      engine_mode: 'auto-lite',
      effective_activity: 'IDLE',
      power_context: 'AC',
      battery_percent: null,
      session_context: 'UNAVAILABLE',
      evidence_fresh: true,
    },
    policy: {
      user_mode: 'auto',
      zen: 'disabled',
      desired_node_state: 'FULL',
      achieved_node_state: 'FULL',
      allow_new_work: true,
      active_resource_profile: 'idle',
      resource_control_enabled: false,
      reason_code: 'wsl-host-idle-clear',
      policy_revision: 1,
      remote_control_enabled: true,
    },
    resource_capabilities: {
      job_object_cpu_rate: 'UNSUPPORTED',
      process_priority: 'SUPPORTED',
      eco_qos: 'UNSUPPORTED',
      memory_monitoring: 'SUPPORTED',
      requires_elevation: false,
    },
    runners: [],
  },
}
const grouped = groupMeshNodesByParent([nodes[1], wslChildNode, nodes[0]])
assert(grouped.length === 3, 'all 3 nodes preserved after grouping')
assert(grouped[1].node.node_id === 'node-alpha-0001' && !grouped[1].isChild, 'parent workstation appears as root')
assert(grouped[2].node.node_id === 'node-wsl-child-0003' && grouped[2].isChild && grouped[2].parentAlias === 'Studio-A', 'WSL2 child grouped directly beneath parent')

// Mutual parent cycle MUST NEVER drop nodes from the fleet list.
const cycleA: MeshNodeView = {
  ...wslChildNode,
  node_id: 'node-cycle-a',
  latest_snapshot: {
    ...wslChildNode.latest_snapshot!,
    node_id: 'node-cycle-a',
    host: { ...wslChildNode.latest_snapshot!.host, parent_node_id: 'node-cycle-b' },
  },
}
const cycleB: MeshNodeView = {
  ...wslChildNode,
  node_id: 'node-cycle-b',
  latest_snapshot: {
    ...wslChildNode.latest_snapshot!,
    node_id: 'node-cycle-b',
    host: { ...wslChildNode.latest_snapshot!.host, parent_node_id: 'node-cycle-a' },
  },
}
const cycleGrouped = groupMeshNodesByParent([cycleA, cycleB])
assert(cycleGrouped.length === 2, 'mutual parent cycle preserves all nodes')
assert(
  validateSupplyProfile({ ...disabledPublish, priority_weight: 0 }, 'en') !== null,
  'priority weight 0 rejected',
)
assert(
  validateSupplyProfile({ ...disabledPublish, max_admitted_runners: 17 }, 'en') !== null,
  'max_admitted_runners > 16 rejected',
)
assert(
  validateSupplyProfile({ ...disabledPublish, capability_tags: ['rmn_secret'] }, 'en') !== null,
  'secret-shaped capability tag rejected',
)
assert(
  validateSupplyProfile({ ...disabledPublish, capability_tags: ['rust', 'rust'] }, 'en') !== null,
  'duplicate capability tag rejected',
)
assert(
  environmentBadgeLabel('macos-workstation', 'macos', 'en') === 'macOS',
  'macos-workstation badge maps to macOS',
)
assert(
  environmentBadgeLabel(undefined, 'macos', 'zh') === 'macOS',
  'macos os fallback maps to macOS',
)

const reported: MeshNodeView = {
  ...wslChildNode, last_sequence: 1,
  latest_snapshot: {
    ...wslChildNode.latest_snapshot!,
    runners: Array.from({ length: 13 }, (_, i) => ({
      runner_key: 'rn-' + i, backend_kind: 'user-session', desired_enabled: true,
      managed_admission: true, reachability: 'BUSY', worker_busy: true,
      admission_sync_state: 'APPLIED', selector_present: false, resource_target_profile: null,
      resource_effective_state: null, effective_cpu_max_percent: null, memory_working_set_mib: null, reason_code: null,
    })),
  },
}
const child = meshBranches([reported, nodes[0]])[1]
assert(child.parent === 'Studio-A' && child.runners[0].label === 'absent', 'current WSL child retains verified parent and label')
for (const presence of ['STALE', 'OFFLINE', 'UNKNOWN'] as const) {
  const [branch] = meshBranches([{ ...reported, presence }])
  assert(branch.runners[0].state === 'UNKNOWN' && branch.runners[0].label === 'unknown', 'old evidence is not live')
}
for (const change of [{ revoked: true }, { current_session_epoch: 2 }, { last_sequence: 2 }, { node_id: 'other' }]) {
  const [branch] = meshBranches([{ ...reported, ...change }])
  assert(!branch.reported && !branch.runners.length && branch.presence !== 'ONLINE', 'invalid snapshot ignored')
}
const many = Array.from({ length: 16 }, (_, i) => ({ ...child, id: 'id-' + i, name: 'Lab-' + i }))
const last = topologyPage(many, '', 'id-15', 'rn-12')
assert(last.nodes.length === 4 && last.nodeStart === 12 && last.runnerStart === 12, 'independent last pages')
assert(last.entries.length === 1 && last.entries[0].node === many[15], 'runner keys scoped by node')
const moved = topologyPage(many.slice().reverse(), '', 'id-15', 'rn-12')
assert(moved.nodeStart === 0 && moved.current === last.current, 'selection survives reordering')
assert(topologyPage(many, 'LAB-15', '', '').filtered.length === 1, 'search across node pages')
assert(topologyPage(many, 'rn-12', '', '').entries.length === 1, 'search across runner pages')
assert(!topologyPage(many, 'missing', '', '').active, 'no match does not expose unrelated records')
const few = many.slice(0, 3).map(b => ({ ...b, runners: b.runners.slice(0, 2) }))
assert(topologyPage(few, '', '', '').entries.length === 6, 'small fleet expands all runners')
assert(topologyPage(few, '', '', '', true).entries.length === 2, 'narrow view keeps a single owner')
assert(!topologyPage([{ ...child, runners: [] }], '', '', '').entries[0].runner, 'empty node has no fake runner')

console.log('mesh helper tests passed')
