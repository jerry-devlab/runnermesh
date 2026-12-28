<!-- Cuff-Link Wrist Terminal Tray HUD. Preserves ResizeObserver fitTray & acceptance hooks. -->
<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { call, closeTray, fitTray, openTrayDestination, trayBounds, traySnapshot } from './bridge'
  import type { TrayDestination, TraySnapshot, UserModeKey } from './bridge'
  import { fleetLabels, fleetOrder, fleetOverview, runnerMemory } from './fleet'
  import { playCuffSweep, playCuffTick } from './cuffAudio'

  let data = $state<TraySnapshot>()
  let feedback = $state('')
  let cmdBusy = $state(false)
  let disposed = false
  let polling = false
  let panel: HTMLElement
  let width = $state<number>()
  let maxHeight = $state<number>()
  let priorityLimit = $state(3)
  let showQuickModes = $state(true)
  let clipped = $state(false)
  let lastHeight = 0
  let layoutPending = false
  let layoutRunning = false
  let suppressResizeObserver = false
  let resizeObserver: ResizeObserver | null = null
  const overview = $derived(fleetOverview(data?.records ?? [], data?.services ?? [], data?.observed_at_ms ?? Date.now()))
  const priority = $derived(data?.connected ? overview.priority.slice(0, priorityLimit) : [])
  const zen = $derived(data?.snapshot?.zen === 'enabled')
  const currentMode = $derived(data?.snapshot?.user_mode ?? 'auto')
  const shortLabels = { listening: '监听', busy: '忙碌', draining: '排空', attention: '需处理', stopped: '已停用' }
  const modes: Record<string, string> = { auto: '自动', work: '工作', gaming: '游戏', idle: '空闲', maintenance: '维护', 'force-ci': '强制 CI' }
  const quickModes = [
    ['auto', 'AUTO'],
    ['work', 'WORK'],
    ['gaming', 'GAME'],
  ] as const satisfies readonly (readonly [UserModeKey, string])[]

  function observeResize(node: HTMLElement) {
    resizeObserver?.observe(node)
    return {
      destroy() {
        resizeObserver?.unobserve(node)
      },
    }
  }

  $effect(() => {
    const theme = data?.snapshot?.effective_ui_preferences.theme
    document.documentElement.dataset.theme = theme === 'dark' || theme === 'light' ? theme : 'system'
  })

  onMount(() => {
    const observer = new ResizeObserver(() => {
      if (!suppressResizeObserver) requestLayout()
    })
    resizeObserver = observer
    for (const section of panel.querySelectorAll('.tray-brand, .tray-status, .tray-overview, .tray-actions, .cuff-quick-modes, .tray-feedback')) {
      observer.observe(section)
    }
    void trayBounds().then((bounds) => {
      if (disposed) return
      width = bounds.width
      maxHeight = bounds.max_height
      requestLayout()
    }).catch((error) => { feedback = String(error) })
    void refresh()
    const timer = window.setInterval(() => { void refresh() }, 750)
    return () => {
      disposed = true
      resizeObserver = null
      observer.disconnect()
      window.clearInterval(timer)
    }
  })

  $effect(() => {
    void data
    void feedback
    requestLayout()
  })

  function requestLayout() {
    layoutPending = true
    if (!layoutRunning && maxHeight !== undefined && !disposed) void sizeToContent()
  }

  async function sizeToContent() {
    layoutRunning = true
    suppressResizeObserver = true
    try {
      while (layoutPending && maxHeight !== undefined && !disposed) {
        layoutPending = false
        const budget = maxHeight
        priorityLimit = 3
        showQuickModes = true
        clipped = false
        await tick()
        if (disposed) return
        if (priority.length > 1 && panel.getBoundingClientRect().height > budget) {
          priorityLimit = 1
          await tick()
        }
        if (disposed) return
        if (priority.length && panel.getBoundingClientRect().height > budget) {
          priorityLimit = 0
          await tick()
        }
        if (disposed) return
        if (showQuickModes && data?.connected && data.snapshot && panel.getBoundingClientRect().height > budget) {
          showQuickModes = false
          await tick()
        }
        if (disposed) return
        const natural = panel.getBoundingClientRect().height
        clipped = natural > budget
        const height = Math.min(Math.ceil(natural), budget)
        if (height !== lastHeight) {
          await fitTray(height)
          lastHeight = height
        }
      }
    } catch (error) {
      if (!disposed) console.error('RunnerMesh tray layout', error)
    } finally {
      layoutRunning = false
      requestAnimationFrame(() => {
        if (!layoutRunning) suppressResizeObserver = false
      })
    }
  }

  async function refresh() {
    if (polling) return
    polling = true
    try {
      const snapshot = await traySnapshot()
      if (!disposed) data = snapshot
    } catch (error) {
      if (!disposed) feedback = String(error)
    } finally { polling = false }
  }

  function navigate(destination?: TrayDestination) {
    playCuffSweep(true)
    void openTrayDestination(destination).catch((error) => { feedback = String(error) })
  }

  async function quickSwitchMode(mode: UserModeKey) {
    if (!data?.connected || cmdBusy) return
    cmdBusy = true
    feedback = ''
    playCuffSweep(true)
    try {
      await call({ action: 'mode', mode }, 'accepted')
      await refresh()
    } catch (err) {
      feedback = err instanceof Error ? err.message : String(err)
    } finally {
      cmdBusy = false
    }
  }

  async function quickToggleZen() {
    if (!data?.connected || cmdBusy) return
    cmdBusy = true
    feedback = ''
    playCuffSweep(!zen)
    try {
      await call({ action: 'zen', zen: zen ? 'disabled' : 'enabled' }, 'accepted')
      await refresh()
    } catch (err) {
      feedback = err instanceof Error ? err.message : String(err)
    } finally {
      cmdBusy = false
    }
  }
</script>

<svelte:window onkeydown={(event) => { if (event.key === 'Escape') void closeTray() }} />

<section
  class="tray-panel"
  aria-label="RunnerMesh 状态面板"
  bind:this={panel}
  style:inline-size={width === undefined ? undefined : width + 'px'}
  style:max-height={clipped ? maxHeight + 'px' : undefined}
  class:clipped
>
  <header class="tray-brand">
    <svg class="cuff-mark" viewBox="0 0 28 28" aria-hidden="true">
      <circle cx="14" cy="14" r="11" fill="none" stroke="var(--accent)" stroke-width="1.8" stroke-dasharray="16 4" />
      <circle cx="14" cy="14" r="4" fill="var(--accent)" />
    </svg>
    <div>
      <div class="cuff-kicker">BRIDGES // CUFF-LINK</div>
      <h1>RunnerMesh</h1>
    </div>
    <button class="subtle close-x" type="button" aria-label="关闭状态面板" onclick={() => closeTray()}>×</button>
  </header>

  <div class="tray-status" class:warn={!data?.connected} class:zen-on={zen} role="status">
    <span class="dot" class:offline={!data?.connected}></span>
    <strong>{data ? data.connected ? 'Agent 在线' : 'Agent 未连接' : '正在连接 Agent'}</strong>
    {#if data?.snapshot}<small>{modes[data.snapshot.user_mode] ?? data.snapshot.user_mode}{zen ? ' · ZEN' : ''}</small>{/if}
  </div>

  {#if showQuickModes && data?.connected && data.snapshot}
    <div class="cuff-quick-modes" role="group" aria-label="快捷工作模式" use:observeResize>
      {#each quickModes as [mKey, mTag]}
        <button
          type="button"
          class:mode-active={currentMode === mKey && !zen}
          disabled={cmdBusy}
          onmouseenter={playCuffTick}
          onclick={() => void quickSwitchMode(mKey)}
        >
          {mTag}
        </button>
      {/each}
      <button
        type="button"
        class:zen-active={zen}
        disabled={cmdBusy}
        onmouseenter={playCuffTick}
        onclick={() => void quickToggleZen()}
      >
        {zen ? 'ZEN ON' : 'ZEN'}
      </button>
    </div>
  {/if}

  <section class="tray-overview" aria-label="在管 Runner 汇总">
    <div class="tray-line">
      <strong data-managed-count>
        {data?.observed_at_ms ? overview.fleet.length ? overview.fleet.length + ' 台在管' : '暂无在管 Runner' : '等待 Runner 状态'}
      </strong>
      {#if data?.observed_at_ms}<small>{data.connected ? 'CHIRAL LIVE' : '上次已知'}</small>{/if}
    </div>
    {#if overview.fleet.length}
      <div class="tray-counts">
        {#each fleetOrder as bucket}
          <button
            type="button"
            data-bucket={bucket}
            disabled={overview.counts[bucket] === 0}
            onmouseenter={playCuffTick}
            onclick={() => navigate({ page: 'runners', bucket })}
          >
            <strong>{overview.counts[bucket]}</strong>
            <small>{shortLabels[bucket]}</small>
          </button>
        {/each}
      </div>
    {/if}
  </section>

  {#if priority.length}
    <section class="tray-priority" aria-label="优先 Runner">
      <div class="tray-line">
        <strong>{overview.fleet.length === 1 ? 'PORTER UNIT' : 'PRIORITY UNITS'}</strong>
        {#if overview.priorityCount > priority.length}<small>{priority.length} / {overview.priorityCount}</small>{/if}
      </div>
      {#each priority as row (row.runner.local_runner_key)}
        {@const bytes = data?.connected ? runnerMemory(row.runner, row.service, data.observed_at_ms ?? Date.now()) : undefined}
        <button
          class="tray-runner"
          type="button"
          data-runner-key={row.runner.local_runner_key}
          onmouseenter={playCuffTick}
          onclick={() => navigate({ page: 'runners', bucket: 'all', runner_key: row.runner.local_runner_key })}
        >
          <span>
            <strong>{row.runner.expected_runner_name}</strong>
            <small>{row.service?.service_state === 'running' ? 'SCM · ' : ''}{bytes === undefined ? (data?.connected ? '内存待核验' : '资源已过期') : (bytes / 1048576).toFixed(1) + ' MiB'}</small>
          </span>
          <span class="state" data-status={row.bucket}>{fleetLabels[row.bucket]}</span>
        </button>
      {/each}
    </section>
  {/if}

  {#if feedback}<p class="tray-feedback" role="status" use:observeResize>{feedback}</p>{/if}

  <div class="tray-actions">
    <button class="primary" type="button" onmouseenter={playCuffTick} onclick={() => navigate({ page: 'overview' })}>打开概览</button>
    {#if !data?.connected}
      <button type="button" onmouseenter={playCuffTick} onclick={() => navigate({ page: 'connection' })}>连接诊断</button>
    {:else if overview.fleet.length}
      <button type="button" onmouseenter={playCuffTick} onclick={() => navigate({ page: 'runners', bucket: 'all' })}>全部 Runner</button>
    {:else}
      <button type="button" onmouseenter={playCuffTick} onclick={() => navigate({ page: 'discover' })}>查看发现结果</button>
    {/if}
  </div>
</section>

<style>
  .tray-panel {
    display: grid;
    align-content: start;
    gap: 7px;
    padding: 11px 12px;
    border: 1px solid var(--accent);
    background: var(--surface-strong);
  }
  .tray-panel.clipped { overflow: auto; }
  .tray-brand { display: flex; align-items: center; gap: 9px; padding-bottom: 5px; border-bottom: 1px solid var(--rule); }
  .cuff-mark { width: 26px; height: 26px; flex: none; }
  .cuff-kicker { font: 700 9.5px/1 var(--mono); letter-spacing: 0.2em; color: var(--accent); }
  .tray-brand h1 { font-size: 15px; letter-spacing: 0.14em; font-weight: 600; }
  .close-x { margin-left: auto; font-size: 16px; min-height: 24px; padding: 0 6px; }

  .tray-status {
    display: flex;
    gap: 8px;
    align-items: center;
    min-height: 26px;
    padding: 4px 9px;
    border-left: 3px solid var(--good);
    background: var(--good-soft);
    color: var(--good);
  }
  .tray-status.warn { color: var(--warning); background: var(--warning-soft); border-left-color: var(--warning); }
  .tray-status.zen-on { color: var(--warning); background: var(--warning-soft); border-left-color: var(--warning); }
  .tray-status small { margin-left: auto; font-family: var(--mono); font-size: 11px; }

  .cuff-quick-modes {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 4px;
  }
  .cuff-quick-modes button {
    min-height: 24px;
    padding: 2px 4px;
    font: 700 10.5px/1 var(--mono);
    letter-spacing: 0.08em;
    background: var(--sidebar);
    color: var(--muted);
    border: 1px solid var(--rule);
  }
  .cuff-quick-modes button.mode-active {
    background: var(--accent);
    color: var(--primary-ink);
    border-color: var(--accent);
  }
  .cuff-quick-modes button.zen-active {
    background: var(--warning);
    color: #020910;
    border-color: var(--warning);
  }

  .tray-overview {
    display: grid;
    gap: 4px;
    padding: 6px 8px;
    border-top: 1px solid var(--border);
    border-bottom: 1px solid var(--rule);
    background: var(--sidebar);
  }
  .tray-line { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
  .tray-line strong { font-size: 11.5px; letter-spacing: 0.06em; }
  .tray-line small { font: 600 10px/1 var(--mono); color: var(--accent); }
  .tray-counts { display: grid; grid-template-columns: repeat(5, minmax(0, 1fr)); gap: 3px; }
  .tray-counts button {
    display: grid;
    place-items: center;
    gap: 0;
    padding: 3px 1px;
    min-width: 0;
    border: 1px solid var(--rule);
    background: var(--surface);
  }
  .tray-counts button:hover:not(:disabled) {
    background: var(--accent);
    color: var(--primary-ink);
  }
  .tray-counts button:hover:not(:disabled) :is(strong, small) { color: var(--primary-ink); }
  .tray-counts button strong { font: 300 16px/1.1 var(--mono); font-variant-numeric: tabular-nums; }
  .tray-counts button[data-bucket='attention'] strong, .state[data-status='attention'] { color: var(--warning); }

  .tray-priority > .tray-line { padding-inline: 2px; margin-bottom: 2px; }
  .tray-runner {
    position: relative;
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    padding: 5px 7px;
    border: 0;
    border-bottom: 1px solid var(--rule);
    border-left: 2px solid var(--accent);
    background: var(--sidebar);
    text-align: start;
    overflow: hidden;
  }
  .tray-runner:hover {
    background: var(--accent);
    color: var(--primary-ink);
  }
  .tray-runner:hover :is(strong, small, .state) { color: var(--primary-ink); }
  .tray-runner strong, .tray-runner small { display: block; }
  .tray-runner strong { font-size: 12px; overflow-wrap: anywhere; }
  .state { font: 600 10.5px/1 var(--mono); flex: none; }
  .state[data-status='listening'] { color: var(--good); }
  .state[data-status='busy'] { color: var(--accent); }
  .tray-actions { display: flex; flex-wrap: wrap; gap: 6px; padding-top: 2px; }
  .tray-actions button { flex: 1; white-space: nowrap; }
  .tray-feedback { color: var(--warning); font-size: 11px; overflow-wrap: anywhere; }
</style>
