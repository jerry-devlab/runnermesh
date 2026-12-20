import type {
  MeshConnectorConfig,
  MeshConnectorState,
  MeshHealthState,
  MeshNodeView,
  MeshPresenceState,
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

export function looksLikeRawSecret(value: string): boolean {
  const lower = value.trim().toLowerCase()
  return (
    lower.startsWith('ghp_')
    || lower.startsWith('github_pat_')
    || lower.startsWith('gho_')
    || lower.startsWith('rmn_')
    || lower.startsWith('rmb_')
    || lower.startsWith('rmv_')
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
  return null
}

export function validatePublishConfig(cfg: MeshConnectorConfig, locale: UiLocale = 'zh'): string | null {
  if (!Number.isInteger(cfg.heartbeat_interval_secs) || cfg.heartbeat_interval_secs < 5 || cfg.heartbeat_interval_secs > 120) {
    return locale === 'en' ? 'Heartbeat interval must be 5–120 seconds' : '心跳间隔必须在 5 至 120 秒之间'
  }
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
