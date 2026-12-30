import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright-core'

const [endpoint, pid, output, caseName, fixtureRoot] = process.argv.slice(2)
assert.ok(endpoint && pid && output && ['real', '0', '1', '32', '64', '64-short'].includes(caseName))
mkdirSync(output, { recursive: true })
const helper = fileURLToPath(new URL('./tray-proof.ps1', import.meta.url))
const trayAction = (action) => JSON.parse(execFileSync('pwsh.exe',
  ['-NoProfile', '-File', helper, '-DesktopProcessId', pid, '-Action', action],
  { encoding: 'utf8', windowsHide: true }))
const browser = await chromium.connectOverCDP(endpoint)
const context = browser.contexts()[0]
const main = context.pages().find((page) => page.url().includes('tauri.localhost'))
assert.ok(main)
const real = caseName === 'real'
const proof = { case: caseName, input: 'Win32', pid: Number(pid), checks: {} }
const name = process.env.RUNNERMESH_PROOF_RUNNER_NAME
const runnerId = Number(process.env.RUNNERMESH_PROOF_RUNNER_ID)
const rows = main.getByRole('region', { name: 'Runner 列表' })
const details = main.getByRole('region', { name: 'Runner 详情' })
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
const readView = (page) => page.evaluate(() => window.__TAURI_INTERNALS__.invoke('tray_snapshot'))

async function popup() {
  const prior = new Set(context.pages())
  trayAction('LeftEvent')
  const deadline = Date.now() + 25000
  while (Date.now() < deadline) {
    for (const page of context.pages()) {
      if (!prior.has(page) && !page.isClosed()
          && await page.getByRole('region', { name: 'RunnerMesh 状态面板' }).count()) return page
    }
    await sleep(250)
  }
  throw new Error('Windows tray status WebView did not become available')
}

async function matchedGeometry(panel) {
  await panel.waitForFunction(() => {
    const card = document.querySelector('.tray-panel')
    return card && Math.abs(innerHeight - card.getBoundingClientRect().height) <= 2
  })
  const css = await panel.locator('.tray-panel').evaluate((card) => ({
    viewport: innerHeight, height: card.getBoundingClientRect().height, scroll: card.scrollHeight,
    client: card.clientHeight, actions: card.querySelector('.tray-actions').getBoundingClientRect().bottom
  }))
  const native = trayAction('Inspect')
  assert.ok(native.popup_client && native.popup_dpi, 'Windows reports a visible native popup')
  const physicalHeight = native.popup_client[3] - native.popup_client[1]
  assert.ok(Math.abs(physicalHeight - css.height * native.popup_dpi / 96) <= 3, JSON.stringify({css,native}))
  assert.ok(css.scroll <= css.client + 2 && css.actions <= css.viewport + 2, JSON.stringify(css))
  return { css, native: native.popup_client, frame: native.popup_rect, dpi: native.popup_dpi, icon: native.icon_rect }
}

try {
  await main.getByRole('heading', { name: '概览', exact: true }).waitFor()
  await main.getByRole('button', { name: 'Agent 在线', exact: true }).waitFor()
  assert.notEqual(trayAction('Inspect').id, null)
  const online = await readView(main)
  const expected = real ? online.records.length : parseInt(caseName)
  await main.getByRole('heading', { name: '本机在管 Runner · ' + expected, exact: true }).waitFor()
  if (real) assert.ok(name && runnerId > 0)
  await main.screenshot({ path: join(output, 'overview.png') })

  const panel = await popup()
  await panel.getByText('Agent 在线', { exact: true }).waitFor()
  await panel.getByText(expected ? expected + ' 台在管' : '暂无在管 Runner', { exact: true }).waitFor()
  proof.checks.geometry = await matchedGeometry(panel)
  proof.checks.counts = (await panel.locator('[data-bucket] strong').allTextContents()).map(Number)
  assert.equal(proof.checks.counts.reduce((sum, count) => sum + count, 0), expected)
  proof.checks.priority = await panel.locator('.tray-runner').count()
  if (caseName === '0') assert.equal(proof.checks.priority, 0)
  else if (caseName === '1') assert.equal(proof.checks.priority, 1)
  else if (caseName === '64-short') assert.ok(proof.checks.priority <= 1)
  else if (!real) assert.equal(proof.checks.priority, 3)
  await panel.screenshot({ path: join(output, 'tray.png') })

  if (caseName === '64') {
    assert.ok(fixtureRoot, 'The offline test requires its isolated fixture directory')
    writeFileSync(join(fixtureRoot, 'disconnect'), 'disconnect\n')
    await panel.getByText('Agent 未连接', { exact: true }).waitFor({ timeout: 25000 })
    await main.getByRole('button', { name: 'Agent 离线', exact: true }).waitFor()
    assert.deepEqual((await panel.locator('[data-bucket] strong').allTextContents()).map(Number), proof.checks.counts)
    assert.match(await panel.locator('.tray-panel').innerText(), /上次已知/)
    assert.match(await main.getByRole('region', { name: '主机与 Runner 资源' }).innerText(), /Runner 实时资源不可用/)
    assert.equal(await main.locator('[data-overview-resource]').count(), 0)
    const offline = await matchedGeometry(panel)
    assert.ok(offline.css.height < proof.checks.geometry.css.height)
    assert.equal(offline.native[3], proof.checks.geometry.native[3])
    proof.checks.offline = offline
    await panel.screenshot({ path: join(output, 'offline.png') })
  }
  await panel.getByRole('button', { name: '打开概览', exact: true }).click()
  await main.getByRole('heading', { name: '概览', exact: true }).waitFor()

  if (real) {
    const runner = online.records.find((row) => row.expected_runner_name === name)
    assert.equal(runner?.runner_id, runnerId)
    const service = online.services.find((status) => status.key === runner.local_runner_key)
    assert.equal(service?.service_state, 'running')
    assert.ok(['listening', 'busy'].includes(service.lifecycle))
    assert.ok(service.resources.some((sample) => sample.pid > 0 && sample.working_set_bytes > 0))
    await main.locator('[data-overview-resource]').click()
    await details.getByRole('heading', { name, exact: true }).waitFor()
    assert.match(await details.innerText(), /Listener · PID \d+\s+[\d.]+ MiB\s+CPU/)
    proof.checks.runner = { id: runnerId, lifecycle: service.lifecycle, pid: service.resources[0].pid, working_set_bytes: service.resources[0].working_set_bytes }
    await main.screenshot({ path: join(output, 'resources.png') })
    await details.getByRole('button', { name: '路径', exact: true }).click()
    await details.getByText(/_work/).first().waitFor()
    await main.getByRole('button', { name: '概览', exact: true }).click()
    await main.locator('[data-overview-bucket="'+service.lifecycle+'"]').click()
    assert.equal(await main.getByLabel('筛选运行器').inputValue(), service.lifecycle)
  } else if (caseName === '32' || caseName === '64-short') {
    await main.locator('[data-overview-bucket="attention"]').click()
    assert.equal(await main.getByLabel('筛选运行器').inputValue(), 'attention')
    await main.getByRole('button', { name: '概览', exact: true }).click()
    await main.locator('[data-overview-runner="fleet-key-10"]').click()
    const located = rows.getByRole('button', { name: 'fixture-runner-10', pressed: true })
    await located.waitFor()
    assert.match(await rows.locator('.runner-pagination').innerText(), /第 2 \/ [48] 页/)
    assert.equal(await located.evaluate((row) => document.activeElement === row), true)
    proof.checks.exact_location = 'fixture-runner-10 / page 2'
  }

  await main.getByRole('button', { name: '概览', exact: true }).click()
  const source = main.locator('[data-overview-source]').first()
  if (await source.count()) {
    const key = await source.getAttribute('data-overview-source')
    await source.click()
    assert.equal(await main.locator('[data-scan-source="'+key+'"]').evaluate((section) => document.activeElement === section), true)
    proof.checks.scan = { source: key, focused: true }
  } else {
    await main.locator('[data-overview-scan]').click()
    assert.equal(await main.locator('[data-scan-results]').evaluate((heading) => document.activeElement === heading), true)
    proof.checks.scan = { results: true, cached: Boolean(online.inventory?.scanned_at_unix_ms) }
  }
  if (!real) assert.ok((await main.getByText('fixture-candidate', { exact: true }).count()) > 0)

  trayAction('RightEvent')
  await sleep(250)
  const menu = trayAction('Inspect')
  assert.equal(menu.visible_native_menus, 1)
  assert.ok(menu.menu_labels.includes('打开 RunnerMesh'))
  assert.ok(menu.menu_labels.includes('退出 RunnerMesh 桌面端'))
  trayAction('Dismiss')
  proof.checks.menu = menu.menu_labels
  proof.result = 'PASS'
} finally {
  writeFileSync(join(output, 'tray-acceptance.json'), JSON.stringify(proof, null, 2) + '\n')
  await browser.close()
}
