import type {
  CapabilitySupport,
  ModeResourcePolicy,
  ResourceControlCapabilities,
  ResourceEnforcementState,
  ResourcePolicyConfig,
  ResourcePolicyProfileKey,
  ResourcePriorityClass,
} from './bridge'

export type PolicyFieldKey = 'idle' | 'force_ci' | 'work' | 'gaming' | 'battery' | 'zen' | 'maintenance'

export const profileMeta: { key: ResourcePolicyProfileKey; field: PolicyFieldKey; label: string; hint: string }[] = [
  { key: 'idle', field: 'idle', label: '空闲 (Idle)', hint: '工作站空闲，默认不施加额外资源限制。' },
  { key: 'force-ci', field: 'force_ci', label: '强制 CI', hint: '优先保障构建吞吐，默认不施加额外限制（仍保留硬安全规则）。' },
  { key: 'work', field: 'work', label: '工作 (Work)', hint: '前台友好，允许在自然完成中的任务上施加可配置 CPU 限额与低优先级。' },
  { key: 'gaming', field: 'gaming', label: '游戏 (Gaming)', hint: '前台优先度最高，对在跑任务施加更严格的 CPU 限额、低优先级与 EcoQoS。' },
  { key: 'battery', field: 'battery', label: '电池 (Battery)', hint: '电池供电上下文使用的节能档位（默认 30% CPU、BelowNormal、EcoQoS，可按需调整）。' },
  { key: 'zen', field: 'zen', label: 'Zen 覆盖', hint: '撤回新接单准入，让已有任务自然完成并按支持能力施加资源限制。' },
  { key: 'maintenance', field: 'maintenance', label: '维护', hint: '撤回新接单准入，为自然排空中的任务施加温和限额。' },
]

export const capabilityLabels: Record<CapabilitySupport, string> = {
  SUPPORTED: '支持',
  DEGRADED: '降级可用',
  UNSUPPORTED: '不支持',
  UNKNOWN: '未知',
}

export const priorityLabels: Record<ResourcePriorityClass, string> = {
  normal: '正常 (Normal)',
  'below-normal': '低于正常 (Below Normal)',
  idle: '最低后台 (Idle)',
}

export const enforcementStateLabels: Record<ResourceEnforcementState, string> = {
  ENFORCED: '已生效',
  PARTIALLY_ENFORCED: '部分生效',
  UNRESTRICTED: '无限制',
  IDLE_NO_WORKER: '无活跃 Worker',
  OBSERVE_ONLY: '仅监测',
  DISABLED: '已关闭',
  UNSUPPORTED: '平台不支持',
  REFUSED: '已拒绝',
}

export const resourceReasonLabels: Record<string, string> = {
  'resource-policy-enforced': '目标策略已写入内核并完成回读核验',
  'resource-enforced-memory-budget-exceeded': 'CPU/优先级已生效，但工作集超过软预算提醒阈值',
  'resource-policy-unrestricted': '当前模式策略为不限制，已解除先前限额',
  'resource-control-disabled': '资源控制总开关已关闭，保持纯观察模式，未写入进程限制',
  'resource-no-active-worker': '未检测到正在运行的本用户 Runner.Worker 进程',
  'resource-worker-exited': '受管 Worker 进程已退出，已清理 Job 句柄',
  'resource-external-service-observe-only': '外部 Windows 服务 Runner（跨身份会话）：保持仅监测，不提权也不修改服务进程',
  'resource-access-denied-observe-only': '当前普通用户权限不足以控制目标进程，已降级为仅监测',
  'resource-job-object-assign-denied': '无法将目标进程加入 Job Object（可能存在非嵌套 Job 冲突或权限边界），已降级处理',
  'resource-child-job-assign-failed': '部分子进程未能加入 Job Object，已如实降级为部分生效',
  'resource-child-attribute-apply-failed': '部分子进程优先级或 EcoQoS 写入/回读失败，已如实降级为部分生效',
  'resource-cpu-rate-apply-failed': 'Job Object CPU 限额设置或内核回读失败，已如实降级报告',
  'resource-eco-qos-unsupported-or-denied': '当前平台或目标进程不支持/拒绝 EcoQoS 效率模式',
  'resource-partial-enforcement': '仅部分控制项生效，请核对上方支持状态与内核回读',
  'resource-pid-reuse-detected': '检测到 PID 复用或进程创建时间漂移，已拒绝修改并清理旧绑定',
  'resource-process-snapshot-unavailable': '本机进程快照暂不可用，降级为仅监测',
  'resource-non-windows-platform': '非 Windows 宿主不支持 Windows 原生资源控制',
  'resource-hard-safety-unsafe': '硬安全状态为不安全，自动施加保守降载策略',
  'resource-zen-override': '由 Zen 人工覆盖决定',
  'resource-manual-maintenance': '由手动维护模式决定',
  'resource-manual-force-ci': '由手动强制 CI 模式决定',
  'resource-manual-idle': '由手动空闲模式决定',
  'resource-manual-gaming': '由手动游戏模式决定',
  'resource-manual-work': '由手动工作模式决定',
  'resource-auto-gaming-active': '自动模式检测到游戏探针活跃',
  'resource-auto-activity-active': '自动模式检测到前台用户/进程活动',
  'resource-auto-hard-safety': '自动模式受硬安全状态约束（保守降载）',
  'resource-auto-probe-unknown': '自动模式探针状态未知（保守降载）',
  'resource-auto-no-enabled-probes': '自动模式未启用探针（保守降载）',
  'resource-auto-awaiting-idle': '自动模式等待确认空闲（保守降载）',
  'resource-auto-idle': '自动模式确认空闲（解除限制）',
  'resource-auto-battery-active': '电池供电保护已生效，应用电池节能档位',
  'resource-auto-high-performance-active': '命中高性能应用规则，应用已映射资源档位',
  'resource-auto-session-locked': '会话已锁定但尚未确认空闲，保持保守档位',
  'resource-auto-resume-reverify': '睡眠唤醒后重新核验中，保持保守档位',
  'resource-auto-evidence-stale': '工作站观测已过期，保持保守档位',
  'resource-cpu-percent-out-of-range': 'CPU 限额必须在 5% 至 100% 之间',
  'resource-memory-budget-too-small': '内存软预算提醒阈值不能小于 64 MiB',
}

export function canConfigureCpuCap(cap?: ResourceControlCapabilities): boolean {
  return cap?.job_object_cpu_rate === 'SUPPORTED'
}

export function canConfigurePriority(cap?: ResourceControlCapabilities): boolean {
  return cap?.process_priority === 'SUPPORTED'
}

export function canConfigureEcoQos(cap?: ResourceControlCapabilities): boolean {
  return cap?.eco_qos === 'SUPPORTED'
}

export function cloneResourcePolicy(policy: ResourcePolicyConfig): ResourcePolicyConfig {
  return {
    enabled: policy.enabled,
    idle: { ...policy.idle },
    force_ci: { ...policy.force_ci },
    work: { ...policy.work },
    gaming: { ...policy.gaming },
    battery: { ...(policy.battery ?? { cpu_max_percent: 30, priority_class: 'below-normal', eco_qos: true, memory_soft_budget_mib: null }) },
    zen: { ...policy.zen },
    maintenance: { ...policy.maintenance },
  }
}

export function validateModePolicy(policy: ModeResourcePolicy): string | null {
  if (policy.cpu_max_percent !== null) {
    if (!Number.isInteger(policy.cpu_max_percent) || policy.cpu_max_percent < 5 || policy.cpu_max_percent > 100) {
      return resourceReasonLabels['resource-cpu-percent-out-of-range']
    }
  }
  if (policy.memory_soft_budget_mib !== null) {
    if (!Number.isInteger(policy.memory_soft_budget_mib) || policy.memory_soft_budget_mib < 64) {
      return resourceReasonLabels['resource-memory-budget-too-small']
    }
  }
  return null
}

export function validateResourcePolicy(policy: ResourcePolicyConfig): string | null {
  for (const item of profileMeta) {
    const err = validateModePolicy(policy[item.field])
    if (err) return `${item.label}：${err}`
  }
  return null
}

export function formatCpuCap(value: number | null): string {
  return value === null || value >= 100 ? '不限制' : `${value}%`
}

export function explainResourceReason(code: string | null | undefined): string {
  if (!code) return '无附加原因'
  return resourceReasonLabels[code] ?? code
}
