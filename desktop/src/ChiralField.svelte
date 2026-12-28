<script lang="ts">
  import { onMount } from 'svelte'

  export type CuffCondition = 'normal' | 'busy' | 'cooling' | 'severed'

  let {
    condition = 'normal',
    pulseSeq = 0,
    lightTheme = false,
  }: {
    condition?: CuffCondition
    pulseSeq?: number
    lightTheme?: boolean
  } = $props()

  let canvas: HTMLCanvasElement
  let shockwave = 0
  let lastPulseSeq = 0
  let staticRedraw: (() => void) | null = null

  function canAnimateNow(): boolean {
    if (typeof window === 'undefined' || typeof document === 'undefined') return false
    if (document.hidden) return false
    if (window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) return false
    return true
  }

  $effect(() => {
    if (pulseSeq !== lastPulseSeq) {
      if (lastPulseSeq !== 0 && canAnimateNow()) {
        shockwave = 1.0
      } else {
        shockwave = 0
      }
      lastPulseSeq = pulseSeq
    }
  })

  $effect(() => {
    void condition
    void lightTheme
    staticRedraw?.()
  })

  function paletteFor(cond: CuffCondition, light: boolean) {
    if (cond === 'busy') {
      return {
        rgb: light ? '196, 119, 0' : '242, 170, 54',
        core: light ? '#9a5b00' : '#fff0c2',
        speed: 2.1,
        severed: false,
        odradekRpm: 2.2,
        alphaScale: light ? 0.55 : 1.0,
      }
    }
    if (cond === 'cooling') {
      return {
        rgb: light ? '196, 119, 0' : '242, 170, 54',
        core: light ? '#9a5b00' : '#ffe299',
        speed: 0.45,
        severed: false,
        odradekRpm: 0.42,
        alphaScale: light ? 0.5 : 0.88,
      }
    }
    if (cond === 'severed') {
      return {
        rgb: light ? '190, 42, 62' : '255, 82, 99',
        core: light ? '#a61c30' : '#ffd0d6',
        speed: 0.2,
        severed: true,
        odradekRpm: 0.16,
        alphaScale: light ? 0.45 : 0.75,
      }
    }
    return {
      rgb: light ? '0, 124, 168' : '92, 225, 255',
      core: light ? '#005f82' : '#c8f7ff',
      speed: 1.0,
      severed: false,
      odradekRpm: 1.0,
      alphaScale: light ? 0.52 : 0.95,
    }
  }

  onMount(() => {
    const ctx = canvas.getContext('2d')
    if (!ctx) return

    let width = 0
    let height = 0
    let dpr = 1
    let rafId = 0
    let running = false
    let mouseX = 0
    let mouseY = 0
    let targetMX = 0
    let targetMY = 0

    const reducedQuery = window.matchMedia('(prefers-reduced-motion: reduce)')

    function resize() {
      dpr = Math.min(window.devicePixelRatio || 1, 2)
      width = window.innerWidth
      height = window.innerHeight
      canvas.width = Math.max(1, Math.floor(width * dpr))
      canvas.height = Math.max(1, Math.floor(height * dpr))
      ctx!.setTransform(dpr, 0, 0, dpr, 0, 0)
      if (!running) drawFrame(performance.now())
    }

    function onMouseMove(e: MouseEvent) {
      if (width <= 0 || height <= 0) return
      targetMX = (e.clientX / width - 0.5) * 2
      targetMY = (e.clientY / height - 0.5) * 2
    }

    function drawFrame(nowMs: number) {
      if (!ctx || width <= 0 || height <= 0) return
      const t = nowMs * 0.001
      mouseX += (targetMX - mouseX) * 0.07
      mouseY += (targetMY - mouseY) * 0.07

      const pal = paletteFor(condition, lightTheme)
      const a = pal.alphaScale

      ctx.clearRect(0, 0, width, height)
      ctx.save()
      ctx.globalCompositeOperation = lightTheme ? 'source-over' : 'lighter'

      // 1. 3D Perspective Chiral Topographic Point-Cloud Terrain (Lower Horizon)
      const cols = 30
      const rows = 14
      const horizonY = height * 0.6 + mouseY * 10
      for (let r = 1; r < rows; r++) {
        const depth = r / rows
        const persp = Math.pow(depth, 1.75)
        const yBase = horizonY + persp * (height * 0.44)
        const spread = width * (0.48 + persp * 0.92)

        ctx.beginPath()
        for (let c = 0; c <= cols; c++) {
          const u = c / cols - 0.5
          const x = width * 0.54 + u * spread + mouseX * 20 * depth
          const wave =
            Math.sin(c * 0.42 + t * 1.05 * pal.speed + r * 0.36) * 10 * depth
            + Math.cos(c * 0.21 - t * 0.65 + r * 0.48) * 7 * depth
          const y = yBase - wave
          if (c === 0) ctx.moveTo(x, y)
          else ctx.lineTo(x, y)

          if (c % 2 === 0) {
            ctx.fillStyle = `rgba(${pal.rgb}, ${((0.06 + depth * 0.2) * a).toFixed(3)})`
            ctx.fillRect(x - 1, y - 1, 1.8, 1.8)
          }
        }
        ctx.strokeStyle = `rgba(${pal.rgb}, ${((0.025 + depth * 0.085) * a).toFixed(3)})`
        ctx.lineWidth = 0.75
        ctx.stroke()
      }

      // 2. Articulated 5-Flap Counter-Rotating Mechanical Odradek Scanner
      const cx = width * 0.58 + mouseX * 14
      const cy = height * 0.44 + mouseY * 10
      const baseR = Math.min(width, height) * 0.24

      ctx.strokeStyle = `rgba(${pal.rgb}, ${(0.12 * a).toFixed(3)})`
      ctx.lineWidth = 0.9
      ctx.beginPath()
      ctx.arc(cx, cy, baseR, 0, Math.PI * 2)
      ctx.stroke()

      const flaps = 5
      for (let i = 0; i < flaps; i++) {
        const ang = (i / flaps) * Math.PI * 2 + t * 0.38 * pal.odradekRpm
        ctx.strokeStyle = `rgba(${pal.rgb}, ${(0.24 * a).toFixed(3)})`
        ctx.lineWidth = 1.8
        ctx.beginPath()
        ctx.arc(cx, cy, baseR * 0.82, ang, ang + 0.52)
        ctx.stroke()

        const ang2 = -t * 0.68 * pal.odradekRpm + (i / flaps) * Math.PI * 2
        ctx.strokeStyle = `rgba(${pal.rgb}, ${(0.17 * a).toFixed(3)})`
        ctx.lineWidth = 1.1
        ctx.beginPath()
        ctx.arc(cx, cy, baseR * 0.54, ang2, ang2 + 0.34)
        ctx.stroke()
      }

      // 3. Multi-Filament Entangled Chiral Strands + Photon Packets
      if (!pal.severed) {
        const xStart = width * 0.2
        const xEnd = width * 0.94
        const strandCount = 4
        for (let s = 0; s < strandCount; s++) {
          ctx.beginPath()
          const amp = (8 + s * 5) * (pal.speed > 1.2 ? 1.35 : 1)
          const freq = 0.011 + s * 0.0028
          const phase = t * (1.6 + s * 0.32) * pal.speed + s * 1.35
          for (let x = xStart; x <= xEnd; x += 10) {
            const norm = (x - xStart) / Math.max(1, xEnd - xStart)
            const env = Math.sin(norm * Math.PI)
            const y = cy + Math.sin(x * freq - phase) * amp * env
            if (x === xStart) ctx.moveTo(x, y)
            else ctx.lineTo(x, y)
          }
          ctx.strokeStyle = `rgba(${pal.rgb}, ${((s === 0 ? 0.28 : 0.11) * a).toFixed(3)})`
          ctx.lineWidth = s === 0 ? 1.4 : 0.85
          ctx.stroke()

          const pNorm = (t * 0.32 * pal.speed + s * 0.24) % 1
          const px = xStart + pNorm * (xEnd - xStart)
          const pEnv = Math.sin(pNorm * Math.PI)
          const py = cy + Math.sin(px * freq - phase) * amp * pEnv
          const grad = ctx.createRadialGradient(px, py, 0, px, py, 9)
          grad.addColorStop(0, pal.core)
          grad.addColorStop(0.4, `rgba(${pal.rgb}, ${(0.45 * a).toFixed(3)})`)
          grad.addColorStop(1, 'rgba(0, 0, 0, 0)')
          ctx.fillStyle = grad
          ctx.beginPath()
          ctx.arc(px, py, 9, 0, Math.PI * 2)
          ctx.fill()
        }
      }

      // 4. Expanding Odradek Radar Shockwave on scan / engage
      if (shockwave > 0.01) {
        const sr = (1 - shockwave) * Math.max(width, height) * 0.68
        ctx.strokeStyle = `rgba(${pal.rgb}, ${(shockwave * 0.85).toFixed(3)})`
        ctx.lineWidth = 2.6 * shockwave
        ctx.beginPath()
        ctx.arc(cx, cy, sr, 0, Math.PI * 2)
        ctx.stroke()
        shockwave *= 0.92
      } else {
        shockwave = 0
      }

      ctx.restore()
    }

    function loop(nowMs: number) {
      if (!running) return
      drawFrame(nowMs)
      rafId = requestAnimationFrame(loop)
    }

    function syncLoopState() {
      const shouldAnimate = !document.hidden && !reducedQuery.matches
      if (shouldAnimate && !running) {
        running = true
        rafId = requestAnimationFrame(loop)
      } else if (!shouldAnimate && running) {
        running = false
        shockwave = 0
        cancelAnimationFrame(rafId)
        if (!document.hidden) drawFrame(performance.now())
      } else if (!shouldAnimate) {
        shockwave = 0
        if (!document.hidden) drawFrame(performance.now())
      }
    }

    staticRedraw = () => {
      if (!running && !document.hidden) {
        shockwave = 0
        drawFrame(performance.now())
      }
    }

    resize()
    syncLoopState()
    window.addEventListener('resize', resize)
    window.addEventListener('mousemove', onMouseMove, { passive: true })
    document.addEventListener('visibilitychange', syncLoopState)
    reducedQuery.addEventListener('change', syncLoopState)

    return () => {
      running = false
      staticRedraw = null
      cancelAnimationFrame(rafId)
      window.removeEventListener('resize', resize)
      window.removeEventListener('mousemove', onMouseMove)
      document.removeEventListener('visibilitychange', syncLoopState)
      reducedQuery.removeEventListener('change', syncLoopState)
    }
  })
</script>

<canvas bind:this={canvas} class="ds-chiral-canvas" aria-hidden="true"></canvas>
