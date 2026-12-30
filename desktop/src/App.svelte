<script lang="ts">
  import { onMount, tick } from 'svelte'
  import { listen } from '@tauri-apps/api/event'
  import { getCurrentWindow } from '@tauri-apps/api/window'
  import TitleBar from './TitleBar.svelte'
  import ChiralField, { type CuffCondition } from './ChiralField.svelte'
  import HoldButton from './HoldButton.svelte'
  import Overview from './Overview.svelte'
  import AutoPolicyPanel from './AutoPolicyPanel.svelte'
  import MeshPanel from './MeshPanel.svelte'
  import ResourcePolicyPanel from './ResourcePolicyPanel.svelte'
  import WorkflowPanel from './WorkflowPanel.svelte'
  import { playCuffSweep, playCuffTick, playOdradekPulse } from './cuffAudio'
  import { choreographHoloView, scrambleDecode } from './cuffMotion'
  import { cachedInventory, call, checkForUpdates, hostMetrics, isSandbox, runnerSetupScaffold, takeTrayNavigation, traySnapshot } from './bridge'
  import type { Action, Candidate, Doctor, FleetBucket, HostMetrics, Inventory, InventorySource, InventoryStatus, LocalInsightsSummary, Locations, ResourceSample, Runner, RunnerOnboardingReport, RunnerSetupReport, Snapshot, TraySnapshot, UiPreferences, UpdateCheckResult, UserModeKey } from './bridge'
  import { fleetBucket, fleetLabels, fleetOrder, runnerDisplayState } from './fleet'
  import { inventoryRevision, lastRetryStatus, lastScanStatus, observationReasons as collectObservationReasons, scanSources, scanStatus } from './inventory'

  type Page =
    | 'overview'
    | 'runners'
    | 'discover'
    | 'onboarding'
    | 'mesh'
    | 'auto-policy'
    | 'policy'
    | 'workflow'
    | 'connection'
    | 'settings'
    | 'activity'

  // 7 Grouped Navigation Items (1 toggle + 7 nav icons == 8 exact rail axis icons)
  const tacticalNav = [
    { name: 'overview' as Page, zh: '概览', en: 'Overview', icon: 'M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z' },
    { name: 'runners' as Page, zh: '本机 Runner', en: 'Local Runners', icon: 'M3 4h18v16H3z M3 9h18 M9 9v11' },
    { name: 'mesh' as Page, zh: '网格观测', en: 'Mesh Observation', icon: 'M12 4a2 2 0 1 0 0 4 2 2 0 0 0 0-4z M5 16a2 2 0 1 0 0 4 2 2 0 0 0 0-4z M19 16a2 2 0 1 0 0 4 2 2 0 0 0 0-4z M11 8l-5 8 M13 8l5 8 M7 18h10' },
  ] as const

  const protocolNav = [
    { name: 'auto-policy' as Page, zh: '自动策略', en: 'Auto Policy', icon: 'M12 3l2.2 4.5 5 .7-3.6 3.5.9 5-4.5-2.4-4.5 2.4.9-5-3.6-3.5 5-.7z' },
    { name: 'policy' as Page, zh: '资源策略', en: 'Resource Policy', icon: 'M4 7h16M4 12h16M4 17h16M8 5v4m8 1v4m-6 1v4' },
    { name: 'workflow' as Page, zh: '工作流安全', en: 'Workflow Security', icon: 'M12 3l7 3v5c0 4.5-3 8.3-7 10-4-1.7-7-5.5-7-10V6l7-3z M9 12l2 2 4-4' },
    { name: 'connection' as Page, zh: '连接与设置', en: 'System & Settings', icon: 'M12 2v3m0 14v3M2 12h3m14 0h3M5 5l2 2m10 10 2 2M19 5l-2 2M7 17l-2 2M12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10z' },
  ] as const

  const t = { minimize: '最小化', maximize: '最大化', restore: '还原', closeWindow: '关闭', windowError: '窗口操作失败', expandSidebar: '展开侧栏', collapseSidebar: '折叠侧栏' }
  const modes: readonly [UserModeKey, string][] = [ ['auto', '自动'], ['work', '工作'], ['gaming', '游戏'], ['idle', '空闲'], ['maintenance', '维护'], ['force-ci', '强制 CI'] ]
  const statuses: Record<string, string> = { ENABLED: '已启用', DISABLED: '已停用', BUSY: '忙碌', DRAINING: '排空中', STOPPED: '已停止', UNKNOWN: '状态未知', REFUSED: '拒绝', HEALTHY: '正常', DEGRADED: '降级', STARTING: '启动中' }
  const backendNames: Record<string, string> = { 'windows-service': 'Windows 服务', 'user-session': '用户会话' }
  const format = (value: string) => statuses[value] ?? value
  const backend = (value: string) => backendNames[value] ?? value
  const explain = (error: unknown) => error instanceof Error ? error.message : String(error)
  const looksLikeSecretToken = (value: string) => {
    const lower = value.toLowerCase()
    return lower.startsWith('ghp_')
      || lower.startsWith('github_pat_')
      || lower.startsWith('gho_')
      || lower.startsWith('ghu_')
      || lower.startsWith('ghs_')
      || lower.startsWith('ghr_')
      || lower.includes('bearer ')
      || /\s/.test(value)
  }
  const fmtBytes = (value: number) => `${(value / 1048576).toFixed(1)} MiB`
  const scanTime = (value: number) => new Date(value).toLocaleString('zh-CN', { hour12: false })
  const lifeNames = { listening: '监听中', stopped: '已停止', busy: '忙碌', unknown: '待核验' }
  const serviceNames = { running: '服务运行中', stopped: '服务已停止', transitioning: '服务状态变化中' }
  const observationReasons: Record<string, string> = {
    'process-observation-unavailable': '无法读取进程快照',
    'process-state-unverified': '当前权限下的进程证据不足',
    'runner-path-unavailable': '安装目录不可用',
    'runner-identity-unverified': '本机身份或登记有变化',
    'service-binding-missing': '缺少 Windows 服务绑定',
    'service-binding-changed': 'Windows 服务入口或身份需要复核',
    'scm.access-denied': '无权读取 Windows 服务状态',
    'scm.not-found': 'Windows 服务已找不到'
  }
  const now = () => new Date().toLocaleTimeString('zh-CN', { hour12: false })

  let mainEl: HTMLElement | undefined = $state()
  let pulseSeq = $state(1)
  let systemPrefersLight = $state(
    typeof window !== 'undefined' && window.matchMedia?.('(prefers-color-scheme: light)').matches,
  )
  let sidebarCollapsed = $state(localStorage.getItem('runnermesh.sidebar.collapsed') === 'true')
  let page = $state<Page>('overview')
  let snapshot = $state<Snapshot>()
  let rows = $state<Runner[]>([])
  let hostInventory = $state<Inventory>()
  let directoryInventory = $state<Inventory>()
  let directoryMode = $state(false)
  let inventoryStatuses = $state<Record<string, InventoryStatus>>({})
  let registeredStatuses = $state<Record<string, InventoryStatus>>({})
  let selected = $state('')
  let candidateKey = $state('')
  let locations = $state<Locations>()
  let doctor = $state<Doctor>()
  let sandbox = $state(false)
  let connected = $state(false)
  let lastObserved = $state<number>()
  let sampleClock = $state(Date.now())
  let windowHidden = $state(true)
  let host = $state<HostMetrics | null>(null)
  let localInsights = $state<LocalInsightsSummary | null>(null)
  let highlightedSource = $state<InventorySource>()
  let retryingSource = $state<InventorySource>()
  let connectionProblem = $state('')
  let busy = $state(false)
  let addDirectory = $state(false)
  let directory = $state('')
  let detail = $state<'summary' | 'paths' | 'resources'>('summary')
  let filter = $state<FleetBucket | 'all'>('all')
  let search = $state('')
  let credentialKeyDraft = $state('')
  let admissionConfigProblem = $state('')
  let runnerPage = $state(0)
  const pageSize = 8
  let feed = $state('')
  let problem = $state('')
  let updateChannelUrl = $state('')
  let updateCheckBusy = $state(false)
  let updateCheckResult = $state<UpdateCheckResult | null>(null)
  let updateCheckError = $state('')
  let onboardingReport = $state<RunnerOnboardingReport | null>(null)
  let onboardingLoading = $state(false)
  let onboardingError = $state('')
  let setupTargetDir = $state('C:\\runners\\user-session')
  let setupBusy = $state(false)
  let setupReport = $state<RunnerSetupReport | null>(null)
  let setupError = $state('')
  let dialogs: HTMLDialogElement
  let pending = $state<{ title: string; explanation: string; action: Action }>()
  let history = $state<{ time: string; label: string; result: string }[]>([])
  let refreshInProgress = false
  let disposed = false
  let locationRequest = 0
  let navigationRequest = 0

  const isEn = $derived(snapshot?.effective_ui_preferences.locale === 'en-US')
  const lightTheme = $derived(
    snapshot?.effective_ui_preferences.theme === 'light'
    || (snapshot?.effective_ui_preferences.theme !== 'dark' && systemPrefersLight),
  )

  const managed = $derived(rows.filter((item) => item.enrollment_state === 'enrolled'))
  const visible = $derived(managed.filter((item) => {
    const term = search.trim().toLowerCase()
    return (filter === 'all' || bucketFor(item) === filter)
      && (!term || item.expected_runner_name.toLowerCase().includes(term) || String(item.runner_id).includes(term))
  }))
  const pageCount = $derived(Math.max(1, Math.ceil(visible.length / pageSize)))
  const displayPage = $derived(Math.min(runnerPage, pageCount - 1))
  const pagedRunners = $derived(visible.slice(displayPage * pageSize, (displayPage + 1) * pageSize))
  const runner = $derived(pagedRunners.find((item) => item.local_runner_key === selected) ?? pagedRunners[0])
  const inventory = $derived(directoryMode ? directoryInventory : hostInventory)
  const candidates = $derived(inventory?.entries ?? [])
  const processReasons = $derived(connected ? collectObservationReasons(candidates, inventoryStatuses, sampleClock) : new Map<string, number>())
  const selectedEntry = $derived(candidates.find((entry) => entry.candidate.local_discovery_key === candidateKey))
  const candidate = $derived(selectedEntry?.candidate)
  const candidateLocations = $derived(selectedEntry?.locations)
  const selectedName = $derived(runner?.expected_runner_name ?? '')

  const cuffCondition = $derived.by<CuffCondition>(() => {
    if (!connected || snapshot?.zen === 'enabled') return 'severed'
    if (managed.some((item) => bucketFor(item) === 'busy')) return 'busy'
    if (
      snapshot?.supply_budget_status?.protecting
      || managed.some((item) => bucketFor(item) === 'draining')
    ) {
      return 'cooling'
    }
    return 'normal'
  })

  function isSectorCurrent(sector: Page): boolean {
    if (sector === 'runners') return page === 'runners' || page === 'discover' || page === 'onboarding'
    if (sector === 'connection') return page === 'connection' || page === 'settings' || page === 'activity'
    return page === sector
  }

  function emitOdradekPulse() {
    pulseSeq += 1
    playOdradekPulse()
  }

  $effect(() => { localStorage.setItem('runnermesh.sidebar.collapsed', String(sidebarCollapsed)) })
  $effect(() => {
    const theme = snapshot?.effective_ui_preferences.theme
    document.documentElement.dataset.theme = theme === 'dark' ? 'dark' : theme === 'light' ? 'light' : 'system'
  })

  onMount(() => {
    const mq = window.matchMedia?.('(prefers-color-scheme: light)')
    const onMq = (e: MediaQueryListEvent) => { systemPrefersLight = e.matches }
    mq?.addEventListener('change', onMq)

    const navigation = listen('runnermesh:navigate', () => { void receiveNavigation() })
    void navigation.then(() => receiveNavigation()).catch(() => {})
    void isSandbox().then((value) => { if (!disposed) sandbox = value }).catch(() => {})
    void cachedInventory().then((cached) => {
      if (!disposed && !hostInventory) setInventory(cached, false)
    }).catch(() => {})
    let interval: number | undefined
    // WebView2 can report visible and focused even while the HWND is minimized.
    // Check at startup and on window events only. Discard late responses on blur.
    const current = getCurrentWindow()
    let nativeBlurred = false
    let visibilityEpoch = 0
    async function syncVisibility() {
      if (disposed) return
      const epoch = ++visibilityEpoch
      let hidden = document.hidden || nativeBlurred
      if (!hidden) {
        try {
          const [visible, minimized] = await Promise.all([current.isVisible(), current.isMinimized()])
          hidden = !visible || minimized
        } catch {
          hidden = document.hidden || !document.hasFocus()
        }
      }
      if (disposed || epoch !== visibilityEpoch || windowHidden === hidden) return
      windowHidden = hidden
      window.clearInterval(interval)
      interval = undefined
      if (windowHidden) return
      void refresh()
      interval = window.setInterval(() => { void refresh() }, 2500)
    }
    const focus = current.onFocusChanged(({ payload }) => {
      nativeBlurred = !payload
      void syncVisibility()
    })
    const resize = current.onResized(() => { void syncVisibility() })
    document.addEventListener('visibilitychange', syncVisibility)
    void syncVisibility()
    void tick().then(() => choreographHoloView(mainEl))
    return () => {
      disposed = true
      document.removeEventListener('visibilitychange', syncVisibility)
      void focus.then((remove) => remove()).catch(() => {})
      void resize.then((remove) => remove()).catch(() => {})
      mq?.removeEventListener('change', onMq)
      window.clearInterval(interval)
      void navigation.then((remove) => remove()).catch(() => {})
    }
  })

  async function receiveNavigation() {
    try {
      const destination = await takeTrayNavigation()
      if (!destination || disposed) return
      const epoch = ++navigationRequest
      applyView(await traySnapshot())
      if (disposed || epoch !== navigationRequest) return
      if (destination.page === 'runners') await openRunners(destination.bucket, destination.runner_key)
      else if (destination.page === 'discover') await openScan()
      else go(destination.page)
    } catch (error) { if (!disposed) problem = explain(error) }
  }

  async function openRunners(bucket: FleetBucket | 'all' = 'all', key?: string, tab: typeof detail = 'summary') {
    go('runners')
    filter = bucket
    search = ''
    detail = tab
    locations = undefined
    const position = key ? visible.findIndex((item) => item.local_runner_key === key) : -1
    runnerPage = position >= 0 ? Math.floor(position / pageSize) : 0
    chooseRunner(position >= 0 && key ? key : pagedRunners[0]?.local_runner_key ?? '')
    if (key && position < 0) problem = '该 Runner 已不在当前管理列表中。'
    if (position >= 0) {
      await tick()
      const row = document.querySelector<HTMLElement>('.runner-item[aria-pressed="true"]')
      row?.focus({ preventScroll: true })
      row?.scrollIntoView({ block: 'nearest' })
    }
  }

  async function openScan(source?: InventorySource) {
    directoryMode = false
    if (hostInventory) setInventory(hostInventory, false)
    go('discover')
    highlightedSource = source
    await tick()
    const target = source
      ? document.querySelector<HTMLElement>(`[data-scan-source="${source}"]`)
      : document.querySelector<HTMLElement>('[data-scan-results]')
    target?.focus({ preventScroll: true })
    target?.scrollIntoView({ block: 'nearest' })
  }

  async function loadLocations(key: string) {
    const epoch = ++locationRequest
    locations = undefined
    if (!key) return
    try {
      const result = await call({ action: 'locations', key }, 'runner-locations')
      if (disposed) return
      if (epoch === locationRequest) locations = result
    } catch (error) {
      if (!disposed && epoch === locationRequest) problem = explain(error)
    }
  }

  function applyView(view: TraySnapshot) {
    if (disposed) return
    sampleClock = Date.now()
    connected = view.connected
    connectionProblem = connected ? '' : view.observed_at_ms ? '本机 Agent 暂未响应。' : ''
    if (!view.observed_at_ms || view.observed_at_ms === lastObserved) return
    lastObserved = view.observed_at_ms
    snapshot = view.snapshot ?? snapshot
    rows = view.records
    registeredStatuses = Object.fromEntries(view.services.map((status) => [status.key, status]))
    if (view.inventory?.scanned_at_unix_ms) {
      if (inventoryRevision(view.inventory) >= inventoryRevision(hostInventory)) setInventory(view.inventory, false)
    }
    if (runner && runner.local_runner_key !== selected) chooseRunner(runner.local_runner_key)
  }

  async function refresh() {
    if (refreshInProgress || disposed || busy || windowHidden) return
    refreshInProgress = true
    try {
      const view = await traySnapshot()
      if (disposed || busy || windowHidden) return
      applyView(view)
      if (page === 'overview') {
        host = await hostMetrics().catch(() => null)
        if (connected && !windowHidden && !disposed) {
          localInsights = await call({ action: 'local-insights' }, 'local-insights').catch(() => localInsights)
        }
      }
      if (page === 'discover' && connected) await refreshInventory().catch(() => {})
    } catch (error) {
      if (!disposed) { connected = false; connectionProblem = explain(error) }
    } finally { refreshInProgress = false }
  }

  function go(next: Page) {
    if (next !== page) {
      mainEl?.scrollTo({ top: 0 })
      problem = ''
      highlightedSource = undefined
      playCuffSweep(true)
      page = next
      void tick().then(() => choreographHoloView(mainEl))
      return
    }
    page = next
  }

  function inventoryState(key: string) {
    const status = inventoryStatuses[key]
    if (!connected || !status || Date.now() - status.checked_at_unix_ms > 15000) return '等待状态核对'
    if (status.service_state && status.lifecycle === 'unknown') return serviceNames[status.service_state]
    return lifeNames[status.lifecycle]
  }

  function currentService(item: Runner) {
    const observation = registeredStatuses[item.local_runner_key]
    const clock = connected ? sampleClock : lastObserved
    return observation && clock !== undefined && observation.checked_at_unix_ms <= clock
      && clock - observation.checked_at_unix_ms <= 15000 ? observation : undefined
  }

  function runnerState(item: Runner) {
    return runnerDisplayState(item, currentService(item))
  }

  function bucketFor(item: Runner) {
    return fleetBucket(item, currentService(item))
  }

  function runnerLabel(item: Runner) {
    if (item.presentation_status === 'UNKNOWN') {
      const reason = item.observation?.reason_code ?? item.item_reason_code
      return reason ? `状态未知 · ${reason}` : format(item.presentation_status)
    }
    const state = runnerDisplayState(item, currentService(item))
    if (state === item.presentation_status) {
      return format(item.presentation_status)
    }
    const observation = currentService(item)
    return observation ? lifeNames[observation.lifecycle] : format(item.presentation_status)
  }

  function setInventory(result: Inventory, directoryResult: boolean) {
    if (directoryResult) directoryInventory = result
    else hostInventory = result
    if (directoryResult === directoryMode) {
      const selection = result.entries.find((entry) => entry.candidate.local_discovery_key === candidateKey) ?? result.entries[0]
      candidateKey = selection?.candidate.local_discovery_key ?? ''
    }
  }

  async function refreshInventory() {
    const scope = directoryMode
    const result = await call({ action: 'inventory', directory: scope }, 'runner-inventory')
    if (disposed || directoryMode !== scope || busy) return
    if (inventoryRevision(result) >= inventoryRevision(scope ? directoryInventory : hostInventory)) setInventory(result, scope)
    if (result.entries.length === 0) return
    const statuses = await call({ action: 'inventory-statuses', directory: scope }, 'inventory-statuses')
    if (!disposed && directoryMode === scope && !busy) {
      sampleClock = Date.now()
      inventoryStatuses = Object.fromEntries(statuses.map((status) => [status.key, status]))
    }
  }

  async function scan(home: string | null = null) {
    if (busy) return
    go('discover')
    emitOdradekPulse()
    busy = true; problem = ''; feed = '正在扫描本机 Runner…'
    try {
      await call({ action: 'discover', runner_home: home }, 'runners')
      const result = await call({ action: 'inventory', directory: home !== null }, 'runner-inventory')
      directoryMode = home !== null
      setInventory(result, directoryMode)
      inventoryStatuses = {}
      feed = ''
      if (home) { addDirectory = false; directory = '' }
    } catch (error) { feed = ''; problem = explain(error) }
    finally { busy = false }
    if (connected) void refreshInventory().catch(() => {})
  }

  async function retrySource(source: InventorySource) {
    if (busy || directoryMode) return
    emitOdradekPulse()
    busy = true; problem = ''; feed = ''
    retryingSource = source
    try {
      setInventory(await call({ action: 'retry-inventory-source', source }, 'runner-inventory'), false)
    } catch (error) { problem = explain(error) }
    finally { retryingSource = undefined; busy = false }
  }

  function chooseRunner(key: string) {
    selected = key
    const selectedRunner = managed.find((item) => item.local_runner_key === key)
    credentialKeyDraft = selectedRunner?.credential_ref_key ?? ''
    admissionConfigProblem = ''
    if (detail === 'paths') void loadLocations(key)
  }

  function changeRunnerPage(next: number) {
    runnerPage = next
    chooseRunner(pagedRunners[0]?.local_runner_key ?? '')
  }

  function chooseDetail(tab: typeof detail) {
    detail = tab
    if (tab === 'paths') void loadLocations(runner?.local_runner_key ?? '')
  }

  async function run(action: Action, label: string, reply: 'runners' | 'accepted'): Promise<boolean> {
    if (busy) return false
    busy = true; problem = ''; feed = ''
    if (action.action === 'configure-admission') admissionConfigProblem = ''
    let ok = false
    try {
      if (reply === 'runners') {
        const result = await call(action, 'runners')
        const reason = result.reason_code ?? result.records.find((item) => item.item_reason_code)?.item_reason_code
        feed = `${result.applied ? 'Agent 已保存请求' : 'Agent 未应用请求'}${reason ? ` · ${reason}` : ''}`
        if (result.partial_failure) feed += ' · 有项目未完成'
        if (action.action === 'configure-admission') admissionConfigProblem = reason ?? feed
        ok = result.applied && !result.partial_failure
      } else {
        const result = await call(action, 'accepted')
        snapshot = result.snapshot
        feed = 'Agent 已受理'
        ok = true
      }
      history = [{ time: now(), label, result: feed }, ...history].slice(0, 30)
    } catch (error) {
      problem = explain(error)
      if (action.action === 'configure-admission') admissionConfigProblem = problem
      history = [{ time: now(), label, result: problem }, ...history].slice(0, 30)
    } finally { busy = false; await refresh() }
    return ok
  }

  async function request(title: string, explanation: string, action: Action) {
    if (action.action === 'configure-admission' && action.managed_admission) {
      const key = (action.credential_key ?? '').trim()
      if (!key || looksLikeSecretToken(key)) {
        admissionConfigProblem = '请填写 Windows 凭据管理器中的名称，不要粘贴 PAT 明文'
        problem = admissionConfigProblem
        return
      }
    }
    if (
      action.action === 'configure-admission'
      && !action.managed_admission
      && (action.credential_key != null || action.credential_provider != null)
    ) {
      admissionConfigProblem = '关闭受管准入时不能附带凭证引用'
      problem = admissionConfigProblem
      return
    }
    pending = { title, explanation, action }
    await tick()
    dialogs.showModal()
  }

  function control(item: Runner) {
    const key = item.local_runner_key
    if (!item.desired_enabled) void run({ action: 'enable', key }, `启用 ${item.expected_runner_name}`, 'runners')
    else void request(`空闲后停用 ${item.expected_runner_name}`, 'Agent 负责撤出接单、等待当前作业结束并核验进程状态。', { action: 'disable', key })
  }

  async function prepareEnroll(item: Candidate) {
    if (busy) return
    busy = true; problem = ''
    try {
      const key = item.local_discovery_key
      const report = await call({ action: 'enroll', key, prepare: true }, 'runners')
      if (!report.prepare_only) throw new Error('Agent 未返回接管计划')
      await request('确认接管', 'Agent 会重新核验注册身份和权限，并以停用意图写入本机管理记录。', { action: 'enroll', key, prepare: false })
    } catch (error) { problem = explain(error) }
    finally { busy = false }
  }

  async function runDoctor() {
    if (busy) return
    emitOdradekPulse()
    busy = true; problem = ''
    try { doctor = await call({ action: 'doctor' }, 'doctor') }
    catch (error) { problem = explain(error) }
    finally { busy = false }
  }

  async function loadOnboardingGuide() {
    if (onboardingLoading || !connected) return
    emitOdradekPulse()
    onboardingLoading = true
    onboardingError = ''
    try {
      onboardingReport = await call({ action: 'runner-onboarding' }, 'runner-onboarding')
      if (onboardingReport?.suggested_runner_root) {
        setupTargetDir = onboardingReport.suggested_runner_root
      }
    } catch (error) {
      onboardingError = explain(error)
    } finally {
      onboardingLoading = false
    }
  }

  async function runRunnerSetupScaffold(apply: boolean) {
    const dir = setupTargetDir.trim()
    if (!dir || setupBusy) return
    emitOdradekPulse()
    setupBusy = true
    setupError = ''
    try {
      setupReport = await runnerSetupScaffold(dir, apply)
    } catch (error) {
      setupError = explain(error)
    } finally {
      setupBusy = false
    }
  }

  function changePreference<K extends keyof UiPreferences>(key: K, value: UiPreferences[K]) {
    if (snapshot) void run({ action: 'preferences', ui_preferences: { ...snapshot.ui_preferences, [key]: value } }, '保存外观偏好', 'accepted')
  }

  function usable(sample: ResourceSample) {
    return sample.working_set_bytes != null && sample.confidence !== 'UNKNOWN' && Date.now() - sample.sampled_at_unix_ms <= sample.ttl_ms
  }

  function memory(item: Runner) {
    if (!connected) return '资源已过期'
    const serviceSamples = currentService(item)?.resources ?? []
    if (serviceSamples.length) return fmtBytes(serviceSamples.reduce((sum, sample) => sum + sample.working_set_bytes, 0))
    const samples = (item.resource_samples ?? []).filter(usable)
    return samples.length ? fmtBytes(samples.reduce((sum, sample) => sum + (sample.working_set_bytes ?? 0), 0)) : '内存未知'
  }
</script>

{#snippet sidebarToggle()}
  <button type="button" class="subtle sidebar-toggle" aria-expanded={!sidebarCollapsed} aria-controls="main-navigation"
    aria-label={sidebarCollapsed ? t.expandSidebar : t.collapseSidebar}
    title={sidebarCollapsed ? t.expandSidebar : t.collapseSidebar}
    onclick={() => sidebarCollapsed = !sidebarCollapsed}>
    <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M10 4 6 8l4 4" /></svg>
  </button>
{/snippet}

{#snippet serviceResources(observation: InventoryStatus)}
  {#each observation.resources as resource (resource.pid)}
    <dl class="facts">
      <div><dt>{resource.role === 'LISTENER' ? 'Listener' : 'Worker'} · PID {resource.pid}</dt><dd>{fmtBytes(resource.working_set_bytes)}</dd></div>
      <div><dt>CPU · 整机占比</dt><dd>{resource.cpu_basis_points == null ? '等待下一次采样' : `${(resource.cpu_basis_points / 100).toFixed(2)}%`}</dd></div>
    </dl>
  {/each}
{/snippet}

{#snippet pathFacts(value: Locations | undefined)}
  {#if value}
    <dl class="paths">
      <div><dt>安装目录</dt><dd><code>{value.runner_home}</code></dd></div>
      <div><dt>工作目录</dt><dd><code>{value.work_root ?? '未核验'}</code></dd></div>
      <div><dt>启动入口</dt><dd><code>{value.entrypoint ?? value.service_name ?? '未核验'}</code></dd></div>
    </dl>
  {:else}<p class="muted">等待 Agent 提供路径。</p>{/if}
{/snippet}

{#snippet runnerSubtabs()}
  <div class="ds-subtabs" role="group" aria-label={isEn ? 'Runner Management Views' : 'Runner 管理子页面'}>
    <button type="button" aria-pressed={page === 'runners'} onmouseenter={playCuffTick} onclick={() => go('runners')}>
      <span>{isEn ? `Managed Runners (${managed.length})` : `在管 Runner (${managed.length})`}</span>
    </button>
    <button type="button" aria-pressed={page === 'discover'} onmouseenter={playCuffTick} onclick={() => go('discover')}>
      <span>{isEn ? `Discover & Enroll${hostInventory?.scanned_at_unix_ms ? ` (${hostInventory.entries.length})` : ''}` : `发现与接管${hostInventory?.scanned_at_unix_ms ? ` (${hostInventory.entries.length})` : ''}`}</span>
    </button>
    <button type="button" aria-pressed={page === 'onboarding'} onmouseenter={playCuffTick} onclick={() => go('onboarding')}>
      <span>{isEn ? 'User-Session Onboarding' : '用户会话接入向导'}</span>
    </button>
  </div>
{/snippet}

{#snippet systemSubtabs()}
  <div class="ds-subtabs" role="group" aria-label={isEn ? 'System & Diagnostics Views' : '系统与诊断子页面'}>
    <button type="button" aria-pressed={page === 'connection'} onmouseenter={playCuffTick} onclick={() => go('connection')}>
      <span>{isEn ? 'Connection & Diagnostics' : '连接与诊断'}</span>
    </button>
    <button type="button" aria-pressed={page === 'settings'} onmouseenter={playCuffTick} onclick={() => go('settings')}>
      <span>{isEn ? 'Settings & Appearance' : '设置与外观'}</span>
    </button>
    <button type="button" aria-pressed={page === 'activity'} onmouseenter={playCuffTick} onclick={() => go('activity')}>
      <span>{isEn ? `Activity Log (${history.length})` : `操作轨迹 (${history.length})`}</span>
    </button>
  </div>
{/snippet}

<div class="layout" class:sidebar-collapsed={sidebarCollapsed} data-cuff={cuffCondition}>
  {#if page !== 'overview' && !windowHidden}
    <ChiralField condition={cuffCondition} {pulseSeq} {lightTheme} />
    <div class="ds-scanline-overlay" aria-hidden="true"></div>
  {/if}

  <TitleBar
    {t}
    active={true}
    {sidebarToggle}
    {connected}
    {cuffCondition}
    modeLabel={isEn ? (snapshot?.user_mode ?? '') : (modes.find(([key]) => key === snapshot?.user_mode)?.[1] ?? snapshot?.user_mode ?? '')}
    zenEnabled={snapshot?.zen === 'enabled'}
    {isEn}
    onToggleZen={() => {
      if (snapshot && connected && !busy) {
        void run({ action: 'zen', zen: snapshot.zen === 'enabled' ? 'disabled' : 'enabled' }, '切换 Zen', 'accepted')
      }
    }}
  />

  <aside class="sidebar" id="main-sidebar">
    <nav id="main-navigation" aria-label="主导航">
      <div class="nav-sector-head" aria-hidden="true">{isEn ? 'Runners & Mesh' : '运行与网格'}</div>
      {#each tacticalNav as item (item.name)}
        {@const label = isEn ? item.en : item.zh}
        <button
          aria-current={isSectorCurrent(item.name) ? 'page' : undefined}
          aria-label={item.zh}
          title={label}
          onmouseenter={playCuffTick}
          onclick={() => go(item.name)}
        >
          <span class="nav-icon-slot" aria-hidden="true"><svg viewBox="0 0 24 24"><path d={item.icon} /></svg></span>
          <span class="nav-label" aria-hidden="true">{label}</span>
        </button>
      {/each}

      <div class="nav-sector-head" aria-hidden="true">{isEn ? 'Policy & Settings' : '策略与设置'}</div>
      {#each protocolNav as item (item.name)}
        {@const label = isEn ? item.en : item.zh}
        <button
          aria-current={isSectorCurrent(item.name) ? 'page' : undefined}
          aria-label={item.zh}
          title={label}
          onmouseenter={playCuffTick}
          onclick={() => go(item.name)}
        >
          <span class="nav-icon-slot" aria-hidden="true"><svg viewBox="0 0 24 24"><path d={item.icon} /></svg></span>
          <span class="nav-label" aria-hidden="true">{label}</span>
        </button>
      {/each}
    </nav>

    <div class="sidebar-footer">
      <span class="nav-icon-slot" aria-hidden="true"><span class="dot" class:offline={!connected} style:animation-play-state={windowHidden ? 'paused' : 'running'}></span></span>
      <div class="sidebar-footer-text">
        <strong>{connected ? (isEn ? 'Agent Online' : 'Agent 在线') : (isEn ? 'Agent Offline' : 'Agent 未连接')}</strong>
        <small>{sandbox ? (isEn ? 'Isolated Sandbox' : '隔离测试 Agent') : `v${snapshot?.build?.version ?? '1.5.1'}`}</small>
      </div>
    </div>
  </aside>

  <main bind:this={mainEl}>
    {#if page === 'runners'}
      <header class="heading">
        <div>
          <div
            class="ds-kicker"
            use:scrambleDecode={isEn ? 'Local Runner Lifecycle & Admission' : '本机在管 Runner 列表与接单准入'}
          >
            {isEn ? 'Local Runner Lifecycle & Admission' : '本机在管 Runner 列表与接单准入'}
          </div>
          <h1>{isEn ? 'Local Runners' : '本机 Runner'}</h1>
        </div>
        <button class="primary" onmouseenter={playCuffTick} onclick={() => go('discover')}>
          发现结果{hostInventory?.scanned_at_unix_ms ? ` (${hostInventory.entries.length})` : ''}
        </button>
        <div class="ds-strands-bar" aria-hidden="true">
          <span class="ds-strand-drop"></span>
          <span class="ds-strand-drop tall"></span>
          <span class="ds-strand-drop short"></span>
        </div>
      </header>
      {@render runnerSubtabs()}

      <div class="summary">
        <span><strong>{managed.length}</strong> {isEn ? 'Managed' : '台在管'}</span>
        <span><strong>{managed.filter((item) => bucketFor(item) === 'busy').length}</strong> {isEn ? 'Busy' : '台忙碌'}</span>
        <span><strong>{managed.filter((item) => bucketFor(item) === 'attention').length}</strong> {isEn ? 'Attention' : '台需处理'}</span>
        {#if !connected && managed.length}<span>上次已知状态</span>{/if}
        {#if sandbox}<span>隔离测试 Agent</span>{/if}
      </div>

      <div class="split">
        <section class="card" aria-label="Runner 列表">
          <header class="card-head">
            <h2>{isEn ? 'Runners' : '运行器'} <small>{visible.length} / {managed.length}</small></h2>
            <div class="actions">
              <input type="search" aria-label="按名称或 ID 搜索 Runner" placeholder={isEn ? 'Name or ID' : '名称或 ID'} bind:value={search} oninput={() => { runnerPage = 0; selected = ''; if (detail === 'paths') void tick().then(() => loadLocations(runner?.local_runner_key ?? '')) }} />
              <select aria-label="筛选运行器" bind:value={filter} onchange={() => { runnerPage = 0; selected = ''; if (detail === 'paths') void tick().then(() => loadLocations(runner?.local_runner_key ?? '')) }}>
                <option value="all">{isEn ? 'All' : '全部'}</option>{#each fleetOrder as bucket}<option value={bucket}>{fleetLabels[bucket]}</option>{/each}
              </select>
              <button disabled={!connected || busy || rows.length === 0} onclick={() => request('停用全部受管 Runner', 'Agent 逐台评估停止条件并返回各自结果。', { action: 'disable-all' })}>{isEn ? 'Drain All' : '全部停用'}</button>
            </div>
          </header>
          <div class="rows">
            {#each pagedRunners as item (item.local_runner_key)}
              <div class="row" class:chosen={item.local_runner_key === runner?.local_runner_key}>
                <button class="runner-item" aria-label={item.expected_runner_name} aria-pressed={item.local_runner_key === runner?.local_runner_key} onmouseenter={playCuffTick} onclick={() => chooseRunner(item.local_runner_key)}>
                  <span class="runner-icon" aria-hidden="true">{item.backend_kind === 'windows-service' ? 'S' : '›_'}</span>
                  <span class="row-text">
                    <strong>{item.expected_runner_name}</strong>
                    <small>{backend(item.backend_kind)} · {memory(item)}</small>
                    <small><span class="status" data-state={runnerState(item)}>{runnerLabel(item)}</span> {item.desired_enabled ? '允许启动' : '停用意图'}</small>
                  </span>
                </button>
                <button class="row-control" disabled={!connected || busy} aria-label={`${item.desired_enabled ? '空闲后停用' : '启用'} ${item.expected_runner_name}`} onclick={() => control(item)}>{item.desired_enabled ? '空闲后停用' : '启用'}</button>
              </div>
            {:else}
              <p class="empty">{connected ? '此视图暂无运行器。可以运行扫描。' : '等待 Agent 连接。'}</p>
            {/each}
          </div>
          {#if pageCount > 1}
            <div class="runner-pagination"><button disabled={displayPage === 0} onclick={() => changeRunnerPage(displayPage - 1)}>上一页</button><small>第 {displayPage + 1} / {pageCount} 页</small><button disabled={displayPage + 1 >= pageCount} onclick={() => changeRunnerPage(displayPage + 1)}>下一页</button></div>
          {/if}
        </section>

        <section class="card" aria-label="Runner 详情">
          <header class="card-head"><h2>Runner 详情</h2>{#if runner}<small>ID {runner.runner_id}</small>{/if}</header>
          <div class="detail">
            {#if runner}
              {@const service = currentService(runner)}
              <h3>{selectedName}</h3>
              <div class="tags"><span class="status" data-state={runnerState(runner)}>{runnerLabel(runner)}</span><small>{service?.service_state ? serviceNames[service.service_state] : backend(runner.backend_kind)}</small></div>
              <div class="segments" role="group" aria-label="Runner 详情视图">
                <button aria-pressed={detail === 'summary'} onclick={() => chooseDetail('summary')}>概况</button>
                <button aria-pressed={detail === 'paths'} onclick={() => chooseDetail('paths')}>路径</button>
                <button aria-pressed={detail === 'resources'} onclick={() => chooseDetail('resources')}>资源</button>
              </div>
              {#if detail === 'paths'}
                {@render pathFacts(locations)}
              {:else if detail === 'resources'}
                {#if connected && service?.resources.length}
                  {@render serviceResources(service)}
                {:else if connected}
                  {#each runner.resource_samples ?? [] as sample}
                    <dl class="facts"><div><dt>{sample.role} 工作集</dt><dd>{usable(sample) && sample.working_set_bytes != null ? fmtBytes(sample.working_set_bytes) : '未知或已过期'}</dd></div><div><dt>进程与采样</dt><dd>{sample.pid ?? '未知'} · {new Date(sample.sampled_at_unix_ms).toLocaleTimeString('zh-CN')}</dd></div><div><dt>归因与置信度</dt><dd>{sample.attribution} · {sample.confidence}</dd></div></dl>
                  {:else}
                    <p class="muted">Agent 暂无匹配进程的资源样本。</p>
                  {/each}
                {:else}
                  <p class="muted">Agent 未连接 · 资源已过期。</p>
                {/if}
              {:else}
                <dl class="facts">
                  <div><dt>目标意图</dt><dd>{runner.desired_enabled ? '启用' : '停用'}</dd></div>
                  <div><dt>本机状态</dt><dd>{runnerLabel(runner)}</dd></div>
                  {#if service?.service_state}<div><dt>Windows 服务</dt><dd>{serviceNames[service.service_state]}</dd></div>{/if}
                  <div><dt>接单管理</dt><dd>{runner.managed_admission ? '受管' : '未绑定受管路由'}</dd></div>
                  <div><dt>凭证引用</dt><dd>{runner.credential_ref_key || '未配置'}</dd></div>
                  {#if runner.item_reason_code}<div><dt>Agent 原因</dt><dd>{runner.item_reason_code}</dd></div>{/if}
                  {#if admissionConfigProblem}<div><dt>配置结果</dt><dd>{admissionConfigProblem}</dd></div>{/if}
                </dl>
                <div class="settings divider-top">
                  <label for="admission-credential-key">受管准入凭证名</label>
                  <input id="admission-credential-key" bind:value={credentialKeyDraft} placeholder="runnermesh-example-admission" aria-label="Windows 凭据管理器键名" />
                  <small class="muted">仅填写系统凭据管理器键名，切勿粘贴 PAT 明文</small>
                </div>
                <div class="actions mt-sm">
                  <button disabled={!connected || busy || !credentialKeyDraft.trim() || looksLikeSecretToken(credentialKeyDraft.trim())} onclick={() => runner && request('启用受管准入', '将核验本机证据与远端精确 Runner 身份后写入受管路由。', { action: 'configure-admission', key: runner.local_runner_key, managed_admission: true, credential_key: credentialKeyDraft.trim(), credential_provider: 'windows-credential-manager', prepare: false })}>启用受管准入</button>
                  <button disabled={!connected || busy || !runner.managed_admission} onclick={() => runner && request('关闭受管准入', '仅在确认已撤出 runnermesh-admit 且 Worker 空闲后关闭。', { action: 'configure-admission', key: runner.local_runner_key, managed_admission: false, credential_key: null, credential_provider: null, prepare: false })}>关闭受管准入</button>
                  <button disabled={!connected || busy} onclick={() => runner && run({ action: 'reconcile', key: runner.local_runner_key }, '重新核对状态', 'runners')}>重新核对状态</button>
                  {#if runner.presentation_status === 'STOPPED' && !runner.desired_enabled}<button disabled={!connected || busy} onclick={() => runner && request('移出本机管理', '保留 GitHub 注册和工作目录。', { action: 'forget', key: runner.local_runner_key })}>移出管理</button>{/if}
                </div>
              {/if}
            {:else}
              <p class="muted">选择一个运行器。</p>
            {/if}
          </div>
        </section>
      </div>

    {:else if page === 'onboarding'}
      <header class="heading">
        <div>
          <div
            class="ds-kicker"
            use:scrambleDecode={isEn ? 'Standard-User Zero-UAC Runner Setup' : '免管理员提权的用户会话 Runner 接入引导'}
          >
            {isEn ? 'Standard-User Zero-UAC Runner Setup' : '免管理员提权的用户会话 Runner 接入引导'}
          </div>
          <h1>{isEn ? 'User-Session Runner Onboarding' : '用户会话 Runner 接入向导'}</h1>
        </div>
        <div class="ds-strands-bar" aria-hidden="true">
          <span class="ds-strand-drop"></span>
          <span class="ds-strand-drop tall"></span>
        </div>
      </header>
      {@render runnerSubtabs()}

      <div class="split">
        <section class="card" aria-label={isEn ? 'Clean User-Session Runner Onboarding Guide' : '用户会话 Runner 引导指南'}>
          <header class="card-head">
            <h2>{isEn ? 'Host Preflight & Setup Steps' : '本机环境预检与接入步骤'}</h2>
            <div class="actions">
              {#if onboardingReport}
                <span class="status" data-state={onboardingReport.readiness === 'READY_USER_SESSION' ? 'ENABLED' : 'UNKNOWN'}>
                  {onboardingReport.readiness}
                </span>
              {/if}
              <button class="primary" disabled={!connected || onboardingLoading} onclick={loadOnboardingGuide}>
                {onboardingLoading ? (isEn ? 'Scanning…' : '预检中…') : (isEn ? 'Run Preflight' : '生成预检步骤')}
              </button>
            </div>
          </header>
          <div class="detail">
            {#if onboardingError}<p class="notice" role="alert">{onboardingError}</p>{/if}
            {#if onboardingReport}
              <dl class="facts">
                <div><dt>{isEn ? 'User-Session Runners' : '用户会话 Runner'}</dt><dd>{onboardingReport.managed_user_session_count}</dd></div>
                <div><dt>{isEn ? 'External Windows Services' : '外部服务 Runner'}</dt><dd>{onboardingReport.external_service_count}</dd></div>
                <div><dt>{isEn ? 'Observe-Only' : '仅观察 Runner'}</dt><dd>{onboardingReport.observe_only_runner_count}</dd></div>
                <div><dt>{isEn ? 'Suggested Folder' : '推荐独立目录'}</dt><dd><code>{onboardingReport.suggested_runner_root}</code></dd></div>
              </dl>
              {#each onboardingReport.steps as step (step.step_id)}
                <div class="settings divider-top">
                  <strong>{isEn ? step.title_en : step.title_zh}</strong>
                  <p class="muted">{isEn ? step.description_en : step.description_zh}</p>
                  {#if step.command}<code>{step.command}</code>{/if}
                  {#if isEn ? step.reversible_note_en : step.reversible_note_zh}
                    <small class="muted">{isEn ? step.reversible_note_en : step.reversible_note_zh}</small>
                  {/if}
                </div>
              {/each}
            {:else}
              <p class="muted">{isEn ? 'Click Run Preflight to inspect local readiness without touching existing Windows Services.' : '点击「生成预检步骤」生成免 UAC 用户态 Runner 接入清单（绝不改动既有服务）。'}</p>
            {/if}
          </div>
        </section>

        <section class="card" aria-label={isEn ? 'Reversible Directory Scaffold' : '可回滚目录脚手架'}>
          <header class="card-head">
            <h2>{isEn ? 'Reversible Folder Scaffold' : '可回滚用户态目录脚手架'}</h2>
          </header>
          <div class="detail settings">
            <label for="setup-target-dir">{isEn ? 'Dedicated Runner Folder' : '独立用户态目录路径'}</label>
            <input id="setup-target-dir" bind:value={setupTargetDir} placeholder="C:\runners\user-session" />
            <div class="actions">
              <button disabled={setupBusy || !setupTargetDir.trim()} onclick={() => void runRunnerSetupScaffold(false)}>
                {setupBusy ? (isEn ? 'Checking…' : '检查中…') : (isEn ? 'Dry-Run Check' : '预检目录 (Dry-Run)')}
              </button>
              <button class="primary" disabled={setupBusy || !setupTargetDir.trim()} onclick={() => void runRunnerSetupScaffold(true)}>
                {isEn ? 'Create Scaffold' : '创建目录脚手架'}
              </button>
            </div>
            {#if setupError}<p class="notice" role="alert">{setupError}</p>{/if}
            {#if setupReport}
              <dl class="facts mt-sm">
                <div><dt>{isEn ? 'Mode' : '执行模式'}</dt><dd>{setupReport.mode}</dd></div>
                <div><dt>{isEn ? 'Created' : '已创建项'}</dt><dd>{setupReport.created_items.length ? setupReport.created_items.join(', ') : (isEn ? 'None (Dry-Run)' : '无（仅预检）')}</dd></div>
              </dl>
              {#each setupReport.warnings as w}<p class="muted">⚠ {w}</p>{/each}
              {#each setupReport.next_steps as ns}<small class="muted">• {ns}</small>{/each}
            {/if}
          </div>
        </section>
      </div>

    {:else if page === 'discover'}
      <header class="heading">
        <div>
          <div
            class="ds-kicker"
            use:scrambleDecode={isEn ? 'Host Runner Discovery & Enrollment' : '扫描本机官方 GitHub Actions Runner 并按需接管'}
          >
            {isEn ? 'Host Runner Discovery & Enrollment' : '扫描本机官方 GitHub Actions Runner 并按需接管'}
          </div>
          <h1>{isEn ? 'Discover & Enroll' : '发现与接管'}</h1>
        </div>
        <div class="actions">
          <button disabled={!connected || busy} onclick={() => addDirectory = !addDirectory}>{isEn ? 'Inspect Folder' : '仅检查指定目录'}</button>
          <button class="primary" disabled={!connected || busy} onclick={() => scan()}>扫描本机</button>
        </div>
        <div class="ds-strands-bar" aria-hidden="true">
          <span class="ds-strand-drop"></span>
          <span class="ds-strand-drop tall"></span>
        </div>
      </header>
      {@render runnerSubtabs()}

      {#if addDirectory}
        <form class="summary" onsubmit={(event) => { event.preventDefault(); void scan(directory.trim()) }}>
          <label for="runner-home">本机安装目录</label>
          <input id="runner-home" bind:value={directory} required placeholder="C:\runners\build" />
          <button disabled={!connected || busy} type="submit">检查目录</button>
        </form>
      {/if}
      <div class="summary scan-summary" aria-label="扫描范围和来源">
        <strong>{directoryMode ? '指定目录检查' : '最近一次本机全量扫描'}</strong>
        <span data-full-scan-time>{inventory?.scanned_at_unix_ms ? scanTime(inventory.scanned_at_unix_ms) : '暂无扫描记录'}</span>
        {#if inventory?.scanned_at_unix_ms}
          <div class="scan-source-list">
            {#each scanSources as source (source.id)}
              {@const retryTime = inventory.retried_sources?.[source.id]}
              {@const label = directoryMode && source.id === 'sessions' ? '目录读取' : source.label}
              {@const scan = lastScanStatus(inventory, source)}
              {@const retry = lastRetryStatus(inventory, source)}
              {@const evidence = inventory.retry_results?.[source.id]?.process_evidence}
              {@const scanEvidence = source.id === 'processes' ? inventory.full_scan_process_evidence : undefined}
              {@const lastEvidence = retryTime && retryTime >= (inventory.scanned_at_unix_ms ?? 0) ? evidence : scanEvidence}
              {@const recordedReasons = Object.entries(lastEvidence?.reason_counts ?? {})}
              <div class="scan-source" class:highlighted={highlightedSource === source.id} data-scan-source={source.id} tabindex="-1">
                <div class="scan-source-heading">
                  <strong>{label}</strong>
                  <span data-source-scan-status>
                    {directoryMode ? '检查状态' : '最新全量扫描状态'} · {scan ? scanStatus[scan] : '旧记录未保留'}{scanEvidence?.candidates ? ` · 已核验 ${scanEvidence.verified} / ${scanEvidence.candidates} 项` : ''}
                  </span>
                  {#if !directoryMode && (scan !== 'ok' || inventory[source.field] !== 'ok')}
                    <button disabled={!connected || busy} onclick={() => retrySource(source.id)}>{retryingSource === source.id ? '正在重试…' : '重试' + label}</button>
                  {/if}
                </div>
                {#if source.id === 'processes' && (scan !== 'ok' || inventory[source.field] !== 'ok')}
                  <p data-source-reasons>
                    <strong>待核对原因</strong>
                    {#if processReasons.size}
                      {[...processReasons].map(([reason, count]) => `${observationReasons[reason] ?? reason}（${count} 项）`).join('；')}
                    {:else if recordedReasons.length}
                      {recordedReasons.map(([reason, count]) => `${observationReasons[reason] ?? reason}（${count} 项）`).join('；')}
                    {:else if !candidates.length}
                      暂无候选可核验进程归属。
                    {:else}
                      本次扫描未取得完整的进程归属证据。
                    {/if}
                  </p>
                {/if}
                {#if !directoryMode && (retryTime || source.id === 'processes')}
                  <p data-source-retry role="status">
                    <strong>上次单项重试</strong>
                    {#if retryTime}
                      <time datetime={new Date(retryTime).toISOString()}>{scanTime(retryTime)}</time> · {retry ? scanStatus[retry] : '结果未保留'}
                      {#if evidence} · 已核验 {evidence.verified} / {evidence.candidates} 项{/if}
                    {:else}
                      暂无记录
                    {/if}
                  </p>
                {/if}
              </div>
            {/each}
          </div>
        {/if}
        {#if directoryMode}<button onclick={() => { directoryMode = false; if (hostInventory) setInventory(hostInventory, false) }}>查看本机结果</button>{/if}
      </div>
      {#if inventory?.cache_write_failed}<p class="notice">本次结果可查看，Agent 无法保存到本机缓存。</p>{/if}
      <div class="split">
        <section class="card">
          <header class="card-head" data-scan-results tabindex="-1"><h2>发现结果</h2><small>{candidates.length} 个候选</small></header>
          <div class="rows">
            {#each candidates as entry (entry.candidate.local_discovery_key)}
              {@const key = entry.candidate.local_discovery_key}
              <div class="row" class:chosen={key === candidateKey}>
                <button class="runner-item" aria-pressed={candidateKey === key} onmouseenter={playCuffTick} onclick={() => { candidateKey = key }}>
                  <span class="runner-icon" aria-hidden="true">⌕</span>
                  <span class="row-text">
                    <strong>{entry.locations.runner_name ?? '未核实名称'}</strong>
                    <small title={entry.locations.runner_home}>{entry.locations.runner_home}</small>
                    <small>{backend(entry.candidate.backend_kind)} · {inventoryState(key)}{entry.stale ? ' · 上次发现' : ''}</small>
                  </span>
                </button>
              </div>
            {:else}
              <p class="empty">{inventory?.scanned_at_unix_ms ? '本次扫描未找到候选。' : '暂无历史结果。可立即扫描或等待后台更新。'}</p>
            {/each}
          </div>
        </section>
        <section class="card">
          <header class="card-head"><h2>身份与权限</h2></header>
          <div class="detail">
            {#if candidate && selectedEntry}
              {@const observation = inventoryStatuses[candidate.local_discovery_key]}
              <h3>{candidateLocations?.runner_name ?? '未核实名称'}</h3>
              <dl class="facts">
                <div><dt>上次发现</dt><dd>{scanTime(selectedEntry.last_seen_unix_ms)}</dd></div>
                <div><dt>当前状态</dt><dd>{inventoryState(candidate.local_discovery_key)}{observation?.reason ? ` · ${observationReasons[observation.reason] ?? observation.reason}` : ''}</dd></div>
                {#if observation?.service_state}<div><dt>Runner 进程状态</dt><dd>{lifeNames[observation.lifecycle]}</dd></div>{/if}
                <div><dt>接管条件</dt><dd>{directoryMode ? '请先扫描本机，核对注册冲突' : selectedEntry.stale ? '需重新核对发现证据' : candidate.same_scope_collision ? '有同范围 Runner，需核对冲突' : candidate.enrollment_eligible ? '可检查接管' : candidate.refusal_reason ?? '仅观察'}</dd></div>
              </dl>
              {@render pathFacts(candidateLocations)}
              {#if connected && observation?.resources.length}{@render serviceResources(observation)}{/if}
              <button class="primary" disabled={busy || !connected || directoryMode || selectedEntry.stale || !candidate.enrollment_eligible || candidate.same_scope_collision} onclick={() => candidate && prepareEnroll(candidate)}>检查并接管…</button>
            {:else}
              <p class="muted">选择发现结果以检查。</p>
            {/if}
          </div>
        </section>
      </div>

    {:else if page === 'overview'}
      <Overview
        suspended={windowHidden}
        {snapshot}
        {connected}
        {lastObserved}
        {sampleClock}
        {host}
        {localInsights}
        inventory={hostInventory}
        records={rows}
        services={Object.values(registeredStatuses)}
        mode={isEn ? snapshot?.user_mode : modes.find(([key]) => key === snapshot?.user_mode)?.[1] ?? snapshot?.user_mode}
        health={snapshot ? (isEn ? snapshot.health : format(snapshot.health)) : undefined}
        onRunners={openRunners}
        onScan={openScan}
        onPolicy={() => go('auto-policy')}
        onConnection={() => go('connection')}
        onMesh={() => go('mesh')}
        reasonText={(code) => observationReasons[code] ?? code}
      />

    {:else if page === 'workflow'}
      <WorkflowPanel {snapshot} onPulse={emitOdradekPulse} />

    {:else if page === 'mesh'}
      <header class="heading">
        <div>
          <div
            class="ds-kicker"
            use:scrambleDecode={isEn ? 'Headless Hub Fleet Observation & Coordination' : '只读查看无头 Hub 聚合的节点状态与按需协调（支持无本机 Agent 管理）'}
          >
            {isEn ? 'Headless Hub Fleet Observation & Coordination' : '只读查看无头 Hub 聚合的节点状态与按需协调（支持无本机 Agent 管理）'}
          </div>
          <h1>{isEn ? 'Mesh Observation' : '网格观测'}</h1>
        </div>
        <div class="ds-strands-bar" aria-hidden="true">
          <span class="ds-strand-drop"></span>
          <span class="ds-strand-drop tall"></span>
          <span class="ds-strand-drop short"></span>
        </div>
      </header>
      <MeshPanel {snapshot} {connected} {busy} onRun={run} />

    {:else if page === 'auto-policy'}
      <header class="heading">
        <div>
          <div
            class="ds-kicker"
            use:scrambleDecode={isEn ? 'Enhanced Auto Policy · Battery Guard · Daily Budget' : '配置增强自动策略、空闲/冷却防抖、电池保护与每日算力配额'}
          >
            {isEn ? 'Enhanced Auto Policy · Battery Guard · Daily Budget' : '配置增强自动策略、空闲/冷却防抖、电池保护与每日算力配额'}
          </div>
          <h1>{isEn ? 'Intelligent Auto Policy' : '智能自动策略'}</h1>
        </div>
        <div class="ds-strands-bar" aria-hidden="true">
          <span class="ds-strand-drop"></span>
          <span class="ds-strand-drop tall"></span>
        </div>
      </header>
      {#if snapshot}
        <AutoPolicyPanel {snapshot} records={rows} {connected} {busy} onRun={run} />
      {:else}
        <p class="empty">{isEn ? 'Waiting for local Agent connection…' : '等待本机 Agent 连接…'}</p>
      {/if}

    {:else if page === 'policy'}
      <header class="heading">
        <div>
          <div
            class="ds-kicker"
            use:scrambleDecode={isEn ? 'Workstation Mode · Probes · OS Resource Limits' : '由 Agent 统一管理工作站模式、Zen、探针以及系统原生资源控制'}
          >
            {isEn ? 'Workstation Mode · Probes · OS Resource Limits' : '由 Agent 统一管理工作站模式、Zen、探针以及系统原生资源控制'}
          </div>
          <h1>{isEn ? 'Resource Policy' : '资源策略'}</h1>
        </div>
        <div class="ds-strands-bar" aria-hidden="true">
          <span class="ds-strand-drop"></span>
          <span class="ds-strand-drop tall"></span>
        </div>
      </header>
      {#if snapshot}
        <div class="split">
          <section class="card">
            <header class="card-head"><h2>{isEn ? 'Workstation Mode & Zen' : '工作站策略与 Zen 静默'}</h2></header>
            <div class="detail settings">
              <label>
                {isEn ? 'Operating Mode' : '工作模式'}
                <select value={snapshot.user_mode} disabled={busy || !connected} onchange={(event) => run({ action: 'mode', mode: event.currentTarget.value as UserModeKey }, '设置工作模式', 'accepted')}>
                  {#each modes as [key, label]}<option value={key}>{label}</option>{/each}
                </select>
              </label>
              <label>
                {isEn ? 'Idle Threshold' : '自动空闲阈值'}
                <select value={String(snapshot.auto_idle_threshold_seconds)} disabled={busy || !connected} onchange={(event) => run({ action: 'idle-threshold', seconds: +event.currentTarget.value }, '设置空闲阈值', 'accepted')}>
                  <option value="300">5 分钟</option>
                  <option value="600">10 分钟</option>
                  <option value="900">15 分钟</option>
                </select>
              </label>
              <HoldButton
                label={snapshot.zen === 'enabled' ? (isEn ? 'Hold to Exit Zen Quiet Mode' : '长按解除 Zen 静默模式') : (isEn ? 'Hold to Enable Zen Quiet Mode' : '长按开启 Zen 静默模式')}
                tag={isEn ? 'HOLD' : '长按'}
                disabled={busy || !connected}
                onEngage={() => {
                  if (snapshot) {
                    emitOdradekPulse()
                    void run({ action: 'zen', zen: snapshot.zen === 'enabled' ? 'disabled' : 'enabled' }, '切换 Zen', 'accepted')
                  }
                }}
              />
            </div>
          </section>
          <section class="card">
            <header class="card-head"><h2>{isEn ? 'Auto Sensing Probes' : '自动感知探针'}</h2></header>
            <div class="detail settings">
              {#each snapshot.probes as probe (probe.id)}
                <label class="check">
                  <input type="checkbox" checked={probe.enabled} disabled={busy || !connected} onchange={(event) => run({ action: 'probe', probe_id: probe.id, enabled: event.currentTarget.checked }, `设置探针 ${probe.id}`, 'accepted')} />
                  <code>{probe.id}</code>
                  <small>{probe.runtime_state}</small>
                </label>
              {:else}
                <p class="muted">暂无探针快照。</p>
              {/each}
            </div>
          </section>
        </div>
        <ResourcePolicyPanel {snapshot} records={rows} {connected} {busy} onRun={run} />
      {:else}
        <p class="empty">{isEn ? 'Waiting for local Agent connection…' : '等待本机 Agent 连接…'}</p>
      {/if}

    {:else if page === 'activity'}
      <header class="heading">
        <div>
          <div
            class="ds-kicker"
            use:scrambleDecode={isEn ? 'Session IPC Command History' : '本窗口发往本机 Agent 的操作与响应记录'}
          >
            {isEn ? 'Session IPC Command History' : '本窗口发往本机 Agent 的操作与响应记录'}
          </div>
          <h1>{isEn ? 'Activity Log' : '操作轨迹'}</h1>
        </div>
        <div class="ds-strands-bar" aria-hidden="true">
          <span class="ds-strand-drop"></span>
          <span class="ds-strand-drop short"></span>
        </div>
      </header>
      {@render systemSubtabs()}
      <section class="card">
        {#each history as entry}
          <div class="history"><time>{entry.time}</time><span><strong>{entry.label}</strong><small>{entry.result}</small></span></div>
        {:else}
          <p class="empty">{isEn ? 'No commands dispatched in this session.' : '本窗口暂无指令记录。'}</p>
        {/each}
      </section>

    {:else if page === 'connection'}
      <header class="heading">
        <div>
          <div
            class="ds-kicker"
            use:scrambleDecode={isEn ? 'Local IPC Pipe & Runtime Doctor' : '检查本机命名管道连接与 Agent 运行自检状态'}
          >
            {isEn ? 'Local IPC Pipe & Runtime Doctor' : '检查本机命名管道连接与 Agent 运行自检状态'}
          </div>
          <h1>{isEn ? 'Connection & Diagnostics' : '连接与诊断'}</h1>
        </div>
        <button class="primary" disabled={!connected || busy} onclick={runDoctor}>{isEn ? 'Run Doctor' : '运行诊断'}</button>
        <div class="ds-strands-bar" aria-hidden="true">
          <span class="ds-strand-drop"></span>
          <span class="ds-strand-drop tall"></span>
        </div>
      </header>
      {@render systemSubtabs()}
      <div class="split">
        <section class="card">
          <header class="card-head"><h2>{isEn ? 'Local IPC Pipe' : '本机命名管道连接'}</h2></header>
          <div class="detail">
            <p>{connected ? (isEn ? 'Named Pipe IPC synchronized.' : '本机命名管道已连接') : (isEn ? 'Awaiting local Agent.' : '等待 Agent 连接')}</p>
            {#if snapshot}
              <dl class="facts mt-sm">
                {#each snapshot.links as link}
                  <div><dt><code>{link.kind}</code></dt><dd>{link.state}{link.reason_code ? ` · ${link.reason_code}` : ''}</dd></div>
                {/each}
              </dl>
            {/if}
          </div>
        </section>
        <section class="card">
          <header class="card-head"><h2>{isEn ? 'Runtime Diagnostics (Doctor)' : '运行自检结果'}</h2></header>
          <div class="detail">
            {#if doctor}
              <dl class="facts">
                {#each doctor.checks as check}
                  <div>
                    <dt><code>{check.id}</code></dt>
                    <dd>
                      <span class="status" data-state={check.status === 'PASS' ? 'ONLINE' : 'DEGRADED'}>{check.status}</span>
                      {#if check.reason_code} <code>{check.reason_code}</code>{/if}
                    </dd>
                  </div>
                {/each}
              </dl>
            {:else}
              <p class="muted">{isEn ? 'Click Run Doctor to verify host & runtime invariants.' : '点击「运行诊断」核验本机运行时与安全不变量。'}</p>
            {/if}
          </div>
        </section>
      </div>

    {:else}
      <header class="heading">
        <div>
          <div
            class="ds-kicker"
            use:scrambleDecode={isEn ? 'Theme · Language · Guided Transactional Updates' : '通过本机 Agent 更新界面主题、语言与受控版本检查偏好'}
          >
            {isEn ? 'Theme · Language · Guided Transactional Updates' : '通过本机 Agent 更新界面主题、语言与受控版本检查偏好'}
          </div>
          <h1>{isEn ? 'Settings & Appearance' : '设置与外观'}</h1>
        </div>
        <div class="ds-strands-bar" aria-hidden="true">
          <span class="ds-strand-drop"></span>
          <span class="ds-strand-drop tall"></span>
        </div>
      </header>
      {@render systemSubtabs()}
      {#if snapshot}
        <div class="split">
          <section class="card">
            <header class="card-head"><h2>{isEn ? 'Appearance & Language' : '外观与语言'}</h2></header>
            <div class="detail settings">
              <label>
                {isEn ? 'Theme' : '界面主题'}
                <select value={snapshot.ui_preferences.theme} disabled={!connected || busy} onchange={(event) => changePreference('theme', event.currentTarget.value as UiPreferences['theme'])}>
                  <option value="system">{isEn ? 'System' : '跟随系统'}</option>
                  <option value="dark">{isEn ? 'Dark' : '深色'}</option>
                  <option value="light">{isEn ? 'Light' : '明亮'}</option>
                </select>
              </label>
              <label>
                {isEn ? 'Interface Language' : '界面语言'}
                <select value={snapshot.ui_preferences.language} disabled={!connected || busy} onchange={(event) => changePreference('language', event.currentTarget.value as UiPreferences['language'])}>
                  <option value="system">{isEn ? 'System' : '跟随系统'}</option>
                  <option value="zh-CN">简体中文 (zh-CN)</option>
                  <option value="en-US">English (en-US)</option>
                </select>
              </label>
              <label class="check">
                <input type="checkbox" checked={snapshot.ui_preferences.menu_hints_enabled} disabled={!connected || busy} onchange={(event) => changePreference('menu_hints_enabled', event.currentTarget.checked)} />
                {isEn ? 'Tray menu hints' : '托盘菜单提示'}
              </label>
            </div>
          </section>

          <section class="card">
            <header class="card-head"><h2>{isEn ? 'Guided Transactional Updates' : '受控版本核验与事务升级'}</h2></header>
            <div class="detail settings">
              <label class="check">
                <input type="checkbox" checked={snapshot.start_on_login_preference} disabled={!connected || busy} onchange={(event) => run({ action: 'start-on-login', enabled: event.currentTarget.checked }, '登录启动偏好', 'accepted')} />
                {isEn ? 'Remember start-on-login preference' : '记住登录启动偏好'}
              </label>
              <label class="check">
                <input type="checkbox" checked={snapshot.update_checks_enabled} disabled={!connected || busy} onchange={(event) => run({ action: 'update-checks', enabled: event.currentTarget.checked }, '更新检查偏好', 'accepted')} />
                {isEn ? 'Allow manual release-channel metadata check (never auto-overwrites)' : '允许主动核对发布通道 SHA-256（绝不静默覆盖）'}
              </label>
              <label>
                {isEn ? 'Custom Channel HTTPS URL (optional)' : '自定义通道 HTTPS 地址（可选）'}
                <input type="url" placeholder="https://api.github.com/repos/jerry-devlab/runnermesh/releases/latest" bind:value={updateChannelUrl} disabled={updateCheckBusy} />
              </label>
              <div class="actions">
                <button class="primary" disabled={updateCheckBusy} onclick={async () => {
                  emitOdradekPulse()
                  updateCheckBusy = true
                  updateCheckError = ''
                  try {
                    updateCheckResult = await checkForUpdates(updateChannelUrl.trim() || null, false)
                  } catch (err) {
                    updateCheckError = explain(err)
                  } finally {
                    updateCheckBusy = false
                  }
                }}>{updateCheckBusy ? (isEn ? 'Checking…' : '核验中…') : (isEn ? 'Check Release Channel' : '检查版本更新')}</button>
              </div>
              {#if updateCheckError}<p class="notice" role="alert">{updateCheckError}</p>{/if}
              {#if updateCheckResult}
                <dl class="facts mt-sm">
                  <div><dt>{isEn ? 'Status' : '状态'}</dt><dd><strong>{updateCheckResult.status}</strong> <code>({updateCheckResult.reason_code})</code></dd></div>
                  <div><dt>{isEn ? 'Current' : '当前构建'}</dt><dd><code>{updateCheckResult.current_version}</code> ({updateCheckResult.current_target})</dd></div>
                  {#if updateCheckResult.latest_version}<div><dt>{isEn ? 'Published' : '通道最新'}</dt><dd><code>{updateCheckResult.latest_version}</code></dd></div>{/if}
                  {#if updateCheckResult.artifact_sha256}<div><dt>SHA-256</dt><dd><code>{updateCheckResult.artifact_sha256}</code>{updateCheckResult.provenance_verified ? (isEn ? ' (provenance verified)' : '（provenance 已校验）') : ''}</dd></div>{/if}
                  {#if updateCheckResult.guided_upgrade_command}<div><dt>{isEn ? 'Guided Command' : '事务升级命令'}</dt><dd><code>{updateCheckResult.guided_upgrade_command}</code></dd></div>{/if}
                  {#if updateCheckResult.release_notes_url}<div><dt>{isEn ? 'Release Notes' : '发布说明'}</dt><dd><code>{updateCheckResult.release_notes_url}</code></dd></div>{/if}
                </dl>
              {/if}
            </div>
          </section>
        </div>
      {/if}
    {/if}

    {#if !connected && connectionProblem}
      <p class="notice" role="alert">{connectionProblem}</p>
    {:else if problem}
      <p class="notice" role="alert">{problem}</p>
    {:else if feed}
      <p class="notice" role="status">{feed}</p>
    {/if}
  </main>
</div>

<dialog bind:this={dialogs} aria-labelledby="confirm-heading">
  {#if pending}
    <div class="ds-kicker">{isEn ? 'Confirm Action' : '确认操作'}</div>
    <h2 id="confirm-heading">{pending.title}</h2>
    <p>{pending.explanation}</p>
    <div class="actions">
      <button onclick={() => dialogs.close()}>取消</button>
      <button class="primary" onclick={() => { if (pending) { const command = pending; dialogs.close(); emitOdradekPulse(); void run(command.action, command.title, 'runners') } }}>确认</button>
    </div>
  {/if}
</dialog>
