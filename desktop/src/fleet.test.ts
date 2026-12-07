import { fleetBucket } from './fleet'
import type { InventoryStatus, Runner } from './bridge'

function runner(status: string, desired = true): Runner {
  return {
    local_runner_key: 'key-a',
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

function listeningService(): InventoryStatus {
  return {
    key: 'key-a',
    lifecycle: 'listening',
    checked_at_unix_ms: 1,
    reason: null,
    service_state: 'running',
    resources: [{ role: 'LISTENER', pid: 42, working_set_bytes: 1024, cpu_basis_points: null }],
  }
}

const cases: Array<[string, ReturnType<typeof fleetBucket>]> = [
  ['UNKNOWN', 'attention'],
  ['REFUSED', 'attention'],
  ['DRAINING', 'draining'],
  ['BUSY', 'busy'],
  ['ENABLED', 'listening'],
]

for (const [status, expected] of cases) {
  const got = fleetBucket(runner(status), listeningService())
  if (got !== expected) {
    throw new Error(`fleetBucket(${status}) with listening inventory => ${got}, expected ${expected}`)
  }
}

const stopped = fleetBucket(runner('STOPPED', false), undefined)
if (stopped !== 'stopped') {
  throw new Error(`fleetBucket(STOPPED, disabled) => ${stopped}`)
}

console.log('fleetBucket authoritative status cases passed')
