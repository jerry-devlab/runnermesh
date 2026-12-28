<script lang="ts">
  import { playCuffTick, startHoldChargeSound, type HoldChargeSound } from './cuffAudio'
  import { prefersReducedMotion } from './cuffMotion'

  let {
    label,
    tag = 'HOLD',
    disabled = false,
    holdMs = 460,
    onEngage,
  }: {
    label: string
    tag?: string
    disabled?: boolean
    holdMs?: number
    onEngage: () => void
  } = $props()

  let pct = $state(0)
  let rafId = 0
  let chargeAudio: HoldChargeSound | null = null
  let engagedLock = false

  function beginHold(e: PointerEvent) {
    if (disabled || e.button !== 0) return
    if (prefersReducedMotion()) {
      onEngage()
      return
    }
    engagedLock = false
    cancelAnimationFrame(rafId)
    chargeAudio?.stop(false)
    chargeAudio = startHoldChargeSound()
    const started = performance.now()
    const initialPct = pct

    function step(now: number) {
      const elapsed = now - started
      pct = Math.min(100, initialPct + (elapsed / holdMs) * 100)
      chargeAudio?.update(pct)
      if (pct >= 100) {
        engagedLock = true
        chargeAudio?.stop(true)
        chargeAudio = null
        onEngage()
        window.setTimeout(() => {
          pct = 0
          engagedLock = false
        }, 480)
        return
      }
      rafId = requestAnimationFrame(step)
    }
    rafId = requestAnimationFrame(step)
  }

  function releaseHold() {
    cancelAnimationFrame(rafId)
    if (engagedLock) return
    chargeAudio?.stop(false)
    chargeAudio = null
    if (pct <= 0) return

    function decay() {
      pct = Math.max(0, pct - 9)
      if (pct > 0) rafId = requestAnimationFrame(decay)
    }
    rafId = requestAnimationFrame(decay)
  }

  function onKeyDown(e: KeyboardEvent) {
    if (disabled) return
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault()
      chargeAudio?.stop(true)
      onEngage()
    }
  }
</script>

<button
  type="button"
  class="primary ds-hold-btn"
  {disabled}
  aria-label={label}
  style:--hold-pct={`${pct.toFixed(1)}%`}
  onmouseenter={playCuffTick}
  onpointerdown={beginHold}
  onpointerup={releaseHold}
  onpointerleave={releaseHold}
  onpointercancel={releaseHold}
  onkeydown={onKeyDown}
>
  <span class="ds-hold-fill" aria-hidden="true"></span>
  <span class="ds-hold-content">
    <span>{label}</span>
    <small class="ds-hold-tag">{pct > 0 && pct < 100 ? `${Math.round(pct)}%` : tag}</small>
  </span>
</button>
