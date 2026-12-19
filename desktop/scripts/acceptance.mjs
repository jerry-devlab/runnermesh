import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright-core'

const [endpoint, pid, output, ffmpeg] = process.argv.slice(2)
assert.ok(endpoint && pid && output && ffmpeg, 'Usage: acceptance.mjs <CDP URL> <desktop PID> <output> <ffmpeg>')
const helper = fileURLToPath(new URL('./window-proof.ps1', import.meta.url))
const powershell = process.env.RUNNERMESH_PROOF_PWSH ?? 'pwsh.exe'
mkdirSync(output, { recursive: true })

function measureArgs(...rest) {
  return ['-NoProfile', '-File', helper, '-WindowProcessId', pid, ...rest]
}

function nativeRect() {
  return JSON.parse(execFileSync(powershell, measureArgs(), { encoding: 'utf8', windowsHide: true }))
}

function nativeResize(width, height) {
  execFileSync(powershell, measureArgs('-WidthCss', `${width}`, '-HeightCss', `${height}`), { windowsHide: true })
}

function sampleNative() {
  const child = spawn(powershell, measureArgs('-Milliseconds', '1650'), { windowsHide: true })
  let output = ''
  let error = ''
  let release
  const ready = new Promise((resolve) => { release = resolve })
  child.stdout.on('data', (data) => { output += data; if (output.includes('READY')) release() })
  child.stderr.on('data', (data) => { error += data })
  const result = new Promise((resolve, reject) => {
    child.once('error', reject)
    child.once('exit', (code) => {
      release()
      if (code === 0) resolve(JSON.parse(output.split(/\r?\n/).find((line) => line.startsWith('{'))))
      else reject(new Error(error || `Native sampler exit ${code}`))
    })
  })
  return { ready, result }
}

async function geometry(page) {
  const native = sampleNative()
  await native.ready
  const layout = await page.evaluate(async () => {
    const button = document.querySelector('.sidebar-toggle')
    const content = document.querySelector('main')
    const read = () => ({
      axis: [...document.querySelectorAll('.sidebar-toggle svg, .sidebar nav .nav-icon-slot svg')].map((icon) => { const r = icon.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2] }),
      viewport: [innerWidth, innerHeight], width: content.getBoundingClientRect().width,
      rail: document.querySelector('.sidebar').getBoundingClientRect().width,
      expanded: button.getAttribute('aria-expanded'),
      current: document.querySelector('.sidebar nav [aria-current]')?.getAttribute('aria-label'),
      filter: document.querySelector('select[aria-label="筛选运行器"]')?.value,
      selection: document.querySelector('.runner-item[aria-pressed="true"]')?.getAttribute('aria-label'),
    })
    const collect = async (ms) => {
      const samples = [read()]
      const started = performance.now()
      do { await new Promise(requestAnimationFrame); samples.push(read()) } while (performance.now() - started < ms)
      return samples
    }
    const begin = read()
    button.click(); const collapse = await collect(320)
    button.click(); const entering = await collect(95)
    const before = read(); button.click(); const after = read()
    const reverse = await collect(320)
    button.click(); const expand = await collect(320)
    return { begin, before, after, frames: [...collapse, ...entering, ...reverse, ...expand], collapsed: collapse.at(-1), end: read() }
  })
  const physical = await native.result
  assert.equal(layout.begin.axis.length, 8)
  assert.ok(layout.frames.length > 25 && physical.frames.length > 25)
  assert.ok(layout.frames.every((frame) => frame.axis.every(([x, y], index) => Math.abs(x - layout.begin.axis[index][0]) < .05 && Math.abs(y - layout.begin.axis[index][1]) < .05)))
  assert.ok(layout.begin.axis.every(([x]) => Math.abs(x - 26) < .05))
  assert.ok(layout.frames.every((frame) => JSON.stringify(frame.viewport) === JSON.stringify(layout.begin.viewport)))
  assert.ok(layout.frames.every((frame) => ['current', 'filter', 'selection'].every((key) => frame[key] === layout.begin[key])))
  assert.ok(physical.frames.every((frame) => JSON.stringify(frame) === JSON.stringify(physical.frames[0])))
  assert.ok(layout.collapsed.width > layout.begin.width)
  assert.equal(layout.collapsed.rail, 53)
  assert.ok(layout.before.rail > 53 && layout.before.rail < layout.begin.rail)
  assert.ok(Math.abs(layout.before.rail - layout.after.rail) < .1)
  assert.equal(layout.end.rail, layout.begin.rail)
  return { viewport: layout.begin.viewport, axis: layout.begin.axis, layoutFrames: layout.frames.length, windowFrames: physical.frames.length, rectangle: physical.frames[0], dpi: physical.dpi, expandedRail: layout.begin.rail, collapsedRail: layout.collapsed.rail, retainedRunner: layout.begin.selection }
}

async function agent(page, action) {
  const result = await page.evaluate((action) => window.__TAURI_INTERNALS__.invoke('agent', { action }), action)
  assert.notEqual(result.type, 'rejected', JSON.stringify(result))
  return result.payload
}

async function record(page, context, doActions) {
  const session = await context.newCDPSession(page)
  const frames = []
  session.on('Page.screencastFrame', (event) => {
    session.send('Page.screencastFrameAck', { sessionId: event.sessionId }).catch(() => {})
    if (event.metadata.timestamp) frames.push(event)
  })
  await session.send('Page.startScreencast', { format: 'jpeg', quality: 91, maxWidth: 1280, maxHeight: 820 })
  await doActions()
  await session.send('Page.stopScreencast')
  assert.ok(frames.length > 40)
  const temp = join(output, 'capture-work')
  mkdirSync(temp, { recursive: true })
  const list = []
  frames.forEach(({ data, metadata }, index) => {
    const name = `frame-${index}.jpg`
    writeFileSync(join(temp, name), Buffer.from(data, 'base64'))
    const delay = index + 1 < frames.length ? frames[index + 1].metadata.timestamp - metadata.timestamp : .8
    list.push(`file '${name}'`, `duration ${Math.max(.012, delay).toFixed(6)}`)
  })
  list.push(`file 'frame-${frames.length - 1}.jpg'`)
  writeFileSync(join(temp, 'frames.txt'), list.join('\n') + '\n')
  execFileSync(ffmpeg, ['-hide_banner', '-loglevel', 'error', '-y', '-f', 'concat', '-safe', '0', '-i', 'frames.txt', '-vf', 'fps=30,pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p', '-c:v', 'libx264', '-crf', '20', '-movflags', '+faststart', join(output, 'runnermesh-windows.mp4')], { cwd: temp })
  return frames.length
}

const browser = await chromium.connectOverCDP(endpoint)
const context = browser.contexts()[0]
const page = context.pages().find((item) => item.url().includes('tauri.localhost')) ?? context.pages()[0]
const errors = []
page.on('pageerror', (error) => errors.push(error.message))
page.setDefaultTimeout(12_000)
const button = (label) => page.getByRole('button', { name: label, exact: true })
const toggle = page.locator('.sidebar-toggle')
const row = (label) => button(label)
const sleep = (ms) => page.waitForTimeout(ms)

try {
  await button('本机 Runner').click()
  await button('fixture-build').waitFor()
  assert.equal(await page.getByRole('alert').count(), 0)
  const provenance = (await agent(page, { action: 'snapshot' })).build
  if (process.env.RUNNERMESH_PROOF_COMMIT) assert.equal(provenance.commit, process.env.RUNNERMESH_PROOF_COMMIT)
  if ((await toggle.getAttribute('aria-expanded')) === 'false') await toggle.click()
  await button('fixture-tests').click()
  await button('资源').click()
  assert.match(await page.getByRole('region', { name: 'Runner 详情' }).innerText(), /工作集/)
  const before = await agent(page, { action: 'runners' })
  const sample = before.records.find((item) => item.expected_runner_name === 'fixture-tests')
  assert.equal(sample.presentation_status, 'BUSY')
  assert.ok(sample.resource_samples.some((item) => item.pid && item.working_set_bytes > 0), JSON.stringify(sample))
  const initial = nativeRect()
  const regular = await geometry(page)
  await page.screenshot({ path: join(output, 'runnermesh-expanded.png'), animations: 'disabled' })
  await toggle.focus(); await page.keyboard.press('Enter'); await sleep(270)
  assert.equal(await toggle.getAttribute('aria-expanded'), 'false')
  await toggle.blur()
  await page.screenshot({ path: join(output, 'runnermesh-collapsed.png'), animations: 'disabled' })
  await toggle.focus(); await page.keyboard.press('Space'); await sleep(270)
  assert.equal(await toggle.getAttribute('aria-expanded'), 'true')
  nativeResize(560, 510)
  await sleep(420)
  const narrow = await geometry(page)
  assert.ok(narrow.viewport[0] < regular.viewport[0])
  await page.emulateMedia({ reducedMotion: 'reduce' })
  assert.equal(await page.locator('.layout').evaluate((element) => getComputedStyle(element).transitionDuration), '0s')
  await page.emulateMedia({ reducedMotion: 'no-preference' })
  nativeResize(Math.round((initial.frames[0][2] - initial.frames[0][0]) * 96 / initial.dpi), Math.round((initial.frames[0][3] - initial.frames[0][1]) * 96 / initial.dpi))
  await sleep(400)
  let stopped, restarted, enrollment
  const videoFrames = await record(page, context, async () => {
    await sleep(500)
    await toggle.click(); await sleep(540)
    await toggle.click(); await sleep(430)
    await toggle.evaluate(async (button) => { button.click(); await new Promise((resolve) => setTimeout(resolve, 90)); button.click() }); await sleep(400)
    await button('发现结果').click()
    await button('扫描本机').click()
    const fixtureCandidate = page.locator('.rows button').filter({ hasText: 'fixture-docs' })
    await fixtureCandidate.waitFor()
    await sleep(650)
    await fixtureCandidate.click()
    await button('检查并接管…').click(); await button('确认').click()
    await button('本机 Runner').click(); await row('fixture-build').click(); await button('路径').click()
    await page.getByText(/fixture-build.*_work/).waitFor()
    await sleep(650)
    await button('概况').click()
    await button('空闲后停用 fixture-build').click()
    await button('确认').click()
    await page.waitForFunction(() => document.querySelector('button[aria-label="fixture-build"] [data-state="STOPPED"]'))
    stopped = await agent(page, { action: 'runners' })
    await sleep(650)
    await button('启用 fixture-build').click()
    await page.waitForFunction(() => document.querySelector('button[aria-label="fixture-build"] [data-state="ENABLED"]'))
    restarted = await agent(page, { action: 'runners' })
    enrollment = restarted.records.find((item) => item.expected_runner_name === 'fixture-docs')
    await sleep(600)
  })
  const find = (report, name) => report.records.find((item) => item.expected_runner_name === name)
  const a = find(before, 'fixture-build')
  const afterA = find(restarted, 'fixture-build')
  assert.equal(find(stopped, 'fixture-build').desired_enabled, false)
  assert.equal(find(stopped, 'fixture-build').presentation_status, 'STOPPED')
  assert.equal(afterA.desired_enabled, true)
  assert.equal(enrollment.desired_enabled, false)
  assert.equal(enrollment.presentation_status, 'STOPPED')
  assert.ok(afterA.resource_samples.some((item) => item.pid && !a.resource_samples.some((old) => old.pid === item.pid)))
  const worker = (item) => item.resource_samples.find((sample) => sample.role.toUpperCase() === 'WORKER')?.pid
  assert.ok(worker(sample))
  for (const report of [stopped, restarted]) {
    const b = find(report, 'fixture-tests')
    assert.equal(b.desired_enabled, true)
    assert.equal(b.presentation_status, 'BUSY')
    assert.equal(worker(b), worker(sample))
  }
  assert.deepEqual(errors, [])
  await button('最大化').click()
  await button('还原').waitFor()
  await button('还原').click()
  await button('最大化').waitFor()
  writeFileSync(join(output, 'windows-acceptance.json'), JSON.stringify({ scope: 'Native Windows WebView2 client, real Agent IPC and owned fixture processes; in-memory GitHub selector', provenance, regular, narrow, videoFrames, keyboard: true, reducedMotion: true, maximizeRestore: true, discovery: true, enrolledDisabled: true, paths: true, stopStart: { before: a.resource_samples.map(({ pid }) => pid), after: afterA.resource_samples.map(({ pid }) => pid), unaffectedWorker: worker(sample) } }, null, 2) + '\n')
  console.log('Windows desktop acceptance passed')
} finally {
  await browser.close()
}
