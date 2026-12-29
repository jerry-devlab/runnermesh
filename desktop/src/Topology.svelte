<script lang="ts">
  import { onMount, tick, untrack } from 'svelte'
  import { meshNodes, meshViewerConfig, type MeshNodesListResponse, type Snapshot } from './bridge'
  import { type fleetOverview } from './fleet'
  import { connectorStateLabels, reachabilityLabels, validateViewerConfig } from './mesh'
  import { localEndpoints, meshBranches, PAGE_SIZE, topologyPage, type Branch, type Endpoint } from './topology'
  import hub from './topology-hub.svg'

  let { snapshot, connected, fleet, sampleClock, mode, onMesh, openRunner }: {
    snapshot?: Snapshot
    connected: boolean
    fleet: ReturnType<typeof fleetOverview>['fleet']
    sampleClock: number
    mode?: string
    onMesh?: () => void
    openRunner: (key: string) => void
  } = $props()

  const en = $derived(snapshot?.effective_ui_preferences.locale === 'en-US')
  const locale = $derived(en ? 'en' : 'zh')
  let panel: HTMLElement
  let width = $state(0)
  let remote = $state(false)
  let configured = $state(false)
  let waiting = $state(false)
  let failed = $state(false)
  let result = $state.raw<MeshNodesListResponse | null>(null)
  let search = $state('')
  let nodeId = $state('')
  let runnerKey = $state('')
  let motion = $state(true)
  let reduced = $state(false)
  let visible = false
  let alive = false
  let nextRead = 0
  let generation = 0
  let initialized = false
  let effects: Animation[] = []

  const branches = $derived.by<Branch[]>(() => {
    if (remote) return meshBranches(result?.nodes ?? [])
    return [{
      id: 'local', name: en ? 'This PC' : '本机', os: mode ?? '', parent: null,
      presence: connected ? 'ONLINE' : 'OFFLINE', reported: connected, runnerCount: fleet.length,
      runners: localEndpoints(fleet, snapshot?.admission_sync_statuses ?? [], connected),
    }]
  })
  const page = $derived(topologyPage(branches, search, nodeId, runnerKey, width <= 525))
  const active = $derived(page.active)
  const current = $derived(page.current)
  const online = $derived(branches.filter(b => b.presence === 'ONLINE').length)
  const total = $derived(branches.reduce((n, b) => n + b.runners.length, 0))
  const published = $derived(branches.reduce((n, b) => n + b.runners.filter(r => r.label === 'present').length, 0))
  const hubTime = $derived(result?.server_time_unix_ms
    ? new Date(result.server_time_unix_ms).toLocaleTimeString(en ? 'en-US' : 'zh-CN', { hour12: false }) : '')
  const presence = $derived(en
    ? { ONLINE: 'Online', STALE: 'Stale', OFFLINE: 'Offline', UNKNOWN: 'Unknown', REVOKED: 'Revoked' }
    : { ONLINE: '在线', STALE: '上报过期', OFFLINE: '离线', UNKNOWN: '待核验', REVOKED: '已撤销' })
  const labels = $derived(en
    ? { present: 'Present', absent: 'Absent', unmanaged: 'Unmanaged', pending: 'Pending', failed: 'Failed', unknown: 'Unknown' }
    : { present: '已添加', absent: '已撤回', unmanaged: '未受管', pending: '同步中', failed: '同步失败', unknown: '待核验' })
  const states = $derived<Record<string, string>>({
    ...reachabilityLabels[locale], ENABLED: en ? 'Enabled' : '已启用', DISABLED: en ? 'Disabled' : '已停用',
    DRAINING: en ? 'Draining' : '排空中', REFUSED: en ? 'Refused' : '已拒绝',
  })

  // Use the existing overview heartbeat. No timer, per-node reads or controller calls.
  function foreground() {
    return alive && visible && !document.hidden && document.hasFocus()
  }
  async function refresh(offset = result?.offset ?? 0) {
    if (!foreground() || waiting) return
    const token = generation
    const valid = () => token === generation && foreground()
    waiting = true
    try {
      const cfg = await meshViewerConfig()
      if (!valid()) return
      configured = !!cfg.hub_url.trim() && !!cfg.credential_key.trim()
      if (configured && validateViewerConfig(cfg)) throw new Error('invalid-viewer')
      if (!initialized || !configured) remote = configured
      initialized = true
      if (remote) {
        const response = await meshNodes(cfg.hub_url.trim(), cfg.credential_key.trim(), cfg.allow_insecure_loopback, 100, offset)
        if (!valid()) return
        result = response
      } else result = null
      failed = false
    } catch {
      if (!valid()) return
      result = null
      failed = true
    } finally {
      waiting = false
      nextRead = token === generation ? Date.now() + 15000 : 0
      if (token !== generation && foreground() && (remote || !initialized)) void refresh()
    }
  }

  $effect(() => {
    const now = sampleClock
    untrack(() => {
      if (remote && now >= nextRead) void refresh()
    })
  })

  function stop() {
    for (const effect of effects) effect.cancel()
    effects = []
  }
  function suspend() {
    generation++
    stop()
  }
  function resume() {
    if (foreground() && (!initialized || (remote && Date.now() >= nextRead))) void refresh()
  }
  onMount(() => {
    alive = true
    const mq = window.matchMedia('(prefers-reduced-motion: reduce)')
    const updateMotion = () => { reduced = mq.matches; stop() }
    const visibility = () => { if (document.hidden) suspend(); else resume() }
    const observer = new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting
      if (visible) resume()
      else suspend()
    })
    observer.observe(panel)
    updateMotion()
    mq.addEventListener('change', updateMotion)
    document.addEventListener('visibilitychange', visibility)
    window.addEventListener('focus', resume)
    window.addEventListener('blur', suspend)
    return () => {
      alive = false
      suspend()
      observer.disconnect()
      mq.removeEventListener('change', updateMotion)
      document.removeEventListener('visibilitychange', visibility)
      window.removeEventListener('focus', resume)
      window.removeEventListener('blur', suspend)
    }
  })

  function switchSource(useHub: boolean) {
    if (remote === useHub) return
    suspend()
    remote = useHub
    initialized = true
    search = nodeId = runnerKey = ''
    result = null
    failed = false
    if (remote) void refresh(0)
  }

  async function trace(replay = false) {
    stop()
    await tick()
    if (!motion || reduced || !foreground() || active?.presence !== 'ONLINE') return
    const graph = panel.querySelector<HTMLElement>('.graph')!
    if (width <= 525 || !CSS.supports('offset-path', 'path("M0 0L1 1")')) {
      graph.querySelectorAll('[aria-pressed=true] strong').forEach((el, i) => {
        effects.push(el.animate([{ opacity: .55 }, { opacity: 1 }], { duration: 150, delay: 90 * i }))
      })
      return
    }
    // Only measure on interaction. The browser moves two fixed-size lights, never the graph.
    const bounds = graph.getBoundingClientRect()
    const top = bounds.top + graph.clientTop
    const origin = page.centers[page.nodes.indexOf(active)]
    const target = page.entries.findIndex(e => e.runner === current)
    const duration = replay ? 340 : 160
    const ports = Array.from(graph.querySelectorAll('.links'), el => el.getBoundingClientRect())
    graph.querySelectorAll<HTMLElement>('.pulse').forEach((dot, i) => {
      if (i && (!current || target < 0)) return
      const box = ports[i]
      const d = curve(i ? origin : .5, i ? (target + .5) / page.entries.length : origin, box.width, box.height)
      dot.style.left = box.left - bounds.left + 'px'
      dot.style.top = box.top - top + 'px'
      dot.style.offsetPath = `path("${d}")`
      effects.push(dot.animate([
        { offsetDistance: '0%', opacity: 0 }, { opacity: 1, offset: .12 },
        { opacity: 1, offset: .85 }, { offsetDistance: '100%', opacity: 0 },
      ], { duration, delay: i * (duration + 25), easing: 'cubic-bezier(.36,0,.45,1)' }))
    })
  }
  function choose(node: Branch, runner?: Endpoint) {
    nodeId = node.id
    runnerKey = runner?.key ?? ''
    void trace()
  }
  function move(event: KeyboardEvent, column: 'node' | 'runner') {
    if (event.altKey || event.ctrlKey || event.metaKey || !['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return
    event.preventDefault()
    const delta = event.key === 'ArrowUp' ? -1 : 1
    const index = (pos: number, count: number) => event.key === 'Home' ? 0 : event.key === 'End' ? count - 1
      : Math.max(0, Math.min(count - 1, pos + delta))
    if (column === 'node') choose(page.filtered[index(page.filtered.indexOf(active), page.filtered.length)])
    else if (!page.focus) {
      const items = page.entries.filter(entry => entry.runner)
      const entry = items[index(items.findIndex(entry => entry.runner === current), items.length)]
      if (entry) choose(entry.node, entry.runner)
    } else if (current) choose(active, page.runners[index(page.runners.indexOf(current), page.runners.length)])
    void tick().then(() => panel.querySelector<HTMLButtonElement>(`.${column}[aria-pressed="true"]`)?.focus())
  }
  const curve = (from: number, to: number, w = 100, h = 100) =>
    `M0 ${from * h} C${w * .48} ${from * h} ${w * .52} ${to * h} ${w} ${to * h}`
</script>

{#snippet pager(kind: 'node' | 'runner', start: number, count: number)}
  {#if count > PAGE_SIZE}
    {@const title = kind === 'node' ? (en ? 'Nodes' : '节点') : 'Runner'}
    <div class="pager">
      <button type="button" aria-label={title + (en ? ' previous' : '上一页')} disabled={!start}
        onclick={() => kind === 'node' ? choose(page.filtered[start - PAGE_SIZE]) : choose(active, page.runners[start - PAGE_SIZE])}>‹</button>
      <span>{title} {start + 1}–{Math.min(count, start + PAGE_SIZE)} / {count}</span>
      <button type="button" aria-label={title + (en ? ' next' : '下一页')} disabled={start + PAGE_SIZE >= count}
        onclick={() => kind === 'node' ? choose(page.filtered[start + PAGE_SIZE]) : choose(active, page.runners[start + PAGE_SIZE])}>›</button>
    </div>
  {/if}
{/snippet}

<section class="topology" bind:this={panel} bind:clientWidth={width} aria-label={en ? 'Runner topology' : '运行拓扑'}>
  <div class="toolbar">
    <h2>{en ? 'Runner topology' : '运行拓扑'}</h2>
    {#if configured}
      <div class="switch">
        <button type="button" aria-pressed={!remote} onclick={() => switchSource(false)}>{en ? 'Local' : '本机'}</button>
        <button type="button" aria-pressed={remote} onclick={() => switchSource(true)}>{en ? 'Mesh' : '网格'}</button>
      </div>
    {/if}
    {#if branches.length > 1 || total > PAGE_SIZE || search}
      <input type="search" placeholder={en ? 'Node or Runner' : '节点或 Runner'} aria-label={en ? 'Find node or Runner' : '查找节点或 Runner'} bind:value={search} oninput={stop} />
    {/if}
    <button type="button" disabled={reduced || !motion || active?.presence !== 'ONLINE'} onclick={() => trace(true)}>
      {en ? 'Trace path' : '查看路径'}
    </button>
    <button type="button" disabled={reduced} aria-pressed={motion && !reduced} onclick={() => { motion = !motion; stop() }}>
      {motion && !reduced ? (en ? 'Motion on' : '动效开') : (en ? 'Motion off' : '动效关')}
    </button>
    {#if remote || failed}
      <button type="button" disabled={waiting} onclick={() => refresh()}>{waiting ? '…' : en ? 'Refresh' : '刷新'}</button>
    {/if}
  </div>
  {#if failed}
    <p role="status">{en ? 'Hub data unavailable. Check the viewer in Mesh Observation.' : '无法读取 Hub 数据，请检查网格观测中的查看配置。'}
      <button type="button" onclick={onMesh}>{en ? 'Mesh Observation' : '网格观测'}</button>
    </p>
  {/if}
  {#if remote && result && result.total > result.limit}
    <div class="pager">
      <button type="button" disabled={waiting || !result.offset} onclick={() => refresh(Math.max(0, result!.offset - result!.limit))}>‹</button>
      {en ? 'Hub nodes (search this batch)' : 'Hub 节点（搜索当前批次）'} {result.offset + 1}–{result.offset + result.nodes.length} / {result.total}
      <button type="button" disabled={waiting || result.offset + result.limit >= result.total} onclick={() => refresh(result!.offset + result!.limit)}>›</button>
    </div>
  {/if}
  {#if active}
    <div class="columns" aria-hidden="true">
      <span>{remote ? 'Hub' : 'Agent'}{hubTime ? ' · ' + hubTime : ''}</span>
      <span>{en ? 'Node · Runners' : '节点 · Runner 数'}</span>
      <div><span>Runner</span><span>{en ? 'State' : '运行状态'}</span><span>{en ? 'Label' : '接单标签'}</span></div>
    </div>
    <div class="graph" style:--rows={page.size}>
      <i class="pulse" aria-hidden="true"></i><i class="pulse" aria-hidden="true"></i>
      <div class="origin">
        <img src={hub} alt="" />
        <strong>{remote ? (en ? 'Mesh Hub' : '网格 Hub') : (en ? 'Local Agent' : '本机 Agent')}</strong>
        {#if remote}
          <small>{online} / {branches.length} {en ? 'online' : '在线'}</small>
          {#if total}<small>{published} / {total} {en ? 'tagged' : '已加标签'}</small>{/if}
        {:else}
          <small>{!connected ? presence.OFFLINE : snapshot?.mesh_status ? connectorStateLabels[locale][snapshot.mesh_status.state] : en ? 'Local only' : '仅本机'}</small>
        {/if}
      </div>
      <svg class="links" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
        {#each page.nodes as node, i (node.id)}
          <path d={curve(.5, page.centers[i])} class:selected={node === active} class:live={node.presence === 'ONLINE'} />
        {/each}
      </svg>
      <div class="nodes">
        {#each page.nodes as node (node.id)}
          <button type="button" class="node" style:flex-grow={page.focus ? 1 : Math.max(1, node.runners.length)}
            aria-pressed={node === active} title={[node.name, node.id, node.parent].filter(Boolean).join(' · ')}
            onclick={() => choose(node)} onkeydown={e => move(e, 'node')}>
            <span class="device">
              <svg viewBox="0 0 48 42" aria-hidden="true">
                {#if node.os === 'linux'}
                  <path d="M3 9 32 3 45 9 17 16Z M3 9V31L17 39 45 33V9M17 16V39M3 16L17 24 45 17M3 24L17 32 45 25M21 19l13-3m-13 11 13-3m-13 11 13-3M38 15l4-1m-4 9 4-1m-4 9 4-1"/>
                {:else}
                  <path d="M3 7 36 3V28L3 33Z M7 10 32 7V25L7 29Z M14 32V36L9 39 21 41 29 38 21 36V30M36 3l4 3v24L6 35l-3-2 M11 15l4 3-4 4m7-1 6-1" />
                {/if}
              </svg>
              <span class="copy"><strong>{node.parent ? '↳ ' : ''}{node.name}</strong>
                <small class:warn={node.presence !== 'ONLINE'}>{node.os ? node.os + ' · ' : ''}{presence[node.presence]}{node.reported ? ' · ' + node.runnerCount : ''}</small>
              </span>
            </span>
          </button>
        {/each}
      </div>
      <svg class="links" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
        {#each page.entries as entry, i}
          {#if entry.runner}
            <path d={curve(page.centers[page.nodes.indexOf(entry.node)], (i + .5) / page.entries.length)}
              class:selected={entry.runner === current} class:live={entry.node.presence === 'ONLINE'} />
          {/if}
        {/each}
      </svg>
      <div class="endpoints">
        {#each page.entries as entry}
          {@const r = entry.runner}
          {#if r}
            <button type="button" class="runner" aria-pressed={r === current}
              title={entry.node.name + ' / ' + r.name} onclick={() => choose(entry.node, r)} onkeydown={e => move(e, 'runner')}>
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M2 4H22V20H2Z M6 9l3 3-3 3m6 0h5" /></svg>
              <strong>{remote && r.name.length > 17 ? r.name.slice(0, 9) + '…' + r.name.slice(-5) : r.name}</strong>
              <span class:warn={r.state === 'UNKNOWN' || r.state === 'REFUSED'}>{states[r.state] ?? states.UNKNOWN}</span>
              <span class:warn={r.label === 'failed' || r.label === 'unknown'}>{labels[r.label]}</span>
            </button>
          {:else}
            <small>{entry.node.reported ? (en ? 'No runners' : '暂无 Runner') : (en ? 'No current snapshot' : '暂无有效快照')}</small>
          {/if}
        {/each}
      </div>
    </div>
    <div class="controls">
      {@render pager('node', page.nodeStart, page.filtered.length)}
      {#if page.filtered.length > PAGE_SIZE && page.filtered.length <= 24}
        <div class="index" role="group" aria-label={en ? 'Jump to node' : '跳转到节点'}>
          {#each page.filtered as node, i (node.id)}
            <button type="button" class:warn={node.presence !== 'ONLINE'} aria-pressed={node === active}
              title={node.name + ' · ' + presence[node.presence]} aria-label={node.name + ' · ' + presence[node.presence]}
              onclick={() => choose(node)}>{String(i + 1).padStart(2, '0')}</button>
          {/each}
        </div>
      {/if}
      {@render pager('runner', page.runnerStart, page.runners.length)}
    </div>
    <div class="detail">
      <span>{active.parent ? active.parent + ' / ' : ''}{active.name}{current ? ' / ' + current.name : ''}</span>
      {#if active.presence !== 'ONLINE'}
        <small class="warn">{presence[active.presence]} · {en ? 'Current status unverified' : '当前状态待核验'}</small>
      {:else if current}
        <small>{current.state === 'BUSY' && current.label === 'absent'
          ? (en ? 'Job running · Admission label removed' : '任务仍在运行 · 接单标签已撤回')
          : (states[current.state] ?? states.UNKNOWN) + (en ? ' · Admission label ' : ' · 接单标签') + labels[current.label]}</small>
      {/if}
      {#if remote}
        <button type="button" onclick={onMesh}>{en ? 'Mesh Observation' : '网格观测'} ›</button>
      {:else if current}
        <button type="button" onclick={() => openRunner(current!.key)}>{en ? 'Runner details' : 'Runner 详情'} ›</button>
      {/if}
    </div>
  {:else if !failed}
    <p>{waiting ? (en ? 'Reading Hub…' : '正在读取 Hub…') : search ? (en ? 'No matches' : '无匹配结果') : (en ? 'No nodes' : '暂无节点')}</p>
  {/if}
</section>

<style>
  .topology {
    container-type: inline-size;
    min-width: 0;
    margin: 0 0 12px;
    border-block: 1px solid var(--border);
    --focus-ink: color-mix(in srgb, var(--primary) 55%, var(--text-bright));
    --rule-ink: color-mix(in srgb, var(--muted) 64%, transparent);
    background: radial-gradient(ellipse at 22% 42%, color-mix(in srgb, var(--primary) 9%, transparent), transparent 64%);
  }
  .topology button { box-shadow: none; letter-spacing: normal; transition: none; }
  .topology button:hover:not(:disabled) { border-color: var(--primary); }
  .toolbar, .controls, .pager, .detail, .switch { display: flex; align-items: center; gap: 6px; }
  .toolbar, .controls, .detail { flex-wrap: wrap; }
  .toolbar, .detail, p { padding: 8px 5px; }
  h2 { margin-right: auto; letter-spacing: .04em; }
  .toolbar input { width: 148px; }
  .toolbar button, .pager button, .detail button { padding: 3px 8px; min-height: 28px; }
  .switch { gap: 0; }
  .switch button[aria-pressed=true] { background: var(--primary); color: var(--primary-ink); }
  .graph, .columns {
    display: grid;
    grid-template-columns: 17% 10% 22% 10% 41%;
    border-top: 1px solid var(--rule);
    margin-right: 5px;
  }
  .graph {
    position: relative;
    height: max(144px, calc(var(--rows) * 51px));
    background: radial-gradient(circle, color-mix(in srgb, var(--primary) 11%, transparent) .8px, transparent 1px) 0 0 / 19px 19px;
  }
  .pulse {
    position: absolute; z-index: 1; pointer-events: none; opacity: 0;
    width: 6px; height: 6px; background: var(--text-bright); box-shadow: 0 0 8px 2px var(--primary);
  }
  .columns { color: var(--muted); font: 11px/2 var(--mono); }
  .columns > span:first-child { grid-column: 1 / 3; padding-left: 6px; }
  .columns > div { grid-column: 5; display: flex; gap: 8px; padding-inline: 10px; }
  .columns > div span:first-child { flex: 1; }
  .origin, .nodes, .endpoints { min-width: 0; display: flex; flex-direction: column; }
  .origin { justify-content: center; align-items: center; text-align: center; }
  .origin img { width: 92%; height: min(54%, 144px); object-fit: contain; }
  .origin strong { font-size: 15px; font-weight: 550; color: var(--focus-ink); }
  .origin small { overflow-wrap: anywhere; }
  .links { width: 100%; height: 100%; min-width: 0; }
  path { stroke: currentColor; stroke-width: 1.4; fill: none; }
  .links path { vector-effect: non-scaling-stroke; stroke: var(--rule-ink); stroke-width: 1; }
  .links .selected { stroke: var(--focus-ink); stroke-width: 2; }
  .links path:not(.live) { stroke: var(--warning); stroke-dasharray: 4 5; }
  .topology .node, .topology .runner {
    display: flex;
    align-items: center;
    text-align: start;
    min-width: 0;
    min-height: 0;
    padding: 0;
    border: none;
    background: none;
    flex: 1 1 0;
  }
  .device, .topology .runner {
    position: relative;
    width: 100%;
    gap: 8px;
    padding-inline: 10px;
    background: linear-gradient(90deg, var(--surface-strong), var(--surface));
    border-block: 1px solid var(--rule);
    max-height: 68px;
  }
  .device { display: flex; align-items: center; height: calc(100% - 6px); }
  .device svg { flex: none; width: min(25%, 50px); color: var(--muted); }
  .device::before, .device::after, .runner::before {
    content: ''; width: 6px; height: 6px; box-sizing: border-box;
    position: absolute; left: -3px; top: calc(50% - 3px); transform: rotate(45deg);
    border: 1px solid var(--muted); background: var(--bg);
  }
  .device::after { left: auto; right: -3px; }
  .node[aria-pressed=true] .device { background: var(--hover); border-color: var(--rule-ink); }
  .node[aria-pressed=true] .device::before, .node[aria-pressed=true] .device::after, .runner[aria-pressed=true]::before {
    background: var(--focus-ink); border-color: var(--focus-ink);
  }
  .node:hover .device, .topology .runner:hover { background-color: var(--hover); }
  .copy, .copy > *, .runner strong { display: block; min-width: 0; white-space: nowrap; text-overflow: ellipsis; overflow: hidden; }
  .graph strong { font-size: 14px; font-weight: 600; }
  .endpoints { display: grid; grid-auto-rows: 1fr; grid-template-columns: minmax(0, 1fr); align-items: center; }
  .topology .runner { height: calc(100% - 6px); font-size: 12px; }
  .runner strong { flex: 1; direction: ltr; text-align: left; }
  .runner svg { width: 17px; flex: none; }
  .runner span, .columns > div span:not(:first-child) { min-width: 22%; text-align: end; }
  .endpoints > small { flex: 1; display: grid; place-items: center; }
  .topology .runner[aria-pressed=true] {
    background: linear-gradient(97deg, var(--focus-ink), var(--primary));
    color: var(--primary-ink);
    box-shadow: 4px 0 0 -1px var(--primary);
  }
  .warn { color: var(--warning); }
  .runner[aria-pressed=true] .warn { color: inherit; }
  .detail { border-top: 1px solid var(--rule); gap: 6px 14px; }
  .detail span { overflow-wrap: anywhere; font-family: var(--mono); }
  .detail button { margin-left: auto; }
  .controls { justify-content: space-between; }
  .index { display: flex; flex-wrap: wrap; gap: 2px; padding: 4px; }
  .index button {
    padding: 0; min-height: 24px; min-width: 20px; font: 11px var(--mono);
    background: transparent; border: 1px solid transparent; border-bottom-color: var(--rule-ink);
  }
  .index button.warn { border-bottom: 2px dashed var(--warning); }
  .index button[aria-pressed=true] { color: var(--primary-ink); background: var(--focus-ink); }
  .pager { color: var(--muted); padding: 4px 5px; font: 12px var(--mono); }
  .pager button { font-size: 16px; min-width: 30px; }
  @container (max-width: 820px) {
    .graph, .columns { grid-template-columns: 16% 9% 22% 8% 45%; }
    .device, .topology .runner, .columns > div { padding-inline: 7px; gap: 5px; }
    .runner svg { display: none; }
    .graph strong { font-size: 13px; }
  }
  @container (max-width: 655px) {
    .graph, .columns { grid-template-columns: 15% 7% 22% 7% 49%; }
    .device svg { display: none; }
    .origin small { font-size: 10px; }
    .columns { font-size: 10px; }
  }
  @container (max-width: 525px) {
    .graph { display: flex; height: auto; flex-direction: column; margin: 0; }
    .origin { flex-direction: row; gap: 8px; flex-wrap: wrap; justify-content: start; }
    .origin img { width: 46px; height: 44px; }
    .columns, .links, .device::after, .pulse { display: none; }
    .nodes, .endpoints { padding-left: 12px; margin-left: 15px; border-left: 1px solid var(--rule-ink); }
    .endpoints { margin-left: 30px; gap: 4px; }
    .topology .node, .topology .runner { flex: none; min-height: 39px; }
    .copy { display: flex; gap: 8px; align-items: baseline; }
    .device { padding: 6px; }
    .toolbar input { flex: 1; min-width: 110px; }
  }
</style>
