<script lang="ts">
  import { onMount } from 'svelte'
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
  let resetTimerId = 0
  let chargeAudio: HoldChargeSound | null = null
  let engagedLock = false
  let unmounted = false

  function clearResetTimer() {
    if (resetTimerId !== 0) {
      window.clearTimeout(resetTimerId)
      resetTimerId = 0
    }
  }

  function scheduleEngageReset() {
    clearResetTimer()
    resetTimerId = window.setTimeout(() => {
      resetTimerId = 0
      if (unmounted) return
      pct = 0
      engagedLock = false
    }, 480)
  }

  function abortHoldImmediate() {
    cancelAnimationFrame(rafId)
    rafId = 0
    clearResetTimer()
    chargeAudio?.stop(false)
    chargeAudio = null
    engagedLock = false
    if (!unmounted) pct = 0
  }

  onMount(() => {
    const onWindowBlur = () => abortHoldImmediate()
    window.addEventListener('blur', onWindowBlur)
    return () => {
      unmounted = true
      window.removeEventListener('blur', onWindowBlur)
      abortHoldImmediate()
    }
  })

  $effect(() => {
    if (disabled && (pct > 0 || chargeAudio !== null || rafId !== 0)) {
      abortHoldImmediate()
    }
  })

  function beginHold(e: PointerEvent) {
    if (unmounted || disabled || engagedLock || e.button !== 0) return
    if (prefersReducedMotion()) {
      engagedLock = true
      onEngage()
      scheduleEngageReset()
      return
    }
    clearResetTimer()
    cancelAnimationFrame(rafId)
    chargeAudio?.stop(false)
    chargeAudio = startHoldChargeSound()
    const started = performance.now()
    const initialPct = pct

    function step(now: number) {
      if (unmounted || disabled) {
        abortHoldImmediate()
        return
      }
      const elapsed = now - started
      pct = Math.min(100, initialPct + (elapsed / holdMs) * 100)
      chargeAudio?.update(pct)
      if (pct >= 100) {
        rafId = 0
        engagedLock = true
        chargeAudio?.stop(true)
        chargeAudio = null
        onEngage()
        scheduleEngageReset()
        return
      }
      rafId = requestAnimationFrame(step)
    }
    rafId = requestAnimationFrame(step)
  }

  function releaseHold() {
    cancelAnimationFrame(rafId)
    rafId = 0
    if (unmounted || engagedLock) return
    chargeAudio?.stop(false)
    chargeAudio = null
    if (pct <= 0) return

    function decay() {
      if (unmounted || engagedLock) return
      pct = Math.max(0, pct - 9)
      if (pct > 0) rafId = requestAnimationFrame(decay)
      else rafId = 0
    }
    rafId = requestAnimationFrame(decay)
  }

  function onKeyDown(e: KeyboardEvent) {
    if (unmounted || disabled || e.repeat || engagedLock) return
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault()
      cancelAnimationFrame(rafId)
      rafId = 0
      engagedLock = true
      if (chargeAudio) {
        chargeAudio.stop(true)
        chargeAudio = null
      }
      pct = 100
      onEngage()
      scheduleEngageReset()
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
