import { fleetBucket, fleetOverview, runnerDisplayState } from './fleet'
import type { InventoryStatus, Runner, RunnerAdmissionSyncStatus } from './bridge'
import { localEndpoints } from './topology'

function runner(status: string, desired = true, key = 'key-a'): Runner {
  return {
    local_runner_key: key,
    expected_runner_name: 'fixture',
    runner_id: 1,
    desired_enabled: desired,
    enrollment_state: 'enrolled',
    managed_admission: true,
    backend_kind: 'windows-service',
    presentation_status: status,
    resource_samples: [],
    item_applied: null,
    item_reason_code: null,
    credential_ref_key: null,
    observation: status === 'UNKNOWN'
      ? {
          worker_present: false,
          ownership_verified: false,
          selector_observation_unknown: true,
          reason_code: 'runners-ownership-unverified',
          observed_at_unix_ms: 1,
        }
      : null,
  }
}

function listeningService(key = 'key-a'): InventoryStatus {
  return {
    key,
    lifecycle: 'listening',
    checked_at_unix_ms: 1,
    reason: null,
    service_state: 'running',
    resources: [{ role: 'LISTENER', pid: 42, working_set_bytes: 1024, cpu_basis_points: null }],
  }
}

const cases: Array<[string, ReturnType<typeof fleetBucket>, string]> = [
  ['UNKNOWN', 'attention', 'UNKNOWN'],
  ['REFUSED', 'attention', 'REFUSED'],
  ['DRAINING', 'draining', 'DRAINING'],
  ['BUSY', 'busy', 'BUSY'],
  ['ENABLED', 'listening', 'ENABLED'],
  ['STOPPED', 'attention', 'STOPPED'],
  ['DISABLED', 'stopped', 'DISABLED'],
]

for (const [status, expectedBucket, expectedDisplay] of cases) {
  const row = runner(status, true)
  const stale = listeningService()
  const got = fleetBucket(row, stale)
  if (got !== expectedBucket) {
    throw new Error(`fleetBucket(${status}) with listening inventory => ${got}, expected ${expectedBucket}`)
  }
  const display = runnerDisplayState(row, stale)
  if (display !== expectedDisplay) {
    throw new Error(`runnerDisplayState(${status}) with listening inventory => ${display}, expected ${expectedDisplay}`)
  }
}

const stoppedDisabled = fleetBucket(runner('STOPPED', false), listeningService())
if (stoppedDisabled !== 'stopped') {
  throw new Error(`fleetBucket(STOPPED, disabled) with stale listening => ${stoppedDisabled}`)
}
if (runnerDisplayState(runner('STOPPED', false), listeningService()) !== 'STOPPED') {
  throw new Error('runnerDisplayState(STOPPED, disabled) must stay STOPPED over stale listening')
}

const statusCycle = ['ENABLED', 'BUSY', 'DRAINING', 'STOPPED', 'REFUSED', 'UNKNOWN'] as const
for (const count of [0, 1, 32, 64] as const) {
  const started = performance.now()
  const records = Array.from({ length: count }, (_, index) => {
    const status = statusCycle[index % statusCycle.length]
    const desired = status !== 'STOPPED'
    return runner(status, desired, `fleet-key-${String(index + 1).padStart(2, '0')}`)
  })
  const services = records
    .filter((row) => row.presentation_status === 'UNKNOWN' || row.presentation_status === 'REFUSED')
    .map((row) => listeningService(row.local_runner_key))
  const overview = fleetOverview(records, services, 1)
  if (overview.fleet.length !== count) {
    throw new Error(`fleetOverview(${count}) length ${overview.fleet.length}`)
  }
  const unknownOrRefused = overview.fleet.filter((row) =>
    row.runner.presentation_status === 'UNKNOWN' || row.runner.presentation_status === 'REFUSED')
  if (unknownOrRefused.some((row) => row.bucket !== 'attention')) {
    throw new Error(`fleetOverview(${count}) leaked inventory Listening over Unknown/Refused`)
  }
  const elapsed = performance.now() - started
  if (elapsed > 50) {
    throw new Error(`fleetOverview(${count}) took ${elapsed.toFixed(1)}ms (>50ms budget)`)
  }
  console.log(`fleetOverview(${count}) ok in ${elapsed.toFixed(2)}ms`)
}

const fleet = fleetOverview([runner('BUSY'), runner('ENABLED', true, 'key-b')], [], 1).fleet
const sync: RunnerAdmissionSyncStatus = {
  runner_id: 1, local_runner_key: 'key-a', sync_state: 'APPLIED', desired_revision: 2, applied_revision: 2,
  desired_intent: 'withdraw', selector_present: false, runner_busy: true, last_observed_unix_ms: 1, reason_code: null,
}
const endpoints = localEndpoints(fleet, [sync], true)
if (endpoints[0].state !== 'BUSY' || endpoints[0].label !== 'absent' || endpoints[1].label !== 'unknown') {
  throw new Error('busy state and label must be independent, scoped to the exact local runner')
}
for (const statuses of [[sync, sync], [{ ...sync, runner_id: 2 }], [{ ...sync, applied_revision: 1 }],
  [{ ...sync, selector_present: null }], [{ ...sync, local_runner_key: null }]]) {
  if (localEndpoints(fleet, statuses, true)[0].label !== 'unknown') throw new Error('unverified label must stay unknown')
}
if (localEndpoints(fleet, [sync], false).some(row => row.state !== 'UNKNOWN' || row.label !== 'unknown')) {
  throw new Error('disconnected agent must not show live status')
}

console.log('fleetBucket authoritative status cases passed')
