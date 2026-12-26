import type {
  MeshCommandStatus,
  MeshConnectorConfig,
  MeshConnectorState,
  MeshHealthState,
  MeshNodeView,
  MeshPresenceState,
  MeshRemoteCommandKind,
  MeshRunnerReachability,
  MeshViewerConfig,
} from './bridge'
import type { UiLocale } from './autoPolicy'

export const presenceLabels: Record<UiLocale, Record<MeshPresenceState, string>> = {
  zh: {
    ONLINE: '在线（新鲜）',
    STALE: '数据过期 (Stale)',
    OFFLINE: '离线 (Offline)',
    UNKNOWN: '未知',
  },
  en: {
    ONLINE: 'Online (Fresh)',
    STALE: 'Stale',
    OFFLINE: 'Offline',
    UNKNOWN: 'Unknown',
  },
}

export const meshHealthLabels: Record<UiLocale, Record<MeshHealthState, string>> = {
  zh: {
    STARTING: '启动中',
    HEALTHY: '健康',
    DEGRADED: '降级',
    UNHEALTHY: '异常',
    UNKNOWN: '未知',
  },
  en: {
    STARTING: 'Starting',
    HEALTHY: 'Healthy',
    DEGRADED: 'Degraded',
    UNHEALTHY: 'Unhealthy',
    UNKNOWN: 'Unknown',
  },
}

export const reachabilityLabels: Record<UiLocale, Record<MeshRunnerReachability, string>> = {
  zh: {
    LISTENING: '监听中',
    BUSY: '忙碌',
    STOPPED: '已停止',
    UNAVAILABLE: '不可用',
    UNKNOWN: '未知',
  },
  en: {
    LISTENING: 'Listening',
    BUSY: 'Busy',
    STOPPED: 'Stopped',
    UNAVAILABLE: 'Unavailable',
    UNKNOWN: 'Unknown',
  },
}

export const connectorStateLabels: Record<UiLocale, Record<MeshConnectorState, string>> = {
  zh: {
    DISABLED: '未启用（默认仅本机）',
    CONNECTING: '连接中',
    CONNECTED: '已连接并上报',
    DISCONNECTED: 'Hub 不可达（退避重试中）',
    AUTH_FAILED: '凭据认证失败',
    SESSION_SUPERSEDED: '会话已被新注册取代',
    CONFIG_INVALID: '配置无效',
  },
  en: {
    DISABLED: 'Disabled (Local-only default)',
    CONNECTING: 'Connecting',
    CONNECTED: 'Connected & Publishing',
    DISCONNECTED: 'Hub Unreachable (Backoff)',
    AUTH_FAILED: 'Auth Rejected',
    SESSION_SUPERSEDED: 'Session Superseded',
    CONFIG_INVALID: 'Invalid Config',
  },
}

export const commandStatusLabels: Record<UiLocale, Record<MeshCommandStatus, string>> = {
  zh: {
    PENDING: '待执行',
    ACCEPTED: '已签收',
    APPLIED: '已生效',
    REJECTED: '已拒绝',
    EXPIRED: '已过期',
    FAILED: '执行失败',
  },
  en: {
    PENDING: 'Pending',
    ACCEPTED: 'Accepted',
    APPLIED: 'Applied',
    REJECTED: 'Rejected',
    EXPIRED: 'Expired',
    FAILED: 'Failed',
  },
}

export function formatRemoteCommandKind(kind: MeshRemoteCommandKind, locale: UiLocale = 'zh'): string {
  switch (kind.action) {
    case 'set-mode':
      return locale === 'en' ? `Set Mode → ${kind.mode}` : `切换模式 → ${kind.mode}`
    case 'set-zen':
      return locale === 'en'
        ? `Zen → ${kind.enabled ? 'ON' : 'OFF'}`
        : `禅模式 → ${kind.enabled ? '开启' : '关闭'}`
    case 'set-resource-control':
      return locale === 'en'
        ? `Resource Control → ${kind.enabled ? 'ON' : 'OFF'}`
        : `资源控制 → ${kind.enabled ? '开启' : '关闭'}`
    case 'suspend-admission':
      return locale === 'en' ? `Suspend Admission (${kind.reason_code})` : `暂停接单（${kind.reason_code}）`
    case 'request-natural-drain':
      return locale === 'en' ? 'Request Natural Drain' : '请求自然排空'
    case 'coordination-hint':
      return locale === 'en'
        ? `Coordination Hint (${kind.admit_preferred ? 'Resume Admit' : 'Pause Surplus'}, ${kind.lease_ttl_secs}s)`
        : `容量协调建议（${kind.admit_preferred ? '恢复接单' : '暂停冗余接单'}，租约 ${kind.lease_ttl_secs} 秒）`
  }
}

export function looksLikeRawSecret(value: string): boolean {
  const lower = value.trim().toLowerCase()
  return (
    lower.startsWith('ghp_')
    || lower.startsWith('github_pat_')
    || lower.startsWith('gho_')
    || lower.startsWith('rmn_')
    || lower.startsWith('rmb_')
    || lower.startsWith('rmv_')
    || lower.startsWith('rmm_')
    || lower.includes('bearer ')
    || /\s/.test(value.trim())
  )
}

export function validateHubUrl(rawUrl: string, allowInsecureLoopback: boolean, locale: UiLocale = 'zh'): string | null {
  const trimmed = rawUrl.trim()
  if (!trimmed) return locale === 'en' ? 'Hub URL is required' : '请填写 Hub 地址'
  if (trimmed.includes('?') || trimmed.includes('#') || trimmed.includes('@')) {
    return locale === 'en'
      ? 'Hub URL must not contain query parameters or embedded credentials'
      : 'Hub 地址禁止包含查询参数或内嵌凭据'
  }
  const isHttps = trimmed.startsWith('https://')
  const isHttp = trimmed.startsWith('http://')
  if (!isHttps && !isHttp) {
    return locale === 'en' ? 'Hub URL must start with https://' : 'Hub 地址必须以 https:// 开头'
  }
  if (isHttp) {
    const rest = trimmed.slice('http://'.length)
    const authority = rest.split('/')[0] ?? ''
    const host = authority.startsWith('[')
      ? authority.slice(0, authority.indexOf(']') + 1).toLowerCase()
      : authority.split(':')[0].toLowerCase()
    const isLoopback = host === '127.0.0.1' || host === 'localhost' || host === '[::1]'
    if (!isLoopback) {
      return locale === 'en'
        ? 'Non-loopback Hub endpoints require HTTPS/TLS'
        : '非本机回环 Hub 端点必须使用 HTTPS/TLS'
    }
    if (!allowInsecureLoopback) {
      return locale === 'en'
        ? 'Enable explicit loopback HTTP opt-in for localhost testing'
        : '本地回环 HTTP 仅在显式勾选测试选项后可用'
    }
  }
  return null
}

export function validateViewerConfig(cfg: MeshViewerConfig, locale: UiLocale = 'zh'): string | null {
  const urlErr = validateHubUrl(cfg.hub_url, cfg.allow_insecure_loopback, locale)
  if (urlErr) return urlErr
  const key = cfg.credential_key.trim()
  if (!key) {
    return locale === 'en'
      ? 'Viewer credential key name is required'
      : '请填写 Windows 凭据管理器中的只读查看凭据键名'
  }
  if (looksLikeRawSecret(key)) {
    return locale === 'en'
      ? 'Enter a Windows Credential Manager key name, never paste a raw token'
      : '请填写凭据管理器键名，切勿粘贴明文 Token 或 PAT'
  }
  const mgrKey = cfg.manager_credential_key?.trim()
  if (mgrKey && looksLikeRawSecret(mgrKey)) {
    return locale === 'en'
      ? 'Manager credential key must be a Windows Credential Manager key name, never a raw rmm_ token'
      : '管理凭据键名必须填写系统凭据管理器键名，切勿粘贴明文 rmm_ 令牌'
  }
  return null
}

export function environmentBadgeLabel(
  environment: string | null | undefined,
  os: string | null | undefined,
  locale: UiLocale = 'zh',
): string {
  switch (environment) {
    case 'linux-server':
      return locale === 'en' ? 'Linux Server' : 'Linux 服务器'
    case 'linux-wsl2':
      return 'WSL2'
    case 'linux-workstation':
      return locale === 'en' ? 'Linux Workstation' : 'Linux 工作站'
    case 'windows-workstation':
      return 'Windows'
    case 'macos-workstation':
      return 'macOS'
    default:
      if (os === 'windows') return 'Windows'
      if (os === 'linux') return 'Linux'
      if (os === 'macos') return 'macOS'
      return locale === 'en' ? 'Unknown OS' : '未知系统'
  }
}

export function parseCapabilityTags(raw: string): string[] {
  return raw
    .split(',')
    .map((t) => t.trim())
    .filter((t) => t.length > 0)
}

export function validateSupplyProfile(cfg: MeshConnectorConfig, locale: UiLocale = 'zh'): string | null {
  const weight = cfg.priority_weight ?? 100
  if (!Number.isInteger(weight) || weight < 1 || weight > 1000) {
    return locale === 'en'
      ? 'Priority weight must be an integer between 1 and 1000'
      : '优先级权重必须是 1 至 1000 之间的整数'
  }
  const budget = cfg.max_admitted_runners ?? 1
  if (!Number.isInteger(budget) || budget < 0 || budget > 16) {
    return locale === 'en'
      ? 'Max admitted runners must be an integer between 0 and 16'
      : '最大准入 Runner 数必须是 0 至 16 之间的整数'
  }
  const tags = cfg.capability_tags ?? []
  if (tags.length > 8) {
    return locale === 'en'
      ? 'At most 8 capability tags are allowed'
      : '最多允许配置 8 个能力标签'
  }
  const seen = new Set<string>()
  const tagPattern = /^[a-z0-9][a-z0-9_-]{0,31}$/
  for (const tag of tags) {
    if (looksLikeRawSecret(tag) || !tagPattern.test(tag)) {
      return locale === 'en'
        ? `Invalid capability tag "${tag}" (use lowercase letters, digits, "-" or "_", max 32 chars, no secrets)`
        : `能力标签「${tag}」无效（仅限小写字母、数字、- 或 _，最长 32 字符，禁止令牌）`
    }
    if (seen.has(tag)) {
      return locale === 'en'
        ? `Duplicate capability tag "${tag}"`
        : `能力标签「${tag}」重复`
    }
    seen.add(tag)
  }
  return null
}

export function validatePublishConfig(cfg: MeshConnectorConfig, locale: UiLocale = 'zh'): string | null {
  if (!Number.isInteger(cfg.heartbeat_interval_secs) || cfg.heartbeat_interval_secs < 5 || cfg.heartbeat_interval_secs > 120) {
    return locale === 'en' ? 'Heartbeat interval must be 5–120 seconds' : '心跳间隔必须在 5 至 120 秒之间'
  }
  const supplyErr = validateSupplyProfile(cfg, locale)
  if (supplyErr) return supplyErr
  if (cfg.hub_url && cfg.hub_url.trim()) {
    const urlErr = validateHubUrl(cfg.hub_url, cfg.allow_insecure_loopback, locale)
    if (urlErr) return urlErr
  }
  if (cfg.credential_key && looksLikeRawSecret(cfg.credential_key)) {
    return locale === 'en'
      ? 'Enter a Windows Credential Manager key name, never paste a raw token'
      : '请填写凭据管理器键名，切勿粘贴明文 Token 或 PAT'
  }
  if (cfg.enabled) {
    if (!cfg.hub_url?.trim()) return locale === 'en' ? 'Hub URL required when enabled' : '启用上报时必须填写 Hub 地址'
    if (!cfg.node_id?.trim()) return locale === 'en' ? 'Node ID required when enabled' : '启用上报时必须填写 Node ID'
    if (!cfg.credential_key?.trim()) return locale === 'en' ? 'Node credential key required when enabled' : '启用上报时必须填写节点凭据键名'
    if (!Number.isInteger(cfg.session_epoch) || cfg.session_epoch < 1) {
      return locale === 'en' ? 'Registered session epoch (>=1) required' : '请先通过引导注册获取有效会话纪元（>= 1）'
    }
  }
  return null
}

export function filterMeshNodes(
  nodes: MeshNodeView[],
  presenceFilter: MeshPresenceState | 'ALL',
  search: string,
): MeshNodeView[] {
  const q = search.trim().toLowerCase()
  return nodes.filter((node) => {
    if (presenceFilter !== 'ALL' && node.presence !== presenceFilter) return false
    if (!q) return true
    return (
      node.node_id.toLowerCase().includes(q)
      || (node.display_alias ?? '').toLowerCase().includes(q)
    )
  })
}

export function formatOptionalMetric(value: number | null | undefined, unit: string, locale: UiLocale = 'zh'): string {
  if (value === null || value === undefined) {
    return locale === 'en' ? 'Unavailable' : '不可用/未知'
  }
  return `${value} ${unit}`
}

export type MeshErrorKind = 'cancelled' | 'credential-missing' | 'auth-revoked-or-expired' | 'wrong-scope' | 'tls-required' | 'hub-offline' | 'other'

export function classifyMeshError(raw: string, locale: UiLocale = 'zh'): { kind: MeshErrorKind; message: string } {
  const lower = raw.toLowerCase()
  if (lower.includes('cancelled')) {
    return {
      kind: 'cancelled',
      message: locale === 'en' ? 'OS secure prompt cancelled; no changes were made.' : '已取消系统安全输入框，未作任何更改。',
    }
  }
  if (
    lower.includes('expected-viewer-read-token-rmv')
    || lower.includes('expected-one-time-bootstrap-token-rmb')
    || lower.includes('expected-manager-control-token-rmm')
  ) {
    return {
      kind: 'wrong-scope',
      message: locale === 'en'
        ? `Wrong token role (${raw}). Viewer requires rmv_, Manager requires rmm_, and node registration requires a one-time rmb_ token.`
        : `Token 角色不匹配（${raw}）。只读查看需 rmv_，远程管理需 rmm_，节点注册需一次性 rmb_ 令牌。`,
    }
  }
  if (lower.includes('local-zen-precedence')) {
    return {
      kind: 'auth-revoked-or-expired',
      message: locale === 'en'
        ? `Rejected by local node Zen precedence (${raw}). Remote commands cannot disable or bypass an active local Zen override.`
        : `已被节点本地禅模式优先级拒绝（${raw}）。远程命令不能关闭或绕过本机开启的禅模式。`,
    }
  }
  if (lower.includes('policy-revision') || lower.includes('revision-mismatch')) {
    return {
      kind: 'other',
      message: locale === 'en'
        ? `Stale policy revision (${raw}). Refresh the node snapshot to observe the latest revision before retrying.`
        : `策略版本号已过期（${raw}）。请先刷新节点快照获取最新版本号后再重试。`,
    }
  }
  if (lower.includes('hub-node-remote-control-not-consented') || lower.includes('remote-control-disabled-locally')) {
    return {
      kind: 'auth-revoked-or-expired',
      message: locale === 'en'
        ? `Target node has not opted into remote control (${raw}). Enable remote-control consent locally on that node first.`
        : `目标节点未开启本机远程管理授权（${raw}）。请先在该节点本机显式开启远程控制授权。`,
    }
  }
  if (lower.includes('401') || lower.includes('403') || lower.includes('revoked') || lower.includes('expired') || lower.includes('unauthorized')) {
    return {
      kind: 'auth-revoked-or-expired',
      message: locale === 'en'
        ? `Hub rejected credential (${raw}). Token may be revoked, expired, or wrong scope; ask Hub admin to issue a fresh credential and re-import.`
        : `Hub 拒绝了凭据（${raw}）。令牌可能已吊销、过期或权限不匹配，请联系 Hub 管理员签发新凭据后重新导入。`,
    }
  }
  if (lower.includes('credential-not-found') || lower.includes('credential-unavailable') || lower.includes('credential-key-required')) {
    return {
      kind: 'credential-missing',
      message: locale === 'en'
        ? `Local OS credential missing (${raw}). Use "Import Viewer Token (OS Secure Prompt)" to store a read-only rmv_ token locally.`
        : `本机 Windows 凭据不存在（${raw}）。请点击「系统安全导入只读令牌」将 rmv_ 令牌存入系统凭据管理器。`,
    }
  }
  if (lower.includes('tls-required') || lower.includes('mesh-hub-url')) {
    return {
      kind: 'tls-required',
      message: locale === 'en'
        ? `TLS/URL policy rejected endpoint (${raw}). Non-loopback Hub URLs require trusted HTTPS.`
        : `TLS/地址安全策略拒绝了该端点（${raw}）。非本机回环 Hub 必须使用受信 HTTPS。`,
    }
  }
  if (lower.includes('unreachable') || lower.includes('connect-failed') || lower.includes('winhttp') || lower.includes('dns')) {
    return {
      kind: 'hub-offline',
      message: locale === 'en'
        ? `Hub unreachable or TLS handshake failed (${raw}). Local Agent policy remains unaffected.`
        : `Hub 暂不可达或 TLS 校验失败（${raw}）。本机 Agent 策略完全不受影响。`,
    }
  }
  return { kind: 'other', message: raw }
}

export type GroupedMeshNode = {
  node: MeshNodeView
  isChild: boolean
  parentAlias: string | null
}

/**
 * Groups WSL2 child nodes visually directly beneath their parent workstation card
 * whenever the parent exists in the current filtered list, while preserving independent
 * node selection and controls (v0.6-B G02).
 */
export function groupMeshNodesByParent(nodes: MeshNodeView[]): GroupedMeshNode[] {
  const byId = new Map<string, MeshNodeView>()
  for (const n of nodes) byId.set(n.node_id, n)

  const childrenByParent = new Map<string, MeshNodeView[]>()
  const roots: MeshNodeView[] = []

  for (const n of nodes) {
    const parentId = n.latest_snapshot?.host.parent_node_id ?? null
    if (parentId && parentId !== n.node_id && byId.has(parentId)) {
      const list = childrenByParent.get(parentId) ?? []
      list.push(n)
      childrenByParent.set(parentId, list)
    } else {
      roots.push(n)
    }
  }

  const ordered: GroupedMeshNode[] = []
  const visited = new Set<string>()
  for (const root of roots) {
    if (visited.has(root.node_id)) continue
    visited.add(root.node_id)
    ordered.push({ node: root, isChild: false, parentAlias: null })
    const children = childrenByParent.get(root.node_id) ?? []
    for (const child of children) {
      if (visited.has(child.node_id)) continue
      visited.add(child.node_id)
      ordered.push({
        node: child,
        isChild: true,
        parentAlias: root.display_alias ?? root.node_id,
      })
    }
  }
  // Never drop nodes participating in mutual parent cycles or depth >= 2 chains.
  for (const n of nodes) {
    if (!visited.has(n.node_id)) {
      visited.add(n.node_id)
      ordered.push({ node: n, isChild: false, parentAlias: null })
    }
  }
  return ordered
}
