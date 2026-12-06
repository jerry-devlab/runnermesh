import type { Inventory, InventoryStatus, SourceStatus } from './bridge'

export const scanSources = [
  { id: 'services', label: '服务', field: 'service_enumeration' },
  { id: 'sessions', label: '用户会话', field: 'session_enumeration' },
  { id: 'processes', label: '进程证据', field: 'process_observation' }
] as const

export const scanStatus: Record<SourceStatus, string> = { ok: '已完成', incomplete: '部分完成', unavailable: '不可用' }
type Source = (typeof scanSources)[number]

export function lastScanStatus(inventory: Inventory, source: Source): SourceStatus | undefined {
  return inventory.full_scan_statuses?.[source.id]
    ?? (inventory.retried_sources?.[source.id] ? undefined : inventory[source.field])
}

export function lastRetryStatus(inventory: Inventory, source: Source): SourceStatus | undefined {
  return inventory.retry_results?.[source.id]?.status
    ?? (inventory.retried_sources?.[source.id] && !inventory.full_scan_statuses?.[source.id]
      ? inventory[source.field] : undefined)
}

export function inventoryRevision(inventory?: Inventory) {
  return Math.max(inventory?.scanned_at_unix_ms ?? 0, ...Object.values(inventory?.retried_sources ?? {}))
}

export function observationReasons(
  entries: Inventory['entries'], observations: Record<string, InventoryStatus>,
  now: number
) {
  const counts = new Map<string, number>()
  for (const { candidate } of entries) {
    const observation = observations[candidate.local_discovery_key]
    if (observation?.lifecycle !== 'unknown' || !observation.reason || observation.checked_at_unix_ms > now
      || now - observation.checked_at_unix_ms > 15000) continue
    counts.set(observation.reason, (counts.get(observation.reason) ?? 0) + 1)
  }
  return counts
}
