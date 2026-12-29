import type { MeshNodeView, RunnerAdmissionSyncStatus } from './bridge'
import { runnerDisplayState, type fleetOverview } from './fleet'
import { groupMeshNodesByParent } from './mesh'

export type LabelState = 'present' | 'absent' | 'unmanaged' | 'pending' | 'failed' | 'unknown'
export interface Endpoint {
  key: string
  name: string
  state: string
  label: LabelState
}

export interface Branch {
  id: string
  name: string
  os: string
  parent: string | null
  presence: MeshNodeView['presence'] | 'REVOKED'
  runners: Endpoint[]
  runnerCount: number
  reported: boolean
}

function selector(managed: boolean, sync?: string, present?: boolean | null): LabelState {
  if (!managed) return 'unmanaged'
  if (sync === 'FAILED') return 'failed'
  if (sync === 'PENDING') return 'pending'
  if (sync !== 'APPLIED' || present == null) return 'unknown'
  return present ? 'present' : 'absent'
}

export function localEndpoints(
  fleet: ReturnType<typeof fleetOverview>['fleet'],
  statuses: RunnerAdmissionSyncStatus[],
  connected: boolean,
): Endpoint[] {
  // Numeric runner IDs are not unique across registration scopes.
  const byKey = new Map<string, RunnerAdmissionSyncStatus | null>()
  for (const status of statuses) {
    const key = status.local_runner_key
    if (key) byKey.set(key, byKey.has(key) ? null : status)
  }
  return fleet.map(({ runner, service }) => {
    const key = runner.local_runner_key
    const sync = byKey.get(key)
    const matches = sync && sync.runner_id === runner.runner_id && sync.desired_revision === sync.applied_revision
    return {
      key, name: runner.expected_runner_name,
      state: connected ? runnerDisplayState(runner, service) : 'UNKNOWN',
      label: connected
        ? selector(runner.managed_admission, sync?.runner_id === runner.runner_id ? sync.sync_state : undefined,
          matches ? sync.selector_present : null)
        : 'unknown',
    }
  })
}

export function meshBranches(nodes: MeshNodeView[]): Branch[] {
  const verified = nodes.map(node => {
    const snap = node.latest_snapshot
    const valid = snap && snap.node_id === node.node_id
      && snap.session_epoch === node.current_session_epoch && snap.sequence === node.last_sequence
    return valid && !node.revoked ? node : { ...node, latest_snapshot: null }
  })
  return groupMeshNodesByParent(verified).map(({ node, parentAlias }) => {
    const report = node.latest_snapshot
    const presence = node.revoked ? 'REVOKED' : !report && node.presence === 'ONLINE' ? 'UNKNOWN' : node.presence
    const online = presence === 'ONLINE'
    return {
      id: node.node_id, name: node.display_alias || node.node_id,
      parent: parentAlias, os: report?.host.os ?? '', presence, reported: !!report,
      runnerCount: report?.runners.length ?? 0,
      runners: (report?.runners ?? []).map(r => ({
        key: r.runner_key, name: r.runner_key,
        state: online ? r.reachability : 'UNKNOWN',
        label: online ? selector(r.managed_admission, r.admission_sync_state, r.selector_present) : 'unknown',
      })),
    }
  })
}

export const PAGE_SIZE = 6

// Keep the whole fan-out for small fleets. For larger fleets bound both columns
// independently, retaining selection by node and node-scoped runner key.
export function topologyPage(branches: Branch[], query: string, nodeId: string, runnerKey: string, narrow = false) {
  const term = query.trim().toLowerCase()
  const matches = (s: string) => s.toLowerCase().includes(term)
  const filtered = term ? branches.flatMap(b => {
    if (matches(b.name) || matches(b.id)) return [b]
    const runners = b.runners.filter(r => matches(r.name) || matches(r.key))
    return runners.length ? [{ ...b, runners }] : []
  }) : branches
  const active = filtered.find(b => b.id === nodeId) ?? filtered[0]
  const runners = active?.runners ?? []
  const current = runners.find(r => r.key === runnerKey && active.id === nodeId) ?? runners[0]
  const focus = narrow || filtered.length > 3 || filtered.reduce((n, b) => n + Math.max(1, b.runners.length), 0) > PAGE_SIZE
  const start = (index: number) => Math.floor(Math.max(0, index) / PAGE_SIZE) * PAGE_SIZE
  const nodeStart = start(filtered.indexOf(active))
  const runnerStart = start(runners.indexOf(current))
  const nodes = filtered.slice(nodeStart, nodeStart + PAGE_SIZE)
  const entries = (focus && active ? [active] : nodes).flatMap(b => {
    const slice = b.runners.slice(runnerStart, runnerStart + PAGE_SIZE)
    return (slice.length ? slice : [undefined]).map(runner => ({ node: b, runner }))
  })
  const size = Math.max(1, nodes.length, entries.length)
  const centers = nodes.map((b, i) => focus ? (i + .5) / nodes.length
    : (entries.findIndex(e => e.node === b) + Math.max(1, b.runners.length) / 2) / entries.length)
  return { filtered, active, runners, current, focus, nodeStart, runnerStart, nodes, entries, size, centers }
}
