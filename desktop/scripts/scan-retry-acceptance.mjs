import assert from 'node:assert/strict'
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { chromium } from 'playwright-core'

const [endpoint, root, output] = process.argv.slice(2)
const expectedRunner = process.env.RUNNERMESH_PROOF_RUNNER_NAME
assert.ok(endpoint && root && output && expectedRunner)
const file = join(root, 'agent_state', 'runner-inventory.json')
const read = () => JSON.parse(readFileSync(file, 'utf8'))
const labels = { ok: '已完成', incomplete: '部分完成', unavailable: '不可用' }
const browser = await chromium.connectOverCDP(endpoint)
const page = browser.contexts()[0].pages().find((target) => target.url().includes('tauri.localhost'))
assert.ok(page)
const proof = { result: 'UNPROVEN' }
const source = page.locator('[data-scan-source="processes"]')
const fullTime = page.locator('[data-full-scan-time]')
const retryLine = source.locator('[data-source-retry]')
const scanLine = source.locator('[data-source-scan-status]')

try {
  const overviewSource = page.locator('[data-overview-source="processes"]')
  await overviewSource.click()
  await source.waitFor()
  assert.equal(await source.evaluate((element) => document.activeElement === element), true)
  await page.waitForFunction(() => document.querySelector('[data-source-reasons]')?.textContent.includes('当前权限下的进程证据不足'))
  const candidate = page.getByRole('button', { name: new RegExp(expectedRunner, 'i') }).first()
  await candidate.locator('small').filter({ hasText: /监听中|忙碌/ }).waitFor()
  assert.match(await candidate.innerText(), /监听中|忙碌/)
  const baseline = read()
  const runner = baseline.entries.find((item) => item.locations.runner_name === expectedRunner)
  assert.equal(runner?.candidate.backend_kind, 'windows-service')
  assert.match(await retryLine.innerText(), /暂无记录/)
  assert.equal(baseline.full_scan_statuses.processes, 'incomplete')
  assert.match(await scanLine.innerText(), /部分完成 · 已核验/)
  assert.equal(baseline.full_scan_process_evidence.candidates, baseline.entries.length)
  proof.baseline = { at: baseline.scanned_at_unix_ms, status: baseline.full_scan_statuses.processes,
    process_evidence: baseline.full_scan_process_evidence, renderedScan: await scanLine.innerText() }
  await page.screenshot({ path: join(output, 'before-retry.png') })

  await source.getByRole('button', { name: '重试进程证据', exact: true }).click()
  await retryLine.locator('time').waitFor()
  const after = read()
  const receipt = after.retry_results.processes
  const retryTime = after.retried_sources.processes
  assert.equal(after.scanned_at_unix_ms, baseline.scanned_at_unix_ms)
  assert.deepEqual(after.full_scan_statuses, baseline.full_scan_statuses)
  assert.deepEqual(after.entries, baseline.entries)
  assert.deepEqual(Object.keys(after.retried_sources), ['processes'])
  assert.equal(receipt.status, 'incomplete')
  assert.deepEqual(receipt.process_evidence, baseline.full_scan_process_evidence)
  assert.ok(receipt.process_evidence.verified > 0 && receipt.process_evidence.verified < receipt.process_evidence.candidates)
  assert.equal(await retryLine.locator('time').getAttribute('datetime'), new Date(retryTime).toISOString())
  assert.match(await retryLine.innerText(), /部分完成/)
  proof.retry = { previousScan: baseline.scanned_at_unix_ms, at: retryTime, ...receipt }
  await page.screenshot({ path: join(output, 'after-retry.png') })

  const originalScan = await fullTime.innerText()
  await page.waitForFunction((text) => document.querySelector('[data-full-scan-time]').textContent.trim() !== text,
    originalScan, { timeout: 65000 })
  const periodic = read()
  assert.ok(periodic.scanned_at_unix_ms > baseline.scanned_at_unix_ms)
  assert.equal(periodic.retried_sources.processes, retryTime)
  assert.deepEqual(periodic.retry_results.processes, receipt)
  assert.equal(periodic.process_observation, periodic.full_scan_statuses.processes)
  assert.equal(periodic.full_scan_statuses.processes, receipt.status)
  assert.deepEqual(periodic.full_scan_process_evidence, receipt.process_evidence)
  assert.equal(await retryLine.locator('time').getAttribute('datetime'), new Date(retryTime).toISOString())
  assert.match(await retryLine.innerText(), /部分完成/)
  assert.match(await scanLine.innerText(), new RegExp(labels[periodic.full_scan_statuses.processes]))
  assert.match(await source.locator('[data-source-reasons]').innerText(), /进程证据不足/)
  proof.periodic = { at: periodic.scanned_at_unix_ms, status: periodic.full_scan_statuses.processes,
    process_evidence: periodic.full_scan_process_evidence,
    renderedScan: await scanLine.innerText(), renderedRetry: await retryLine.innerText(),
    renderedReasons: await source.locator('[data-source-reasons]').innerText() }
  await page.screenshot({ path: join(output, 'after-periodic-scan.png') })
  proof.result = 'PASS'
} finally {
  writeFileSync(join(output, 'acceptance.json'), JSON.stringify(proof, null, 2) + '\n')
  await browser.close()
}
