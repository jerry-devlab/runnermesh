// Run after npm run build. No native bridge, host data or outbound requests.
import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright-core'

const dist = fileURLToPath(new URL('../dist/', import.meta.url))
const browser = await chromium.launch({ channel: 'msedge' })
const output = process.argv[2]
const errors = []

function fixture({ count, lang, theme, trayHidden }) {
  window.trayHidden = trayHidden
  const names = ['build-win', 'test-unit', 'package', 'lint', 'docs', 'integration']
  const records = names.map((name, i) => ({
    local_runner_key: name, expected_runner_name: name, runner_id: i + 1,
    presentation_status: ['ENABLED', 'BUSY', 'DRAINING', 'ENABLED', 'DISABLED', 'UNKNOWN'][i],
    desired_enabled: ![2, 4].includes(i), resource_samples: [], managed_admission: true,
    backend_kind: 'user-session', enrollment_state: 'enrolled',
  }))
  const snapshot = {
    effective_ui_preferences: { locale: lang, theme }, user_mode: 'auto', health: 'HEALTHY', links: [],
    probes: [], zen: 'disabled', admission: { allow_new_work: true },
    admission_sync_statuses: records.slice(0, 5).map(r => ({
      runner_id: r.runner_id, local_runner_key: r.local_runner_key,
      desired_revision: 1, applied_revision: 1, sync_state: 'APPLIED', selector_present: r.presentation_status === 'ENABLED',
    })),
  }
  const nodes = Array.from({ length: count }, (_, i) => {
    const node_id = 'node-' + String(i + 1).padStart(2, '0')
    const size = count === 3 ? [2, 3, 1][i] : i === 1 ? 18 : 4
    return {
      node_id, current_session_epoch: 1, last_sequence: 10, presence: i === 2 ? 'STALE' : 'ONLINE',
      display_alias: (i % 2 ? 'Build' : 'Studio') + '-' + node_id.slice(-2),
      latest_snapshot: {
        node_id, session_epoch: 1, sequence: 10, host: { os: i % 2 ? 'linux' : 'windows' },
        runners: Array.from({ length: size }, (_, j) => ({
          runner_key: 'rn-' + ((i + 12) * 311 + j).toString(16).repeat(8),
          managed_admission: true, admission_sync_state: 'APPLIED',
          reachability: j === 1 ? 'BUSY' : 'LISTENING', selector_present: j !== 1,
        })),
      },
    }
  })
  window.requests = []
  const callbacks = []
  const listeners = new Map()
  window.nativeEvent = name => listeners.get(name).forEach(id => callbacks[id]({
    event: name, payload: name === 'tauri://resize' ? { width: innerWidth, height: innerHeight } : null,
  }))
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
    transformCallback: callback => callbacks.push(callback) - 1,
    invoke: async (cmd, args) => {
      window.requests.push(cmd)
      switch (cmd) {
        case 'plugin:event|listen':
          if (!listeners.has(args.event)) listeners.set(args.event, [])
          listeners.get(args.event).push(args.handler)
          return args.handler
        case 'plugin:window|is_visible': return !window.trayHidden
        case 'plugin:window|is_minimized': return !!window.minimized
        case 'is_sandbox': return true
        case 'tray_snapshot': return { connected: true, observed_at_ms: Date.now(), services: [], snapshot, records }
        case 'mesh_viewer_config': return {
          hub_url: count ? 'https://example.invalid' : '', credential_key: count ? 'example-viewer' : '',
          allow_insecure_loopback: false,
        }
        case 'mesh_nodes':
          if (window.fail) throw new Error('private-error-detail')
          if (window.delay) await new Promise(done => { window.complete = done })
          return { nodes: nodes.slice(args.offset, args.offset + args.limit), total: count, limit: args.limit,
            offset: args.offset, server_time_unix_ms: Date.now() }
        default: return null
      }
    },
  }
}

async function open(count, lang = 'zh-CN', theme = 'dark', trayHidden = false) {
  const p = await browser.newPage({ viewport: { width: 1000, height: 680 } })
  p.setDefaultTimeout(4500)
  p.on('pageerror', error => errors.push(error.message))
  p.on('console', msg => { if (/Content Security Policy/i.test(msg.text())) errors.push(msg.text()) })
  await p.route('**/*', route => {
    const url = new URL(route.request().url())
    if (url.hostname !== 'topology.invalid') return route.abort()
    const path = url.pathname === '/' ? 'index.html' : url.pathname.slice(1)
    return route.fulfill({ path: resolve(dist, path), headers: {
      'Content-Security-Policy': "default-src 'self'; img-src 'self' data:; style-src 'self'",
    } })
  })
  await p.addInitScript(fixture, { count, lang, theme, trayHidden })
  await p.goto('https://topology.invalid/')
  if (trayHidden) {
    await p.waitForFunction(() => window.requests.includes('plugin:window|is_visible'))
    await p.waitForTimeout(2700)
    assert.equal(await p.evaluate(() => window.requests.some(cmd => cmd === 'tray_snapshot' || cmd.startsWith('mesh_'))), false)
    await p.evaluate(() => {
      window.trayHidden = false
      window.nativeEvent('tauri://focus')
    })
  }
  await p.locator(count ? '.topology .node' : '.topology .runner').first().waitFor()
  if (count) await p.getByText('Studio-01', { exact: true }).first().waitFor()
  await p.waitForTimeout(760)
  return p
}
async function capture(p, name) {
  if (output) await p.screenshot({ path: resolve(output, 'overview-' + name + '.png') })
  assert(await p.locator('.topology').evaluate(el => el.scrollWidth <= el.clientWidth + 1))
}

try {
  const p = await open(16)
  await capture(p, '16')
  const panel = p.locator('.topology')
  assert.equal(await panel.locator('.node').count(), 6)
  assert.equal(await panel.evaluate(el => el.getAnimations({ subtree: true }).length), 0)
  await panel.getByText('查看路径').click()
  assert.equal(await panel.evaluate(el => el.getAnimations({ subtree: true }).length), 2)
  await panel.locator('.index button').last().click()
  assert.equal(await panel.locator('.node[aria-pressed=true] strong').innerText(), 'Build-16')
  await panel.locator('.index button').first().click()
  const times = await panel.evaluate(async el => {
    const samples = []
    for (let i = 0; i < 60; ++i) {
      await new Promise(requestAnimationFrame)
      const start = performance.now()
      const key = i % 30 < 15 ? 'ArrowDown' : 'ArrowUp'
      el.querySelector('.node[aria-pressed=true]').dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }))
      await Promise.resolve()
      el.getBoundingClientRect()
      samples.push(performance.now() - start)
    }
    return samples.sort((a, b) => a - b)
  })
  console.log('60 node selections, handler through layout (ms)', { median: times[29], p95: times[56] })
  assert.equal(await panel.locator('.node[aria-pressed=true] strong').innerText(), 'Studio-01')
  const before = await p.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true })
    document.dispatchEvent(new Event('visibilitychange'))
    const now = Date.now
    Date.now = () => now() + 30000
    return window.requests.length
  })
  await p.waitForTimeout(2800)
  assert.equal(await p.evaluate(() => window.requests.length), before)
  assert.equal(await panel.evaluate(el => el.getAnimations({ subtree: true }).length), 0)
  assert.equal(await p.locator('.sidebar-footer .dot').evaluate(el => getComputedStyle(el).animationPlayState), 'paused')
  await p.evaluate(() => {
    delete document.hidden
    document.dispatchEvent(new Event('visibilitychange'))
  })
  await p.waitForFunction(() => window.requests.filter(name => name === 'mesh_nodes').length === 2)
  await p.waitForTimeout(100)
  assert.equal(await p.evaluate(() => window.requests.filter(name => name === 'mesh_nodes').length), 2)
  await p.evaluate(() => {
    const now = Date.now
    Date.now = () => now() + 30000
    document.hasFocus = () => false
    window.dispatchEvent(new Event('blur'))
  })
  await p.waitForTimeout(2700)
  assert.equal(await p.evaluate(() => window.requests.filter(name => name.startsWith('mesh_')).length), 4)
  await p.evaluate(() => {
    delete document.hasFocus
    window.dispatchEvent(new Event('focus'))
  })
  await p.waitForFunction(() => window.requests.filter(name => name === 'mesh_nodes').length === 3)
  // A tray-hidden WebView2 can still report visible and focused to JavaScript.
  const blurred = await p.evaluate(() => {
    window.nativeEvent('tauri://blur')
    return window.requests.length
  })
  await p.waitForTimeout(2700)
  assert.equal(await p.evaluate(() => window.requests.length), blurred)
  assert.equal(await p.locator('.sidebar-footer .dot').evaluate(el => getComputedStyle(el).animationPlayState), 'paused')
  // A spurious focus event must not restart a minimized window.
  const trayReads = await p.evaluate(() => {
    window.minimized = true
    window.nativeEvent('tauri://focus')
    return window.requests.filter(cmd => cmd === 'tray_snapshot').length
  })
  await p.waitForTimeout(2700)
  assert.equal(await p.evaluate(() => window.requests.filter(cmd => cmd === 'tray_snapshot').length), trayReads)
  await p.evaluate(() => {
    window.minimized = false
    window.nativeEvent('tauri://resize')
  })
  await p.waitForFunction(n => window.requests.filter(cmd => cmd === 'tray_snapshot').length > n, trayReads)
  await panel.locator('.node').nth(1).click()
  assert.equal(await panel.locator('.runner').count(), 6)
  await panel.getByLabel('Runner下一页').click()
  await capture(p, 'multi')
  await panel.getByLabel('节点下一页').click()
  await panel.getByLabel('节点下一页').click()
  assert.equal(await panel.locator('.node').count(), 4)
  await panel.locator('input').fill('Build-16')
  assert.equal(await panel.locator('.node').count(), 1)
  await panel.locator('input').fill('Studio-03')
  assert.equal(await panel.locator('.links .live').count(), 0)
  assert(!(await panel.innerText()).includes('已添加'))
  await panel.locator('input').fill('')
  await p.emulateMedia({ reducedMotion: 'reduce' })
  await panel.locator('.runner').first().click()
  assert.equal(await panel.evaluate(el => el.getAnimations({ subtree: true }).length), 0)
  await p.setViewportSize({ width: 480, height: 420 })
  await p.waitForTimeout(100)
  await capture(p, 'narrow')
  if (output) await panel.screenshot({ path: resolve(output, 'overview-stack.png') })
  await p.setViewportSize({ width: 1000, height: 680 })
  await p.evaluate(() => { window.delay = true })
  await panel.getByText('刷新', { exact: true }).click()
  await p.waitForFunction(() => window.complete)
  await panel.getByText('本机', { exact: true }).first().click()
  await p.evaluate(() => window.complete())
  await panel.getByText('test-unit', { exact: true }).click()
  assert.match(await panel.locator('.detail').innerText(), /任务仍在运行.*已撤回/)
  await capture(p, 'local')
  await panel.getByText('Runner 详情', { exact: false }).click()
  assert.equal(await p.locator('.runner-item[aria-pressed="true"]').getAttribute('aria-label'), 'test-unit')
  await p.evaluate(() => { window.complete = undefined })
  await p.getByRole('button', { name: '概览', exact: true }).click()
  await p.waitForFunction(() => window.complete)
  await p.getByRole('button', { name: '本机 Runner', exact: true }).click()
  await p.evaluate(() => window.complete())
  assert.equal(await panel.count(), 0)
  await p.close()

  const small = await open(3, 'en-US', 'light')
  await small.setViewportSize({ width: 1360, height: 820 })
  await capture(small, '3')
  assert.equal(await small.locator('.topology .runner').count(), 6)
  await small.locator('.topology .runner').nth(1).click()
  await small.keyboard.press('ArrowDown')
  assert.equal(await small.locator('.node[aria-pressed=true] strong').innerText(), 'Build-02')
  await small.setViewportSize({ width: 480, height: 950 })
  await small.waitForFunction(() => document.querySelectorAll('.topology .runner').length === 3)
  await capture(small, 'compact')
  await small.setViewportSize({ width: 1360, height: 820 })
  await small.evaluate(() => { window.fail = true })
  await small.locator('.topology').getByText('Refresh').click()
  await small.locator('.topology [role=status]').waitFor()
  assert(!((await small.locator('body').innerText()).includes('private-error-detail')))
  await small.close()

  const local = await open(0, 'zh-CN', 'dark', true)
  assert.equal(await local.locator('.topology .runner').count(), 6)
  assert.equal(await local.evaluate(() => window.requests.includes('mesh_nodes')), false)
  await local.locator('[data-overview-bucket=busy]').click()
  assert.equal(await local.locator('.runner-item').count(), 1)
  await local.close()
  assert.deepEqual(errors, [])
  console.log('Overview topology integration passed')
} finally {
  await browser.close()
}
