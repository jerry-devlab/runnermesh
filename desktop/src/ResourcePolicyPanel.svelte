<script lang="ts">
  import type {
    Action,
    ResourcePolicyConfig,
    ResourcePolicyProfileKey,
    ResourcePriorityClass,
    Runner,
    Snapshot,
  } from './bridge'
  import {
    canConfigureCpuCap,
    canConfigureEcoQos,
    canConfigurePriority,
    capabilityLabels,
    cloneResourcePolicy,
    enforcementStateLabels,
    explainResourceReason,
    formatCpuCap,
    priorityLabels,
    profileMeta,
    validateResourcePolicy,
  } from './resourcePolicy'

  type Props = {
    snapshot: Snapshot
    records: Runner[]
    connected: boolean
    busy: boolean
    onRun: (action: Action, label: string, reply: 'runners' | 'accepted') => Promise<boolean>
  }

  const presetCpuCaps = [15, 20, 25, 30, 40, 50, 60, 75, 85] as const

  let { snapshot, records, connected, busy, onRun }: Props = $props()

  let selectedProfile = $state<ResourcePolicyProfileKey>('work')
  let draft = $state<ResourcePolicyConfig | null>(null)
  let dirty = $state(false)
  let validationError = $state('')

  const capabilities = $derived(snapshot.resource_capabilities)
  const cpuSupported = $derived(canConfigureCpuCap(capabilities))
  const prioritySupported = $derived(canConfigurePriority(capabilities))
  const ecoQosSupported = $derived(canConfigureEcoQos(capabilities))
  const runnerControls = $derived(snapshot.runner_resource_controls ?? [])

  $effect(() => {
    const incoming = snapshot.resource_policy
    if (incoming && !dirty) {
      draft = cloneResourcePolicy(incoming)
      validationError = ''
    }
  })

  const activeMeta = $derived(profileMeta.find((item) => item.key === selectedProfile) ?? profileMeta[2])
  const currentModePolicy = $derived(draft ? draft[activeMeta.field] : null)

  function runnerName(key: string): string {
    return records.find((item) => item.local_runner_key === key)?.expected_runner_name ?? key
  }

  function fmtBytes(bytes: number | null): string {
    if (bytes === null) return '未知'
    return `${(bytes / 1048576).toFixed(1)} MiB`
  }

  function markDirty() {
    dirty = true
    validationError = draft ? (validateResourcePolicy(draft) ?? '') : ''
  }

  function toggleEnabled(next: boolean) {
    if (!draft) return
    draft.enabled = next
    markDirty()
  }

  function setCpuCap(raw: string) {
    if (!draft) return
    const target = draft[activeMeta.field]
    if (raw === '' || raw === 'unlimited') {
      target.cpu_max_percent = null
    } else {
      const parsed = Number.parseInt(raw, 10)
      target.cpu_max_percent = Number.isFinite(parsed) ? parsed : null
    }
    markDirty()
  }

  function setPriority(value: string) {
    if (!draft) return
    draft[activeMeta.field].priority_class = value as ResourcePriorityClass
    markDirty()
  }

  function setEcoQos(enabled: boolean) {
    if (!draft) return
    draft[activeMeta.field].eco_qos = enabled
    markDirty()
  }

  function setSoftMemoryBudget(raw: string) {
    if (!draft) return
    const trimmed = raw.trim()
    if (!trimmed) {
      draft[activeMeta.field].memory_soft_budget_mib = null
    } else {
      const parsed = Number.parseInt(trimmed, 10)
      draft[activeMeta.field].memory_soft_budget_mib = Number.isFinite(parsed) ? parsed : null
    }
    markDirty()
  }

  async function applyPolicy() {
    if (!draft) return
    const err = validateResourcePolicy(draft)
    if (err) {
      validationError = err
      return
    }
    validationError = ''
    const payload = cloneResourcePolicy(draft)
    const accepted = await onRun({ action: 'set-resource-policy', policy: payload }, '应用 Windows 资源策略', 'accepted')
    if (accepted) dirty = false
  }

  async function resetDefaults() {
    validationError = ''
    const accepted = await onRun({ action: 'reset-resource-policy' }, '恢复默认资源策略', 'accepted')
    if (accepted) dirty = false
  }

  async function reverify() {
    await onRun({ action: 'reverify-resource-control' }, '重新核验资源控制状态', 'accepted')
  }
</script>

<div class="split policy-section">
  <section class="card" aria-label="Windows 资源控制能力">
    <header class="card-head">
      <h2>Windows 原生资源控制能力</h2>
      <div class="actions">
        <button disabled={!connected || busy} onclick={reverify}>重新核验</button>
        <button disabled={!connected || busy} onclick={resetDefaults}>恢复默认策略</button>
      </div>
    </header>
    <div class="detail settings">
      {#if draft}
        <label class="check">
          <input
            type="checkbox"
            checked={draft.enabled}
            disabled={!connected || busy || (!cpuSupported && !prioritySupported && !ecoQosSupported)}
            onchange={(event) => toggleEnabled(event.currentTarget.checked)}
          />
          启用内核级资源限额（Job Object + EcoQoS，仅作用于本用户态受管 Worker）
        </label>
      {/if}
      <details class="ds-protocol-note">
        <summary>[ ? 资源限额与接单准入解耦契约 ]</summary>
        <div>
          资源限额仅约束活跃构建的 CPU 占比与调度优先级；不会自动放开 <code>runnermesh-admit</code>，也绝不启用硬内存 OOM 强杀。
        </div>
      </details>
      {#if capabilities}
        <dl class="facts">
          <div>
            <dt>当前解析档位</dt>
            <dd>
              <strong>{profileMeta.find((p) => p.key === snapshot.active_resource_profile)?.label ?? snapshot.active_resource_profile ?? '未知'}</strong>
              {#if snapshot.active_resource_reason_code}
                · {explainResourceReason(snapshot.active_resource_reason_code)}
              {/if}
            </dd>
          </div>
          <div>
            <dt>宿主平台与内核</dt>
            <dd>{capabilities.platform_is_windows ? `Windows Build ${capabilities.windows_build} · ${capabilities.logical_cpu_count} 逻辑核心` : '非 Windows 宿主'}</dd>
          </div>
          <div>
            <dt>权限模型</dt>
            <dd>{capabilities.requires_elevation ? '需要提权' : '普通标准用户会话（无需管理员提权）'}</dd>
          </div>
          <div>
            <dt>Job Object CPU 限额</dt>
            <dd><span class="status" data-state={capabilities.job_object_cpu_rate}>{capabilityLabels[capabilities.job_object_cpu_rate]}</span></dd>
          </div>
          <div>
            <dt>嵌套 Job Object</dt>
            <dd><span class="status" data-state={capabilities.nested_job_objects}>{capabilityLabels[capabilities.nested_job_objects]}</span></dd>
          </div>
          <div>
            <dt>进程优先级 / EcoQoS</dt>
            <dd>
              <span class="status" data-state={capabilities.process_priority}>{capabilityLabels[capabilities.process_priority]}</span>
              /
              <span class="status" data-state={capabilities.eco_qos}>{capabilityLabels[capabilities.eco_qos]}</span>
            </dd>
          </div>
          <div>
            <dt>内存监测与限制方式</dt>
            <dd>
              监测：<span class="status" data-state={capabilities.memory_monitoring}>{capabilityLabels[capabilities.memory_monitoring]}</span>
              · 限制：仅工作集软预算提醒（常规 Runner 禁用硬内存限额，防止活跃构建 OOM 异常退出）
            </dd>
          </div>
        </dl>
      {:else}
        <p class="muted">等待 Agent 上报 Windows 资源控制能力探测结果。</p>
      {/if}
    </div>
  </section>

  <section class="card" aria-label="各模式资源配置">
    <header class="card-head">
      <h2>各模式资源配置</h2>
      <div class="actions">
        {#if dirty}<small class="muted">有未应用更改</small>{/if}
        <button class="primary" disabled={!connected || busy || !draft || !!validationError} onclick={applyPolicy}>应用配置</button>
      </div>
    </header>
    <div class="detail settings">
      <div class="segments" role="group" aria-label="选择要编辑的模式档位">
        {#each profileMeta as item (item.key)}
          <button aria-pressed={selectedProfile === item.key} onclick={() => { selectedProfile = item.key }}>{item.label}</button>
        {/each}
      </div>
      <p class="muted">{activeMeta.hint}</p>

      {#if draft && currentModePolicy}
        <label>
          CPU 硬限额（Job Object）
          {#if cpuSupported}
            {@const currentCap = currentModePolicy.cpu_max_percent}
            {@const selectCap = currentCap === null || currentCap >= 100 ? 'unlimited' : String(currentCap)}
            <select
              aria-label="CPU 限额百分比"
              value={selectCap}
              disabled={!connected || busy}
              onchange={(event) => setCpuCap(event.currentTarget.value)}
            >
              <option value="unlimited">不限制</option>
              {#if currentCap !== null && currentCap >= 5 && currentCap < 100 && !presetCpuCaps.includes(currentCap as (typeof presetCpuCaps)[number])}
                <option value={String(currentCap)}>{currentCap}%（自定义）</option>
              {/if}
              {#each presetCpuCaps as pct}
                <option value={String(pct)}>{pct}%</option>
              {/each}
            </select>
          {:else}
            <small>当前宿主不支持 Job Object CPU 限额</small>
          {/if}
        </label>

        <label>
          进程优先级
          {#if prioritySupported}
            <select
              aria-label="进程优先级"
              value={currentModePolicy.priority_class}
              disabled={!connected || busy}
              onchange={(event) => setPriority(event.currentTarget.value)}
            >
              <option value="normal">{priorityLabels.normal}</option>
              <option value="below-normal">{priorityLabels['below-normal']}</option>
              <option value="idle">{priorityLabels.idle}</option>
            </select>
          {:else}
            <small>当前宿主不支持进程优先级调整</small>
          {/if}
        </label>

        <label class="check">
          <input
            type="checkbox"
            checked={currentModePolicy.eco_qos}
            disabled={!connected || busy || !ecoQosSupported}
            onchange={(event) => setEcoQos(event.currentTarget.checked)}
          />
          启用 EcoQoS 效率模式
          <small>{ecoQosSupported ? '将后台构建线程引导至能效核心/低频运行' : '当前平台不支持 EcoQoS，已禁用'}</small>
        </label>

        <label>
          内存软预算提醒（MiB，留空为不设阈值）
          <input
            type="number"
            min="64"
            step="64"
            placeholder="例如 4096"
            value={currentModePolicy.memory_soft_budget_mib ?? ''}
            disabled={!connected || busy || capabilities?.memory_monitoring !== 'SUPPORTED'}
            oninput={(event) => setSoftMemoryBudget(event.currentTarget.value)}
          />
        </label>
        <small class="muted">仅用于工作集监测与超限状态反馈，绝不强杀活跃 CI 构建。</small>

        {#if validationError}
          <p class="notice" role="alert">{validationError}</p>
        {/if}
      {:else}
        <p class="muted">等待 Agent 返回当前资源策略配置。</p>
      {/if}
    </div>
  </section>
</div>

<section class="card policy-section" aria-label="各 Runner 资源控制状态">
  <header class="card-head">
    <h2>各 Runner 目标策略与实际生效状态</h2>
    <small>{runnerControls.length} 台在管 Runner</small>
  </header>
  <div class="detail">
    {#if runnerControls.length}
      <div class="policy-runner-list">
        {#each runnerControls as item (item.local_runner_key)}
          <div class="policy-runner-item">
            <div class="policy-runner-head">
              <strong>{runnerName(item.local_runner_key)}</strong>
              <small>{item.backend_kind === 'windows-service' ? 'Windows 服务' : '用户会话'}</small>
              <span class="status" data-state={item.effective_state}>{enforcementStateLabels[item.effective_state]}</span>
            </div>
            <dl class="facts">
              <div>
                <dt>目标策略（{profileMeta.find((p) => p.key === item.target_profile)?.label ?? item.target_profile}）</dt>
                <dd>
                  CPU {formatCpuCap(item.target_policy.cpu_max_percent)} ·
                  优先级 {priorityLabels[item.target_policy.priority_class]} ·
                  EcoQoS {item.target_policy.eco_qos ? '开' : '关'}
                </dd>
              </div>
              <div>
                <dt>实际内核生效（回读验证）</dt>
                <dd>
                  CPU {formatCpuCap(item.effective_cpu_max_percent)} ·
                  优先级 {item.effective_priority_class ? priorityLabels[item.effective_priority_class] : '未知/未附着'} ·
                  EcoQoS {item.effective_eco_qos === null ? '未知' : item.effective_eco_qos ? '已启用' : '未启用'} ·
                  Job Object {item.job_object_attached ? `已附着（${item.tracked_process_count} 进程，Worker PID ${item.tracked_worker_pid ?? '—'}）` : '未附着'}
                </dd>
              </div>
              <div>
                <dt>内存监测</dt>
                <dd>
                  当前工作集 {fmtBytes(item.memory_working_set_bytes)} · 峰值 {fmtBytes(item.memory_peak_working_set_bytes)}
                  {#if item.memory_soft_budget_mib !== null}
                    · 软预算 {item.memory_soft_budget_mib} MiB（{item.memory_soft_budget_exceeded === true ? '已超软预算' : item.memory_soft_budget_exceeded === false ? '正常' : '未知'}）
                  {:else}
                    · 未设软预算
                  {/if}
                </dd>
              </div>
              <div>
                <dt>状态原因</dt>
                <dd>{explainResourceReason(item.reason_code)}{item.reason_code ? ` (${item.reason_code})` : ''}</dd>
              </div>
            </dl>
          </div>
        {/each}
      </div>
    {:else}
      <p class="muted">暂无已接管 Runner 的资源控制记录。接管用户会话 Runner 后，此处将实时显示目标策略与内核实际回读状态。</p>
    {/if}
  </div>
</section>
