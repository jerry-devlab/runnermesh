// Procedural Web Audio API Cuff-Link UI SFX Synthesizer (zero audio assets, zero network).
const STORAGE_KEY = 'runnermesh.cuff.sfx'

let ctx: AudioContext | null = null
let enabled = typeof localStorage !== 'undefined' && localStorage.getItem(STORAGE_KEY) === 'true'
let lastTickMs = 0

function ensureCtx(): AudioContext | null {
  if (!enabled || typeof window === 'undefined') return null
  if (!ctx) {
    const AC = window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext
    if (!AC) return null
    ctx = new AC()
  }
  if (ctx.state === 'suspended') {
    void ctx.resume().catch(() => {})
  }
  return ctx
}

export function isCuffSfxEnabled(): boolean {
  return enabled
}

export function toggleCuffSfx(): boolean {
  enabled = !enabled
  if (typeof localStorage !== 'undefined') {
    localStorage.setItem(STORAGE_KEY, String(enabled))
  }
  if (enabled) {
    playCuffSweep(true)
  }
  return enabled
}

/** Crisp 20ms high-frequency Bridges reticle tick on item hover/focus. */
export function playCuffTick(): void {
  const nowMs = typeof performance !== 'undefined' ? performance.now() : Date.now()
  if (nowMs - lastTickMs < 28) return
  lastTickMs = nowMs
  const ac = ensureCtx()
  if (!ac) return
  const t = ac.currentTime
  const osc = ac.createOscillator()
  const gain = ac.createGain()
  osc.type = 'sine'
  osc.frequency.setValueAtTime(1920, t)
  osc.frequency.exponentialRampToValueAtTime(880, t + 0.02)
  gain.gain.setValueAtTime(0.036, t)
  gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.022)
  osc.connect(gain).connect(ac.destination)
  osc.start(t)
  osc.stop(t + 0.024)
}

/** Dual-harmonic Cuff-Link holographic projection sweep on tab/mode transition. */
export function playCuffSweep(up = true): void {
  const ac = ensureCtx()
  if (!ac) return
  const t = ac.currentTime
  const fStart = up ? 480 : 1040
  const fEnd = up ? 1160 : 440

  const osc1 = ac.createOscillator()
  const osc2 = ac.createOscillator()
  const gain = ac.createGain()
  osc1.type = 'triangle'
  osc2.type = 'sine'
  osc1.frequency.setValueAtTime(fStart, t)
  osc1.frequency.exponentialRampToValueAtTime(fEnd, t + 0.09)
  osc2.frequency.setValueAtTime(fStart * 1.5, t)
  osc2.frequency.exponentialRampToValueAtTime(fEnd * 1.5, t + 0.09)

  gain.gain.setValueAtTime(0.042, t)
  gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.095)
  osc1.connect(gain)
  osc2.connect(gain)
  gain.connect(ac.destination)
  osc1.start(t)
  osc2.start(t)
  osc1.stop(t + 0.1)
  osc2.stop(t + 0.1)
}

/** Odradek radar shockwave pulse sound on scan/audit/engage completion. */
export function playOdradekPulse(): void {
  const ac = ensureCtx()
  if (!ac) return
  const t = ac.currentTime
  const osc = ac.createOscillator()
  const gain = ac.createGain()
  osc.type = 'triangle'
  osc.frequency.setValueAtTime(1420, t)
  osc.frequency.exponentialRampToValueAtTime(320, t + 0.21)
  gain.gain.setValueAtTime(0.055, t)
  gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.22)
  osc.connect(gain).connect(ac.destination)
  osc.start(t)
  osc.stop(t + 0.23)
}

export interface HoldChargeSound {
  update(progressPct: number): void
  stop(completed: boolean): void
}

const MAX_HOLD_CHARGE_SECS = 5.0

/** Rising frequency synthesizer for Bridges Hold-to-Engage triggers. */
export function startHoldChargeSound(): HoldChargeSound {
  const ac = ensureCtx()
  if (!ac) {
    return {
      update() {},
      stop() {},
    }
  }
  const t = ac.currentTime
  const osc = ac.createOscillator()
  const gain = ac.createGain()
  osc.type = 'sawtooth'
  osc.frequency.setValueAtTime(220, t)
  gain.gain.setValueAtTime(0.024, t)
  osc.connect(gain).connect(ac.destination)
  osc.start(t)
  // Failsafe upper bound so an interrupted caller can never leave a stuck tone.
  osc.stop(t + MAX_HOLD_CHARGE_SECS)
  let stopped = false

  osc.onended = () => {
    stopped = true
    try {
      osc.disconnect()
      gain.disconnect()
    } catch {
      // ignore already-disconnected nodes
    }
  }

  return {
    update(pct: number) {
      if (stopped) return
      const clamped = Math.max(0, Math.min(100, pct))
      osc.frequency.setValueAtTime(220 + clamped * 7.4, ac.currentTime)
    },
    stop(completed: boolean) {
      if (stopped) return
      stopped = true
      try {
        const now = ac.currentTime
        gain.gain.cancelScheduledValues(now)
        gain.gain.setValueAtTime(0.024, now)
        gain.gain.exponentialRampToValueAtTime(0.0001, now + 0.03)
        osc.stop(now + 0.035)
      } catch {
        // ignore already-stopped oscillator
      }
      if (completed) playOdradekPulse()
    },
  }
}
