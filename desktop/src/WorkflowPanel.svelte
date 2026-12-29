<script lang="ts">
  import { workflowAuditPath, workflowInitTemplates } from './bridge'
  import type { Snapshot, WorkflowAuditReport, WorkflowInitReport } from './bridge'
  import HoldButton from './HoldButton.svelte'
  import { scrambleDecode } from './cuffMotion'

  let {
    snapshot,
    onPulse,
  }: {
    snapshot?: Snapshot
    onPulse?: () => void
  } = $props()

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
    onPulse?.()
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
    onPulse?.()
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
    <div
      class="ds-kicker"
      use:scrambleDecode={isEn
        ? 'Offline Self-Hosted CI Security Audit & Templates'
        : '离线检测自托管 CI 安全风险与开源 PR 洪峰隐患'}
    >
      {isEn
        ? 'Offline Self-Hosted CI Security Audit & Templates'
        : '离线检测自托管 CI 安全风险与开源 PR 洪峰隐患'}
    </div>
    <h1>{isEn ? 'Workflow Security & Templates' : '工作流安全与模板'}</h1>
  </div>
  <div class="ds-strands-bar" aria-hidden="true">
    <span class="ds-strand-drop"></span>
    <span class="ds-strand-drop tall"></span>
    <span class="ds-strand-drop short"></span>
  </div>
</header>

<details class="ds-protocol-note">
  <summary>{isEn ? 'View Offline Audit & Safe Template Rules' : '查看离线安全审计与模板写入说明'}</summary>
  <div>
    {isEn
      ? 'Strictly offline read-only scan for self-hosted CI injection & PR-flood risks (RM-WF-001..005). Refuses symlinks, NTFS junctions, and files > 512 KiB. Template generation preserves unrelated files.'
      : '纯本地离线检测自托管 CI 注入与开源 PR 洪峰隐患（RM-WF-001..005）。自动拒绝符号链接、NTFS Junction 与 >512 KiB 文件；模板生成绝不触碰无关工作流。'}
  </div>
</details>

<div class="split">
  <section class="card" aria-label={isEn ? 'Offline Workflow Auditor' : '离线工作流安全审计'}>
    <header class="card-head">
      <h2>{isEn ? 'Offline Workflow Security Audit (RM-WF-001..005)' : '离线工作流安全审计（RM-WF-001..005）'}</h2>
      {#if auditReport}
        <span class="status" data-state={auditReport.passed ? 'ENABLED' : 'REFUSED'}>
          {auditReport.passed ? 'PASS' : 'WARN'}
        </span>
      {/if}
    </header>
    <div class="detail">
      <div class="settings">
        <label for="wf-audit-path">{isEn ? 'Workflow Directory or YAML' : '工作流目录或 YAML 路径'}</label>
        <input
          id="wf-audit-path"
          bind:value={auditPath}
          placeholder="./.github/workflows"
        />
        <label class="check">
          <input type="checkbox" bind:checked={showFixHints} />
          {isEn ? 'Include YAML remediation patches (--fix-hint)' : '展开 YAML 修复补丁建议'}
        </label>
        <div class="actions">
          <HoldButton
            label={auditBusy ? (isEn ? 'Auditing…' : '正在审计…') : (isEn ? 'Hold to Run Security Audit' : '长按执行离线安全审计')}
            tag={isEn ? 'HOLD' : '长按'}
            disabled={auditBusy || !auditPath.trim()}
            onEngage={() => void runAudit()}
          />
        </div>
      </div>

      {#if auditError}<p class="notice" role="alert">{auditError}</p>{/if}

      {#if auditReport}
        <dl class="facts mt-sm">
          <div><dt>{isEn ? 'Scanned Files' : '已扫描文件'}</dt><dd>{auditReport.scanned_files}</dd></div>
          <div><dt>CRITICAL / HIGH</dt><dd>{auditReport.critical_count} / {auditReport.high_count}</dd></div>
          <div><dt>MEDIUM / LOW</dt><dd>{auditReport.medium_count} / {auditReport.low_count}</dd></div>
        </dl>

        {#if auditReport.findings.length === 0}
          <p class="notice">
            {isEn ? 'No self-hosted security or PR-flood issues detected.' : '未发现自托管安全或开源 PR 洪峰隐患。'}
          </p>
        {:else}
          {#each auditReport.findings as f, idx (`${f.rule_id}-${f.file}-${idx}`)}
            <div class="settings divider-top">
              <strong>[{f.severity}] {f.rule_id} · {f.file}{f.job ? ` (${f.job})` : ''}{f.line ? `:${f.line}` : ''}</strong>
              <p class="muted">{f.message}</p>
              <small>{isEn ? 'Fix: ' : '修复：'}{f.remediation}</small>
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
      <h2>{isEn ? 'Generate Safe Workflow Templates' : '一键生成安全双轨工作流模板'}</h2>
    </header>
    <div class="detail">
      <div class="settings">
        <label for="wf-init-dir">{isEn ? 'Target .github/workflows Folder' : '目标 .github/workflows 目录'}</label>
        <input
          id="wf-init-dir"
          bind:value={initDir}
          placeholder="./.github/workflows"
        />
        <label for="wf-init-preset">{isEn ? 'Template Preset' : '工作流模板预设'}</label>
        <select id="wf-init-preset" bind:value={initPreset}>
          <option value="oss-dual-track">
            {isEn ? 'oss-dual-track (Fork -> Hosted; Trusted -> RunnerMesh)' : 'oss-dual-track（开源双轨防洪峰）'}
          </option>
          <option value="demand-bridge">
            {isEn ? 'demand-bridge (Zero-PAT Hub demand signal)' : 'demand-bridge（零 PAT 队列需求信号桥）'}
          </option>
          <option value="all">
            {isEn ? 'all (Generate both templates)' : 'all（同时生成两套模板）'}
          </option>
        </select>
        <label class="check">
          <input type="checkbox" bind:checked={initForce} />
          {isEn ? 'Overwrite existing RunnerMesh templates (--force)' : '允许覆盖同名 RunnerMesh 模板文件'}
        </label>
        <div class="actions">
          <button class="primary" disabled={initBusy || !initDir.trim()} onclick={() => void runInit()}>
            {initBusy ? (isEn ? 'Writing…' : '写入中…') : (isEn ? 'Generate Safe Templates' : '生成安全工作流')}
          </button>
        </div>
      </div>

      {#if initError}<p class="notice" role="alert">{initError}</p>{/if}

      {#if initReport}
        <dl class="facts mt-sm">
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
    margin: 4px 0 0;
    padding: 8px 10px;
    background: var(--sidebar);
    border: 1px solid var(--border);
    border-left: 2px solid var(--accent);
    font: 11.5px/1.45 var(--mono);
    overflow-x: auto;
    white-space: pre-wrap;
    word-break: break-word;
  }
</style>
