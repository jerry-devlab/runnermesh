import type { FleetBucket, InventoryStatus, Runner } from './bridge'

export const fleetLabels: Record<FleetBucket, string> = {
  listening: '监听中', busy: '忙碌', draining: '排空中', attention: '需处理', stopped: '已停用'
}

export const fleetOrder: FleetBucket[] = ['listening', 'busy', 'draining', 'attention', 'stopped']
const priorities: FleetBucket[] = ['attention', 'draining', 'busy']

export function runnerDisplayState(runner: Runner, service?: InventoryStatus): string {
  // Authoritative RunnersStatus presentation always takes priority over
  // cached/stale inventory observations across Overview, List, and Tray.
  switch (runner.presentation_status) {
    case 'DRAINING':
    case 'REFUSED':
    case 'UNKNOWN':
    case 'BUSY':
    case 'STOPPED':
    case 'DISABLED':
    case 'ENABLED':
      return runner.presentation_status
    default:
      return service ? service.lifecycle.toUpperCase() : runner.presentation_status
  }
}

export function fleetBucket(runner: Runner, service?: InventoryStatus): FleetBucket {
  // Authoritative RunnersStatus wins over inventory across all states,
  // including STOPPED with desired_enabled=true so stale Listening inventory
  // can never mask a stopped or degraded Runner.
  if (runner.presentation_status === 'DRAINING') return 'draining'
  if (runner.presentation_status === 'REFUSED') return 'attention'
  if (runner.presentation_status === 'UNKNOWN') return 'attention'
  if (runner.presentation_status === 'BUSY') return 'busy'
  if (runner.presentation_status === 'STOPPED') return runner.desired_enabled ? 'attention' : 'stopped'
  if (runner.presentation_status === 'DISABLED') return 'stopped'
  if (runner.presentation_status === 'ENABLED') return 'listening'
  if (service) {
    if (service.lifecycle === 'listening') return 'listening'
    if (service.lifecycle === 'busy') return 'busy'
    return service.lifecycle === 'stopped' && !runner.desired_enabled ? 'stopped' : 'attention'
  }
  return 'attention'
}

export function fleetOverview(records: Runner[], services: InventoryStatus[], time: number) {
  const byKey = new Map(services
    .filter((status) => status.checked_at_unix_ms <= time && time - status.checked_at_unix_ms <= 15000)
    .map((status) => [status.key, status]))
  const fleet = records.filter((row) => row.enrollment_state === 'enrolled').map((runner) => {
    const service = byKey.get(runner.local_runner_key)
    return { runner, service, bucket: fleetBucket(runner, service) }
  })
  const counts = { listening: 0, busy: 0, draining: 0, attention: 0, stopped: 0 }
  for (const { bucket } of fleet) counts[bucket]++
  const work = priorities.flatMap((bucket) => fleet.filter((row) => row.bucket === bucket))
  const priority = fleet.length === 1 ? fleet : work.slice(0, 3)
  return { fleet, counts, priority, priorityCount: work.length }
}

export function runnerMemory(runner: Runner, service: InventoryStatus | undefined, time: number) {
  if (service?.resources.length) return service.resources.reduce((sum, sample) => sum + sample.working_set_bytes, 0)
  const samples = runner.resource_samples.filter((sample) => sample.working_set_bytes != null
    && sample.confidence !== 'UNKNOWN' && sample.sampled_at_unix_ms <= time && time - sample.sampled_at_unix_ms <= sample.ttl_ms)
  return samples.length ? samples.reduce((sum, sample) => sum + (sample.working_set_bytes ?? 0), 0) : undefined
}
