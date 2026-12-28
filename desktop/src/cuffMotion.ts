// GSAP Holographic Choreography Engine for RunnerMesh Cuff-Link UI.
import gsap from 'gsap'

const GLYPHS = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789//+#=:'

export function prefersReducedMotion(): boolean {
  return (
    typeof window !== 'undefined'
    && typeof window.matchMedia === 'function'
    && window.matchMedia('(prefers-reduced-motion: reduce)').matches
  )
}

let activeTimeline: gsap.core.Timeline | null = null
let reducedMotionListenerBound = false

function flushActiveTimeline(): void {
  if (activeTimeline) {
    activeTimeline.progress(1).kill()
    activeTimeline = null
  }
}

function ensureReducedMotionGuard(): void {
  if (
    reducedMotionListenerBound
    || typeof window === 'undefined'
    || typeof window.matchMedia !== 'function'
  ) {
    return
  }
  reducedMotionListenerBound = true
  const mq = window.matchMedia('(prefers-reduced-motion: reduce)')
  mq.addEventListener('change', (e) => {
    if (e.matches) {
      flushActiveTimeline()
    }
  })
}

/**
 * Runs a 4-stage Death Stranding Cuff-Link holographic materialization timeline:
 * 1. Horizontal laser hairlines shoot outward (expo.out)
 * 2. 2-frame optical shutter projection lock-in
 * 3. Floating holographic panels stagger into focus
 * 4. Vertical hanging chiral strands drip downward
 */
export function choreographHoloView(root: HTMLElement | null | undefined): void {
  ensureReducedMotionGuard()
  flushActiveTimeline()
  if (!root || prefersReducedMotion()) return

  const hairlines = root.querySelectorAll<HTMLElement>('.ds-hairline')
  const panels = root.querySelectorAll<HTMLElement>('.card, .summary, .ds-drawer, .ds-topo-frame')
  const strands = root.querySelectorAll<HTMLElement>('.ds-strand-drop')

  gsap.killTweensOf(root)
  if (hairlines.length) gsap.killTweensOf(hairlines)
  if (panels.length) gsap.killTweensOf(panels)
  if (strands.length) gsap.killTweensOf(strands)

  const tl = gsap.timeline({
    onComplete() {
      if (activeTimeline === tl) activeTimeline = null
    },
  })
  activeTimeline = tl

  tl.fromTo(
    root,
    { opacity: 0.42 },
    { opacity: 1, duration: 0.16, ease: 'steps(3)', clearProps: 'opacity' },
    0,
  )

  if (hairlines.length) {
    tl.fromTo(
      hairlines,
      { scaleX: 0.06, opacity: 0.25 },
      {
        scaleX: 1,
        opacity: 1,
        duration: 0.34,
        stagger: 0.03,
        ease: 'expo.out',
        clearProps: 'transform,opacity',
      },
      0,
    )
  }

  if (panels.length) {
    tl.fromTo(
      panels,
      { y: 8, opacity: 0 },
      {
        y: 0,
        opacity: 1,
        duration: 0.26,
        stagger: 0.024,
        ease: 'power3.out',
        clearProps: 'transform,opacity',
      },
      0.03,
    )
  }

  if (strands.length) {
    tl.fromTo(
      strands,
      { scaleY: 0, opacity: 0 },
      {
        scaleY: 1,
        opacity: 1,
        duration: 0.52,
        stagger: 0.04,
        ease: 'expo.out',
        clearProps: 'transform,opacity',
      },
      0.07,
    )
  }
}

/**
 * Svelte action (`use:scrambleDecode={text}`) that decodes telemetry headings
 * character-by-character like a Bridges Cuff-Link holographic terminal.
 */
export function scrambleDecode(node: HTMLElement, initialText: string) {
  let tween: gsap.core.Tween | null = null
  let lastText = initialText

  function run(target: string) {
    tween?.kill()
    if (prefersReducedMotion() || !target) {
      node.textContent = target
      return
    }
    const chars = Array.from(target)
    const state = { p: 0 }
    tween = gsap.to(state, {
      p: 1,
      duration: 0.28,
      ease: 'power2.out',
      onUpdate() {
        const locked = Math.floor(state.p * chars.length)
        let out = ''
        for (let i = 0; i < chars.length; i++) {
          const ch = chars[i]
          if (i < locked || ch === ' ' || ch === '·') {
            out += ch
          } else {
            out += GLYPHS[(Math.random() * GLYPHS.length) | 0]
          }
        }
        node.textContent = out
      },
      onComplete() {
        node.textContent = target
      },
    })
  }

  const mq =
    typeof window !== 'undefined' && typeof window.matchMedia === 'function'
      ? window.matchMedia('(prefers-reduced-motion: reduce)')
      : null
  const onMqChange = (e: MediaQueryListEvent) => {
    if (e.matches) {
      tween?.kill()
      tween = null
      node.textContent = lastText
    }
  }
  mq?.addEventListener('change', onMqChange)

  // Initial mount decode
  run(initialText)

  return {
    update(nextText: string) {
      if (nextText !== lastText) {
        lastText = nextText
        run(nextText)
      }
    },
    destroy() {
      mq?.removeEventListener('change', onMqChange)
      tween?.kill()
    },
  }
}
