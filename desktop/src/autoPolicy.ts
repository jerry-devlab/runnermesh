import type {
  AdmissionSyncState,
  AppMatchScope,
  AppRule,
  AppRuleCategory,
  AutoEngineMode,
  AutoPolicyConfig,
  AutoPolicySimulationInput,
  EffectiveActivityContext,
  HighPerformanceTarget,
  PowerContextSummary,
  QuietHoursRule,
  SessionContextSummary,
  Snapshot,
} from './bridge'

export type UiLocale = 'zh' | 'en'

export const MAX_APP_RULES = 64
export const MAX_QUIET_HOURS_RULES = 16
export const MAX_RULE_FIELD_LEN = 64

export function resolveUiLocale(effectiveLocale?: string | null): UiLocale {
  return effectiveLocale === 'en-US' ? 'en' : 'zh'
}

export const engineModeLabels: Record<UiLocale, Record<AutoEngineMode, string>> = {
  zh: {
    'auto-lite': '经典 Auto Lite（默认）',
    'enhanced-auto': 'v0.3 增强自动策略（已启用）',
  },
  en: {
    'auto-lite': 'Legacy Auto Lite (Default)',
    'enhanced-auto': 'v0.3 Enhanced Auto (Opted-in)',
  },
}

export const activityLabels: Record<UiLocale, Record<EffectiveActivityContext, string>> = {
  zh: {
    IDLE: '空闲 (Idle)',
    PRODUCTIVE: '工作/前台活动 (Productive)',
    GAMING: '游戏 (Gaming)',
    HIGH_PERFORMANCE: '高性能应用 (High Performance)',
    UNKNOWN: '未知 / 保守停单 (Unknown)',
  },
  en: {
    IDLE: 'Idle',
    PRODUCTIVE: 'Productive',
    GAMING: 'Gaming',
    HIGH_PERFORMANCE: 'High Performance',
    UNKNOWN: 'Unknown (Fail-Closed)',
  },
}

export const powerLabels: Record<UiLocale, Record<PowerContextSummary, string>> = {
  zh: {
    AC: '交流电源 (AC)',
    BATTERY: '电池供电 (Battery)',
    LOW_BATTERY: '低电量电池 (Low Battery)',
    UNKNOWN: '未知',
    UNAVAILABLE: '不可用',
  },
  en: {
    AC: 'AC Power',
    BATTERY: 'On Battery',
    LOW_BATTERY: 'Low Battery',
    UNKNOWN: 'Unknown',
    UNAVAILABLE: 'Unavailable',
  },
}

export const sessionLabels: Record<UiLocale, Record<SessionContextSummary, string>> = {
  zh: {
    UNLOCKED: '已解锁',
    LOCKED: '已锁屏（不等于空闲）',
    RESUMING: '唤醒重验中',
    INACTIVE: '非活动会话',
    UNKNOWN: '未知',
    UNAVAILABLE: '不可用',
  },
  en: {
    UNLOCKED: 'Unlocked',
    LOCKED: 'Locked (not Idle proof)',
    RESUMING: 'Resume Re-verifying',
    INACTIVE: 'Inactive Session',
    UNKNOWN: 'Unknown',
    UNAVAILABLE: 'Unavailable',
  },
}

export const admissionSyncLabels: Record<UiLocale, Record<AdmissionSyncState, string>> = {
  zh: {
    APPLIED: '已同步并回读',
    PENDING: '后台同步中',
    FAILED: '同步失败（已重试/未伪造成功）',
    STALE: '待重验（过期）',
    UNKNOWN: '未知',
  },
  en: {
    APPLIED: 'Applied & Verified',
    PENDING: 'Sync Pending',
    FAILED: 'Sync Failed',
    STALE: 'Stale (Re-verifying)',
    UNKNOWN: 'Unknown',
  },
}

export const appCategoryLabels: Record<UiLocale, Record<AppRuleCategory, string>> = {
  zh: {
    gaming: '游戏 (Gaming)',
    productive: '工作/生产力 (Productive)',
    'high-performance': '高性能应用 (High Performance)',
  },
  en: {
    gaming: 'Gaming',
    productive: 'Productive',
    'high-performance': 'High Performance',
  },
}

export const appScopeLabels: Record<UiLocale, Record<AppMatchScope, string>> = {
  zh: {
    'foreground-only': '仅前台窗口',
    'any-running': '任意本用户运行进程',
  },
  en: {
    'foreground-only': 'Foreground Only',
    'any-running': 'Any Same-User Process',
  },
}

export const highPerfTargetLabels: Record<UiLocale, Record<HighPerformanceTarget, string>> = {
  zh: {
    gaming: '映射到 Gaming 严格档位',
    work: '映射到 Work 前台友好档位',
  },
  en: {
    gaming: 'Map to strict Gaming profile',
    work: 'Map to Work profile',
  },
}

const reasonLabels: Record<UiLocale, Record<string, string>> = {
  zh: {
    'auto-policy-debounce-out-of-range': '保护防抖时长必须在 0 至 60 秒之间',
    'auto-policy-idle-threshold-out-of-range': '确认空闲准入时长必须在 30 至 3600 秒之间',
    'auto-policy-cooldown-out-of-range': '游戏退出冷却时长必须在 0 至 600 秒之间',
    'auto-policy-resume-window-out-of-range': '唤醒重验窗口必须在 5 至 120 秒之间',
    'auto-policy-stale-window-out-of-range': '证据过期判定窗口必须在 5 至 300 秒之间',
    'auto-policy-low-battery-out-of-range': '低电量阈值必须在 5% 至 95% 之间',
    'auto-policy-too-many-rules': `自定义应用规则不能超过 ${MAX_APP_RULES} 条`,
    'auto-policy-duplicate-rule-id': '存在重复的应用规则 ID',
    'auto-policy-rule-id-invalid': '规则 ID 仅允许 ASCII 字母、数字、- 和 _（1–64 字符）',
    'auto-policy-rule-exe-invalid': '可执行文件名必须为纯基名（如 blender.exe），禁止路径、通配符或 ..',
    'auto-verified-idle': '已持续空闲且证据新鲜，允许新任务准入',
    'auto-steam-game-active': '检测到 Steam 游戏运行中，已撤回新任务准入并保护前台体验',
    'auto-app-rule-gaming': '命中自定义游戏规则，已撤回新任务准入并保护前台体验',
    'auto-app-rule-high-performance': '命中高性能应用规则，已撤回新任务准入',
    'auto-app-rule-productive': '命中自定义生产力应用规则，暂不投放新任务',
    'auto-user-input-active': '检测到键盘/鼠标活跃操作，暂不投放新任务',
    'auto-awaiting-verified-idle': '等待持续空闲时间达到阈值后恢复接单',
    'auto-game-exit-cooldown': '游戏刚退出，处于冷却期，暂不恢复接单',
    'auto-non-runner-cpu-pressure': '检测到外部非 CI 进程持续高 CPU 压力，已撤回新任务准入',
    'auto-gpu-pressure': '检测到高 GPU 占用（只读观测，无 GPU 硬限额），已撤回新任务准入',
    'auto-pressure-exit-cooldown': '外部 CPU/GPU 压力刚回落，处于防抖冷却期',
    'wsl-host-busy-protect': 'Windows 宿主机处于忙碌/游戏/电池状态，WSL2 已同步撤回准入',
    'wsl-host-hint-stale': 'Windows 宿主状态桥文件缺失、损坏或超过 TTL，WSL2 按 fail-closed 停单',
    'wsl-host-idle-clear': 'Windows 宿主机状态新鲜且空闲，WSL2 允许接单',
    'auto-protect-debounce': '检测到活动，保护防抖计时中',
    'auto-battery-protection': '当前使用电池供电，按策略阻止新任务准入',
    'auto-low-battery-protection': '当前处于低电量状态，阻止新任务准入并优先保护续航',
    'auto-session-locked-not-idle': '锁屏本身不等于空闲，需等待确认持续闲置',
    'auto-session-inactive': '会话处于非活动状态，按保守原则停止新准入',
    'auto-post-resume-reverifying': '刚从睡眠/休眠唤醒，正在重新核验证据新鲜度',
    'auto-evidence-stale': '工作站观测证据已过期，按 fail-closed 原则停止新准入',
    'auto-evidence-unknown': '工作站观测证据未知/不可用，按 fail-closed 原则停止新准入',
    'hard-safety-unsafe': '硬安全检查未通过，强制停止新准入（任何模式不可绕过）',
    'hard-safety-unknown': '硬安全状态未知，按 fail-closed 原则停止新准入',
    'zen-enabled': 'Zen 人工覆盖已开启，撤回新准入并允许现有任务自然完成',
    'manual-force-ci': '手动强制 CI 模式允许接单（仍受硬安全约束）',
    'manual-idle': '手动空闲模式允许接单',
    'manual-work': '手动工作模式已撤回新准入',
    'manual-gaming': '手动游戏模式已撤回新准入',
    'manual-maintenance': '手动维护模式已撤回新准入',
    'auto-battery-blocks-force-ci': '手动强制 CI 未开启电池覆盖权限，电池供电期间暂不接单',
    'admission-advertised-verified': '远端 GitHub 准入标签已投放并完成独立回读',
    'admission-withdrawn-verified': '远端 GitHub 准入标签已撤回并完成独立回读',
    'admission-observed': '已完成远端 GitHub 准入标签只读核验',
    'admission-observation-unknown': '远端 GitHub 准入标签当前未知',
    'admission-sync-pending': '远端 GitHub 标签同步正在后台执行',
    'admission-sync-retrying': '远端 GitHub 标签同步重试中',
    'admission-transport-failed': '远端 GitHub API 通信失败，未伪造成功状态',
    'admission-response-superseded': '较早的准入请求已被更新版本取代',
    'admission-readback-mismatch': '远端回读结果与目标意图不一致，已标记待重验',
    'supply-daily-budget-exhausted': '今日 CI 算力配额已用尽，已优雅撤回新准入（次日自动恢复）',
    'supply-continuous-busy-cooldown': '已达到连续满载时长上限，正在散热冷却期（暂不接新单）',
  },
  en: {
    'auto-policy-debounce-out-of-range': 'Protect debounce must be between 0 and 60 seconds',
    'auto-policy-idle-threshold-out-of-range': 'Verified idle threshold must be between 30 and 3600 seconds',
    'auto-policy-cooldown-out-of-range': 'Game-exit cooldown must be between 0 and 600 seconds',
    'auto-policy-resume-window-out-of-range': 'Resume re-verify window must be between 5 and 120 seconds',
    'auto-policy-stale-window-out-of-range': 'Evidence stale timeout must be between 5 and 300 seconds',
    'auto-policy-low-battery-out-of-range': 'Low-battery threshold must be between 5% and 95%',
    'auto-policy-too-many-rules': `Cannot exceed ${MAX_APP_RULES} custom application rules`,
    'auto-policy-duplicate-rule-id': 'Duplicate application rule ID',
    'auto-policy-rule-id-invalid': 'Rule ID must be 1–64 ASCII alphanumeric, hyphen, or underscore characters',
    'auto-policy-rule-exe-invalid': 'Executable name must be an exact basename (e.g. blender.exe) without paths or wildcards',
    'auto-verified-idle': 'Sustained idle verified with fresh evidence; new work admitted',
    'auto-steam-game-active': 'Steam game active; new admission withdrawn',
    'auto-app-rule-gaming': 'Custom gaming app rule matched; new admission withdrawn',
    'auto-app-rule-high-performance': 'High-performance app rule matched; new admission withdrawn',
    'auto-app-rule-productive': 'Productive app rule matched; new admission paused',
    'auto-user-input-active': 'Recent keyboard/mouse input detected; new admission paused',
    'auto-awaiting-verified-idle': 'Waiting for verified sustained idle threshold',
    'auto-game-exit-cooldown': 'Game recently exited; holding admission during cooldown',
    'auto-non-runner-cpu-pressure': 'External non-CI CPU pressure above threshold; new admission withdrawn',
    'auto-gpu-pressure': 'Read-only GPU utilization above threshold (no GPU hard caps); new admission withdrawn',
    'auto-pressure-exit-cooldown': 'External CPU/GPU pressure recently cleared; holding cooldown',
    'wsl-host-busy-protect': 'Windows parent host is active/busy/on battery; WSL2 admission withdrawn',
    'wsl-host-hint-stale': 'Windows host bridge hint missing, malformed, or stale past TTL; fail-closed',
    'wsl-host-idle-clear': 'Fresh Windows host idle hint verified; WSL2 admission cleared',
    'auto-protect-debounce': 'Activity detected; protection debounce active',
    'auto-battery-protection': 'Running on battery; new admission blocked by policy',
    'auto-low-battery-protection': 'Low battery detected; new admission blocked',
    'auto-session-locked-not-idle': 'Screen lock alone does not prove Idle; awaiting verified idle',
    'auto-session-inactive': 'Session inactive; failing closed without admission',
    'auto-post-resume-reverifying': 'Recently resumed from sleep; re-verifying observation freshness',
    'auto-evidence-stale': 'Workstation evidence is stale; failing closed without admission',
    'auto-evidence-unknown': 'Workstation evidence unknown/unavailable; failing closed',
    'hard-safety-unsafe': 'Hard safety check failed; admission blocked across all modes',
    'hard-safety-unknown': 'Hard safety status unknown; failing closed',
    'zen-enabled': 'Zen override active; new admission withdrawn while active work finishes',
    'manual-force-ci': 'Manual Force CI allows admission (subject to hard safety)',
    'manual-idle': 'Manual Idle mode allows admission',
    'manual-work': 'Manual Work mode withdraws new admission',
    'manual-gaming': 'Manual Gaming mode withdraws new admission',
    'manual-maintenance': 'Manual Maintenance mode withdraws new admission',
    'auto-battery-blocks-force-ci': 'Manual Force CI battery override is disabled; admission paused on battery',
    'admission-advertised-verified': 'Remote GitHub selector advertised and independently verified',
    'admission-withdrawn-verified': 'Remote GitHub selector withdrawn and independently verified',
    'admission-observed': 'Remote GitHub selector observed read-only',
    'admission-observation-unknown': 'Remote GitHub selector state currently unknown',
    'admission-sync-pending': 'Background GitHub selector synchronization in progress',
    'admission-sync-retrying': 'Retrying background GitHub selector synchronization',
    'admission-transport-failed': 'GitHub API transport error; status kept honest',
    'admission-response-superseded': 'Older admission revision superseded by newer intent',
    'admission-readback-mismatch': 'Remote selector readback did not match target intent',
    'supply-daily-budget-exhausted': 'Daily CI supply budget exhausted; new admission withdrawn until next local day',
    'supply-continuous-busy-cooldown': 'Continuous busy limit reached; holding new admission during thermal cooldown',
  },
}

export function explainAutoReason(code: string | null | undefined, locale: UiLocale = 'zh'): string {
  if (!code) return locale === 'en' ? 'No additional reason' : '无附加原因'
  return reasonLabels[locale][code] ?? code
}

export function cloneAutoPolicy(policy: AutoPolicyConfig): AutoPolicyConfig {
  const pp = policy.pressure_policy
  return {
    enhanced_enabled: policy.enhanced_enabled,
    protect_debounce_seconds: policy.protect_debounce_seconds,
    idle_admission_seconds: policy.idle_admission_seconds,
    game_exit_cooldown_seconds: policy.game_exit_cooldown_seconds,
    resume_reverify_seconds: policy.resume_reverify_seconds,
    evidence_stale_after_seconds: policy.evidence_stale_after_seconds,
    battery_policy: { ...policy.battery_policy },
    high_performance_maps_to: policy.high_performance_maps_to,
    app_rules: policy.app_rules.map((rule) => ({ ...rule })),
    pressure_policy: pp
      ? { ...pp }
      : {
          enabled: false,
          non_runner_cpu_protect_percent: 80,
          gpu_protect_percent: null,
          pressure_exit_cooldown_seconds: 30,
        },
    quiet_hours: (policy.quiet_hours ?? []).map((rule) => ({
      ...rule,
      days_of_week: [...rule.days_of_week],
    })),
  }
}

export function validateQuietHoursRule(rule: QuietHoursRule, locale: UiLocale = 'zh'): string | null {
  const id = rule.id.trim()
  if (!id || id.length > 48 || !/^[A-Za-z0-9._-]+$/.test(id)) {
    return locale === 'en'
      ? 'Quiet-hours rule ID must be 1–48 ASCII letters, digits, ., _, or -'
      : '静默时段规则 ID 需为 1–48 位字母、数字、.、_ 或 -'
  }
  const hhmm = /^([01]\d|2[0-3]):([0-5]\d)$/
  if (!hhmm.test(rule.start_hhmm) || !hhmm.test(rule.end_hhmm)) {
    return locale === 'en'
      ? 'Start and end time must use 24-hour HH:MM format (e.g. 22:00)'
      : '起止时间必须为 24 小时制 HH:MM 格式（例如 22:00）'
  }
  if (rule.start_hhmm === rule.end_hhmm) {
    return locale === 'en'
      ? 'Start and end time cannot be identical'
      : '开始时间与结束时间不能相同'
  }
  if (!Number.isInteger(rule.weight_multiplier_percent) || rule.weight_multiplier_percent < 10 || rule.weight_multiplier_percent > 300) {
    return locale === 'en'
      ? 'Weight multiplier must be between 10% and 300%'
      : '权重倍率必须在 10%–300% 之间'
  }
  if (!Number.isInteger(rule.local_utc_offset_minutes) || rule.local_utc_offset_minutes < -720 || rule.local_utc_offset_minutes > 840) {
    return locale === 'en'
      ? 'UTC offset minutes must be between -720 and 840'
      : 'UTC 偏移分钟数必须在 -720 到 840 之间'
  }
  const seenDays = new Set<number>()
  for (const d of rule.days_of_week) {
    if (!Number.isInteger(d) || d < 0 || d > 6 || seenDays.has(d)) {
      return locale === 'en' ? 'Days of week must be unique values in 0..6' : '星期取值需为不重复的 0..6'
    }
    seenDays.add(d)
  }
  return null
}

export function validateAppRule(rule: AppRule, locale: UiLocale = 'zh'): string | null {
  const id = rule.id.trim()
  if (!id || id.length > MAX_RULE_FIELD_LEN || !/^[A-Za-z0-9_-]+$/.test(id)) {
    return reasonLabels[locale]['auto-policy-rule-id-invalid']
  }
  const exe = rule.executable_name.trim()
  if (
    !exe
    || exe.length > MAX_RULE_FIELD_LEN
    || exe.includes('/')
    || exe.includes('\\')
    || exe.includes(':')
    || exe.includes('*')
    || exe.includes('?')
    || exe.includes('..')
    || /[\x00-\x1f\x7f]/.test(exe)
  ) {
    return reasonLabels[locale]['auto-policy-rule-exe-invalid']
  }
  return null
}

function inIntRange(value: number, min: number, max: number): boolean {
  return Number.isInteger(value) && value >= min && value <= max
}

export function validateAutoPolicy(policy: AutoPolicyConfig, locale: UiLocale = 'zh'): string | null {
  if (!inIntRange(policy.protect_debounce_seconds, 0, 60)) {
    return reasonLabels[locale]['auto-policy-debounce-out-of-range']
  }
  if (!inIntRange(policy.idle_admission_seconds, 30, 3600)) {
    return reasonLabels[locale]['auto-policy-idle-threshold-out-of-range']
  }
  if (!inIntRange(policy.game_exit_cooldown_seconds, 0, 600)) {
    return reasonLabels[locale]['auto-policy-cooldown-out-of-range']
  }
  if (!inIntRange(policy.resume_reverify_seconds, 5, 120)) {
    return reasonLabels[locale]['auto-policy-resume-window-out-of-range']
  }
  if (!inIntRange(policy.evidence_stale_after_seconds, 5, 300)) {
    return reasonLabels[locale]['auto-policy-stale-window-out-of-range']
  }
  if (!inIntRange(policy.battery_policy.low_battery_threshold_percent, 5, 95)) {
    return reasonLabels[locale]['auto-policy-low-battery-out-of-range']
  }
  if (policy.app_rules.length > MAX_APP_RULES) {
    return reasonLabels[locale]['auto-policy-too-many-rules']
  }
  const seen = new Set<string>()
  for (const rule of policy.app_rules) {
    const err = validateAppRule(rule, locale)
    if (err) return err
    const key = rule.id.trim().toLowerCase()
    if (seen.has(key)) return reasonLabels[locale]['auto-policy-duplicate-rule-id']
    seen.add(key)
  }
  if (policy.pressure_policy) {
    if (!inIntRange(policy.pressure_policy.non_runner_cpu_protect_percent, 30, 98)) {
      return locale === 'en'
        ? 'Non-Runner CPU pressure threshold must be between 30% and 98%'
        : '外部非 CI CPU 压力保护阈值必须在 30%–98% 之间'
    }
    if (
      policy.pressure_policy.gpu_protect_percent !== null
      && !inIntRange(policy.pressure_policy.gpu_protect_percent, 30, 98)
    ) {
      return locale === 'en'
        ? 'Read-only GPU pressure threshold must be between 30% and 98%'
        : '只读 GPU 压力保护阈值必须在 30%–98% 之间'
    }
    if (!inIntRange(policy.pressure_policy.pressure_exit_cooldown_seconds, 0, 600)) {
      return locale === 'en'
        ? 'Pressure-exit cooldown must be between 0 and 600 seconds'
        : '压力退出冷却时间必须在 0–600 秒之间'
    }
  }
  const qhRules = policy.quiet_hours ?? []
  if (qhRules.length > MAX_QUIET_HOURS_RULES) {
    return locale === 'en'
      ? `At most ${MAX_QUIET_HOURS_RULES} quiet-hours rules are allowed`
      : `最多支持 ${MAX_QUIET_HOURS_RULES} 条静默/错峰时段规则`
  }
  const seenQh = new Set<string>()
  for (const qh of qhRules) {
    const err = validateQuietHoursRule(qh, locale)
    if (err) return err
    const key = qh.id.trim().toLowerCase()
    if (seenQh.has(key)) {
      return locale === 'en' ? 'Duplicate quiet-hours rule ID' : '静默时段规则 ID 重复'
    }
    seenQh.add(key)
  }
  return null
}

export function defaultSimulationInput(snapshot?: Snapshot): AutoPolicySimulationInput {
  return {
    user_mode: snapshot?.user_mode ?? 'auto',
    zen: snapshot?.zen ?? 'disabled',
    hard_safety: 'CLEAR',
    idle_seconds: 360,
    foreground_executable: null,
    running_executables: [],
    steam_app_active: false,
    power_source: 'AC',
    battery_percent: 100,
    session_state: 'UNLOCKED',
    recently_resumed: false,
    evidence_stale: false,
    draft_auto_policy: null,
    simulated_unix_ms: null,
  }
}
