<script lang="ts">
  import { onMount } from 'svelte'
  import {
    meshHealth,
    meshNodeDetail,
    meshNodeHistory,
    meshNodes,
    meshViewerConfig,
    saveMeshViewerConfig,
  } from './bridge'
  import type {
    Action,
    HubHealthResponse,
    MeshConnectorConfig,
    MeshHistoryPoint,
    MeshNodeView,
    MeshNodesListResponse,
    MeshPresenceState,
    MeshViewerConfig,
    Snapshot,
  } from './bridge'
  import { resolveUiLocale } from './autoPolicy'
  import {
    connectorStateLabels,
    filterMeshNodes,
    formatOptionalMetric,
    meshHealthLabels,
    presenceLabels,
    reachabilityLabels,
    validatePublishConfig,
    validateViewerConfig,
  } from './mesh'

  type Props = {
    snapshot?: Snapshot
    connected: boolean
    busy: boolean
    onRun: (action: Action, label: string, reply: 'runners' | 'accepted') => Promise<boolean>
  }

  let { snapshot, connected, busy, onRun }: Props = $props()

  const locale = $derived(resolveUiLocale(snapshot?.effective_ui_preferences.locale))
  const isEn = $derived(locale === 'en')

  // Independent read-only Hub viewer state (works in Management-Only mode even without local Agent!)
  let viewerCfg = $state<MeshViewerConfig>({
    hub_url: '',
    credential_key: '',
    allow_insecure_loopback: false,
  })
  let viewerValidation = $state('')
  let viewerBusy = $state(false)
  let viewerError = $state('')
  let healthInfo = $state<HubHealthResponse | null>(null)
  let fleet = $state<MeshNodesListResponse | null>(null)
  let presenceFilter = $state<MeshPresenceState | 'ALL'>('ALL')
  let search = $state('')
  let selectedNodeId = $state('')
  let selectedNode = $state<MeshNodeView | null>(null)
  let selectedHistory = $state<MeshHistoryPoint[]>([])
  let detailError = $state('')

  // Separate local Agent outbound publish configuration (opt-in, default disabled).
  let publishDraft = $state<MeshConnectorConfig | null>(null)
  let publishDirty = $state(false)
  let publishValidation = $state('')
  let publishError = $state('')

  const filteredNodes = $derived(filterMeshNodes(fleet?.nodes ?? [], presenceFilter, search))
  const activeNode = $derived(
    selectedNode?.node_id === selectedNodeId
      ? selectedNode
      : filteredNodes.find((n) => n.node_id === selectedNodeId) ?? filteredNodes[0] ?? null,
  )

  $effect(() => {
    const incoming = snapshot?.mesh_config
    if (incoming && !publishDirty) {
      publishDraft = { ...incoming }
      publishValidation = ''
    }
  })

  onMount(() => {
    void meshViewerConfig()
      .then((cfg) => {
        viewerCfg = { ...cfg }
        if (cfg.hub_url.trim() && cfg.credential_key.trim()) {
          void refreshFleet()
        }
      })
      .catch(() => {})
  })

  async function testHubHealth() {
    viewerError = ''
    viewerValidation = ''
    viewerBusy = true
    try {
      healthInfo = await meshHealth(viewerCfg.hub_url.trim(), viewerCfg.allow_insecure_loopback)
    } catch (err) {
      healthInfo = null
      viewerError = err instanceof Error ? err.message : String(err)
    } finally {
      viewerBusy = false
    }
  }

  async function saveAndRefreshFleet() {
    const err = validateViewerConfig(viewerCfg, locale)
    if (err) {
      viewerValidation = err
      return
    }
    viewerValidation = ''
    viewerError = ''
    viewerBusy = true
    try {
      viewerCfg = await saveMeshViewerConfig({
        hub_url: viewerCfg.hub_url.trim(),
        credential_key: viewerCfg.credential_key.trim(),
        allow_insecure_loopback: viewerCfg.allow_insecure_loopback,
      })
      await refreshFleetInternal()
    } catch (e) {
      viewerError = e instanceof Error ? e.message : String(e)
    } finally {
      viewerBusy = false
    }
  }

  async function refreshFleet() {
    const err = validateViewerConfig(viewerCfg, locale)
    if (err) {
      viewerValidation = err
      return
    }
    viewerValidation = ''
    viewerError = ''
    viewerBusy = true
    try {
      await refreshFleetInternal()
    } catch (e) {
      viewerError = e instanceof Error ? e.message : String(e)
    } finally {
      viewerBusy = false
    }
  }

  async function refreshFleetInternal() {
    const data = await meshNodes(
      viewerCfg.hub_url.trim(),
      viewerCfg.credential_key.trim(),
      viewerCfg.allow_insecure_loopback,
      100,
      0,
    )
    fleet = data
    const nextId = data.nodes.some((n) => n.node_id === selectedNodeId)
      ? selectedNodeId
      : data.nodes[0]?.node_id ?? ''
    if (nextId) {
      await selectNode(nextId)
    } else {
      selectedNodeId = ''
      selectedNode = null
      selectedHistory = []
    }
  }

  async function selectNode(nodeId: string) {
    selectedNodeId = nodeId
    detailError = ''
    if (!nodeId || !viewerCfg.hub_url.trim() || !viewerCfg.credential_key.trim()) return
    try {
      const [detail, hist] = await Promise.all([
        meshNodeDetail(
          viewerCfg.hub_url.trim(),
          viewerCfg.credential_key.trim(),
          viewerCfg.allow_insecure_loopback,
          nodeId,
        ),
        meshNodeHistory(
          viewerCfg.hub_url.trim(),
          viewerCfg.credential_key.trim(),
          viewerCfg.allow_insecure_loopback,
          nodeId,
          100,
        ),
      ])
      selectedNode = detail
      selectedHistory = [...hist.points].reverse()
    } catch (e) {
      detailError = e instanceof Error ? e.message : String(e)
    }
  }

  function markPublishDirty() {
    publishDirty = true
    publishError = ''
    publishValidation = publishDraft ? (validatePublishConfig(publishDraft, locale) ?? '') : ''
  }

  async function applyPublishConfig() {
    if (!publishDraft) return
    const err = validatePublishConfig(publishDraft, locale)
    if (err) {
      publishValidation = err
      return
    }
    publishValidation = ''
    publishError = ''
    const payload: MeshConnectorConfig = {
      ...publishDraft,
      hub_url: publishDraft.hub_url?.trim() || null,
      node_id: publishDraft.node_id?.trim() || null,
      display_alias: publishDraft.display_alias?.trim() || null,
      credential_key: publishDraft.credential_key?.trim() || null,
    }
    const ok = await onRun(
      { action: 'set-mesh-config', config: payload },
      isEn ? 'Apply Local Mesh Publish Config' : '应用本机 Mesh 上报配置',
      'accepted',
    )
    if (ok) publishDirty = false
    else {
      publishError = isEn
        ? 'Agent rejected Mesh publish config; your draft has been preserved.'
        : 'Agent 拒绝了 Mesh 上报配置，已保留草稿。'
    }
  }

  async function resetPublishConfig() {
    publishValidation = ''
    publishError = ''
    const ok = await onRun(
      { action: 'reset-mesh-config' },
      isEn ? 'Disable & Reset Local Mesh Publish' : '关闭并重置本机 Mesh 上报',
      'accepted',
    )
    if (ok) publishDirty = false
  }

  function formatTs(ms: number | null): string {
    if (ms === null) return isEn ? 'Never' : '暂无'
    return new Date(ms).toLocaleTimeString(isEn ? 'en-US' : 'zh-CN', { hour12: false })
  }
</script>

<div class="summary" aria-label={isEn ? 'Mesh Mode Banner' : '网格观测模式说明'}>
  <strong>{isEn ? 'v0.4-A Read-Only Mesh Observation' : 'v0.4-A 只读网格观测'}</strong>
  <span>
    {connected
      ? (isEn ? 'Local Agent connected (Local & Mesh scopes stay separate)' : '本机 Agent 在线（本机控制与远程观测严格分离）')
      : (isEn ? 'Management-only mode: observing Hub without requiring a local Agent' : '纯管理端模式：无需本机 Agent 即可只读观测 Hub')}
  </span>
  <span>{isEn ? 'No remote mode/command/drain controls in v0.4-A' : 'v0.4-A 不含远程模式切换、排空或命令执行'}</span>
</div>

<section class="card" aria-label={isEn ? 'Hub Viewer Connection' : 'Hub 只读查看连接'}>
  <header class="card-head">
    <h2>{isEn ? 'Hub Viewer Connection (Read-Only)' : 'Hub 只读观测连接（独立于本机上报凭据）'}</h2>
    <div class="actions">
      <button disabled={viewerBusy || !viewerCfg.hub_url.trim()} onclick={testHubHealth}>
        {isEn ? 'Check Health' : '检测健康'}
      </button>
      <button class="primary" disabled={viewerBusy} onclick={saveAndRefreshFleet}>
        {viewerBusy ? (isEn ? 'Loading…' : '读取中…') : (isEn ? 'Save & Refresh Fleet' : '保存并刷新节点')}
      </button>
    </div>
  </header>
  <div class="detail settings">
    <div class="sim-grid">
      <label>
        {isEn ? 'Hub URL (HTTPS required off-loopback)' : 'Hub 地址（非回环强制 HTTPS）'}
        <input type="url" placeholder="https://hub.internal.example:8443" bind:value={viewerCfg.hub_url} />
      </label>
      <label>
        {isEn ? 'Viewer Credential Key (OS Credential Manager)' : '只读查看凭据键名（系统凭据管理器）'}
        <input type="text" placeholder="runnermesh-hub-viewer" bind:value={viewerCfg.credential_key} />
      </label>
    </div>
    <label class="check">
      <input type="checkbox" bind:checked={viewerCfg.allow_insecure_loopback} />
      {isEn
        ? 'Allow plain HTTP strictly on localhost / 127.0.0.1 (isolated loopback test only)'
        : '仅允许 localhost / 127.0.0.1 明文 HTTP（隔离回环测试专用）'}
    </label>
    <small class="muted">
      {isEn
        ? 'Viewer tokens are resolved exclusively in the Rust backend; the GUI renderer never receives raw secrets.'
        : '只读 Token 仅在 Rust 后端读取，前端界面与日志绝不接触明文密钥。'}
    </small>
    {#if healthInfo}
      <p class="muted">Hub Health: <strong>{healthInfo.status}</strong> (protocol v{healthInfo.schema_version})</p>
    {/if}
    {#if viewerValidation}<p class="notice" role="alert">{viewerValidation}</p>{/if}
    {#if viewerError}<p class="notice" role="alert">{viewerError}</p>{/if}
  </div>
</section>

{#if fleet}
  <div class="summary policy-section" aria-label={isEn ? 'Fleet Aggregation Summary' : '集群聚合摘要'}>
    <span><strong>{fleet.summary.online_nodes}</strong> {isEn ? 'Online (Fresh)' : '在线（新鲜）'}</span>
    <span><strong>{fleet.summary.stale_nodes}</strong> {isEn ? 'Stale' : '过期'}</span>
    <span><strong>{fleet.summary.offline_nodes}</strong> {isEn ? 'Offline' : '离线'}</span>
    <span><strong>{fleet.summary.unknown_nodes}</strong> {isEn ? 'Unknown' : '未知'}</span>
    <span><strong>{fleet.summary.fresh_admitted_idle_runners}</strong> {isEn ? 'Fresh Eligible Idle Runners' : '新鲜可接单空闲 Runner'}</span>
    <span><strong>{fleet.summary.fresh_busy_runners}</strong> {isEn ? 'Fresh Busy' : '新鲜忙碌'}</span>
    <span><strong>{fleet.summary.fresh_unknown_runners}</strong> {isEn ? 'Fresh Unknown' : '状态未知'}</span>
    <span><strong>{fleet.summary.fresh_online_logical_cpus}</strong> {isEn ? 'Fresh Online CPUs' : '新鲜在线逻辑核'}</span>
  </div>
{/if}

<div class="split policy-section">
  <section class="card" aria-label={isEn ? 'Mesh Nodes' : '网格节点列表'}>
    <header class="card-head">
      <h2>{isEn ? 'Registered Nodes' : '已注册节点'} <small>{filteredNodes.length} / {fleet?.total ?? 0}</small></h2>
      <div class="actions">
        <input type="search" placeholder={isEn ? 'Node ID or alias' : '节点 ID 或别名'} bind:value={search} />
        <select bind:value={presenceFilter}>
          <option value="ALL">{isEn ? 'All states' : '全部状态'}</option>
          <option value="ONLINE">{presenceLabels[locale].ONLINE}</option>
          <option value="STALE">{presenceLabels[locale].STALE}</option>
          <option value="OFFLINE">{presenceLabels[locale].OFFLINE}</option>
          <option value="UNKNOWN">{presenceLabels[locale].UNKNOWN}</option>
        </select>
        <button disabled={viewerBusy || !fleet} onclick={refreshFleet}>{isEn ? 'Refresh' : '刷新'}</button>
      </div>
    </header>
    <div class="rows">
      {#each filteredNodes as item (item.node_id)}
        <div class="row" class:chosen={item.node_id === activeNode?.node_id}>
          <button class="runner-item" aria-pressed={item.node_id === activeNode?.node_id} onclick={() => selectNode(item.node_id)}>
            <span class="runner-icon" aria-hidden="true">◈</span>
            <span class="row-text">
              <strong>{item.display_alias ?? item.node_id}</strong>
              <small><code>{item.node_id}</code> · {item.latest_snapshot?.agent_version ?? '—'}</small>
              <small>
                <span class="status" data-state={item.presence}>{presenceLabels[locale][item.presence]}</span>
                {#if item.age_seconds !== null} · {item.age_seconds}s{/if}
                {#if item.revoked} · {isEn ? 'REVOKED' : '已吊销'}{/if}
              </small>
            </span>
          </button>
        </div>
      {:else}
        <p class="empty">
          {fleet
            ? (isEn ? 'No nodes match the current filter.' : '当前筛选条件下无节点。')
            : (isEn ? 'Configure a Hub URL and viewer credential key above to load fleet observations.' : '请在上方填写 Hub 地址与只读凭据键名后刷新节点列表。')}
        </p>
      {/each}
    </div>
  </section>

  <section class="card" aria-label={isEn ? 'Node Detail' : '节点详情'}>
    <header class="card-head">
      <h2>{isEn ? 'Node Detail (Read-Only)' : '节点观测详情（只读）'}</h2>
      {#if activeNode}
        <span class="status" data-state={activeNode.presence}>{presenceLabels[locale][activeNode.presence]}</span>
      {/if}
    </header>
    <div class="detail">
      {#if detailError}<p class="notice" role="alert">{detailError}</p>{/if}
      {#if activeNode}
        {@const snap = activeNode.latest_snapshot}
        <h3>{activeNode.display_alias ?? activeNode.node_id}</h3>
        {#if activeNode.presence === 'STALE' || activeNode.presence === 'OFFLINE'}
          <p class="notice" role="alert">
            {isEn
              ? 'Last-known snapshot is stale/offline based on Hub receipt clock and is excluded from available capacity.'
              : '按 Hub 接收时间判定，该节点数据已过期/离线，不计入可用容量。'}
          </p>
        {/if}
        <dl class="facts">
          <div><dt>Node ID</dt><dd><code>{activeNode.node_id}</code></dd></div>
          <div><dt>{isEn ? 'Hub Last Receipt' : 'Hub 最近接收'}</dt><dd>{formatTs(activeNode.received_at_unix_ms)}{activeNode.age_seconds !== null ? ` (${activeNode.age_seconds}s)` : ''}</dd></div>
          <div><dt>{isEn ? 'Session Epoch / Seq' : '会话纪元 / 序号'}</dt><dd>epoch {activeNode.current_session_epoch} · seq {activeNode.last_sequence}</dd></div>
          {#if snap}
            <div><dt>{isEn ? 'Agent & Host' : 'Agent 与宿主'}</dt><dd>{snap.agent_version} · {snap.host.os}/{snap.host.arch} · {snap.host.logical_cpu_count} CPUs</dd></div>
            <div><dt>{isEn ? 'Host Telemetry' : '宿主资源观测'}</dt><dd>CPU {formatOptionalMetric(snap.host.cpu_utilization_percent, '%', locale)} · Mem {formatOptionalMetric(snap.host.memory_available_mib, 'MiB', locale)} / {formatOptionalMetric(snap.host.memory_total_mib, 'MiB', locale)}</dd></div>
            <div><dt>{isEn ? 'Health / Mode' : '健康 / 模式'}</dt><dd>{meshHealthLabels[locale][snap.health]} · {snap.policy.user_mode} ({snap.activity.effective_activity}) · {snap.activity.power_context}</dd></div>
            <div><dt>{isEn ? 'Desired vs Achieved Admission' : '目标准入 vs 实际达成'}</dt><dd>{snap.policy.allow_new_work ? (isEn ? 'ALLOW' : '允许新任务') : (isEn ? 'WITHDRAW' : '撤回准入')} · {snap.policy.desired_node_state} / {snap.policy.achieved_node_state ?? (isEn ? 'UNKNOWN' : '未知')} (<code>{snap.policy.reason_code}</code>)</dd></div>
            <div><dt>{isEn ? 'Resource Capabilities' : '资源控制能力'}</dt><dd>CPU {snap.resource_capabilities.job_object_cpu_rate} · EcoQoS {snap.resource_capabilities.eco_qos} · {snap.policy.resource_control_enabled ? snap.policy.active_resource_profile : (isEn ? 'Observe Only' : '仅观察')}</dd></div>
          {:else}
            <div><dt>{isEn ? 'Snapshot' : '快照'}</dt><dd>{isEn ? 'Registered, awaiting first snapshot' : '已注册，尚未收到首条快照'}</dd></div>
          {/if}
        </dl>

        {#if snap?.runners.length}
          <h3 class="subsection-title">{isEn ? 'Opaque Scoped Runners' : '匿名隔离 Runner 摘要'}</h3>
          <div class="policy-runner-list">
            {#each snap.runners as r (r.runner_key)}
              <div class="policy-runner-item">
                <div class="policy-runner-head">
                  <code>{r.runner_key}</code>
                  <small>{r.backend_kind}</small>
                  <span class="status" data-state={r.reachability}>{reachabilityLabels[locale][r.reachability]}</span>
                </div>
                <small class="muted">
                  {isEn ? 'Admission' : '准入'}: {r.admission_sync_state} ({r.selector_present === null ? 'UNKNOWN' : r.selector_present ? 'admit' : 'withdrawn'})
                  · {isEn ? 'Resource' : '资源'}: {r.resource_effective_state ?? 'UNKNOWN'}
                  {r.effective_cpu_max_percent !== null ? ` (${r.effective_cpu_max_percent}%)` : ''}
                  · {isEn ? 'Mem' : '内存'}: {formatOptionalMetric(r.memory_working_set_mib, 'MiB', locale)}
                  {#if r.reason_code} · <code>{r.reason_code}</code>{/if}
                </small>
              </div>
            {/each}
          </div>
        {/if}

        <h3 class="subsection-title">{isEn ? 'Bounded Node History' : '节点有限历史采样'} ({selectedHistory.length})</h3>
        {#if selectedHistory.length}
          {#each selectedHistory.slice(0, 20) as pt (`${pt.session_epoch}-${pt.sequence}`)}
            <div class="history">
              <time>{formatTs(pt.received_at_unix_ms)}</time>
              <span>
                <strong>{meshHealthLabels[locale][pt.health]} · {pt.user_mode} · {pt.effective_activity} · {pt.power_context}</strong>
                <small>
                  seq {pt.sequence} · {pt.allow_new_work ? (isEn ? 'ALLOW' : '允许') : (isEn ? 'WITHDRAW' : '撤回')}
                  · runners {pt.runners_total} (idle {pt.runners_admitted_idle}, busy {pt.runners_busy}, unk {pt.runners_unknown})
                </small>
              </span>
            </div>
          {/each}
        {:else}
          <p class="muted">{isEn ? 'No history samples recorded yet.' : '暂无历史采样记录。'}</p>
        {/if}
      {:else}
        <p class="muted">{isEn ? 'Select a node to inspect its latest verified observation.' : '请选择一个节点查看其只读观测详情。'}</p>
      {/if}
    </div>
  </section>
</div>

<section class="card policy-section" aria-label={isEn ? 'Local Agent Outbound Mesh Publisher' : '本机 Agent 出站上报设置'}>
  <header class="card-head">
    <h2>{isEn ? 'Local Agent Outbound Mesh Publish (Opt-In)' : '本机 Agent 出站上报设置（默认关闭，独立凭据）'}</h2>
    <div class="actions">
      {#if snapshot?.mesh_status}
        <span class="status" data-state={snapshot.mesh_status.state}>
          {connectorStateLabels[locale][snapshot.mesh_status.state]}
        </span>
      {/if}
      <button disabled={!connected || busy} onclick={resetPublishConfig}>{isEn ? 'Disable & Reset' : '关闭并重置'}</button>
      <button class="primary" disabled={!connected || busy || !publishDraft || !!publishValidation} onclick={applyPublishConfig}>{isEn ? 'Save Publish Settings' : '保存上报配置'}</button>
    </div>
  </header>
  <div class="detail settings">
    {#if connected && publishDraft}
      <label class="check">
        <input type="checkbox" checked={publishDraft.enabled} disabled={busy}
          onchange={(e) => { if (publishDraft) { publishDraft.enabled = e.currentTarget.checked; markPublishDirty() } }} />
        {isEn
          ? 'Enable outbound sanitized snapshot publishing to Hub (off by default; local policy works completely offline)'
          : '启用本机脱敏快照出站上报（默认关闭；离线时本机策略不受任何影响）'}
      </label>
      <div class="sim-grid">
        <label>
          {isEn ? 'Hub URL' : 'Hub 地址'}
          <input type="url" placeholder="https://hub.internal.example:8443" value={publishDraft.hub_url ?? ''}
            oninput={(e) => { if (publishDraft) { publishDraft.hub_url = e.currentTarget.value || null; markPublishDirty() } }} />
        </label>
        <label>
          {isEn ? 'Opaque Node ID' : '稳定匿名 Node ID'}
          <input type="text" placeholder="node-..." value={publishDraft.node_id ?? ''}
            oninput={(e) => { if (publishDraft) { publishDraft.node_id = e.currentTarget.value || null; markPublishDirty() } }} />
        </label>
        <label>
          {isEn ? 'Display Alias (optional)' : '显示别名（可选，非敏感）'}
          <input type="text" placeholder="workstation-a" value={publishDraft.display_alias ?? ''}
            oninput={(e) => { if (publishDraft) { publishDraft.display_alias = e.currentTarget.value || null; markPublishDirty() } }} />
        </label>
        <label>
          {isEn ? 'Node-Write Credential Key' : '节点写凭据键名（系统凭据管理器）'}
          <input type="text" placeholder="runnermesh-hub-node-write" value={publishDraft.credential_key ?? ''}
            oninput={(e) => { if (publishDraft) { publishDraft.credential_key = e.currentTarget.value || null; markPublishDirty() } }} />
        </label>
        <label>
          {isEn ? 'Session Epoch' : '已注册会话纪元'}
          <input type="number" min="0" value={publishDraft.session_epoch}
            oninput={(e) => { if (publishDraft) { publishDraft.session_epoch = Number.parseInt(e.currentTarget.value, 10) || 0; markPublishDirty() } }} />
        </label>
        <label>
          {isEn ? 'Heartbeat (5–120 s)' : '心跳间隔（5–120 秒）'}
          <input type="number" min="5" max="120" value={publishDraft.heartbeat_interval_secs}
            oninput={(e) => { if (publishDraft) { publishDraft.heartbeat_interval_secs = Number.parseInt(e.currentTarget.value, 10) || 15; markPublishDirty() } }} />
        </label>
      </div>
      <label class="check">
        <input type="checkbox" checked={publishDraft.allow_insecure_loopback} disabled={busy}
          onchange={(e) => { if (publishDraft) { publishDraft.allow_insecure_loopback = e.currentTarget.checked; markPublishDirty() } }} />
        {isEn ? 'Allow loopback HTTP only (isolated test)' : '仅允许本机回环 HTTP（隔离测试）'}
      </label>
      {#if snapshot?.mesh_status}
        <small class="muted">
          seq {snapshot.mesh_status.last_published_sequence}
          · {isEn ? 'Last Hub Receipt' : '最近 Hub 确认'}: {formatTs(snapshot.mesh_status.last_hub_received_unix_ms)}
          {#if snapshot.mesh_status.reason_code} · <code>{snapshot.mesh_status.reason_code}</code>{/if}
        </small>
      {/if}
      {#if publishValidation}<p class="notice" role="alert">{publishValidation}</p>{/if}
      {#if publishError}<p class="notice" role="alert">{publishError}</p>{/if}
    {:else}
      <p class="muted">
        {isEn
          ? 'Local Agent is not connected; outbound publish settings are unavailable in management-only mode.'
          : '本机 Agent 未连接；纯管理端模式下仅使用上方 Mesh 只读观测功能。'}
      </p>
    {/if}
  </div>
</section>
