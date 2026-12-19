import {
  canConfigureCpuCap,
  canConfigureEcoQos,
  canConfigurePriority,
  cloneResourcePolicy,
  explainResourceReason,
  formatCpuCap,
  validateResourcePolicy,
} from './resourcePolicy'
import type { ResourceControlCapabilities, ResourcePolicyConfig } from './bridge'

function assert(condition: unknown, message: string) {
  if (!condition) throw new Error(message)
}

function sampleCapabilities(overrides: Partial<ResourceControlCapabilities> = {}): ResourceControlCapabilities {
  return {
    platform_is_windows: true,
    windows_build: 29728,
    logical_cpu_count: 8,
    job_object_cpu_rate: 'SUPPORTED',
    nested_job_objects: 'SUPPORTED',
    process_priority: 'SUPPORTED',
    eco_qos: 'SUPPORTED',
    memory_monitoring: 'SUPPORTED',
    memory_hard_limit_policy: 'isolated-contract-only',
    requires_elevation: false,
    notes: [],
    ...overrides,
  }
}

function samplePolicy(): ResourcePolicyConfig {
  return {
    enabled: true,
    idle: { cpu_max_percent: null, priority_class: 'normal', eco_qos: false, memory_soft_budget_mib: null },
    force_ci: { cpu_max_percent: null, priority_class: 'normal', eco_qos: false, memory_soft_budget_mib: null },
    work: { cpu_max_percent: 50, priority_class: 'below-normal', eco_qos: false, memory_soft_budget_mib: 4096 },
    gaming: { cpu_max_percent: 20, priority_class: 'idle', eco_qos: true, memory_soft_budget_mib: 2048 },
    battery: { cpu_max_percent: 30, priority_class: 'below-normal', eco_qos: true, memory_soft_budget_mib: null },
    zen: { cpu_max_percent: 25, priority_class: 'idle', eco_qos: true, memory_soft_budget_mib: null },
    maintenance: { cpu_max_percent: 30, priority_class: 'below-normal', eco_qos: true, memory_soft_budget_mib: null },
  }
}

const full = sampleCapabilities()
assert(canConfigureCpuCap(full) === true, 'full host must allow CPU cap')
assert(canConfigurePriority(full) === true, 'full host must allow priority')
assert(canConfigureEcoQos(full) === true, 'full host must allow EcoQoS')

const degraded = sampleCapabilities({
  job_object_cpu_rate: 'DEGRADED',
  eco_qos: 'UNSUPPORTED',
  process_priority: 'UNKNOWN',
})
assert(canConfigureCpuCap(degraded) === false, 'degraded CPU cap must disable selector')
assert(canConfigureEcoQos(degraded) === false, 'unsupported EcoQoS must disable checkbox')
assert(canConfigurePriority(degraded) === false, 'unknown priority must disable selector')

const ok = samplePolicy()
assert(validateResourcePolicy(ok) === null, 'valid policy must pass')

const badCpu = cloneResourcePolicy(ok)
badCpu.work.cpu_max_percent = 3
assert(validateResourcePolicy(badCpu)?.includes('5%'), 'CPU cap < 5% must be rejected')

const badMem = cloneResourcePolicy(ok)
badMem.gaming.memory_soft_budget_mib = 16
assert(validateResourcePolicy(badMem)?.includes('64 MiB'), 'memory soft budget < 64 MiB must be rejected')

const badBattery = cloneResourcePolicy(ok)
badBattery.battery.cpu_max_percent = 101
assert(validateResourcePolicy(badBattery)?.includes('5%'), 'battery CPU cap > 100% must be rejected')

assert(formatCpuCap(null) === '不限制', 'null CPU cap displays unrestricted')
assert(formatCpuCap(100) === '不限制', '100% CPU cap displays unrestricted')
assert(formatCpuCap(35) === '35%', '35% CPU cap displays percentage')
assert(
  explainResourceReason('resource-external-service-observe-only').includes('仅监测'),
  'external service observe-only reason must explain read-only degradation',
)
assert(
  explainResourceReason('resource-child-job-assign-failed').includes('部分生效'),
  'child job assign failure reason must explain partial enforcement',
)
assert(
  explainResourceReason('resource-child-attribute-apply-failed').includes('部分生效'),
  'child attribute failure reason must explain partial enforcement',
)
assert(
  explainResourceReason('custom-future-code') === 'custom-future-code',
  'unknown future reason code must fall back to exact machine token',
)

console.log('resourcePolicy helper tests passed')
