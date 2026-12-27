<script lang="ts">
  import type { FleetBucket, HostMetrics, Inventory, InventorySource, InventoryStatus, LocalInsightsSummary, Runner, Snapshot } from './bridge'
  import { fleetLabels, fleetOrder, fleetOverview, runnerMemory } from './fleet'
  import { lastScanStatus, scanSources } from './inventory'

  let {
    snapshot, connected, lastObserved, sampleClock, host, localInsights, inventory, records, services, mode, health,
    onRunners, onScan, onPolicy, onConnection, reasonText
  }: {
    snapshot?: Snapshot
    connected: boolean
    lastObserved?: number
    sampleClock: number
    host: HostMetrics | null
    localInsights?: LocalInsightsSummary | null
    inventory?: Inventory
    records: Runner[]
    services: InventoryStatus[]
    mode?: string
    health?: string
    onRunners: (bucket?: FleetBucket | 'all', key?: string, tab?: 'summary' | 'resources') => void
    onScan: (source?: InventorySource) => void
    onPolicy: () => void
    onConnection: () => void
    reasonText: (code: string) => string
  } = $props()

  const observed = $derived(lastObserved !== undefined)
  const time = $derived(connected ? sampleClock : lastObserved ?? sampleClock)
  const overview = $derived(fleetOverview(records, services, time))
  const attention = $derived(overview.fleet.filter((row) => row.bucket === 'attention'))
  const draining = $derived(overview.fleet.filter((row) => row.bucket === 'draining'))
  const queue = $derived([...attention, ...draining].slice(0, 3))
  const samples = $derived(connected ? overview.fleet.flatMap(({ runner, service }) => {
    const bytes = runnerMemory(runner, service, time)
    return bytes === undefined ? [] : [{ runner, bytes }]
  }) : [])
  const heaviest = $derived(samples.reduce<(typeof samples)[number] | undefined>(
    (heaviest, next) => !heaviest || next.bytes > heaviest.bytes ? next : heaviest, undefined
  ))
  const workingSets = $derived(samples.reduce((total, sample) => total + sample.bytes, 0))
  const failures = $derived.by(() => {
    const scan = inventory
    return scan?.scanned_at_unix_ms ? scanSources.filter((source) => lastScanStatus(scan, source) !== 'ok') : []
  })
  const managedKeys = $derived(new Set(overview.fleet.map(({ runner }) => runner.local_runner_key)))
  const candidates = $derived(inventory?.entries.filter(({ candidate, stale }) =>
    !stale && candidate.enrollment_eligible && !candidate.same_scope_collision
      && !managedKeys.has(candidate.local_discovery_key)).length ?? 0)
  const github = $derived(snapshot?.links.find((link) => link.kind === 'github-actions'))
  const isEn = $derived(snapshot?.effective_ui_preferences.locale === 'en-US')
  const budgetStatus = $derived(snapshot?.supply_budget_status)
  const dailyUsedMin = $derived(Math.floor((budgetStatus?.daily_used_secs ?? 0) / 60))
  const dailyBudgetMin = $derived(Math.floor((budgetStatus?.daily_budget_secs ?? 0) / 60))
  const budgetPct = $derived(
    budgetStatus && budgetStatus.daily_budget_secs > 0
      ? Math.min(100, Math.round((budgetStatus.daily_used_secs * 100) / budgetStatus.daily_budget_secs))
      : null,
  )
  const protectedEvents = $derived((snapshot?.policy_history ?? []).filter((e) => !e.allow_new_work))
  const enforcedRunners = $derived(
    (snapshot?.runner_resource_controls ?? []).filter(
      (r) => r.effective_state === 'ENFORCED' || r.effective_state === 'PARTIALLY_ENFORCED',
    ).length,
  )
  const observeOnlyRunners = $derived(
    (snapshot?.runner_resource_controls ?? []).filter((r) => r.effective_state === 'OBSERVE_ONLY').length,
  )
  const historyDays = $derived(localInsights?.daily_history ?? [])
  const total7dMin = $derived(Math.floor((localInsights?.total_7d_ci_secs ?? 0) / 60))
  const maxDaySecs = $derived(Math.max(60, ...historyDays.map((d) => d.ci_busy_secs)))
  const budgetAlertBanner = $derived.by(() => {
    if (!connected || !budgetStatus?.enabled) return ''
    if (budgetStatus.state === 'BUDGET_EXHAUSTED') {
      return isEn
        ? 'Daily CI supply budget reached — new admission is paused until local midnight (active jobs are never killed).'
        : '今日 CI 算力配额已用完 — 已自动暂停接新任务，等待次日重置（绝不强杀活跃任务）。'
    }
    if (budgetStatus.state === 'THERMAL_COOLDOWN') {
      const rem = Math.ceil((budgetStatus.cooldown_remaining_secs ?? 0) / 60)
      return isEn
        ? `Thermal cooldown active (${rem}m remaining) — letting workstation cool down without killing active jobs.`
        : `连续满载散热冷却中（剩余约 ${rem} 分钟）— 暂停接新任务，绝不强杀活跃任务。`
    }
    return ''
  })

  const capacity: Record<string, string> = { FULL:'完整容量', THROTTLED:'限量', DRAINED:'已排空', OFFLINE:'离线' }
  const linkNames: Record<string, string> = { CONNECTED:'已连接', CONNECTING:'连接中', DISCONNECTED:'已断开', UNKNOWN:'待核验', NOT_CONFIGURED:'未配置' }
  const clock = (time: number) => new Date(time).toLocaleTimeString('zh-CN', { hour12: false })
  const date = (time: number) => new Date(time).toLocaleString('zh-CN', { hour12: false })
  const mib = (bytes: number) => `${(bytes / 1048576).toFixed(1)} MiB`
  const gib = (bytes: number) => `${(bytes / 1073741824).toFixed(1)} GiB`
</script>

<header class="heading">
  <div><h1>概览</h1><div class="overview-context">
    <button type="button" class="subtle connection-chip" class:online={connected} onclick={onConnection}>{connected ? 'Agent 在线' : observed ? 'Agent 离线' : '等待 Agent 连接'}</button>
    {#if mode}<small>{mode}{snapshot?.zen === 'enabled' ? ' · Zen' : ''}{health ? ' · ' + health : ''}</small>{/if}
    {#if lastObserved}<small>{connected ? '状态更新于' : '上次收到状态'} {clock(lastObserved)}</small>{/if}
  </div></div>
  <button type="button" class="primary" onclick={() => onRunners()}>打开 Runner 列表</button>
</header>

{#if budgetAlertBanner}
  <p class="notice" role="status" style="margin-bottom:10px">{budgetAlertBanner}</p>
{/if}

<section class="card fleet-summary" aria-label="在管 Runner 状态">
  <header class="card-head"><h2>{observed ? overview.fleet.length + ' 台在管 Runner' : '在管 Runner'}</h2>{#if observed && !connected}<small>上次已知</small>{/if}</header>
  {#if overview.fleet.length}
    <div class="fleet-statuses">
      {#each fleetOrder as bucket}
        <button type="button" data-overview-bucket={bucket} disabled={!overview.counts[bucket]} onclick={() => onRunners(bucket)}>
          <strong>{overview.counts[bucket]}</strong><small>{fleetLabels[bucket]}</small>
        </button>
      {/each}
    </div>
  {:else}
    <p class="empty">{observed ? '暂无在管 Runner。' : '等待 Agent 返回 Runner 状态。'}</p>
  {/if}
</section>

<div class="overview-grid">
  <section class="card" aria-label="需要关注">
    <header class="card-head"><h2>需要关注</h2>
      {#if connected && (attention.length || draining.length)}
        <button type="button" class="subtle jump" onclick={() => onRunners(attention.length ? 'attention' : 'draining')}>{attention.length ? attention.length + ' 台需处理' : draining.length + ' 台排空中'} ›</button>
      {/if}
    </header>
    {#if connected && queue.length}
      <div class="attention-list">
        {#each queue as row (row.runner.local_runner_key)}
          {@const reason = row.runner.observation?.reason_code ?? row.runner.item_reason_code ?? row.service?.reason}
          <button type="button" class="attention-row" data-overview-runner={row.runner.local_runner_key} onclick={() => onRunners('all', row.runner.local_runner_key)}>
            <span><strong>{row.runner.expected_runner_name}</strong><small>{reason ? reasonText(reason) : row.bucket === 'draining' ? '等待排空' : '需核对当前状态'}</small></span>
            <span class="attention-state">{fleetLabels[row.bucket]}</span>
          </button>
        {/each}
      </div>
    {:else}
      <p class="empty">{connected ? '当前没有需要处理或正在排空的 Runner。' : '连接恢复后更新待处理状态。'}</p>
    {/if}
  </section>

  <section class="card" aria-label="主机与 Runner 资源">
    <header class="card-head"><h2>主机与 Runner 资源</h2></header>
    <div class="overview-detail">
      {#if host}
        <dl class="facts">
          <div><dt>整机 CPU · Windows</dt><dd>{host.cpu_percent == null ? '等待采样' : host.cpu_percent + '%'}</dd></div>
          <div><dt>整机内存 · 可用 / 总量</dt><dd>{host.memory_available_bytes == null ? '未知' : gib(host.memory_available_bytes)} / {host.memory_total_bytes == null ? '未知' : gib(host.memory_total_bytes)}</dd></div>
        </dl>
      {/if}
      {#if !connected}
        <p class="muted">Agent 未连接 · Runner 实时资源不可用。</p>
      {:else if samples.length}
        <dl class="facts">
          <div><dt>Runner 进程工作集合计</dt><dd data-overview-working-set>{workingSets >= 1073741824 ? gib(workingSets) : mib(workingSets)}</dd></div>
          <div><dt>工作集采样覆盖</dt><dd>{samples.length} / {overview.fleet.length} 台</dd></div>
        </dl>
        {#if heaviest}<button type="button" class="subtle jump resource-link" data-overview-resource={heaviest.runner.local_runner_key} onclick={() => onRunners('all', heaviest?.runner.local_runner_key, 'resources')}>资源详情 · {heaviest.runner.expected_runner_name} ›</button>{/if}
      {:else}
        <p class="muted">暂无可归属的 Runner 资源样本。</p>
      {/if}
    </div>
  </section>

  <section class="card" aria-label="接单与策略">
    <header class="card-head"><h2>接单与策略</h2><button type="button" class="subtle jump" onclick={onPolicy}>资源策略 ›</button></header>
    <div class="overview-detail">
      <dl class="facts">
        <div><dt>目标接单{!connected && observed ? ' · 上次已知' : ''}</dt><dd>{snapshot ? snapshot.admission.allow_new_work ? '允许接单' : '暂停接单' : '等待 Agent'}</dd></div>
        <div><dt>已核验容量</dt><dd>{connected && snapshot?.achieved_node_state ? capacity[snapshot.achieved_node_state] ?? snapshot.achieved_node_state : '待核验'}</dd></div>
        <div><dt>GitHub Actions</dt><dd><button type="button" class="subtle jump" onclick={onConnection}>{connected && github ? linkNames[github.state] ?? github.state : '待核验'} ›</button></dd></div>
      </dl>
    </div>
  </section>

  <section class="card" aria-label="发现与接管">
    <header class="card-head"><h2>发现与接管</h2><button type="button" class="subtle jump" data-overview-scan onclick={() => onScan()}>查看发现结果 ›</button></header>
    <div class="overview-detail">
      {#if inventory?.scanned_at_unix_ms}
        <dl class="facts">
          <div><dt>上次扫描 · 本机</dt><dd>{date(inventory.scanned_at_unix_ms)}</dd></div>
          <div><dt>发现候选</dt><dd>{inventory.entries.length} 个 · {candidates} 个可检查接管</dd></div>
          <div><dt>来源检查</dt><dd>{failures.length ? failures.length + ' 项待核对' : '服务、用户会话、进程证据已完成'}</dd></div>
        </dl>
        {#if failures.length}
          <div class="actions">
            {#each failures as source (source.id)}
              <button type="button" class="subtle jump source-link" data-overview-source={source.id} onclick={() => onScan(source.id)}>{source.label} ›</button>
            {/each}
          </div>
        {/if}
        {#if inventory.cache_write_failed}<p class="muted">Agent 未能保存本次扫描缓存。</p>{/if}
      {:else}
        <p class="muted">暂无缓存扫描记录。</p>
      {/if}
    </div>
  </section>

  <section class="card" aria-label={isEn ? 'Capacity & Protection Insights' : '容量与保护洞察'}>
    <header class="card-head">
      <h2>{isEn ? 'Capacity & Protection Insights' : '今日容量与保护洞察'}</h2>
      <button type="button" class="subtle jump" onclick={onPolicy}>{isEn ? 'Budget & Policy ›' : '预算与策略 ›'}</button>
    </header>
    <div class="overview-detail">
      {#if snapshot}
        <dl class="facts">
          <div>
            <dt>{isEn ? 'Daily CI Contributed' : '今日贡献 CI 时长'}</dt>
            <dd>
              {dailyUsedMin}m{#if budgetStatus?.enabled && dailyBudgetMin > 0} / {dailyBudgetMin}m ({budgetPct ?? 0}%){:else} · {isEn ? 'Budget Off' : '未启用日限额'}{/if}
            </dd>
          </div>
          <div>
            <dt>{isEn ? 'Protection Triggers (Recent)' : '近期触发保护次数'}</dt>
            <dd>{protectedEvents.length} / {(snapshot.policy_history ?? []).length}</dd>
          </div>
          <div>
            <dt>{isEn ? 'Resource Control Coverage' : '资源管控覆盖'}</dt>
            <dd>
              {enforcedRunners} {isEn ? 'Enforced' : '强制受控'} · {observeOnlyRunners} {isEn ? 'Observe-Only' : '仅监测'}
            </dd>
          </div>
          {#if historyDays.length > 0}
            <div>
              <dt>{isEn ? '7-Day Persisted CI Total' : '近 7 天累计贡献'}</dt>
              <dd>{total7dMin}m ({historyDays.length} {isEn ? 'days' : '天'})</dd>
            </div>
          {/if}
        </dl>
        {#if historyDays.length > 0}
          <svg class="mini-bars" viewBox="0 0 210 38" role="img" aria-label={isEn ? '7-day CI contribution bars' : '近 7 天 CI 贡献柱状图'}>
            {#each historyDays as day, idx (day.day_key)}
              {@const h = Math.max(3, Math.round((day.ci_busy_secs / maxDaySecs) * 28))}
              {@const x = idx * 29 + 4}
              <rect {x} y={32 - h} width="22" height={h} rx="3" fill="var(--accent)" opacity={idx === historyDays.length - 1 ? 1 : 0.6}>
                <title>{Math.floor(day.ci_busy_secs / 60)}m · {day.protected_events} protected</title>
              </rect>
            {/each}
          </svg>
        {/if}
      {:else}
        <p class="muted">{isEn ? 'Waiting for Agent snapshot.' : '等待 Agent 返回状态。'}</p>
      {/if}
    </div>
  </section>
</div>

<style>
  .overview-context { display: flex; align-items: center; flex-wrap: wrap; gap: 5px 8px; margin-top: 4px; }
  .connection-chip { padding: 2px 7px; min-height: 22px; background: var(--warning-soft); color: var(--warning); }
  .connection-chip.online { background: var(--good-soft); color: var(--good); }
  .fleet-summary { margin-bottom: 11px; }
  .fleet-statuses { display: grid; grid-template-columns: repeat(5, minmax(0, 1fr)); padding: 0 10px 10px; gap: 5px; }
  .fleet-statuses button { display: grid; text-align: start; background: var(--bg); border-color: transparent; padding: 4px 7px; }
  .fleet-statuses button strong { font-size: 20px; font-variant-numeric: tabular-nums; }
  .fleet-statuses button[data-overview-bucket='attention'] strong { color: var(--warning); }
  .overview-grid { display: grid; gap: 11px; grid-template-columns: repeat(2, minmax(0, 1fr)); align-items: start; }
  .overview-detail { display: grid; gap: 5px; padding: 0 11px 10px; }
  .overview-detail .facts { margin: 0; }
  .jump { min-height: 22px; padding: 1px 3px; color: var(--accent); text-align: start; }
  .resource-link { justify-self: start; overflow-wrap: anywhere; }
  .attention-list { padding: 0 9px 6px; }
  .attention-row { display: flex; align-items: center; justify-content: space-between; text-align: start; gap: 7px; width: 100%; padding: 5px; border: 0; border-top: 1px solid var(--rule); }
  .attention-row strong, .attention-row small { display: block; overflow-wrap: anywhere; }
  .attention-state, .source-link { color: var(--warning); }
  .attention-state { flex: none; font-size: 12px; }
  .mini-bars { width: 100%; max-width: 220px; height: 38px; margin-top: 4px; display: block; }
  @media (max-width: 850px) { .overview-grid { grid-template-columns: minmax(0, 1fr); } }
  @media (max-width: 560px) { .fleet-statuses { grid-template-columns: repeat(3, minmax(0, 1fr)); } }
</style>
