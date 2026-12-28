<script lang="ts">
  import { onMount } from 'svelte'
  import type { Snippet } from 'svelte'
  import { getCurrentWindow } from '@tauri-apps/api/window'
  import type { Text } from './i18n'
  import { isCuffSfxEnabled, playCuffTick, toggleCuffSfx } from './cuffAudio'
  import type { CuffCondition } from './ChiralField.svelte'

  let {
    t,
    active,
    sidebarToggle,
    connected = false,
    cuffCondition = 'normal',
    modeLabel = '',
    zenEnabled = false,
    isEn = false,
    onToggleZen,
  }: {
    t: Text
    active: boolean
    sidebarToggle?: Snippet
    connected?: boolean
    cuffCondition?: CuffCondition
    modeLabel?: string
    zenEnabled?: boolean
    isEn?: boolean
    onToggleZen?: () => void
  } = $props()

  let maximized = $state(false)
  let failure = $state('')
  let sfxOn = $state(isCuffSfxEnabled())
  const appWindow = $derived(active ? getCurrentWindow() : undefined)

  const conditionCode = $derived(
    !connected
      ? 'LINK // OFFLINE'
      : zenEnabled
        ? 'ZEN // ISOLATED'
        : cuffCondition === 'busy'
          ? 'CARGO // BUSY'
          : cuffCondition === 'cooling'
            ? 'TIMEFALL // GUARD'
            : 'CHIRAL // SYNCED',
  )

  onMount(() => {
    const current = appWindow
    if (!current) return
    const refresh = async () => { maximized = await current.isMaximized() }
    let disposed = false
    const cleanup: (() => void)[] = []
    const keep = (stop: () => void) => { if (disposed) stop(); else cleanup.push(stop) }
    void current.onResized(() => void refresh().catch(report)).then(keep).then(refresh).catch(report)
    return () => { disposed = true; cleanup.forEach((stop) => stop()) }
  })

  function report(error: unknown) { failure = String(error) }
  async function operate(action: 'minimize' | 'toggleMaximize' | 'close') {
    failure = ''
    try { await appWindow?.[action]() }
    catch (error) { report(error) }
  }

  function handleSfxClick() {
    sfxOn = toggleCuffSfx()
  }
</script>

<header class="titlebar">
  <div class="titlebar-rail" class:has-sidebar={sidebarToggle !== undefined} data-tauri-drag-region>
    {#if sidebarToggle}
      {@render sidebarToggle()}
    {/if}
    <div class="titlebar-brand-inline" data-tauri-drag-region>
      <span class="titlebar-brand-badge">BRIDGES</span>
      <span class="titlebar-brand-name">RUNNERMESH</span>
    </div>
  </div>

  <div class="titlebar-drag" data-tauri-drag-region>
    <div class="titlebar-telemetry" data-tauri-drag-region>
      <span>{conditionCode}</span>
      {#if modeLabel}
        <span>// {modeLabel.toUpperCase()}</span>
      {/if}
      {#if failure}<span role="alert" title={failure}>{t.windowError}</span>{/if}
    </div>

    <div class="titlebar-controls">
      {#if connected && onToggleZen}
        <button
          type="button"
          class="cuff-pill"
          class:active-zen={zenEnabled}
          aria-pressed={zenEnabled}
          onmouseenter={playCuffTick}
          onclick={onToggleZen}
          title={isEn ? 'Toggle Zen Isolation Override' : '切换 ZEN 静默隔离覆盖'}
        >
          {zenEnabled ? 'ZEN // ON' : 'ZEN // OFF'}
        </button>
      {/if}
      <button
        type="button"
        class="cuff-pill"
        aria-pressed={sfxOn}
        onmouseenter={playCuffTick}
        onclick={handleSfxClick}
        title={isEn ? 'Toggle Cuff-Link Procedural UI Sound' : '切换铐环电子合成微音效'}
      >
        {sfxOn ? 'SFX // ON' : 'SFX // OFF'}
      </button>
    </div>
  </div>

  {#if active}
    <div class="window-actions">
      <button class="window-action" type="button" aria-label={t.minimize} title={t.minimize} onclick={() => operate('minimize')}>
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M3 8.5h10" /></svg>
      </button>
      <button class="window-action" type="button" aria-label={maximized ? t.restore : t.maximize} title={maximized ? t.restore : t.maximize} onclick={() => operate('toggleMaximize')}>
        <svg viewBox="0 0 16 16" aria-hidden="true">
          {#if maximized}<path d="M5.5 2.5h8v8m-11-5h8v8h-8z" />{:else}<path d="M3.5 3.5h9v9h-9z" />{/if}
        </svg>
      </button>
      <button class="window-action window-close" type="button" aria-label={t.closeWindow} title={t.closeWindow} onclick={() => operate('close')}>
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m3.5 3.5 9 9m0-9-9 9" /></svg>
      </button>
    </div>
  {/if}
  <div class="titlebar-ruler" aria-hidden="true"></div>
</header>
