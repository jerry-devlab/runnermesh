<script lang="ts">
  import { workflowAuditPath, workflowInitTemplates } from './bridge'
  import type { Snapshot, WorkflowAuditReport, WorkflowInitReport } from './bridge'

  let { snapshot }: { snapshot?: Snapshot } = $props()

  const isEn = $derived(snapshot?.effective_ui_preferences.locale === 'en-US')

  let auditPath = $state('')
  let auditBusy = $state(false)
  let auditError = $state('')
  let auditReport = $state<WorkflowAuditReport | null>(null)
  let showFixHints = $state(true)

  let initDir = $state('')
  let initPreset = $state<'oss-dual-track' | 'demand-bridge' | 'all'>('oss-dual-track')
  let initForce = $state(false)
  let initBusy = $state(false)
  let initError = $state('')
  let initReport = $state<WorkflowInitReport | null>(null)

  const explain = (err: unknown) => (err instanceof Error ? err.message : String(err))

  async function runAudit() {
    const target = auditPath.trim()
    if (!target || auditBusy) return
    auditBusy = true
    auditError = ''
    try {
      auditReport = await workflowAuditPath(target)
    } catch (e) {
      auditReport = null
      auditError = explain(e)
    } finally {
      auditBusy = false
    }
  }

  async function runInit() {
    const target = initDir.trim()
    if (!target || initBusy) return
    initBusy = true
    initError = ''
    try {
      initReport = await workflowInitTemplates(target, initPreset, initForce)
    } catch (e) {
      initReport = null
      initError = explain(e)
    } finally {
      initBusy = false
    }
  }
</script>

<header class="heading">
  <div>
    <h1>{isEn ? 'Workflow Security & Templates (v1.4)' : '工作流安全审计与模板（v1.4）'}</h1>
    <p>
      {isEn
        ? 'Offline static scan for self-hosted CI security & PR-flood risks (RM-WF-001..005), plus safe dual-track OSS template scaffolding.'
        : '纯离线扫描 GitHub Actions 自托管 CI 安全与 PR 洪峰风险（RM-WF-001..005），并一键生成零告警双轨开源模板。'}
    </p>
  </div>
</header>

<div class="split">
  <section class="card" aria-label={isEn ? 'Offline Workflow Auditor' : '离线工作流安全审计'}>
    <header class="card-head">
      <h2>{isEn ? '1. Offline Workflow Audit' : '1. 离线工作流安全体检'}</h2>
      {#if auditReport}
        <span class="status" data-state={auditReport.passed ? 'ENABLED' : 'REFUSED'}>
          {auditReport.passed ? 'PASS' : 'FAIL'}
        </span>
      {/if}
    </header>
    <div class="detail">
      <p class="muted">
        {isEn
          ? 'Strictly read-only (zero network, refuses symlinks/junctions & files > 512 KiB). Point to a `.github/workflows` folder or a single `.yml` file.'
          : '纯本地只读扫描（零网络、拒绝符号链接/Junction 及超过 512 KiB 文件）。输入 `.github/workflows` 目录或单个 `.yml` 文件路径。'}
      </p>
      <div class="settings">
        <label for="wf-audit-path">{isEn ? 'Workflow Folder or YAML Path' : '工作流目录或 YAML 文件路径'}</label>
        <input
          id="wf-audit-path"
          bind:value={auditPath}
          placeholder="./.github/workflows"
        />
        <label class="check">
          <input type="checkbox" bind:checked={showFixHints} />
          {isEn ? 'Show concrete YAML patch hints (--fix-hint)' : '显示具体 YAML 修复补丁建议（--fix-hint）'}
        </label>
        <div class="actions">
          <button class="primary" disabled={auditBusy || !auditPath.trim()} onclick={() => void runAudit()}>
            {auditBusy ? (isEn ? 'Scanning…' : '正在扫描…') : (isEn ? 'Scan Workflows' : '开始离线体检')}
          </button>
        </div>
      </div>

      {#if auditError}<p class="notice" role="alert">{auditError}</p>{/if}

      {#if auditReport}
        <dl class="facts" style="margin-top:0.75rem">
          <div><dt>{isEn ? 'Scanned Files' : '扫描文件数'}</dt><dd>{auditReport.scanned_files}</dd></div>
          <div><dt>CRITICAL / HIGH</dt><dd>{auditReport.critical_count} / {auditReport.high_count}</dd></div>
          <div><dt>MEDIUM / LOW</dt><dd>{auditReport.medium_count} / {auditReport.low_count}</dd></div>
        </dl>

        {#if auditReport.findings.length === 0}
          <p class="muted" style="margin-top:0.5rem">
            {isEn ? 'No self-hosted CI security or PR-flood issues detected.' : '未发现自托管 CI 安全或 PR 洪峰隐患。'}
          </p>
        {:else}
          {#each auditReport.findings as f, idx (`${f.rule_id}-${f.file}-${idx}`)}
            <div class="settings" style="margin-top:0.75rem; padding-top:0.5rem; border-top:1px solid var(--rule)">
              <strong>[{f.severity}] {f.rule_id} · {f.file}{f.job ? ` (${f.job})` : ''}{f.line ? `:${f.line}` : ''}</strong>
              <p class="muted">{f.message}</p>
              <small>{isEn ? 'Fix: ' : '建议：'}{f.remediation}</small>
              {#if showFixHints && f.fix_hint}
                <pre class="wf-patch">{f.fix_hint}</pre>
              {/if}
            </div>
          {/each}
        {/if}
      {/if}
    </div>
  </section>

  <section class="card" aria-label={isEn ? 'Safe Workflow Template Generator' : '安全工作流模板生成'}>
    <header class="card-head">
      <h2>{isEn ? '2. Generate Safe Templates (workflow init)' : '2. 生成零告警工作流模板（workflow init）'}</h2>
    </header>
    <div class="detail">
      <p class="muted">
        {isEn
          ? 'Generates pre-audited templates (passing workflow audit with 0 findings). Never modifies unrelated workflows and preserves existing files unless overwrite is checked.'
          : '生成预审计通过（0 告警）的模板文件。绝不改动无关工作流，默认跳过已有同名文件，拒绝符号链接/Junction。'}
      </p>
      <div class="settings">
        <label for="wf-init-dir">{isEn ? 'Target .github/workflows Directory' : '目标 .github/workflows 目录'}</label>
        <input
          id="wf-init-dir"
          bind:value={initDir}
          placeholder="./.github/workflows"
        />
        <label for="wf-init-preset">{isEn ? 'Template Preset' : '模板预设'}</label>
        <select id="wf-init-preset" bind:value={initPreset}>
          <option value="oss-dual-track">
            {isEn ? 'oss-dual-track (Public Fork -> GitHub-hosted; Trusted -> RunnerMesh)' : 'oss-dual-track（开源双轨防洪峰 CI）'}
          </option>
          <option value="demand-bridge">
            {isEn ? 'demand-bridge (Zero-PAT Hub demand signal bridge)' : 'demand-bridge（零 PAT 队列需求信号桥）'}
          </option>
          <option value="all">
            {isEn ? 'all (Generate both templates)' : 'all（同时生成两套模板）'}
          </option>
        </select>
        <label class="check">
          <input type="checkbox" bind:checked={initForce} />
          {isEn ? 'Overwrite existing RunnerMesh template files (--force)' : '允许覆盖同名 RunnerMesh 模板文件（--force）'}
        </label>
        <div class="actions">
          <button class="primary" disabled={initBusy || !initDir.trim()} onclick={() => void runInit()}>
            {initBusy ? (isEn ? 'Writing…' : '正在生成…') : (isEn ? 'Generate Templates' : '生成安全模板')}
          </button>
        </div>
      </div>

      {#if initError}<p class="notice" role="alert">{initError}</p>{/if}

      {#if initReport}
        <dl class="facts" style="margin-top:0.75rem">
          <div><dt>{isEn ? 'Preset' : '预设'}</dt><dd>{initReport.preset}</dd></div>
          {#each initReport.files as f (f.file_name)}
            <div><dt><code>{f.file_name}</code></dt><dd>{f.status} ({f.bytes} B)</dd></div>
          {/each}
        </dl>
      {/if}
    </div>
  </section>
</div>

<style>
  .wf-patch {
    margin: 0.35rem 0 0;
    padding: 0.5rem 0.65rem;
    border-radius: 6px;
    background: var(--bg);
    border: 1px solid var(--rule);
    font-size: 12px;
    overflow-x: auto;
    white-space: pre-wrap;
    word-break: break-word;
  }
</style>
