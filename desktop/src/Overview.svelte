<script lang="ts">
  import type { FleetBucket, HostMetrics, Inventory, InventorySource, InventoryStatus, LocalInsightsSummary, Runner, Snapshot } from './bridge'
  import { fleetLabels, fleetOrder, fleetOverview, runnerMemory } from './fleet'
  import { lastScanStatus, scanSources } from './inventory'
  import { playCuffTick } from './cuffAudio'
  import { scrambleDecode } from './cuffMotion'

  let {
    snapshot, connected, lastObserved, sampleClock, host, localInsights, inventory, records, services, mode, health,
    onRunners, onScan, onPolicy, onConnection, onMesh, reasonText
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
    onMesh?: () => void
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
      : 0,
  )
  const cpuPct = $derived(Math.max(0, Math.min(100, host?.cpu_percent ?? 0)))
  const RING_CIRC = 188.5 // 2 * pi * 30
  const budgetDashOffset = $derived(RING_CIRC - (RING_CIRC * budgetPct) / 100)
  const cpuDashOffset = $derived(RING_CIRC - (RING_CIRC * cpuPct) / 100)

  const protectedEvents = $derived((snapshot?.policy_history ?? []).filter((e) => !e.allow_new_work))
  const enforcedRunners = $derived(
    (snapshot?.runner_resource_controls ?? []).filter(
      (r) => r.effective_state === 'ENFORCED' || r.effective_state === 'PARTIALLY_ENFORCED',
    ).length,
  )
  const historyDays = $derived(localInsights?.daily_history ?? [])
  const total7dMin = $derived(Math.floor((localInsights?.total_7d_ci_secs ?? 0) / 60))
  const maxDaySecs = $derived(Math.max(60, ...historyDays.map((d) => d.ci_busy_secs)))
  const meshConnected = $derived(snapshot?.mesh_status?.state === 'CONNECTED')
  const zenActive = $derived(snapshot?.zen === 'enabled')
  const admitting = $derived(Boolean(connected && snapshot?.admission.allow_new_work && !zenActive))

  const budgetAlertBanner = $derived.by(() => {
    if (!connected) return ''
    if (zenActive) {
      return isEn
        ? 'Zen quiet mode is active — new CI jobs are paused while active jobs finish undisturbed.'
        : 'Zen 静默模式已开启 — 已暂停接收新 CI 任务，正在运行的构建不受影响。'
    }
    if (!budgetStatus?.enabled) return ''
    if (budgetStatus.state === 'BUDGET_EXHAUSTED') {
      return isEn
        ? 'Daily CI budget reached — new admission paused until local reset (active jobs are never killed).'
        : '今日 CI 算力配额已达上限 — 已优雅暂停新任务准入，等待次日重置（绝不强杀运行中任务）。'
    }
    if (budgetStatus.state === 'THERMAL_COOLDOWN') {
      const rem = Math.ceil((budgetStatus.cooldown_remaining_secs ?? 0) / 60)
      return isEn
        ? `Continuous-load thermal cooldown active (${rem}m left) — resting workstation without interrupting active jobs.`
        : `连续满载散热冷却中（剩余约 ${rem} 分钟）— 暂停新接单降温，运行中任务不受影响。`
    }
    return ''
  })

  const capacity: Record<string, string> = { FULL: '完整容量', THROTTLED: '限频守护', DRAINED: '已排空', OFFLINE: '离线' }
  const linkNames: Record<string, string> = { CONNECTED: '已连接', CONNECTING: '连接中', DISCONNECTED: '已断开', UNKNOWN: '待核验', NOT_CONFIGURED: '未配置' }
  const clock = (t: number) => new Date(t).toLocaleTimeString('zh-CN', { hour12: false })
  const date = (t: number) => new Date(t).toLocaleString('zh-CN', { hour12: false })
  const mib = (bytes: number) => `${(bytes / 1048576).toFixed(1)} MiB`
  const gib = (bytes: number) => `${(bytes / 1073741824).toFixed(1)} GiB`
</script>

<header class="heading">
  <div>
    <div
      class="ds-kicker"
      use:scrambleDecode={connected
        ? (isEn ? 'Local Agent · Live Overview' : '本机 Agent · 实时运行总览')
        : (isEn ? 'Local Agent · Waiting for Connection' : '本机 Agent · 等待连接')}
    >
      {connected
        ? (isEn ? 'Local Agent · Live Overview' : '本机 Agent · 实时运行总览')
        : (isEn ? 'Local Agent · Waiting for Connection' : '本机 Agent · 等待连接')}
    </div>
    <h1>{isEn ? 'Overview' : '概览'}</h1>
    <div class="overview-context">
      <button type="button" class="subtle connection-chip" class:online={connected} onmouseenter={playCuffTick} onclick={onConnection}>
        {connected ? 'Agent 在线' : observed ? 'Agent 离线' : '等待 Agent 连接'}
      </button>
      {#if mode}<small>{mode}{zenActive ? ' · Zen' : ''}{health ? ' · ' + health : ''}</small>{/if}
      {#if lastObserved}<small>{connected ? (isEn ? 'Updated' : '更新于') : (isEn ? 'Last seen' : '上次记录')} {clock(lastObserved)}</small>{/if}
    </div>
  </div>
  <button type="button" class="primary" onmouseenter={playCuffTick} onclick={() => onRunners()}>
    {isEn ? 'Open Runner List' : '打开 Runner 列表'}
  </button>
  <div class="ds-strands-bar" aria-hidden="true">
    <span class="ds-strand-drop"></span>
    <span class="ds-strand-drop tall"></span>
    <span class="ds-strand-drop short"></span>
    <span class="ds-strand-drop"></span>
  </div>
</header>

{#if budgetAlertBanner}
  <p class="notice hazard-banner mb-sm" role="status">{budgetAlertBanner}</p>
{/if}

<section class="card ds-topo-frame mb-sm" aria-label={isEn ? 'Local Runner & Mesh Topology' : '本机 Runner 与网格连接状态'}>
  <header class="card-head">
    <h2>{observed ? overview.fleet.length + ' 台在管 Runner' : '在管 Runner'}</h2>
    <div class="actions">
      <span class="mono-tag">{admitting ? (isEn ? 'Admitting New Jobs' : '当前允许接单') : (isEn ? 'New Jobs Paused' : '当前暂停接单')}</span>
      {#if observed && !connected}<small>上次已知</small>{/if}
    </div>
  </header>

  <div class="topo-svg-wrap">
    <svg viewBox="0 0 680 96" class="topo-svg" aria-hidden="true">
      <line x1="0" y1="48" x2="680" y2="48" stroke="var(--rule)" stroke-dasharray="2 6" />
      <path d="M 148 48 C 205 48, 215 48, 270 48" fill="none" stroke="var(--border)" stroke-width="1.2" />
      <path
        d="M 148 48 C 205 48, 215 48, 270 48"
        fill="none"
        stroke={admitting ? 'var(--accent)' : 'var(--warning)'}
        stroke-width="2"
        class:strand-flow={connected && !zenActive}
      />
      <path d="M 410 48 C 468 48, 482 48, 534 48" fill="none" stroke="var(--border)" stroke-width="1.2" />
      <path
        d="M 410 48 C 468 48, 482 48, 534 48"
        fill="none"
        stroke={meshConnected ? 'var(--good)' : 'var(--muted)'}
        stroke-width="1.8"
        opacity={meshConnected ? 0.95 : 0.3}
        class:strand-flow={meshConnected}
      />

      <g transform="translate(14, 18)">
        <rect width="134" height="60" fill="var(--sidebar)" stroke="var(--accent)" stroke-width="1.2" />
        <text x="10" y="21" fill="var(--muted)" font-family="var(--mono)" font-size="10">{isEn ? 'LOCAL MODE' : '本机工作模式'}</text>
        <text x="10" y="43" fill="var(--text-bright)" font-family="var(--mono)" font-weight="700" font-size="12">
          {mode ?? snapshot?.user_mode ?? (isEn ? 'Offline' : '离线')}{zenActive ? ' · Zen' : ''}
        </text>
      </g>

      <g transform="translate(270, 18)">
        <rect width="140" height="60" fill="var(--sidebar)" stroke="var(--border)" stroke-width="1.2" />
        <text x="10" y="21" fill="var(--muted)" font-family="var(--mono)" font-size="10">{isEn ? 'LOCAL RUNNERS' : '本机在管 Runner'}</text>
        <text x="10" y="43" fill="var(--text-bright)" font-family="var(--mono)" font-weight="700" font-size="12">
          {isEn ? `${overview.counts.busy} Busy · ${overview.counts.listening} Idle` : `${overview.counts.busy} 忙碌 · ${overview.counts.listening} 监听`}
        </text>
      </g>

      <g transform="translate(534, 18)">
        <rect width="132" height="60" fill="var(--sidebar)" stroke={meshConnected ? 'var(--good)' : 'var(--border)'} stroke-width="1.2" />
        <text x="10" y="21" fill="var(--muted)" font-family="var(--mono)" font-size="10">{isEn ? 'MESH HUB' : '网格 Hub 连接'}</text>
        <text x="10" y="43" fill={meshConnected ? 'var(--good)' : 'var(--muted)'} font-family="var(--mono)" font-weight="700" font-size="12">
          {meshConnected ? (isEn ? 'Connected' : '已连接') : (isEn ? 'Local Only' : '仅本机运行')}
        </text>
      </g>
    </svg>
  </div>

  {#if overview.fleet.length}
    <div class="fleet-statuses">
      {#each fleetOrder as bucket}
        <button
          type="button"
          class="sweep-tile"
          data-overview-bucket={bucket}
          disabled={!overview.counts[bucket]}
          onmouseenter={playCuffTick}
          onclick={() => onRunners(bucket)}
        >
          <strong>{overview.counts[bucket]}</strong>
          <small>{fleetLabels[bucket]}</small>
        </button>
      {/each}
    </div>
  {:else}
    <p class="empty">{observed ? '暂无在管 Runner。' : '等待 Agent 返回 Runner 状态。'}</p>
  {/if}
</section>

<!-- 3-Column Visual Holographic Gauges -->
<div class="gauge-strip mb-sm">
  <!-- Gauge 1: Chiral Daily Quota Ring -->
  <section class="card gauge-card" aria-label={isEn ? 'Capacity & Protection Insights' : '容量与保护洞察'}>
    <svg viewBox="0 0 72 72" class="ring-svg" aria-hidden="true">
      <circle cx="36" cy="36" r="30" fill="none" stroke="var(--rule)" stroke-width="5" />
      <circle
        cx="36"
        cy="36"
        r="30"
        fill="none"
        stroke={budgetStatus?.protecting ? 'var(--warning)' : 'var(--accent)'}
        stroke-width="5"
        stroke-dasharray={RING_CIRC}
        stroke-dashoffset={budgetStatus?.enabled ? budgetDashOffset : RING_CIRC * 0.78}
        class="ring-arc"
      />
    </svg>
    <div class="gauge-meta">
      <span class="ds-kicker">{isEn ? 'Daily CI Budget' : '今日 CI 配额与护栏'}</span>
      <div class="gauge-num">
        {dailyUsedMin}<small>{budgetStatus?.enabled && dailyBudgetMin > 0 ? ` / ${dailyBudgetMin}m` : 'm'}</small>
      </div>
      <small>
        {budgetStatus?.enabled ? `${budgetPct}% · ` : ''}{enforcedRunners} {isEn ? 'Enforced' : '受控'} · {protectedEvents.length} {isEn ? 'Guards' : '次保护'}
      </small>
      <button type="button" class="subtle jump" onclick={onPolicy}>{isEn ? 'Auto & Budget Policy ›' : '自动策略与配额 ›'}</button>
    </div>
  </section>

  <!-- Gauge 2: Host & Runner Resource Ring -->
  <section class="card gauge-card" aria-label="主机与 Runner 资源">
    <svg viewBox="0 0 72 72" class="ring-svg" aria-hidden="true">
      <circle cx="36" cy="36" r="30" fill="none" stroke="var(--rule)" stroke-width="5" />
      <circle
        cx="36"
        cy="36"
        r="30"
        fill="none"
        stroke={cpuPct > 80 ? 'var(--warning)' : 'var(--good)'}
        stroke-width="5"
        stroke-dasharray={RING_CIRC}
        stroke-dashoffset={cpuDashOffset}
        class="ring-arc"
      />
    </svg>
    <div class="gauge-meta">
      <span class="ds-kicker">{isEn ? 'Host & Runner Load' : '主机与 Runner 资源'}</span>
      <div class="gauge-num">
        {host?.cpu_percent == null ? '—' : `${host.cpu_percent}%`}<small> CPU</small>
      </div>
      {#if !connected}
        <small>Agent 未连接 · Runner 实时资源不可用。</small>
      {:else if samples.length}
        <small data-overview-working-set>
          Runner {workingSets >= 1073741824 ? gib(workingSets) : mib(workingSets)}
          {#if host?.memory_available_bytes != null} · {isEn ? 'Free' : '余'} {gib(host.memory_available_bytes)}{/if}
        </small>
        {#if heaviest}
          <button
            type="button"
            class="subtle jump resource-link"
            data-overview-resource={heaviest.runner.local_runner_key}
            onclick={() => onRunners('all', heaviest?.runner.local_runner_key, 'resources')}
          >
            {heaviest.runner.expected_runner_name} ›
          </button>
        {/if}
      {:else}
        <small>{host?.memory_available_bytes != null ? `${gib(host.memory_available_bytes)} 可用` : '等待采样'}</small>
      {/if}
    </div>
  </section>

  <!-- Gauge 3: 7-Day Persisted Contribution Waveform -->
  <section class="card gauge-waveform" aria-label={isEn ? '7-Day Contribution Ledger' : '近 7 天累计构建'}>
    <div class="wave-head">
      <span class="ds-kicker">{isEn ? '7-Day CI Minutes' : '近 7 天累计构建'}</span>
      <strong class="mono-num">{total7dMin}m</strong>
    </div>
    {#if historyDays.length > 0}
      <svg class="mini-bars" viewBox="0 0 210 38" role="img" aria-label={isEn ? '7-day CI contribution bars' : '近 7 天 CI 贡献柱状图'}>
        {#each historyDays as day, idx (day.day_key)}
          {@const h = Math.max(4, Math.round((day.ci_busy_secs / maxDaySecs) * 30))}
          {@const x = idx * 29 + 4}
          <rect {x} y={34 - h} width="21" height={h} fill="var(--accent)" opacity={idx === historyDays.length - 1 ? 1 : 0.45}>
            <title>{Math.floor(day.ci_busy_secs / 60)}m · {day.protected_events} protected</title>
          </rect>
        {/each}
      </svg>
    {:else}
      <small class="muted">{isEn ? 'Ledger ready · awaiting completed CI minutes' : '统计已就绪 · 等待构建时长记录'}</small>
    {/if}
    {#if onMesh}
      <button type="button" class="subtle jump" onclick={onMesh}>
        {meshConnected ? (isEn ? 'Mesh Connected ›' : '网格观测（已连接） ›') : (isEn ? 'Open Mesh Observation ›' : '打开网格观测 ›')}
      </button>
    {/if}
  </section>
</div>

<div class="overview-grid">
  <section class="card" aria-label="需要关注">
    <header class="card-head">
      <h2>{isEn ? 'Needs Attention' : '需要关注'}</h2>
      {#if connected && (attention.length || draining.length)}
        <button type="button" class="subtle jump" onclick={() => onRunners(attention.length ? 'attention' : 'draining')}>
          {attention.length ? attention.length + ' 台需处理' : draining.length + ' 台排空中'} ›
        </button>
      {/if}
    </header>
    {#if connected && queue.length}
      <div class="attention-list">
        {#each queue as row (row.runner.local_runner_key)}
          {@const reason = row.runner.observation?.reason_code ?? row.runner.item_reason_code ?? row.service?.reason}
          <button
            type="button"
            class="attention-row"
            data-overview-runner={row.runner.local_runner_key}
            onmouseenter={playCuffTick}
            onclick={() => onRunners('all', row.runner.local_runner_key)}
          >
            <span>
              <strong>{row.runner.expected_runner_name}</strong>
              <small>{reason ? reasonText(reason) : row.bucket === 'draining' ? '等待排空' : '需核对当前状态'}</small>
            </span>
            <span class="attention-state">{fleetLabels[row.bucket]}</span>
          </button>
        {/each}
      </div>
    {:else}
      <p class="empty">{connected ? (isEn ? 'No managed Runners need attention.' : '当前没有需要处理的在管 Runner。') : '连接恢复后更新待处理状态。'}</p>
    {/if}
  </section>

  <section class="card" aria-label="接单与发现">
    <header class="card-head">
      <h2>{isEn ? 'Admission & Discovery' : '接单与发现'}</h2>
      <button type="button" class="subtle jump" data-overview-scan onclick={() => onScan()}>
        {isEn ? 'View Discovery ›' : '查看发现结果 ›'}
      </button>
    </header>
    <div class="overview-detail">
      <dl class="facts">
        <div>
          <dt>{isEn ? 'Admission Gate' : '接单准入'}{!connected && observed ? ' · 上次已知' : ''}</dt>
          <dd>{snapshot ? snapshot.admission.allow_new_work ? (isEn ? 'Allowed' : '允许接单') : (isEn ? 'Paused' : '暂停接单') : (isEn ? 'Waiting for Agent' : '等待 Agent')}</dd>
        </div>
        <div>
          <dt>{isEn ? 'Verified Capacity / GitHub' : '已核验容量 / GitHub'}</dt>
          <dd>
            {connected && snapshot?.achieved_node_state ? capacity[snapshot.achieved_node_state] ?? snapshot.achieved_node_state : '待核验'}
            {' · '}
            <button type="button" class="subtle jump" onclick={onConnection}>
              {connected && github ? linkNames[github.state] ?? github.state : '待核验'} ›
            </button>
          </dd>
        </div>
        <div>
          <dt>{isEn ? 'Last Host Scan' : '最近本机扫描'}</dt>
          <dd>
            {#if inventory?.scanned_at_unix_ms}
              {inventory.entries.length} {isEn ? 'found' : '候选'} ({candidates} {isEn ? 'eligible' : '可接管'}) · {date(inventory.scanned_at_unix_ms)}
            {:else}
              {isEn ? 'No cached scan' : '暂无缓存扫描'}
            {/if}
          </dd>
        </div>
      </dl>
      {#if failures.length}
        <div class="actions">
          {#each failures as source (source.id)}
            <button type="button" class="subtle jump source-link" data-overview-source={source.id} onclick={() => onScan(source.id)}>
              {source.label} ›
            </button>
          {/each}
        </div>
      {/if}
    </div>
  </section>
</div>

<style>
  .overview-context { display: flex; align-items: center; flex-wrap: wrap; gap: 6px 10px; margin-top: 4px; }
  .connection-chip {
    font: 700 11px/1 var(--mono);
    padding: 3px 8px;
    min-height: 22px;
    border: 1px solid var(--warning);
    background: var(--warning-soft);
    color: var(--warning);
  }
  .connection-chip.online {
    border-color: var(--good);
    background: var(--good-soft);
    color: var(--good);
  }
  .mono-tag { font: 600 10.5px/1 var(--mono); letter-spacing: 0.12em; color: var(--accent); }
  .mono-num { font: 300 22px/1 var(--mono); color: var(--text-bright); font-variant-numeric: tabular-nums; }

  .topo-svg-wrap { padding: 6px 10px 4px; overflow-x: auto; }
  .topo-svg { width: 100%; min-width: 480px; height: 84px; display: block; }
  @keyframes strandDash {
    from { stroke-dashoffset: 36; }
    to { stroke-dashoffset: 0; }
  }
  .strand-flow {
    stroke-dasharray: 6 12;
    animation: strandDash 1.3s linear infinite;
  }

  .fleet-statuses {
    display: grid;
    grid-template-columns: repeat(5, minmax(0, 1fr));
    padding: 6px 10px 10px;
    gap: 6px;
  }
  .sweep-tile {
    position: relative;
    display: grid;
    text-align: start;
    background: var(--sidebar);
    border: 1px solid var(--rule);
    border-left: 2px solid var(--accent);
    padding: 6px 9px;
    overflow: hidden;
  }
  .sweep-tile::before {
    content: '';
    position: absolute;
    inset: 0;
    background: var(--accent);
    transform: scaleX(0);
    transform-origin: left center;
    transition: transform 170ms cubic-bezier(.16, 1, .3, 1);
    z-index: 0;
  }
  .sweep-tile > * { position: relative; z-index: 1; }
  .sweep-tile:hover:not(:disabled)::before { transform: scaleX(1); }
  .sweep-tile:hover:not(:disabled) :is(strong, small) { color: var(--primary-ink); }
  .sweep-tile strong { font: 300 22px/1.1 var(--mono); font-variant-numeric: tabular-nums; color: var(--text-bright); }
  .sweep-tile[data-overview-bucket='attention'] { border-left-color: var(--warning); }
  .sweep-tile[data-overview-bucket='attention'] strong { color: var(--warning); }

  .gauge-strip {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 12px;
  }
  .gauge-card {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 11px 12px;
  }
  .ring-svg { width: 64px; height: 64px; flex: none; transform: rotate(-90deg); }
  .ring-arc { transition: stroke-dashoffset 480ms cubic-bezier(.16, 1, .3, 1), stroke 220ms ease; }
  .gauge-meta { display: grid; gap: 2px; min-width: 0; }
  .gauge-num { font: 300 24px/1.1 var(--mono); color: var(--text-bright); font-variant-numeric: tabular-nums; }
  .gauge-num small { font-size: 12px; color: var(--muted); }
  .gauge-waveform { display: flex; flex-direction: column; justify-content: space-between; padding: 11px 12px; gap: 4px; }
  .wave-head { display: flex; align-items: baseline; justify-content: space-between; gap: 8px; }

  .overview-grid { display: grid; gap: 12px; grid-template-columns: repeat(2, minmax(0, 1fr)); align-items: start; }
  .overview-detail { display: grid; gap: 5px; padding: 4px 12px 10px; }
  .overview-detail .facts { margin: 0; }
  .jump { min-height: 20px; padding: 1px 3px; color: var(--accent); text-align: start; font-size: 12px; }
  .resource-link { justify-self: start; overflow-wrap: anywhere; }
  .attention-list { padding: 4px 0; }
  .attention-row {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: space-between;
    text-align: start;
    gap: 8px;
    width: 100%;
    padding: 7px 12px;
    border: 0;
    border-bottom: 1px solid var(--rule);
    background: transparent;
    overflow: hidden;
  }
  .attention-row::before {
    content: '';
    position: absolute;
    inset: 0;
    background: var(--warning);
    transform: scaleX(0);
    transform-origin: left center;
    transition: transform 180ms cubic-bezier(.16, 1, .3, 1);
    z-index: 0;
  }
  .attention-row > * { position: relative; z-index: 1; }
  .attention-row:hover::before { transform: scaleX(1); }
  .attention-row:hover :is(strong, small, .attention-state) { color: #020910; }
  .attention-row strong, .attention-row small { display: block; overflow-wrap: anywhere; }
  .attention-state, .source-link { color: var(--warning); font-family: var(--mono); }
  .attention-state { flex: none; font-size: 11.5px; }
  .mini-bars { width: 100%; height: 36px; display: block; }

  @media (max-width: 900px) {
    .gauge-strip { grid-template-columns: minmax(0, 1fr); }
    .overview-grid { grid-template-columns: minmax(0, 1fr); }
  }
  @media (max-width: 560px) {
    .fleet-statuses { grid-template-columns: repeat(3, minmax(0, 1fr)); }
  }
</style>
