<script lang="ts">
  import { onMount } from 'svelte'
  import {
    meshAlertsStatus,
    meshCoordinationStatus,
    meshDisconnectViewer,
    meshEvaluateCoordination,
    meshHealth,
    meshInsights,
    meshNodeCommands,
    meshNodeDetail,
    meshNodeHistory,
    meshNodes,
    meshPrepareNodeIdentity,
    meshPromptImportManager,
    meshPromptImportViewer,
    meshPromptRegisterNode,
    meshSendRemoteCommand,
    meshTestConnection,
    meshUpdateCoordinationPolicy,
    meshViewerConfig,
    saveMeshViewerConfig,
  } from './bridge'
  import type {
    Action,
    CoordinationStatusResponse,
    FleetInsightsResponse,
    HubAlertStatusResponse,
    HubHealthResponse,
    MeshConnectorConfig,
    MeshHistoryPoint,
    MeshNodeHistoryResponse,
    MeshNodeView,
    MeshNodesListResponse,
    MeshPresenceState,
    MeshRemoteCommandKind,
    MeshRemoteCommandRecord,
    MeshViewerConfig,
    NodeEnrollmentReceipt,
    PreparedNodeIdentity,
    Snapshot,
    ViewerConnectionCheck,
  } from './bridge'
  import { resolveUiLocale } from './autoPolicy'
  import {
    classifyMeshError,
    commandStatusLabels,
    connectorStateLabels,
    environmentBadgeLabel,
    filterMeshNodes,
    formatOptionalMetric,
    formatRemoteCommandKind,
    groupMeshNodesByParent,
    meshHealthLabels,
    parseCapabilityTags,
    presenceLabels,
    reachabilityLabels,
    validateHubUrl,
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
    manager_credential_key: null,
  })
  let viewerValidation = $state('')
  let viewerBusy = $state(false)
  let viewerError = $state('')
  let viewerNotice = $state('')
  let deleteLocalCredOnDisconnect = $state(false)
  let healthInfo = $state<HubHealthResponse | null>(null)
  let connCheck = $state<ViewerConnectionCheck | null>(null)
  let fleet = $state<MeshNodesListResponse | null>(null)
  let fleetInsights = $state<FleetInsightsResponse | null>(null)
  let alertStatus = $state<HubAlertStatusResponse | null>(null)
  let presenceFilter = $state<MeshPresenceState | 'ALL'>('ALL')
  let search = $state('')
  let selectedNodeId = $state('')
  let selectedNode = $state<MeshNodeView | null>(null)
  let selectedHistory = $state<MeshHistoryPoint[]>([])
  let selectedHistoryMeta = $state<Pick<MeshNodeHistoryResponse, 'retention_hours' | 'max_history_per_node' | 'history_sample_interval_secs'> | null>(null)
  let selectedCommands = $state<MeshRemoteCommandRecord[]>([])
  let remoteModeChoice = $state('work')
  let remoteBusy = $state(false)
  let remoteNotice = $state('')
  let remoteError = $state('')
  let detailError = $state('')
  let coordStatus = $state<CoordinationStatusResponse | null>(null)
  let coordBusy = $state(false)
  let coordNotice = $state('')
  let coordError = $state('')
  let coordTargetWarm = $state(1)
  let coordDemandEnabled = $state(false)
  let coordMinWarm = $state(0)
  let coordMaxWarm = $state(4)
  let coordScaleUpCooldown = $state(30)
  let coordScaleDownCooldown = $state(180)

  // Separate local Agent outbound publish configuration & guided enrollment state (opt-in, default disabled).
  let publishDraft = $state<MeshConnectorConfig | null>(null)
  let publishTagsText = $state('')
  let publishDirty = $state(false)
  let publishValidation = $state('')
  let publishError = $state('')
  let publishNotice = $state('')
  let onboardingBusy = $state(false)
  let preparedId = $state<PreparedNodeIdentity | null>(null)
  let lastEnrollReceipt = $state<NodeEnrollmentReceipt | null>(null)

  const filteredNodes = $derived(filterMeshNodes(fleet?.nodes ?? [], presenceFilter, search))
  const groupedNodes = $derived(groupMeshNodesByParent(filteredNodes))
  const activeNode = $derived(
    selectedNode?.node_id === selectedNodeId
      ? selectedNode
      : filteredNodes.find((n) => n.node_id === selectedNodeId) ?? filteredNodes[0] ?? null,
  )

  $effect(() => {
    const incoming = snapshot?.mesh_config
    if (incoming && !publishDirty) {
      publishDraft = {
        ...incoming,
        priority_weight: incoming.priority_weight ?? 100,
        max_admitted_runners: incoming.max_admitted_runners ?? 1,
        battery_contribution_allowed: incoming.battery_contribution_allowed ?? false,
        capability_tags: [...(incoming.capability_tags ?? [])],
      }
      publishTagsText = (incoming.capability_tags ?? []).join(', ')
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
    viewerNotice = ''
    viewerValidation = ''
    viewerBusy = true
    try {
      healthInfo = await meshHealth(viewerCfg.hub_url.trim(), viewerCfg.allow_insecure_loopback)
      if (viewerCfg.credential_key.trim()) {
        connCheck = await meshTestConnection(
          viewerCfg.hub_url.trim(),
          viewerCfg.credential_key.trim(),
          viewerCfg.allow_insecure_loopback,
        )
      } else {
        connCheck = null
      }
    } catch (err) {
      connCheck = null
      viewerError = classifyMeshError(err instanceof Error ? err.message : String(err), locale).message
    } finally {
      viewerBusy = false
    }
  }

  async function importViewerWithOsPrompt() {
    const urlErr = validateHubUrl(viewerCfg.hub_url, viewerCfg.allow_insecure_loopback, locale)
    if (urlErr) {
      viewerValidation = urlErr
      return
    }
    viewerValidation = ''
    viewerError = ''
    viewerNotice = ''
    viewerBusy = true
    try {
      const key = viewerCfg.credential_key.trim() || 'runnermesh-mesh-viewer'
      const receipt = await meshPromptImportViewer(
        viewerCfg.hub_url.trim(),
        key,
        viewerCfg.allow_insecure_loopback,
      )
      viewerCfg = {
        hub_url: receipt.hub_url,
        credential_key: receipt.credential_key,
        allow_insecure_loopback: viewerCfg.allow_insecure_loopback,
        manager_credential_key: viewerCfg.manager_credential_key ?? null,
      }
      connCheck = {
        health_status: 'ok',
        hub_version: receipt.hub_version,
        hub_commit: receipt.hub_commit,
        protocol_schema_version: receipt.protocol_schema_version,
        total_nodes: receipt.total_nodes,
      }
      viewerNotice = isEn
        ? `Verified & imported viewer token into Windows Credential Manager key "${receipt.credential_key}" (Hub ${receipt.hub_version}, ${receipt.total_nodes} nodes).`
        : `已通过 Hub 校验并将只读令牌存入系统凭据键「${receipt.credential_key}」（Hub ${receipt.hub_version}，共 ${receipt.total_nodes} 个节点）。`
      await refreshFleetInternal()
    } catch (e) {
      viewerError = classifyMeshError(e instanceof Error ? e.message : String(e), locale).message
    } finally {
      viewerBusy = false
    }
  }

  async function importManagerWithOsPrompt() {
    const urlErr = validateHubUrl(viewerCfg.hub_url, viewerCfg.allow_insecure_loopback, locale)
    if (urlErr) {
      viewerValidation = urlErr
      return
    }
    viewerValidation = ''
    viewerError = ''
    viewerNotice = ''
    viewerBusy = true
    try {
      const key = viewerCfg.manager_credential_key?.trim() || 'runnermesh-mesh-manager'
      const receipt = await meshPromptImportManager(
        viewerCfg.hub_url.trim(),
        key,
        viewerCfg.allow_insecure_loopback,
      )
      viewerCfg = {
        ...viewerCfg,
        hub_url: receipt.hub_url,
        manager_credential_key: receipt.credential_key,
      }
      viewerNotice = isEn
        ? `Verified & imported manager-control token into Windows Credential Manager key "${receipt.credential_key}" (Hub ${receipt.hub_version}).`
        : `已校验并将远程管理令牌存入系统凭据键「${receipt.credential_key}」（Hub ${receipt.hub_version}）。`
    } catch (e) {
      viewerError = classifyMeshError(e instanceof Error ? e.message : String(e), locale).message
    } finally {
      viewerBusy = false
    }
  }

  async function disconnectLocalViewer() {
    viewerError = ''
    viewerNotice = ''
    viewerValidation = ''
    viewerBusy = true
    try {
      const receipt = await meshDisconnectViewer(
        viewerCfg.credential_key.trim() || null,
        deleteLocalCredOnDisconnect,
      )
      viewerCfg = { hub_url: '', credential_key: '', allow_insecure_loopback: false, manager_credential_key: null }
      healthInfo = null
      connCheck = null
      fleet = null
      selectedNodeId = ''
      selectedNode = null
      selectedHistory = []
      selectedHistoryMeta = null
      selectedCommands = []
      viewerNotice = isEn
        ? `Disconnected local viewer (local credential deleted: ${receipt.deleted_local_credential ? 'yes' : 'no'}). Remote Hub token was NOT revoked; Hub admin can run "runnermesh-hub revoke-token" if needed.`
        : `已断开本机查看连接（已删除本机凭据：${receipt.deleted_local_credential ? '是' : '否'}）。此操作不会吊销 Hub 远端令牌；如需远端吊销请由 Hub 管理员执行 revoke-token。`
    } catch (e) {
      viewerError = classifyMeshError(e instanceof Error ? e.message : String(e), locale).message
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
        manager_credential_key: viewerCfg.manager_credential_key?.trim() || null,
      })
      await refreshFleetInternal()
    } catch (e) {
      viewerError = classifyMeshError(e instanceof Error ? e.message : String(e), locale).message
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
      viewerError = classifyMeshError(e instanceof Error ? e.message : String(e), locale).message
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
    void meshCoordinationStatus(
      viewerCfg.hub_url.trim(),
      viewerCfg.credential_key.trim(),
      viewerCfg.allow_insecure_loopback,
      10,
    )
      .then((cs) => {
        coordStatus = cs
        coordTargetWarm = cs.policy.target_warm_admitted_runners
        coordDemandEnabled = cs.policy.demand_elasticity_enabled ?? false
        coordMinWarm = cs.policy.min_warm_admitted_runners ?? 0
        coordMaxWarm = cs.policy.max_warm_admitted_runners ?? 4
        coordScaleUpCooldown = cs.policy.demand_scale_up_cooldown_secs ?? 30
        coordScaleDownCooldown = cs.policy.demand_scale_down_cooldown_secs ?? 180
      })
      .catch(() => {
        coordStatus = null
      })
    void meshInsights(
      viewerCfg.hub_url.trim(),
      viewerCfg.credential_key.trim(),
      viewerCfg.allow_insecure_loopback,
    )
      .then((ins) => {
        fleetInsights = ins
      })
      .catch(() => {
        fleetInsights = null
      })
    void meshAlertsStatus(
      viewerCfg.hub_url.trim(),
      viewerCfg.credential_key.trim(),
      viewerCfg.allow_insecure_loopback,
    )
      .then((al) => {
        alertStatus = al
      })
      .catch(() => {
        alertStatus = null
      })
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
    remoteError = ''
    remoteNotice = ''
    if (!nodeId || !viewerCfg.hub_url.trim() || !viewerCfg.credential_key.trim()) return
    try {
      const [detail, hist, cmds] = await Promise.all([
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
        meshNodeCommands(
          viewerCfg.hub_url.trim(),
          viewerCfg.credential_key.trim(),
          viewerCfg.allow_insecure_loopback,
          nodeId,
          25,
        ).catch(() => null),
      ])
      selectedNode = detail
      selectedHistory = [...hist.points].reverse()
      selectedHistoryMeta = {
        retention_hours: hist.retention_hours,
        max_history_per_node: hist.max_history_per_node,
        history_sample_interval_secs: hist.history_sample_interval_secs,
      }
      selectedCommands = cmds ? cmds.commands : []
    } catch (e) {
      detailError = classifyMeshError(e instanceof Error ? e.message : String(e), locale).message
    }
  }

  async function dispatchRemoteCommand(kind: MeshRemoteCommandKind) {
    if (!activeNode) return
    const mgrKey = viewerCfg.manager_credential_key?.trim()
    if (!mgrKey) {
      remoteError = isEn
        ? 'Import a separate manager-control token (rmm_) above before sending remote commands.'
        : '请先在上方导入独立的远程管理令牌（rmm_）后再下发远程命令。'
      return
    }
    remoteError = ''
    remoteNotice = ''
    remoteBusy = true
    try {
      const expectedRev = activeNode.latest_snapshot?.policy.policy_revision ?? null
      const rec = await meshSendRemoteCommand(
        viewerCfg.hub_url.trim(),
        mgrKey,
        viewerCfg.allow_insecure_loopback,
        activeNode.node_id,
        kind,
        120,
        expectedRev,
        null,
      )
      remoteNotice = isEn
        ? `Queued ${formatRemoteCommandKind(rec.kind, locale)} (${rec.command_id}, status=${rec.status}, TTL=120s). Refresh to inspect node execution receipt.`
        : `已排队下发「${formatRemoteCommandKind(rec.kind, locale)}」（${rec.command_id}，状态=${commandStatusLabels[locale][rec.status]}，TTL 120 秒）。刷新后可查看节点真实回执。`
      await selectNode(activeNode.node_id)
    } catch (e) {
      remoteError = classifyMeshError(e instanceof Error ? e.message : String(e), locale).message
    } finally {
      remoteBusy = false
    }
  }

  async function runCoordinationDryRun() {
    const mgrKey = viewerCfg.manager_credential_key?.trim()
    if (!mgrKey) {
      coordError = isEn
        ? 'Import a Manager token (rmm_) above to run coordination dry-run or policy updates.'
        : '请先在上方导入管理令牌（rmm_）后再执行容量协调演练或策略变更。'
      return
    }
    coordError = ''
    coordNotice = ''
    coordBusy = true
    try {
      const resp = await meshEvaluateCoordination(
        viewerCfg.hub_url.trim(),
        mgrKey,
        viewerCfg.allow_insecure_loopback,
        true,
      )
      coordNotice = isEn
        ? `Dry-run (${resp.evaluation.summary_reason}): eligible=${resp.evaluation.eligible_nodes}, warm_gap=${resp.evaluation.warm_gap}, planned=${resp.evaluation.planned_actions.length} (0 commands emitted).`
        : `演练结果（${resp.evaluation.summary_reason}）：可参与节点=${resp.evaluation.eligible_nodes}，缺口=${resp.evaluation.warm_gap}，计划动作=${resp.evaluation.planned_actions.length}（零实际下发）。`
      if (coordStatus) {
        coordStatus = { ...coordStatus, evaluation: resp.evaluation }
      }
    } catch (e) {
      coordError = classifyMeshError(e instanceof Error ? e.message : String(e), locale).message
    } finally {
      coordBusy = false
    }
  }

  async function saveCoordinationPolicy(enabled: boolean) {
    const mgrKey = viewerCfg.manager_credential_key?.trim()
    if (!mgrKey || !coordStatus) return
    coordError = ''
    coordNotice = ''
    coordBusy = true
    try {
      const clampedMin = Math.max(0, Math.min(64, coordMinWarm))
      const saved = await meshUpdateCoordinationPolicy(
        viewerCfg.hub_url.trim(),
        mgrKey,
        viewerCfg.allow_insecure_loopback,
        {
          ...coordStatus.policy,
          enabled,
          target_warm_admitted_runners: Math.max(0, Math.min(64, coordTargetWarm)),
          demand_elasticity_enabled: coordDemandEnabled,
          min_warm_admitted_runners: clampedMin,
          max_warm_admitted_runners: Math.max(clampedMin, Math.min(64, coordMaxWarm)),
          demand_scale_up_cooldown_secs: Math.max(0, Math.min(3600, coordScaleUpCooldown)),
          demand_scale_down_cooldown_secs: Math.max(0, Math.min(3600, coordScaleDownCooldown)),
        },
      )
      coordNotice = isEn
        ? `Saved coordination policy (enabled=${saved.enabled}, target_warm=${saved.target_warm_admitted_runners}).`
        : `已保存容量协调策略（启用=${saved.enabled ? '是' : '否'}，目标热备数=${saved.target_warm_admitted_runners}）。`
      coordStatus = await meshCoordinationStatus(
        viewerCfg.hub_url.trim(),
        viewerCfg.credential_key.trim(),
        viewerCfg.allow_insecure_loopback,
        10,
      )
    } catch (e) {
      coordError = classifyMeshError(e instanceof Error ? e.message : String(e), locale).message
    } finally {
      coordBusy = false
    }
  }

  async function generateOrReuseNodeId() {
    if (!publishDraft) return
    publishError = ''
    publishNotice = ''
    onboardingBusy = true
    try {
      const prep = await meshPrepareNodeIdentity(
        publishDraft.node_id ?? null,
        publishDraft.node_salt ?? null,
        publishDraft.display_alias ?? null,
      )
      preparedId = prep
      publishDraft = {
        ...publishDraft,
        node_id: prep.node_id,
        node_salt: prep.node_salt,
        credential_key: publishDraft.credential_key?.trim() || prep.default_credential_key,
      }
      publishDirty = true
    } catch (e) {
      publishError = e instanceof Error ? e.message : String(e)
    } finally {
      onboardingBusy = false
    }
  }

  async function registerNodeWithOsPrompt() {
    if (!publishDraft) return
    const url = publishDraft.hub_url?.trim() || viewerCfg.hub_url.trim()
    const urlErr = validateHubUrl(url, publishDraft.allow_insecure_loopback, locale)
    if (urlErr) {
      publishValidation = urlErr
      return
    }
    publishValidation = ''
    publishError = ''
    publishNotice = ''
    onboardingBusy = true
    try {
      const draftNodeId = publishDraft.node_id?.trim() || null
      const prep =
        preparedId && (!draftNodeId || preparedId.node_id === draftNodeId)
          ? preparedId
          : await meshPrepareNodeIdentity(
              draftNodeId,
              publishDraft.node_salt ?? null,
              publishDraft.display_alias ?? null,
            )
      preparedId = prep
      const receipt = await meshPromptRegisterNode(
        url,
        prep.node_id,
        prep.node_salt,
        publishDraft.display_alias?.trim() || null,
        publishDraft.credential_key?.trim() || prep.default_credential_key,
        publishDraft.allow_insecure_loopback,
      )
      lastEnrollReceipt = receipt
      publishDirty = false
      publishNotice = isEn
        ? `Node ${receipt.node_id} registered (epoch ${receipt.session_epoch}, Hub ${receipt.hub_version}). Credential saved in Windows Credential Manager key "${receipt.credential_key}". Outbound publishing remains OFF until you explicitly enable it below.`
        : `节点 ${receipt.node_id} 注册成功（纪元 ${receipt.session_epoch}，Hub ${receipt.hub_version}）。凭据已存入系统凭据键「${receipt.credential_key}」。出站上报默认保持关闭，确认无误后请在下方主动勾选启用。`
      await onRun({ action: 'snapshot' }, isEn ? 'Refresh Agent Snapshot' : '刷新本机快照', 'accepted')
    } catch (e) {
      publishError = classifyMeshError(e instanceof Error ? e.message : String(e), locale).message
    } finally {
      onboardingBusy = false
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
      priority_weight: publishDraft.priority_weight ?? 100,
      max_admitted_runners: publishDraft.max_admitted_runners ?? 1,
      battery_contribution_allowed: publishDraft.battery_contribution_allowed ?? false,
      capability_tags: parseCapabilityTags(publishTagsText),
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

<div class="summary" aria-label={isEn ? 'Mesh Mode Banner' : '网格模式说明'}>
  <strong>{isEn ? 'v0.4-B Mesh Observation & Opt-In Remote Control' : 'v0.4-B 网格观测与按需授权远程管理'}</strong>
  <span>
    {connected
      ? (isEn ? 'Local Agent connected (Local safety always overrides remote commands)' : '本机 Agent 在线（本机硬安全与禅模式始终高于远程命令）')
      : (isEn ? 'Management-only mode: observing/managing Hub without requiring a local Agent' : '纯管理端模式：无需本机 Agent 即可访问 Hub')}
  </span>
  <span>{isEn ? 'Viewer (rmv_) & Manager (rmm_) scopes strictly separated; active workers never killed' : '只读(rmv_)与管理(rmm_)凭据严格分离；绝不强杀活跃任务'}</span>
</div>

<section class="card" aria-label={isEn ? 'Hub Viewer Connection' : 'Hub 连接与凭据'}>
  <header class="card-head">
  <h2>
      {isEn ? 'Hub Connection (Viewer & Optional Manager)' : 'Hub 连接（只读查看与可选远程管理凭据）'}
      {#if viewerCfg.credential_key.trim()}
        <span class="status" data-state={viewerCfg.manager_credential_key?.trim() ? 'ONLINE' : 'UNKNOWN'}>
          {viewerCfg.manager_credential_key?.trim()
            ? (isEn ? 'Viewer + Manager' : '只读 + 远程管理')
            : (isEn ? 'Viewer Only' : '仅只读查看')}
        </span>
      {/if}
    </h2>
    <div class="actions">
      <button disabled={viewerBusy || !viewerCfg.hub_url.trim()} onclick={importViewerWithOsPrompt}>
        {isEn ? 'Import Viewer Token (rmv_)' : '导入只读令牌 (rmv_)'}
      </button>
      <button disabled={viewerBusy || !viewerCfg.hub_url.trim()} onclick={importManagerWithOsPrompt}>
        {isEn ? 'Import Manager Token (rmm_)' : '导入管理令牌 (rmm_)'}
      </button>
      <button disabled={viewerBusy || !viewerCfg.hub_url.trim()} onclick={testHubHealth}>
        {isEn ? 'Test Auth & Version' : '校验认证与版本'}
      </button>
      <button class="primary" disabled={viewerBusy} onclick={saveAndRefreshFleet}>
        {viewerBusy ? (isEn ? 'Loading…' : '读取中…') : (isEn ? 'Save & Refresh Fleet' : '保存并刷新节点')}
      </button>
      <button disabled={viewerBusy} onclick={disconnectLocalViewer}>
        {isEn ? 'Disconnect Local' : '断开本机连接'}
      </button>
    </div>
  </header>
  <div class="detail settings">
    <div class="sim-grid">
      <label>
        {isEn ? 'Hub URL (HTTPS required off-loopback)' : 'Hub 地址（非回环强制 HTTPS）'}
        <input type="url" placeholder="https://hub.internal.example" bind:value={viewerCfg.hub_url} />
      </label>
      <label>
        {isEn ? 'Viewer Credential Key (runnermesh-mesh-*)' : '只读查看凭据键名（runnermesh-mesh-*）'}
        <input type="text" placeholder="runnermesh-mesh-viewer" bind:value={viewerCfg.credential_key} />
      </label>
      <label>
        {isEn ? 'Manager Credential Key (optional, rmm_)' : '远程管理凭据键名（可选，rmm_）'}
        <input
          type="text"
          placeholder="runnermesh-mesh-manager"
          value={viewerCfg.manager_credential_key ?? ''}
          oninput={(e) => { viewerCfg.manager_credential_key = e.currentTarget.value || null }}
        />
      </label>
    </div>
    <label class="check">
      <input type="checkbox" bind:checked={viewerCfg.allow_insecure_loopback} />
      {isEn
        ? 'Allow plain HTTP strictly on localhost / 127.0.0.1 (isolated loopback test only)'
        : '仅允许 localhost / 127.0.0.1 明文 HTTP（隔离回环测试专用）'}
    </label>
    <label class="check">
      <input type="checkbox" bind:checked={deleteLocalCredOnDisconnect} />
      {isEn
        ? 'Also delete local owned credential on Disconnect (does not revoke remote Hub token)'
        : '断开连接时同时删除本机自有凭据（不会吊销 Hub 远端令牌）'}
    </label>
    <small class="muted">
      {isEn
        ? 'First-use: click "Import Viewer Token (OS Prompt)" to enter an rmv_ token directly into the OS security dialog. Raw secrets never enter the WebView renderer.'
        : '首次使用：点击「系统安全导入只读令牌」在 Windows 原生安全框中输入 rmv_ 令牌；明文密钥绝不进入前端界面或日志。'}
    </small>
    {#if connCheck}
      <p class="muted">
        Hub: <strong>{connCheck.hub_version}</strong> (<code>{connCheck.hub_commit.slice(0, 8)}</code> · protocol v{connCheck.protocol_schema_version} · {connCheck.total_nodes} {isEn ? 'nodes' : '节点'})
      </p>
    {:else if healthInfo}
      <p class="muted">Hub Health: <strong>{healthInfo.status}</strong> (protocol v{healthInfo.schema_version})</p>
    {/if}
    {#if viewerNotice}<p class="muted">{viewerNotice}</p>{/if}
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

{#if fleetInsights}
  <section class="card policy-section" aria-label={isEn ? 'Fleet 24h / 7d Capacity Insights' : '车队 24h / 7d 效能洞察'}>
    <header class="card-head">
      <h2>{isEn ? 'Fleet 24h / 7d Capacity Insights (v1.3)' : '车队 24h / 7d 效能洞察（v1.3）'}</h2>
      <small>{isEn ? 'Redacted Hub SQLite aggregation' : '已脱敏 Hub 历史聚合'}</small>
    </header>
    <div class="detail">
      <dl class="facts">
        <div>
          <dt>{isEn ? '24h Busy Ratio / Avg Idle' : '24h 忙碌样本占比 / 平均热备'}</dt>
          <dd>
            {fleetInsights.window_24h.busy_sample_ratio_percent != null ? `${fleetInsights.window_24h.busy_sample_ratio_percent}%` : 'N/A'}
            · {(fleetInsights.window_24h.avg_admitted_idle_x100 / 100).toFixed(2)}
            ({fleetInsights.window_24h.snapshot_samples} {isEn ? 'samples' : '样本'})
          </dd>
        </div>
        <div>
          <dt>{isEn ? '7d Busy Ratio / Avg Idle' : '7d 忙碌样本占比 / 平均热备'}</dt>
          <dd>
            {fleetInsights.window_7d.busy_sample_ratio_percent != null ? `${fleetInsights.window_7d.busy_sample_ratio_percent}%` : 'N/A'}
            · {(fleetInsights.window_7d.avg_admitted_idle_x100 / 100).toFixed(2)}
            ({fleetInsights.window_7d.snapshot_samples} {isEn ? 'samples' : '样本'})
          </dd>
        </div>
        <div>
          <dt>{isEn ? '24h Coordination / Deficit' : '24h 编排评估 / 缺口率'}</dt>
          <dd>
            {fleetInsights.coordination_24h.evaluations_total} {isEn ? 'evals' : '次'} ·
            {fleetInsights.coordination_24h.warm_deficit_ratio_percent != null ? `${fleetInsights.coordination_24h.warm_deficit_ratio_percent}%` : 'N/A'} ·
            {fleetInsights.coordination_24h.commands_emitted_total} {isEn ? 'hints' : '指令'}
          </dd>
        </div>
        <div>
          <dt>{isEn ? '7d Coordination / Rate-Limited' : '7d 编排评估 / 限流次数'}</dt>
          <dd>
            {fleetInsights.coordination_7d.evaluations_total} {isEn ? 'evals' : '次'} ·
            {fleetInsights.coordination_7d.commands_emitted_total} {isEn ? 'hints' : '指令'} ·
            {fleetInsights.coordination_7d.rate_limited_evaluations} {isEn ? 'limited' : '限流'}
          </dd>
        </div>
        {#if alertStatus}
          <div>
            <dt>{isEn ? 'Hub Webhook Alerts (v1.4)' : 'Hub 脱敏 Webhook 告警（v1.4）'}</dt>
            <dd>
              {alertStatus.enabled ? (isEn ? 'Enabled' : '已启用') : (isEn ? 'Disabled' : '未启用')} ·
              {alertStatus.sent_total} {isEn ? 'sent' : '已发送'} /
              {alertStatus.suppressed_cooldown_total} {isEn ? 'cooled' : '冷却抑制'} /
              {alertStatus.failed_total} {isEn ? 'failed' : '失败'}
            </dd>
          </div>
        {/if}
      </dl>
      <svg viewBox="0 0 240 30" style="width:100%;max-width:260px;height:30px;margin-top:6px;display:block" role="img" aria-label={isEn ? '24h vs 7d busy ratio bar' : '24h 与 7d 忙碌占比条形图'}>
        <rect x="0" y="3" width="240" height="9" rx="4" fill="var(--bg)" />
        <rect x="0" y="3" width={Math.max(4, Math.round(((fleetInsights.window_24h.busy_sample_ratio_percent ?? 0) / 100) * 240))} height="9" rx="4" fill="var(--accent)" />
        <rect x="0" y="17" width="240" height="9" rx="4" fill="var(--bg)" />
        <rect x="0" y="17" width={Math.max(4, Math.round(((fleetInsights.window_7d.busy_sample_ratio_percent ?? 0) / 100) * 240))} height="9" rx="4" fill="var(--accent)" opacity="0.55" />
      </svg>
    </div>
  </section>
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
      {#each groupedNodes as entry (entry.node.node_id)}
        {@const item = entry.node}
        <div class="row" class:chosen={item.node_id === activeNode?.node_id} style={entry.isChild ? 'margin-left: 1.5rem; border-left: 2px solid var(--border, #444); padding-left: 0.5rem;' : ''}>
          <button class="runner-item" aria-pressed={item.node_id === activeNode?.node_id} onclick={() => selectNode(item.node_id)}>
            <span class="runner-icon" aria-hidden="true">{entry.isChild ? '↳' : '◈'}</span>
            <span class="row-text">
              <strong>
                {item.display_alias ?? item.node_id}
                {#if item.latest_snapshot}
                  <span class="status" data-state="UNKNOWN">{environmentBadgeLabel(item.latest_snapshot.host.environment, item.latest_snapshot.host.os, locale)}</span>
                {/if}
              </strong>
              <small>
                <code>{item.node_id}</code> · {item.latest_snapshot?.agent_version ?? '—'}
                {#if entry.isChild && entry.parentAlias} · {isEn ? `child of ${entry.parentAlias}` : `隶属 ${entry.parentAlias}`}{/if}
              </small>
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
      <h2>{isEn ? 'Node Detail & Remote Control' : '节点详情与远程管理'}</h2>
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
            <div><dt>{isEn ? 'Agent & Host' : 'Agent 与宿主'}</dt><dd>{snap.agent_version} · {environmentBadgeLabel(snap.host.environment, snap.host.os, locale)} ({snap.host.os}/{snap.host.arch}) · {snap.host.logical_cpu_count} CPUs{#if snap.host.parent_node_id} · {isEn ? 'Parent' : '父宿主'} <code>{snap.host.parent_node_id}</code>{/if}</dd></div>
            <div><dt>{isEn ? 'Host Telemetry' : '宿主资源观测'}</dt><dd>CPU {formatOptionalMetric(snap.host.cpu_utilization_percent, '%', locale)}{snap.host.non_runner_cpu_percent != null ? ` (${isEn ? 'non-CI' : '非 CI'} ${snap.host.non_runner_cpu_percent}%)` : ''}{snap.host.gpu_utilization_percent != null ? ` · GPU ${snap.host.gpu_utilization_percent}%` : ''}{snap.host.load_avg_1m_x100 != null ? ` · Load ${(snap.host.load_avg_1m_x100 / 100).toFixed(2)}` : ''} · Mem {formatOptionalMetric(snap.host.memory_available_mib, 'MiB', locale)} / {formatOptionalMetric(snap.host.memory_total_mib, 'MiB', locale)}</dd></div>
            <div><dt>{isEn ? 'Health / Mode' : '健康 / 模式'}</dt><dd>{meshHealthLabels[locale][snap.health]} · {snap.policy.user_mode} ({snap.activity.effective_activity}) · {snap.activity.power_context}</dd></div>
            <div><dt>{isEn ? 'Desired vs Achieved Admission' : '目标准入 vs 实际达成'}</dt><dd>{snap.policy.allow_new_work ? (isEn ? 'ALLOW' : '允许新任务') : (isEn ? 'WITHDRAW' : '撤回准入')} · {snap.policy.desired_node_state} / {snap.policy.achieved_node_state ?? (isEn ? 'UNKNOWN' : '未知')} (<code>{snap.policy.reason_code}</code>)</dd></div>
            <div><dt>{isEn ? 'Resource Capabilities' : '资源控制能力'}</dt><dd>{snap.host.os === 'linux' ? `cgroup v2 CPU ${snap.resource_capabilities.cgroup_v2_cpu_max ?? 'UNKNOWN'} · Delegation ${snap.resource_capabilities.cgroup_v2_delegation ?? 'UNKNOWN'}` : `CPU ${snap.resource_capabilities.job_object_cpu_rate} · EcoQoS ${snap.resource_capabilities.eco_qos}`} · {snap.policy.resource_control_enabled ? snap.policy.active_resource_profile : (isEn ? 'Observe Only' : '仅观察')}</dd></div>
            {#if snap.supply_profile}
              <div><dt>{isEn ? 'Supply Profile' : '供给配置'}</dt><dd>{isEn ? 'Weight' : '权重'} {snap.supply_profile.priority_weight} · {isEn ? 'Max Runners' : '最大准入'} {snap.supply_profile.max_admitted_runners} · {isEn ? 'Battery' : '电池贡献'} {snap.supply_profile.battery_contribution_allowed ? (isEn ? 'Yes' : '允许') : (isEn ? 'No' : '禁止')}{#if snap.supply_profile.capability_tags.length} · <code>{snap.supply_profile.capability_tags.join(', ')}</code>{/if}</dd></div>
            {/if}
            <div><dt>{isEn ? 'Remote Control / Policy Rev' : '远程管理授权 / 策略版本'}</dt><dd>{snap.policy.remote_control_enabled ? (isEn ? 'OPTED IN' : '节点已开启授权') : (isEn ? 'OFF (Observe Only)' : '关闭（仅观测）')} · rev {snap.policy.policy_revision ?? 0}</dd></div>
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

        <h3 class="subsection-title">{isEn ? 'Bounded Remote Control (v0.4-B)' : '有界远程管理（v0.4-B）'}</h3>
        {@const canRemoteControl = !!viewerCfg.manager_credential_key?.trim() && activeNode.presence === 'ONLINE' && !!snap?.policy.remote_control_enabled}
        <div class="actions">
          <select bind:value={remoteModeChoice} disabled={remoteBusy || !canRemoteControl}>
            <option value="auto">auto</option>
            <option value="work">work</option>
            <option value="gaming">gaming</option>
            <option value="idle">idle</option>
            <option value="maintenance">maintenance</option>
            <option value="force-ci">force-ci</option>
          </select>
          <button disabled={remoteBusy || !canRemoteControl} onclick={() => dispatchRemoteCommand({ action: 'set-mode', mode: remoteModeChoice })}>
            {isEn ? 'Set Mode' : '切换模式'}
          </button>
          <button disabled={remoteBusy || !canRemoteControl} onclick={() => dispatchRemoteCommand({ action: 'set-zen', enabled: true })}>
            {isEn ? 'Zen On' : '开启禅模式'}
          </button>
          <button disabled={remoteBusy || !canRemoteControl} onclick={() => dispatchRemoteCommand({ action: 'set-zen', enabled: false })}>
            {isEn ? 'Zen Off' : '关闭禅模式'}
          </button>
          <button disabled={remoteBusy || !canRemoteControl} onclick={() => dispatchRemoteCommand({ action: 'set-resource-control', enabled: true })}>
            {isEn ? 'Resource On' : '启用资源限额'}
          </button>
          <button disabled={remoteBusy || !canRemoteControl} onclick={() => dispatchRemoteCommand({ action: 'set-resource-control', enabled: false })}>
            {isEn ? 'Resource Off' : '关闭资源限额'}
          </button>
          <button disabled={remoteBusy || !canRemoteControl} onclick={() => dispatchRemoteCommand({ action: 'suspend-admission', reason_code: 'remote-operator-suspend' })}>
            {isEn ? 'Suspend Admission' : '暂停接单'}
          </button>
          <button disabled={remoteBusy || !canRemoteControl} onclick={() => dispatchRemoteCommand({ action: 'request-natural-drain' })}>
            {isEn ? 'Natural Drain' : '自然排空'}
          </button>
        </div>
        {#if !canRemoteControl}
          <small class="muted">
            {isEn
              ? 'Remote controls require: (1) Manager token (rmm_) imported above, (2) Node ONLINE, and (3) Node local remote-control consent enabled. Active workers are never killed.'
              : '远程管理需同时满足：(1) 上方已导入管理令牌(rmm_)；(2) 目标节点在线；(3) 目标节点已在本机开启远程控制授权。绝不强杀活跃任务。'}
          </small>
        {/if}
        {#if remoteNotice}<p class="muted">{remoteNotice}</p>{/if}
        {#if remoteError}<p class="notice" role="alert">{remoteError}</p>{/if}

        <h3 class="subsection-title">
          {isEn ? 'Remote Command & Receipt Audit Log' : '远程命令与回执审计记录'} ({selectedCommands.length})
        </h3>
        {#if selectedCommands.length}
          {#each selectedCommands.slice(0, 15) as cmd (cmd.command_id)}
            <div class="history">
              <time>{formatTs(cmd.completed_at_unix_ms ?? cmd.issued_at_unix_ms)}</time>
              <span>
                <strong>{formatRemoteCommandKind(cmd.kind, locale)} · <span class="status" data-state={cmd.status}>{commandStatusLabels[locale][cmd.status]}</span></strong>
                <small>
                  <code>{cmd.command_id}</code>
                  {#if cmd.result_reason_code} · <code>{cmd.result_reason_code}</code>{/if}
                  {#if cmd.observed_user_mode} · obs={cmd.observed_user_mode} (rev {cmd.observed_policy_revision ?? '—'}){/if}
                </small>
              </span>
            </div>
          {/each}
        {:else}
          <p class="muted">{isEn ? 'No remote commands recorded for this node.' : '该节点暂无远程命令记录。'}</p>
        {/if}

        <h3 class="subsection-title">
          {isEn ? 'Bounded Node History' : '节点有限历史采样'} ({selectedHistory.length})
          {#if selectedHistoryMeta?.retention_hours && selectedHistoryMeta?.max_history_per_node}
            <small class="muted">
              · {Math.round(selectedHistoryMeta.retention_hours / 24)}d / max {selectedHistoryMeta.max_history_per_node} {isEn ? 'rows (logical pruning)' : '条（逻辑裁剪）'}
            </small>
          {/if}
        </h3>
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

<section class="card policy-section" aria-label={isEn ? 'Fleet Capacity Coordination (v0.5)' : '车队动态容量协调（v0.5）'}>
  <header class="card-head">
    <h2>
      {isEn ? 'Dynamic Capacity Coordination (v0.5)' : '动态容量协调（v0.5）'}
      {#if coordStatus}
        <span class="status" data-state={coordStatus.policy.enabled ? 'ONLINE' : 'UNKNOWN'}>
          {coordStatus.policy.enabled ? (isEn ? 'ACTIVE' : '已启用') : (isEn ? 'DISABLED (DEFAULT)' : '未启用（默认）')}
        </span>
      {/if}
    </h2>
    <div class="actions">
      <button disabled={coordBusy || !viewerCfg.manager_credential_key?.trim() || !coordStatus} onclick={runCoordinationDryRun}>
        {isEn ? 'Dry-Run Evaluate' : '只读演练评估'}
      </button>
      {#if coordStatus}
        <button
          class="primary"
          disabled={coordBusy || !viewerCfg.manager_credential_key?.trim()}
          onclick={() => saveCoordinationPolicy(!coordStatus?.policy.enabled)}
        >
          {coordStatus.policy.enabled ? (isEn ? 'Disable Coordination' : '关闭协调') : (isEn ? 'Enable Coordination' : '启用协调')}
        </button>
      {/if}
    </div>
  </header>
  <div class="detail settings">
    {#if coordStatus}
      <div class="summary">
        <span>{isEn ? 'Effective Target' : '生效热备目标'}: <strong>{coordStatus.evaluation.target_warm_admitted_runners}</strong></span>
        <span>{isEn ? 'Eligible Nodes' : '可协调节点'}: <strong>{coordStatus.evaluation.eligible_nodes}</strong></span>
        <span>{isEn ? 'Admitted Idle' : '已准入空闲'}: <strong>{coordStatus.evaluation.admitted_idle_runners}</strong></span>
        <span>{isEn ? 'Busy' : '忙碌'}: <strong>{coordStatus.evaluation.busy_runners}</strong></span>
        <span>{isEn ? 'Warm Gap' : '供给差值'}: <strong>{coordStatus.evaluation.warm_gap}</strong></span>
        {#if (coordStatus.evaluation.active_demand_signals ?? 0) > 0}
          <span>{isEn ? 'Demand Signals' : '活跃需求信号'}: <strong>{coordStatus.evaluation.active_demand_signals} ({coordStatus.evaluation.effective_queued_jobs ?? 0} queued)</strong></span>
        {/if}
        {#if coordStatus.evaluation.active_quiet_hours_rule_id}
          <span>{isEn ? 'Quiet Hours' : '静默时段'}: <code>{coordStatus.evaluation.active_quiet_hours_rule_id}</code></span>
        {/if}
        <span><code>{coordStatus.evaluation.summary_reason}</code></span>
      </div>
      <div class="sim-grid">
        <label>
          {isEn ? 'Fixed Target Warm (0–64)' : '固定热备 Runner 数（0–64）'}
          <input type="number" min="0" max="64" bind:value={coordTargetWarm} />
        </label>
        <label>
          {isEn ? 'Cooldown / Lease TTL / Max/hr' : '防抖冷却 / 租约 TTL / 每小时上限'}
          <input type="text" readonly value={`${coordStatus.policy.min_switch_cooldown_secs}s / ${coordStatus.policy.lease_ttl_secs}s / ${coordStatus.policy.max_commands_per_hour}/h`} />
        </label>
      </div>
      <label class="check">
        <input type="checkbox" bind:checked={coordDemandEnabled} />
        {isEn
          ? 'Enable v0.7 Demand-Aware Elasticity (clamp(min + queued_jobs, min, max); Hub never stores GitHub PATs)'
          : '启用 v0.7 队列需求弹性伸缩（clamp(min + queued_jobs, min, max)；Hub 绝不存储 GitHub PAT）'}
      </label>
      {#if coordDemandEnabled}
        <div class="sim-grid">
          <label>
            {isEn ? 'Min Warm Floor (0–64)' : '最小热备下限（0–64）'}
            <input type="number" min="0" max="64" bind:value={coordMinWarm} />
          </label>
          <label>
            {isEn ? 'Max Warm Ceiling (0–64)' : '最大热备上限（0–64）'}
            <input type="number" min="0" max="64" bind:value={coordMaxWarm} />
          </label>
          <label>
            {isEn ? 'Scale-Up Cooldown (s)' : '扩容防抖冷却（秒）'}
            <input type="number" min="0" max="3600" bind:value={coordScaleUpCooldown} />
          </label>
          <label>
            {isEn ? 'Scale-Down Cooldown (s)' : '缩容防抖冷却（秒）'}
            <input type="number" min="0" max="3600" bind:value={coordScaleDownCooldown} />
          </label>
        </div>
      {/if}
      <small class="muted">
        {isEn
          ? 'GitHub remains the sole job scheduler. Coordination emits bounded TTL supply hints only to opted-in ONLINE nodes; local HardSafety, Zen, manual mode, and Auto protection always win.'
          : 'GitHub 仍是唯一任务调度器。协调器仅向主动开启授权的在线节点发送带 TTL 租约的供给建议；本机硬安全、禅模式、手动模式与本地自动保护始终优先。'}
      </small>
      {#if coordNotice}<p class="muted">{coordNotice}</p>{/if}
      {#if coordError}<p class="notice" role="alert">{coordError}</p>{/if}
    {:else}
      <p class="muted">
        {isEn
          ? 'Connect to a v0.5 Hub above to inspect or dry-run fleet capacity coordination.'
          : '在上方连接 v0.5 Hub 后即可查看或演练车队容量协调状态。'}
      </p>
    {/if}
  </div>
</section>

<section class="card policy-section" aria-label={isEn ? 'Local Agent Outbound Mesh Publisher' : '本机 Agent 出站上报设置'}>
  <header class="card-head">
    <h2>{isEn ? 'Local Agent Outbound Mesh Publish (Opt-In)' : '本机 Agent 出站上报设置（默认关闭，独立凭据）'}</h2>
    <div class="actions">
      {#if snapshot?.mesh_status}
        <span class="status" data-state={snapshot.mesh_status.state}>
          {connectorStateLabels[locale][snapshot.mesh_status.state]}
        </span>
      {/if}
      <button disabled={!connected || busy || onboardingBusy || !publishDraft} onclick={generateOrReuseNodeId}>
        {isEn ? '1. Prepare Node ID' : '1. 生成/复用节点 ID'}
      </button>
      <button disabled={!connected || busy || onboardingBusy || !publishDraft} onclick={registerNodeWithOsPrompt}>
        {isEn ? '2. Register Node (OS Prompt)' : '2. 安全注册节点'}
      </button>
      <button disabled={!connected || busy || onboardingBusy} onclick={resetPublishConfig}>{isEn ? 'Disable & Reset' : '关闭并重置'}</button>
      <button class="primary" disabled={!connected || busy || onboardingBusy || !publishDraft || !!publishValidation} onclick={applyPublishConfig}>{isEn ? 'Save Publish Settings' : '保存上报配置'}</button>
    </div>
  </header>
  <div class="detail settings">
    {#if connected && publishDraft}
      {#if preparedId}
        <div class="notice">
          <strong>{isEn ? 'Hub Admin Provision Command (mint one-time rmb_ bootstrap):' : '请由 Hub 管理员签发单节点一次性引导令牌（rmb_）：'}</strong>
          <div><code>{preparedId.admin_provision_hint}</code></div>
        </div>
      {/if}
      {#if publishNotice}<p class="muted">{publishNotice}</p>{/if}
      {#if lastEnrollReceipt}
        <small class="muted">
          {isEn ? 'Last enrolled' : '最近注册'}: <code>{lastEnrollReceipt.node_id}</code> · epoch {lastEnrollReceipt.session_epoch} · key <code>{lastEnrollReceipt.credential_key}</code>
        </small>
      {/if}
      <label class="check">
        <input type="checkbox" checked={publishDraft.enabled} disabled={busy}
          onchange={(e) => { if (publishDraft) { publishDraft.enabled = e.currentTarget.checked; markPublishDirty() } }} />
        {isEn
          ? 'Enable outbound sanitized snapshot publishing to Hub (off by default; local policy works completely offline)'
          : '启用本机脱敏快照出站上报（默认关闭；离线时本机策略不受任何影响）'}
      </label>
      <label class="check">
        <input type="checkbox" checked={publishDraft.remote_control_enabled ?? false} disabled={busy}
          onchange={(e) => { if (publishDraft) { publishDraft.remote_control_enabled = e.currentTarget.checked; markPublishDirty() } }} />
        {isEn
          ? 'Allow bounded remote management commands from Hub managers (off by default; local HardSafety & Zen overrides always win)'
          : '允许 Hub 管理员下发有界远程管理命令（默认关闭；本机硬安全与禅模式始终优先）'}
      </label>
      <label class="check">
        <input type="checkbox" checked={publishDraft.coordination_enabled ?? false} disabled={busy}
          onchange={(e) => { if (publishDraft) { publishDraft.coordination_enabled = e.currentTarget.checked; markPublishDirty() } }} />
        {isEn
          ? 'Participate in v0.5 Hub dynamic capacity coordination hints (off by default; bounded TTL lease expires automatically on disconnect)'
          : '参与 v0.5 Hub 动态容量协调（默认关闭；断网后有限租约自动过期，绝不绕过本机保护）'}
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
          <input type="text" placeholder="runnermesh-mesh-node-write" value={publishDraft.credential_key ?? ''}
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
        <label>
          {isEn ? 'Priority Weight (1–1000)' : '协调优先级权重（1–1000）'}
          <input type="number" min="1" max="1000" value={publishDraft.priority_weight ?? 100}
            oninput={(e) => { if (publishDraft) { publishDraft.priority_weight = Number.parseInt(e.currentTarget.value, 10); markPublishDirty() } }} />
        </label>
        <label>
          {isEn ? 'Max Admitted Runners (0–16)' : '最大同时准入 Runner 数（0–16）'}
          <input type="number" min="0" max="16" value={publishDraft.max_admitted_runners ?? 1}
            oninput={(e) => { if (publishDraft) { publishDraft.max_admitted_runners = Number.parseInt(e.currentTarget.value, 10); markPublishDirty() } }} />
        </label>
        <label>
          {isEn ? 'Capability Tags (comma-separated, max 8)' : '能力标签（逗号分隔，最多 8 个）'}
          <input type="text" placeholder="windows-x64, rust, gpu" value={publishTagsText}
            oninput={(e) => {
              publishTagsText = e.currentTarget.value
              if (publishDraft) {
                publishDraft.capability_tags = parseCapabilityTags(publishTagsText)
                markPublishDirty()
              }
            }} />
        </label>
      </div>
      <label class="check">
        <input type="checkbox" checked={publishDraft.battery_contribution_allowed ?? false} disabled={busy}
          onchange={(e) => { if (publishDraft) { publishDraft.battery_contribution_allowed = e.currentTarget.checked; markPublishDirty() } }} />
        {isEn
          ? 'Allow coordination to select this node while on battery power (off by default)'
          : '允许容量协调在电池供电时选择本节点（默认关闭）'}
      </label>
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
