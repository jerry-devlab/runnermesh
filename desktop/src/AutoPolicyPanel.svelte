<script lang="ts">
  import { call } from './bridge'
  import type {
    Action,
    AppMatchScope,
    AppRule,
    AppRuleCategory,
    AutoPolicyConfig,
    AutoPolicySimulationInput,
    AutoPolicySimulationResult,
    HardSafetyState,
    HighPerformanceTarget,
    PowerSourceState,
    QuietHoursRule,
    Runner,
    Snapshot,
    SupplyBudgetConfig,
    WorkstationSessionState,
  } from './bridge'
  import {
    MAX_APP_RULES,
    MAX_QUIET_HOURS_RULES,
    activityLabels,
    admissionSyncLabels,
    appCategoryLabels,
    appScopeLabels,
    cloneAutoPolicy,
    defaultSimulationInput,
    engineModeLabels,
    explainAutoReason,
    highPerfTargetLabels,
    powerLabels,
    resolveUiLocale,
    sessionLabels,
    validateAppRule,
    validateAutoPolicy,
    validateQuietHoursRule,
  } from './autoPolicy'
  import { profileMeta } from './resourcePolicy'

  type Props = {
    snapshot: Snapshot
    records: Runner[]
    connected: boolean
    busy: boolean
    onRun: (action: Action, label: string, reply: 'runners' | 'accepted') => Promise<boolean>
  }

  let { snapshot, records, connected, busy, onRun }: Props = $props()

  const locale = $derived(resolveUiLocale(snapshot.effective_ui_preferences.locale))
  const isEn = $derived(locale === 'en')

  let draft = $state<AutoPolicyConfig | null>(null)
  let dirty = $state(false)
  let validationError = $state('')
  let applyError = $state('')

  let newRuleId = $state('')
  let newRuleExe = $state('')
  let newRuleCategory = $state<AppRuleCategory>('gaming')
  let newRuleScope = $state<AppMatchScope>('foreground-only')
  let newRuleError = $state('')

  let newQhId = $state('')
  let newQhStart = $state('09:00')
  let newQhEnd = $state('18:00')
  let newQhDays = $state('1,2,3,4,5')
  let newQhUtc = $state(true)
  let newQhWeight = $state(50)
  let newQhPreferWork = $state(true)
  let newQhError = $state('')
  let simScheduleTime = $state('')

  let simInput = $state<AutoPolicySimulationInput>(defaultSimulationInput())
  let simRunningExesText = $state('')
  let simUseDraft = $state(true)
  let simBusy = $state(false)
  let simError = $state('')
  let simResult = $state<AutoPolicySimulationResult | null>(null)

  const status = $derived(snapshot.auto_policy_status)
  const history = $derived([...(snapshot.policy_history ?? [])].reverse())
  const syncStatuses = $derived(snapshot.admission_sync_statuses ?? [])

  let budgetDraft = $state<SupplyBudgetConfig>({
    enabled: false,
    daily_ci_minutes_budget: 180,
    max_continuous_busy_minutes: 45,
    cooldown_minutes: 15,
    reset_utc_offset_minutes: -new Date().getTimezoneOffset(),
  })
  let budgetDirty = $state(false)
  let budgetError = $state('')
  const budgetStatus = $derived(snapshot.supply_budget_status)

  $effect(() => {
    const incomingBudget = snapshot.supply_budget
    if (incomingBudget && !budgetDirty) {
      budgetDraft = { ...incomingBudget }
      budgetError = ''
    }
  })

  async function applySupplyBudget() {
    budgetError = ''
    if (!Number.isInteger(budgetDraft.daily_ci_minutes_budget) || budgetDraft.daily_ci_minutes_budget < 0 || budgetDraft.daily_ci_minutes_budget > 1440) {
      budgetError = isEn ? 'Daily CI budget must be an integer 0–1440 minutes.' : '每日 CI 配额需为 0–1440 之间的整数分钟。'
      return
    }
    if (!Number.isInteger(budgetDraft.max_continuous_busy_minutes) || budgetDraft.max_continuous_busy_minutes < 0 || budgetDraft.max_continuous_busy_minutes > 720) {
      budgetError = isEn ? 'Max continuous busy must be an integer 0–720 minutes.' : '最大连续满载时长需为 0–720 之间的整数分钟。'
      return
    }
    if (!Number.isInteger(budgetDraft.cooldown_minutes) || budgetDraft.cooldown_minutes < 1 || budgetDraft.cooldown_minutes > 240) {
      budgetError = isEn ? 'Cooldown duration must be an integer 1–240 minutes.' : '散热冷却时长需为 1–240 之间的整数分钟。'
      return
    }
    if (!Number.isInteger(budgetDraft.reset_utc_offset_minutes) || budgetDraft.reset_utc_offset_minutes < -720 || budgetDraft.reset_utc_offset_minutes > 840) {
      budgetError = isEn ? 'UTC offset must be an integer between -720 and +840 minutes.' : '每日重置时区偏移需为 -720 至 +840 分钟整数。'
      return
    }
    const accepted = await onRun(
      { action: 'set-supply-budget', budget: { ...budgetDraft } },
      isEn ? 'Save Supply Budget' : '保存算力配额与冷却策略',
      'accepted',
    )
    if (accepted) {
      budgetDirty = false
    } else {
      budgetError = isEn ? 'Agent rejected budget update.' : 'Agent 拒绝了本次配额更新。'
    }
  }

  async function resetSupplyBudgetCounters() {
    budgetError = ''
    await onRun(
      { action: 'reset-supply-budget-counters' },
      isEn ? 'Reset Budget Counters' : '重置今日已用配额与冷却',
      'accepted',
    )
  }

  $effect(() => {
    const incoming = snapshot.auto_policy
    if (incoming && !dirty) {
      draft = cloneAutoPolicy(incoming)
      validationError = ''
    }
  })

  function markDirty() {
    dirty = true
    applyError = ''
    validationError = draft ? (validateAutoPolicy(draft, locale) ?? '') : ''
  }

  function updateIntField(
    field:
      | 'protect_debounce_seconds'
      | 'idle_admission_seconds'
      | 'game_exit_cooldown_seconds'
      | 'resume_reverify_seconds'
      | 'evidence_stale_after_seconds',
    raw: string,
  ) {
    if (!draft) return
    const parsed = Number.parseInt(raw, 10)
    draft[field] = Number.isFinite(parsed) ? parsed : -1
    markDirty()
  }

  function updateLowBattery(raw: string) {
    if (!draft) return
    const parsed = Number.parseInt(raw, 10)
    draft.battery_policy.low_battery_threshold_percent = Number.isFinite(parsed) ? parsed : -1
    markDirty()
  }

  function addAppRule() {
    if (!draft) return
    if (draft.app_rules.length >= MAX_APP_RULES) {
      newRuleError = isEn ? `Maximum ${MAX_APP_RULES} rules reached.` : `最多仅支持 ${MAX_APP_RULES} 条应用规则。`
      return
    }
    const candidate: AppRule = {
      id: newRuleId.trim(),
      executable_name: newRuleExe.trim(),
      category: newRuleCategory,
      match_scope: newRuleScope,
      enabled: true,
    }
    const err = validateAppRule(candidate, locale)
    if (err) {
      newRuleError = err
      return
    }
    if (draft.app_rules.some((item) => item.id.trim().toLowerCase() === candidate.id.toLowerCase())) {
      newRuleError = isEn ? 'Duplicate rule ID.' : '已存在相同规则 ID。'
      return
    }
    draft.app_rules = [...draft.app_rules, candidate]
    newRuleId = ''
    newRuleExe = ''
    newRuleError = ''
    markDirty()
  }

  function toggleAppRule(id: string, enabled: boolean) {
    if (!draft) return
    draft.app_rules = draft.app_rules.map((rule) => (rule.id === id ? { ...rule, enabled } : rule))
    markDirty()
  }

  function removeAppRule(id: string) {
    if (!draft) return
    draft.app_rules = draft.app_rules.filter((rule) => rule.id !== id)
    markDirty()
  }

  function addQuietHoursRule() {
    if (!draft) return
    const existing = draft.quiet_hours ?? []
    if (existing.length >= MAX_QUIET_HOURS_RULES) {
      newQhError = isEn ? `Maximum ${MAX_QUIET_HOURS_RULES} quiet-hours rules reached.` : `最多仅支持 ${MAX_QUIET_HOURS_RULES} 条静默时段规则。`
      return
    }
    const days = newQhDays
      .split(/[,\s]+/)
      .map((s) => s.trim())
      .filter(Boolean)
      .map((s) => Number.parseInt(s, 10))
    const candidate: QuietHoursRule = {
      id: newQhId.trim(),
      enabled: true,
      days_of_week: days,
      start_hhmm: newQhStart.trim(),
      end_hhmm: newQhEnd.trim(),
      utc: newQhUtc,
      local_utc_offset_minutes: newQhUtc ? 0 : -new Date().getTimezoneOffset(),
      weight_multiplier_percent: Number(newQhWeight),
      prefer_work_profile: newQhPreferWork,
    }
    const err = validateQuietHoursRule(candidate, locale)
    if (err) {
      newQhError = err
      return
    }
    if (existing.some((r) => r.id.trim().toLowerCase() === candidate.id.toLowerCase())) {
      newQhError = isEn ? 'Duplicate quiet-hours rule ID.' : '静默时段规则 ID 重复。'
      return
    }
    draft.quiet_hours = [...existing, candidate]
    newQhId = ''
    newQhError = ''
    markDirty()
  }

  function toggleQuietHoursRule(id: string, enabled: boolean) {
    if (!draft) return
    draft.quiet_hours = (draft.quiet_hours ?? []).map((rule) => (rule.id === id ? { ...rule, enabled } : rule))
    markDirty()
  }

  function removeQuietHoursRule(id: string) {
    if (!draft) return
    draft.quiet_hours = (draft.quiet_hours ?? []).filter((rule) => rule.id !== id)
    markDirty()
  }

  async function applyAutoPolicy() {
    if (!draft) return
    const err = validateAutoPolicy(draft, locale)
    if (err) {
      validationError = err
      return
    }
    validationError = ''
    applyError = ''
    const payload = cloneAutoPolicy(draft)
    const accepted = await onRun(
      { action: 'set-auto-policy', policy: payload },
      isEn ? 'Apply Auto Policy' : '应用自动策略',
      'accepted',
    )
    if (accepted) {
      dirty = false
    } else {
      // Preserve the user's draft on Agent rejection so edits are never lost.
      applyError = isEn
        ? 'Agent rejected the policy update; your draft has been preserved.'
        : 'Agent 拒绝了本次策略更新，已保留当前草稿供修改。'
    }
  }

  async function resetDefaults() {
    validationError = ''
    applyError = ''
    const accepted = await onRun(
      { action: 'reset-auto-policy' },
      isEn ? 'Reset Auto Policy Defaults' : '恢复自动策略默认设置',
      'accepted',
    )
    if (accepted) dirty = false
  }

  async function runSimulation() {
    if (!connected || simBusy) return
    simBusy = true
    simError = ''
    try {
      const running = simRunningExesText
        .split(/[,\s]+/)
        .map((s) => s.trim())
        .filter(Boolean)
      const draftPayload = simUseDraft && draft && !validateAutoPolicy(draft, locale)
        ? cloneAutoPolicy(draft)
        : null
      const parsedSimMs = simScheduleTime.trim() ? Date.parse(simScheduleTime.trim()) : NaN
      const payload: AutoPolicySimulationInput = {
        ...simInput,
        foreground_executable: simInput.foreground_executable?.trim() || null,
        running_executables: running,
        draft_auto_policy: draftPayload,
        simulated_unix_ms: Number.isFinite(parsedSimMs) && parsedSimMs > 0 ? Math.floor(parsedSimMs) : null,
      }
      simResult = await call({ action: 'simulate-auto-policy', input: payload }, 'auto-policy-simulation')
    } catch (error) {
      simError = error instanceof Error ? error.message : String(error)
    } finally {
      simBusy = false
    }
  }

  function runnerNameForSync(item: { runner_id: number; local_runner_key?: string | null; scope_fingerprint?: string | null }): string {
    if (item.local_runner_key) {
      const exact = records.find((r) => r.local_runner_key === item.local_runner_key)
      if (exact) return exact.expected_runner_name
    }
    if (!item.scope_fingerprint) {
      const matching = records.filter((r) => r.runner_id === item.runner_id)
      if (matching.length === 1) return matching[0].expected_runner_name
    }
    const suffix = item.scope_fingerprint ? ` · ${item.scope_fingerprint.slice(0, 8)}` : ''
    return `Runner #${item.runner_id}${suffix}`
  }

  function formatTimestamp(ms: number): string {
    return new Date(ms).toLocaleTimeString(isEn ? 'en-US' : 'zh-CN', { hour12: false })
  }

  function profileLabel(key?: string | null): string {
    if (!key) return isEn ? 'Unknown' : '未知'
    return profileMeta.find((item) => item.key === key)?.label ?? key
  }
</script>

<div class="split">
  <section class="card" aria-label={isEn ? 'Live Auto Decision' : '当前自动策略决策'}>
    <header class="card-head">
      <h2>{isEn ? 'Live Decision & Truthful State' : '实时决策与真实状态'}</h2>
      {#if status}
        <span class="status" data-state={status.effective_activity}>
          {activityLabels[locale][status.effective_activity]}
        </span>
      {/if}
    </header>
    <div class="detail">
      <dl class="facts">
        <div>
          <dt>{isEn ? 'User Mode / Zen' : '工作模式 / Zen 覆盖'}</dt>
          <dd><strong>{snapshot.user_mode}</strong> · {snapshot.zen === 'enabled' ? (isEn ? 'Zen ON' : 'Zen 开启') : (isEn ? 'Zen OFF' : 'Zen 关闭')}</dd>
        </div>
        <div>
          <dt>{isEn ? 'Auto Engine' : '自动策略引擎'}</dt>
          <dd>{status ? engineModeLabels[locale][status.engine_mode] : '—'}</dd>
        </div>
        <div>
          <dt>{isEn ? 'Power Context' : '电源上下文'}</dt>
          <dd>
            {#if status}
              <span class="status" data-state={status.power_context}>{powerLabels[locale][status.power_context]}</span>
              {#if status.battery_percent !== null} · {status.battery_percent}%{/if}
            {:else}—{/if}
          </dd>
        </div>
        <div>
          <dt>{isEn ? 'Session & Freshness' : '会话与证据新鲜度'}</dt>
          <dd>
            {#if status}
              {sessionLabels[locale][status.session_context]} · {status.evidence_fresh ? (isEn ? 'Fresh' : '新鲜') : (isEn ? 'Stale/Unverified' : '过期/待重验')}
            {:else}—{/if}
          </dd>
        </div>
        <div>
          <dt>{isEn ? 'Desired vs Achieved Admission' : '目标准入 vs 实际达成'}</dt>
          <dd>
            <strong>{snapshot.admission.allow_new_work ? (isEn ? 'ALLOW NEW WORK' : '允许新任务') : (isEn ? 'WITHDRAW / DRAIN' : '撤回准入/排空')}</strong>
            · {snapshot.desired_node_state} / {snapshot.achieved_node_state ?? (isEn ? 'UNVERIFIED' : '未达成/未知')}
          </dd>
        </div>
        <div>
          <dt>{isEn ? 'Target Resource Profile' : '目标资源档位（与准入解耦）'}</dt>
          <dd>
            <strong>{profileLabel(snapshot.active_resource_profile)}</strong>
            · {snapshot.resource_policy?.enabled ? (isEn ? 'Enforcement ON' : '资源控制已开启') : (isEn ? 'Observe Only (default)' : '默认仅观察')}
          </dd>
        </div>
        <div>
          <dt>{isEn ? 'Attributed Pressure & GPU (Read-Only)' : '归因压力与只读 GPU 观测'}</dt>
          <dd>
            {isEn ? 'Non-CI CPU' : '非 CI CPU'}: {status?.non_runner_cpu_percent != null ? `${status.non_runner_cpu_percent}%` : (isEn ? 'Unattributed/N/A' : '未归因/不可用')}
            {' · '}GPU ({isEn ? 'Read-Only' : '仅只读'}): {status?.gpu_utilization_percent != null ? `${status.gpu_utilization_percent}%` : (isEn ? 'Unavailable' : '不可用')}
          </dd>
        </div>
        <div>
          <dt>{isEn ? 'Decision Reason' : '触发原因'}</dt>
          <dd>
            {explainAutoReason(status?.reason_code ?? snapshot.admission.reason_code, locale)}
            {#if status?.reason_code} <code>({status.reason_code})</code>{/if}
          </dd>
        </div>
        {#if status?.matched_rule_id}
          <div>
            <dt>{isEn ? 'Matched App Rule' : '命中应用规则'}</dt>
            <dd><code>{status.matched_rule_id}</code></dd>
          </div>
        {/if}
        {#if status?.debounce_remaining_seconds != null || status?.cooldown_remaining_seconds != null}
          <div>
            <dt>{isEn ? 'Hysteresis Timers' : '防抖 / 冷却倒计时'}</dt>
            <dd>
              {#if status.debounce_remaining_seconds != null}{isEn ? 'Debounce' : '保护防抖'} {status.debounce_remaining_seconds}s{/if}
              {#if status.debounce_remaining_seconds != null && status.cooldown_remaining_seconds != null} · {/if}
              {#if status.cooldown_remaining_seconds != null}{isEn ? 'Cooldown' : '游戏退出冷却'} {status.cooldown_remaining_seconds}s{/if}
            </dd>
          </div>
        {/if}
      </dl>

      {#if syncStatuses.length}
        <h3 class="subsection-title">{isEn ? 'Background GitHub Admission Sync' : '后台 GitHub 准入标签同步状态'}</h3>
        <div class="policy-runner-list">
          {#each syncStatuses as item (`${item.local_runner_key ?? item.scope_fingerprint ?? 'unscoped'}-${item.runner_id}`)}
            <div class="policy-runner-item">
              <div class="policy-runner-head">
                <strong>{runnerNameForSync(item)}</strong>
                <small>rev {item.applied_revision}/{item.desired_revision} · {item.desired_intent}</small>
                <span class="status" data-state={item.sync_state}>{admissionSyncLabels[locale][item.sync_state]}</span>
              </div>
              <small class="muted">
                {isEn ? 'Selector readback' : '标签回读'}: {item.selector_present === null ? (isEn ? 'Unknown' : '未知') : item.selector_present ? 'runnermesh-admit' : (isEn ? 'Withdrawn' : '已撤回')}
                {#if item.reason_code} · {explainAutoReason(item.reason_code, locale)} ({item.reason_code}){/if}
              </small>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  </section>

  <section class="card" aria-label={isEn ? 'Auto Policy Configuration' : '自动策略配置'}>
    <header class="card-head">
      <h2>{isEn ? 'Auto Policy Rules & Hysteresis' : '自动策略开关与防抖参数'}</h2>
      <div class="actions">
        {#if dirty}<small class="muted">{isEn ? 'Unsaved draft' : '有未保存草稿'}</small>{/if}
        <button disabled={!connected || busy} onclick={resetDefaults}>{isEn ? 'Reset Defaults' : '恢复默认'}</button>
        <button class="primary" disabled={!connected || busy || !draft || !!validationError} onclick={applyAutoPolicy}>{isEn ? 'Apply Policy' : '应用策略'}</button>
      </div>
    </header>
    <div class="detail settings">
      {#if draft}
        <label class="check">
          <input
            type="checkbox"
            checked={draft.enhanced_enabled}
            disabled={!connected || busy}
            onchange={(event) => { if (draft) { draft.enhanced_enabled = event.currentTarget.checked; markDirty() } }}
          />
          {isEn
            ? 'Enable v0.3 Enhanced Auto (opt-in; uncheck anytime to revert to legacy Auto Lite)'
            : '启用 v0.3 增强自动策略（主动启用，随时可取消以退回经典 Auto Lite）'}
        </label>
        <p class="muted">
          {isEn
            ? 'Privacy invariant: captures only idle duration, same-user foreground executable basename, Steam RunningAppID, AC/battery, and session lock. Never captures keystrokes, window titles, or document paths.'
            : '隐私边界：仅读取闲置时长、同用户前台进程基名、Steam RunningAppID、电源与锁屏状态；绝不采集键入内容、窗口标题或文档路径。'}
        </p>

        <label>
          {isEn ? 'Protection debounce (0–60 s)' : '快速保护防抖（0–60 秒）'}
          <input type="number" min="0" max="60" value={draft.protect_debounce_seconds} disabled={!connected || busy}
            oninput={(e) => updateIntField('protect_debounce_seconds', e.currentTarget.value)} />
        </label>
        <label>
          {isEn ? 'Verified idle before admitting (30–3600 s)' : '确认持续闲置准入阈值（30–3600 秒）'}
          <input type="number" min="30" max="3600" value={draft.idle_admission_seconds} disabled={!connected || busy}
            oninput={(e) => updateIntField('idle_admission_seconds', e.currentTarget.value)} />
        </label>
        <label>
          {isEn ? 'Game-exit cooldown (0–600 s)' : '游戏退出冷却时长（0–600 秒）'}
          <input type="number" min="0" max="600" value={draft.game_exit_cooldown_seconds} disabled={!connected || busy}
            oninput={(e) => updateIntField('game_exit_cooldown_seconds', e.currentTarget.value)} />
        </label>
        <label>
          {isEn ? 'Sleep/resume re-verify window (5–120 s)' : '睡眠唤醒后重验窗口（5–120 秒）'}
          <input type="number" min="5" max="120" value={draft.resume_reverify_seconds} disabled={!connected || busy}
            oninput={(e) => updateIntField('resume_reverify_seconds', e.currentTarget.value)} />
        </label>
        <label>
          {isEn ? 'Evidence stale timeout (5–300 s)' : '证据陈旧判定阈值（5–300 秒）'}
          <input type="number" min="5" max="300" value={draft.evidence_stale_after_seconds} disabled={!connected || busy}
            oninput={(e) => updateIntField('evidence_stale_after_seconds', e.currentTarget.value)} />
        </label>
        <label>
          {isEn ? 'High-Performance rule profile' : '高性能应用映射资源档位'}
          <select value={draft.high_performance_maps_to} disabled={!connected || busy}
            onchange={(e) => { if (draft) { draft.high_performance_maps_to = e.currentTarget.value as HighPerformanceTarget; markDirty() } }}>
            <option value="gaming">{highPerfTargetLabels[locale].gaming}</option>
            <option value="work">{highPerfTargetLabels[locale].work}</option>
          </select>
        </label>

        <h3 class="subsection-title">{isEn ? 'AC / Battery Protection' : 'AC / 电池保护边界'}</h3>
        <label class="check">
          <input type="checkbox" checked={draft.battery_policy.block_admission_on_battery} disabled={!connected || busy}
            onchange={(e) => { if (draft) { draft.battery_policy.block_admission_on_battery = e.currentTarget.checked; markDirty() } }} />
          {isEn ? 'Block new admission while on battery' : '电池供电期间阻止新任务准入'}
        </label>
        <label class="check">
          <input type="checkbox" checked={draft.battery_policy.throttle_active_work_on_battery} disabled={!connected || busy}
            onchange={(e) => { if (draft) { draft.battery_policy.throttle_active_work_on_battery = e.currentTarget.checked; markDirty() } }} />
          {isEn ? 'Apply Battery resource profile to active work (when Resource Control is enabled)' : '电池供电时对活跃任务应用 Battery 资源档位（需在资源策略页开启总开关）'}
        </label>
        <label class="check">
          <input type="checkbox" checked={draft.battery_policy.allow_manual_force_ci_override} disabled={!connected || busy}
            onchange={(e) => { if (draft) { draft.battery_policy.allow_manual_force_ci_override = e.currentTarget.checked; markDirty() } }} />
          {isEn ? 'Allow manual Force CI to override battery block (Hard Safety still cannot be bypassed)' : '允许手动 Force CI 覆盖普通电池阻断（仍不可绕过硬安全）'}
        </label>
        <label>
          {isEn ? 'Low-battery threshold (5–95 %)' : '低电量保护阈值（5–95%）'}
          <input type="number" min="5" max="95" value={draft.battery_policy.low_battery_threshold_percent} disabled={!connected || busy}
            oninput={(e) => updateLowBattery(e.currentTarget.value)} />
        </label>

        {#if draft.pressure_policy}
          <h3 class="subsection-title">{isEn ? 'P1 Attribution-Aware Pressure & Read-Only GPU (Opt-In)' : 'P1 归因感知压力与只读 GPU 保护（可选）'}</h3>
          <label class="check">
            <input type="checkbox" checked={draft.pressure_policy.enabled} disabled={!connected || busy}
              onchange={(e) => { if (draft?.pressure_policy) { draft.pressure_policy.enabled = e.currentTarget.checked; markDirty() } }} />
            {isEn
              ? 'Protect against external non-CI CPU & optional read-only GPU load (own CI jobs subtracted; zero GPU hard caps)'
              : '启用外部非 CI CPU 与可选只读 GPU 压力保护（自动剔除自身 CI 占用，绝不施加 GPU 硬限额）'}
          </label>
          <label>
            {isEn ? 'External non-CI CPU threshold (30–98 %)' : '外部非 CI CPU 触发阈值（30–98%）'}
            <input type="number" min="30" max="98" value={draft.pressure_policy.non_runner_cpu_protect_percent} disabled={!connected || busy || !draft.pressure_policy.enabled}
              oninput={(e) => { if (draft?.pressure_policy) { const p = Number.parseInt(e.currentTarget.value, 10); draft.pressure_policy.non_runner_cpu_protect_percent = Number.isFinite(p) ? p : -1; markDirty() } }} />
          </label>
          <label>
            {isEn ? 'Read-only GPU threshold (30–98 %, empty = off)' : '只读 GPU 触发阈值（30–98%，留空关闭）'}
            <input type="number" min="30" max="98" placeholder={isEn ? 'Disabled' : '关闭'} value={draft.pressure_policy.gpu_protect_percent ?? ''} disabled={!connected || busy || !draft.pressure_policy.enabled}
              oninput={(e) => { if (draft?.pressure_policy) { const raw = e.currentTarget.value.trim(); if (!raw) { draft.pressure_policy.gpu_protect_percent = null } else { const p = Number.parseInt(raw, 10); draft.pressure_policy.gpu_protect_percent = Number.isFinite(p) ? p : -1 } markDirty() } }} />
          </label>
        {/if}

        {#if validationError}<p class="notice" role="alert">{validationError}</p>{/if}
        {#if applyError}<p class="notice" role="alert">{applyError}</p>{/if}
      {:else}
        <p class="muted">{isEn ? 'Waiting for Agent Auto Policy configuration…' : '等待 Agent 返回自动策略配置…'}</p>
      {/if}
    </div>
  </section>
</div>

<div class="split policy-section">
  <section class="card" aria-label={isEn ? 'Custom Non-Steam App Rules' : '自定义非 Steam 应用规则'}>
    <header class="card-head">
      <h2>{isEn ? 'Custom Non-Steam App Rules' : '自定义非 Steam 应用匹配规则'}</h2>
      <small>{draft?.app_rules.length ?? 0} / {MAX_APP_RULES}</small>
    </header>
    <div class="detail settings">
      <p class="muted">
        {isEn
          ? 'Exact same-user executable basenames only (e.g. blender.exe). Gaming is never guessed from CPU/GPU utilization.'
          : '仅精确匹配同用户进程可执行文件基名（例如 blender.exe），绝不通过 CPU/GPU 高占用猜测游戏。'}
      </p>
      {#if draft}
        <div class="sim-grid">
          <input type="text" aria-label={isEn ? 'Rule ID' : '规则 ID'} placeholder={isEn ? 'Rule ID (e.g. blender)' : '规则 ID（如 blender）'} bind:value={newRuleId} disabled={!connected || busy} />
          <input type="text" aria-label={isEn ? 'Executable basename' : '进程文件名'} placeholder={isEn ? 'Executable (e.g. blender.exe)' : '可执行文件名（如 blender.exe）'} bind:value={newRuleExe} disabled={!connected || busy} />
          <select aria-label={isEn ? 'Category' : '类别'} bind:value={newRuleCategory} disabled={!connected || busy}>
            <option value="gaming">{appCategoryLabels[locale].gaming}</option>
            <option value="productive">{appCategoryLabels[locale].productive}</option>
            <option value="high-performance">{appCategoryLabels[locale]['high-performance']}</option>
          </select>
          <select aria-label={isEn ? 'Match scope' : '匹配范围'} bind:value={newRuleScope} disabled={!connected || busy}>
            <option value="foreground-only">{appScopeLabels[locale]['foreground-only']}</option>
            <option value="any-running">{appScopeLabels[locale]['any-running']}</option>
          </select>
          <button disabled={!connected || busy || !newRuleId.trim() || !newRuleExe.trim()} onclick={addAppRule}>
            {isEn ? 'Add Rule' : '添加规则'}
          </button>
        </div>
        {#if newRuleError}<p class="notice" role="alert">{newRuleError}</p>{/if}

        {#if draft.app_rules.length}
          <div class="policy-runner-list">
            {#each draft.app_rules as rule (rule.id)}
              <div class="policy-runner-item rule-row">
                <label class="check">
                  <input type="checkbox" checked={rule.enabled} disabled={!connected || busy}
                    onchange={(e) => toggleAppRule(rule.id, e.currentTarget.checked)} />
                  <strong>{rule.id}</strong>
                  <code>{rule.executable_name}</code>
                </label>
                <small class="muted">{appCategoryLabels[locale][rule.category]} · {appScopeLabels[locale][rule.match_scope]}</small>
                <button disabled={!connected || busy} onclick={() => removeAppRule(rule.id)}>{isEn ? 'Remove' : '删除'}</button>
              </div>
            {/each}
          </div>
        {:else}
          <p class="muted">{isEn ? 'No custom non-Steam rules configured yet.' : '尚未添加自定义非 Steam 应用规则。'}</p>
        {/if}

        <h3 class="subsection-title">{isEn ? 'Quiet Hours / Off-Peak Schedule Weights (v0.7)' : '静默 / 错峰时段权重（v0.7）'} ({draft.quiet_hours?.length ?? 0} / {MAX_QUIET_HOURS_RULES})</h3>
        <p class="muted">
          {isEn
            ? 'Optional schedule windows (days 0=Sun..6=Sat, 24h HH:MM, overnight wrap supported). Preserves HardSafety > Zen > Manual > Auto.'
            : '可选静默/错峰窗口（星期 0=周日..6=周六，24 小时 HH:MM，支持跨夜）。始终遵循 硬安全 > Zen > 手动 > 自动 优先级。'}
        </p>
        <div class="sim-grid">
          <input type="text" placeholder={isEn ? 'Rule ID (e.g. workday-quiet)' : '规则 ID（如 workday-quiet）'} bind:value={newQhId} disabled={!connected || busy} />
          <input type="text" placeholder={isEn ? 'Days (e.g. 1,2,3,4,5 or empty=daily)' : '星期（如 1,2,3,4,5，留空=每天）'} bind:value={newQhDays} disabled={!connected || busy} />
          <input type="text" placeholder="09:00" bind:value={newQhStart} disabled={!connected || busy} />
          <input type="text" placeholder="18:00" bind:value={newQhEnd} disabled={!connected || busy} />
          <input type="number" min="10" max="300" bind:value={newQhWeight} disabled={!connected || busy} title={isEn ? 'Weight multiplier % (10–300)' : '权重倍率 %（10–300）'} />
          <label class="check"><input type="checkbox" bind:checked={newQhUtc} disabled={!connected || busy} />UTC</label>
          <label class="check"><input type="checkbox" bind:checked={newQhPreferWork} disabled={!connected || busy} />{isEn ? 'Work profile' : '偏工作档位'}</label>
          <button disabled={!connected || busy || !newQhId.trim()} onclick={addQuietHoursRule}>{isEn ? 'Add Window' : '添加时段'}</button>
        </div>
        {#if newQhError}<p class="notice" role="alert">{newQhError}</p>{/if}
        {#if draft.quiet_hours?.length}
          <div class="policy-runner-list">
            {#each draft.quiet_hours as qh (qh.id)}
              <div class="policy-runner-item rule-row">
                <label class="check">
                  <input type="checkbox" checked={qh.enabled} disabled={!connected || busy}
                    onchange={(e) => toggleQuietHoursRule(qh.id, e.currentTarget.checked)} />
                  <strong>{qh.id}</strong>
                  <code>{qh.start_hhmm}-{qh.end_hhmm} ({qh.utc ? 'UTC' : `UTC${qh.local_utc_offset_minutes >= 0 ? '+' : ''}${(qh.local_utc_offset_minutes / 60).toFixed(1)}`})</code>
                </label>
                <small class="muted">
                  {qh.days_of_week.length ? `d=[${qh.days_of_week.join(',')}]` : (isEn ? 'daily' : '每天')}
                  · {qh.weight_multiplier_percent}%
                  {#if qh.prefer_work_profile} · {isEn ? 'Work profile' : '工作档位'}{/if}
                </small>
                <button disabled={!connected || busy} onclick={() => removeQuietHoursRule(qh.id)}>{isEn ? 'Remove' : '删除'}</button>
              </div>
            {/each}
          </div>
        {:else}
          <p class="muted">{isEn ? 'No quiet-hours windows configured (default disabled).' : '尚未配置静默/错峰时段（默认关闭）。'}</p>
        {/if}
      {/if}
    </div>
  </section>

  <section class="card" aria-label={isEn ? 'Local Policy Dry-Run Simulator' : '本地策略 Dry-Run 模拟'}>
    <header class="card-head">
      <h2>{isEn ? 'Local Dry-Run Preview (Zero Side Effects)' : '本地模拟 / Dry-Run 预览（零真实写入）'}</h2>
      <button class="primary" disabled={!connected || simBusy} onclick={runSimulation}>
        {simBusy ? (isEn ? 'Simulating…' : '模拟中…') : (isEn ? 'Run Dry-Run' : '执行模拟')}
      </button>
    </header>
    <div class="detail settings">
      <div class="sim-grid">
        <label>
          {isEn ? 'Mode' : '工作模式'}
          <select bind:value={simInput.user_mode}>
            <option value="auto">auto</option>
            <option value="work">work</option>
            <option value="gaming">gaming</option>
            <option value="idle">idle</option>
            <option value="maintenance">maintenance</option>
            <option value="force-ci">force-ci</option>
          </select>
        </label>
        <label>
          {isEn ? 'Zen' : 'Zen'}
          <select bind:value={simInput.zen}>
            <option value="disabled">disabled</option>
            <option value="enabled">enabled</option>
          </select>
        </label>
        <label>
          {isEn ? 'Hard Safety' : '硬安全'}
          <select bind:value={simInput.hard_safety}>
            <option value="CLEAR">CLEAR</option>
            <option value="UNSAFE">UNSAFE</option>
            <option value="UNKNOWN">UNKNOWN</option>
          </select>
        </label>
        <label>
          {isEn ? 'Power' : '电源'}
          <select bind:value={simInput.power_source}>
            <option value="AC">AC</option>
            <option value="BATTERY">BATTERY</option>
            <option value="UNKNOWN">UNKNOWN</option>
          </select>
        </label>
        <label>
          {isEn ? 'Battery %' : '电量 %'}
          <input type="number" min="0" max="100" value={simInput.battery_percent ?? ''}
            oninput={(e) => { const v = Number.parseInt(e.currentTarget.value, 10); simInput.battery_percent = Number.isFinite(v) ? v : null }} />
        </label>
        <label>
          {isEn ? 'Session' : '会话状态'}
          <select bind:value={simInput.session_state}>
            <option value="UNLOCKED">UNLOCKED</option>
            <option value="LOCKED">LOCKED</option>
            <option value="INACTIVE">INACTIVE</option>
            <option value="UNKNOWN">UNKNOWN</option>
          </select>
        </label>
        <label>
          {isEn ? 'Idle seconds' : '闲置秒数'}
          <input type="number" min="0" value={simInput.idle_seconds ?? ''}
            oninput={(e) => { const v = Number.parseInt(e.currentTarget.value, 10); simInput.idle_seconds = Number.isFinite(v) ? v : null }} />
        </label>
        <label>
          {isEn ? 'Foreground exe' : '前台进程名'}
          <input type="text" placeholder="blender.exe" value={simInput.foreground_executable ?? ''}
            oninput={(e) => { simInput.foreground_executable = e.currentTarget.value || null }} />
        </label>
      </div>
      <label>
        {isEn ? 'Running exes (comma-separated)' : '运行中进程基名（逗号分隔）'}
        <input type="text" placeholder="blender.exe, code.exe" bind:value={simRunningExesText} />
      </label>
      <label>
        {isEn ? 'Optional ISO timestamp for Quiet Hours preview (e.g. 2026-12-28T10:00:00Z)' : '可选静默时段预览时间（ISO 格式，如 2026-12-28T10:00:00Z）'}
        <input type="text" placeholder="2026-12-28T10:00:00Z" bind:value={simScheduleTime} />
      </label>
      <div class="actions">
        <label class="check"><input type="checkbox" checked={simInput.steam_app_active === true} onchange={(e) => { simInput.steam_app_active = e.currentTarget.checked }} />{isEn ? 'Steam game active' : 'Steam 游戏运行中'}</label>
        <label class="check"><input type="checkbox" bind:checked={simInput.recently_resumed} />{isEn ? 'Recently resumed' : '刚从睡眠唤醒'}</label>
        <label class="check"><input type="checkbox" bind:checked={simInput.evidence_stale} />{isEn ? 'Evidence stale' : '证据已过期'}</label>
        <label class="check"><input type="checkbox" bind:checked={simUseDraft} />{isEn ? 'Preview unsaved draft' : '使用当前未保存草稿'}</label>
      </div>

      {#if simError}<p class="notice" role="alert">{simError}</p>{/if}
      {#if simResult}
        <dl class="facts">
          <div>
            <dt>{isEn ? 'Mode' : '模拟标记'}</dt>
            <dd><span class="status" data-state="SUPPORTED">{simResult.dry_run ? 'DRY-RUN ONLY' : 'LIVE'}</span></dd>
          </div>
          <div>
            <dt>{isEn ? 'Predicted Admission' : '预计接单准入'}</dt>
            <dd><strong>{simResult.admission.allow_new_work ? (isEn ? 'ALLOW' : '允许接单') : (isEn ? 'WITHDRAW' : '撤回/排空')}</strong> ({simResult.admission.desired_node_state})</dd>
          </div>
          <div>
            <dt>{isEn ? 'Predicted Activity & Profile' : '预计活动场景 / 资源档位'}</dt>
            <dd>{activityLabels[locale][simResult.status.effective_activity]} · {profileLabel(simResult.active_resource_profile)}</dd>
          </div>
          <div>
            <dt>{isEn ? 'Reason' : '决策原因'}</dt>
            <dd>{explainAutoReason(simResult.admission.reason_code, locale)} <code>({simResult.admission.reason_code})</code></dd>
          </div>
          {#if simResult.status.active_quiet_hours_rule_id}
            <div>
              <dt>{isEn ? 'Matched Quiet Hours' : '命中静默/错峰时段'}</dt>
              <dd><code>{simResult.status.active_quiet_hours_rule_id}</code> ({simResult.status.quiet_hours_weight_multiplier_percent ?? 100}%)</dd>
            </div>
          {/if}
        </dl>
      {/if}
    </div>
  </section>
</div>

<section class="card policy-section" aria-label={isEn ? 'Supply Budget and Thermal Cooldown' : '每日算力配额与散热冷却'}>
  <header class="card-head">
    <h2>{isEn ? 'Supply Budget & Thermal Cooldown (v1.1)' : '本机每日算力配额与连续满载散热冷却（v1.1）'}</h2>
    <span class="status" data-state={budgetStatus?.protecting ? 'DEGRADED' : budgetStatus?.enabled ? 'SUPPORTED' : 'UNKNOWN'}>
      {budgetStatus?.state ?? 'DISABLED'}
    </span>
  </header>
  <p class="hint">
    {isEn
      ? 'Prevents personal laptops from running CI non-stop during PR floods. Withdraws runnermesh-admit non-destructively (never kills active Workers); ForceCI overrides budget manually.'
      : '防止连续 PR 洪峰让笔记本全天满载耗电发热。触发后仅优雅撤回 runnermesh-admit（绝不强杀活跃 Worker），手动 ForceCI 可临时覆盖。'}
  </p>
  {#if budgetStatus}
    <dl class="facts">
      <div>
        <dt>{isEn ? 'Daily Used / Cap' : '今日已用 / 配额'}</dt>
        <dd>{Math.floor(budgetStatus.daily_used_secs / 60)}m / {Math.floor(budgetStatus.daily_budget_secs / 60)}m</dd>
      </div>
      <div>
        <dt>{isEn ? 'Continuous Busy / Cap' : '连续满载 / 阈值'}</dt>
        <dd>{Math.floor(budgetStatus.continuous_busy_secs / 60)}m / {Math.floor(budgetStatus.max_continuous_busy_secs / 60)}m</dd>
      </div>
      <div>
        <dt>{isEn ? 'Cooldown Remaining' : '剩余冷却时间'}</dt>
        <dd>{budgetStatus.cooldown_remaining_secs}s</dd>
      </div>
    </dl>
  {/if}
  <div class="form">
    <label class="check">
      <input
        type="checkbox"
        disabled={!connected || busy}
        bind:checked={budgetDraft.enabled}
        onchange={() => { budgetDirty = true }}
      />
      {isEn ? 'Enable daily CI budget & continuous busy thermal cooldown' : '启用每日 CI 配额与连续满载冷却保护'}
    </label>
    <div class="split">
      <label>
        {isEn ? 'Daily CI budget (min, 0=unlimited)' : '每日 CI 总时长上限（分钟，0=不限）'}
        <input
          type="number"
          min="0"
          max="1440"
          step="1"
          disabled={!connected || busy}
          bind:value={budgetDraft.daily_ci_minutes_budget}
          oninput={() => { budgetDirty = true }}
        />
      </label>
      <label>
        {isEn ? 'Max continuous busy (min, 0=off)' : '最大连续满载时长（分钟，0=关闭）'}
        <input
          type="number"
          min="0"
          max="720"
          step="1"
          disabled={!connected || busy}
          bind:value={budgetDraft.max_continuous_busy_minutes}
          oninput={() => { budgetDirty = true }}
        />
      </label>
      <label>
        {isEn ? 'Cooldown duration (min, 1–240)' : '冷却休息时长（分钟，1–240）'}
        <input
          type="number"
          min="1"
          max="240"
          step="1"
          disabled={!connected || busy}
          bind:value={budgetDraft.cooldown_minutes}
          oninput={() => { budgetDirty = true }}
        />
      </label>
      <label>
        {isEn ? 'Daily reset UTC offset (min, e.g. 480 for UTC+8)' : '每日重置时区偏移（分钟，如 UTC+8 填 480）'}
        <input
          type="number"
          min="-720"
          max="840"
          step="1"
          disabled={!connected || busy}
          bind:value={budgetDraft.reset_utc_offset_minutes}
          oninput={() => { budgetDirty = true }}
        />
      </label>
    </div>
    {#if budgetError}<p class="notice" role="alert">{budgetError}</p>{/if}
    <div class="actions">
      <button type="button" disabled={!connected || busy} onclick={applySupplyBudget}>
        {isEn ? 'Save Budget Policy' : '保存配额策略'}
      </button>
      <button type="button" class="secondary" disabled={!connected || busy} onclick={resetSupplyBudgetCounters}>
        {isEn ? 'Reset Counters' : '重置今日计数与冷却'}
      </button>
    </div>
  </div>
</section>

<section class="card policy-section" aria-label={isEn ? 'Redacted Policy Transition History' : '脱敏策略变更记录'}>
  <header class="card-head">
    <h2>{isEn ? 'Bounded Redacted Policy History' : '有限脱敏策略切换记录（最多保留 100 条）'}</h2>
    <small>{history.length} / 100</small>
  </header>
  {#if history.length}
    {#each history as item, idx (`${item.timestamp_unix_ms}-${idx}`)}
      <div class="history">
        <time>{formatTimestamp(item.timestamp_unix_ms)}</time>
        <span>
          <strong>
            {item.user_mode} ({item.engine_mode}) · {activityLabels[locale][item.effective_activity]} · {powerLabels[locale][item.power_context]}
          </strong>
          <small>
            {item.allow_new_work ? (isEn ? 'ADMIT' : '允许接单') : (isEn ? 'WITHDRAW' : '撤回准入')} ({item.desired_node_state})
            · {isEn ? 'Profile' : '档位'}: {profileLabel(item.active_resource_profile)}
            · {explainAutoReason(item.reason_code, locale)} ({item.reason_code})
          </small>
        </span>
      </div>
    {/each}
  {:else}
    <p class="empty">{isEn ? 'No policy transitions recorded yet in this Agent session.' : '本轮 Agent 运行期间暂无策略切换记录。'}</p>
  {/if}
</section>
