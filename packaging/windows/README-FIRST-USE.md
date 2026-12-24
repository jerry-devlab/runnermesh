# RunnerMesh Desktop `0.6.0-rc.2` (Windows x64 Preview) — First Use Guide / 首次使用指南

## English

### Included files

- `runnermesh-0.6.0-rc.2-windows-x64.zip` — Verified paired runtime archive (`runnermesh.exe`, `runnermesh-agent.exe`, `runnermesh-agent.manifest`, `runnermesh-desktop.exe`, `PACKAGE-MANIFEST.json`, `SHA256SUMS`).
- `runnermesh-package.exe` — Same-build immutable operator helper (performs verified install, safe activation/rollback, desktop-tray ownership, current-user startup, and owned uninstall).
- `SHA256SUMS` — Exact SHA-256 digests for `runnermesh-package.exe` and `runnermesh-0.6.0-rc.2-windows-x64.zip`.
- `runnermesh-0.6.0-rc.2-windows-x64.provenance.json` — Release identity (`version`, exact 40-character `commit`, `channel`, `target`) and archive/helper hashes.
- `Install.cmd` — Thin standard-user install/upgrade wrapper.
- `Uninstall.cmd` — Thin standard-user graceful drain and uninstall wrapper.
- `Launch-Desktop.cmd` — Thin launcher for the installed stable `%LOCALAPPDATA%\RunnerMesh\bin\runnermesh-desktop.exe`.

### Prerequisites

- Windows 10 or Windows 11 (x64), ordinary standard-user session (no administrator elevation required).
- **Microsoft Edge WebView2 Runtime** (Evergreen). RunnerMesh Desktop uses the system WebView2 Runtime and does not bundle an offline WebView2 installer. If `Install.cmd` reports WebView2 is missing, install it from Microsoft's official page: <https://developer.microsoft.com/en-us/microsoft-edge/webview2/>.
- One or more already-configured official GitHub Actions Runners (RunnerMesh does not register new GitHub Runners or reimplement the Actions protocol).

### Unsigned preview & SmartScreen notice

The preview binaries in `0.6.0-rc.2` are **not code-signed**. Windows Defender SmartScreen may display an unrecognized-publisher warning before execution. Always verify `SHA256SUMS` and `runnermesh-0.6.0-rc.2-windows-x64.provenance.json` against the official GitHub Release before running any binary.

### Install or upgrade from `v0.2.0-rc.2`

1. Extract this distribution ZIP into an ordinary local folder.
2. Run `Install.cmd` as a standard user (no elevation).
   - Default install root: `%LOCALAPPDATA%\RunnerMesh` (or pass an explicit absolute path: `Install.cmd "<install-root>"`).
   - Pass `--no-autostart` to skip current-user Startup registration.
   - `Install.cmd` verifies `SHA256SUMS`, checks WebView2 Runtime availability, installs `0.6.0-rc.2` into `versions\0.6.0-rc.2`, safely activates it (deferring automatically if an active Runner job is running — never force-killing Workers), enables owned `state\agent\desktop-tray.enabled`, and configures current-user Startup for stable `bin\runnermesh-agent.exe` and `bin\runnermesh-desktop.exe --start-in-tray`.
   - When upgrading from `v0.2.0-rc.2`, your previous `versions\0.2.0-rc.2` slot, config, registry, and cache are preserved.
3. Start the installed Agent (`"%LOCALAPPDATA%\RunnerMesh\bin\runnermesh-agent.exe"`) and run `Launch-Desktop.cmd`.

### Safe activation, rollback, and recovery

- Activate or switch to an already-installed verified slot (upgrade or rollback):

  ```cmd
  runnermesh-package.exe activate "%LOCALAPPDATA%\RunnerMesh" 0.2.0-rc.2
  ```

  Rolling back to a legacy `0.2.0-rc.2` slot removes **only** the owned `bin\runnermesh-desktop.exe`, owned `state\agent\desktop-tray.enabled`, and owned `RunnerMeshDesktop.vbs` startup entry so the Agent safely falls back to its built-in tray. Unrelated files are preserved.

- Recover an interrupted update transaction:

  ```cmd
  runnermesh-package.exe reconcile "%LOCALAPPDATA%\RunnerMesh"
  ```

- Toggle external Desktop tray mode manually (restart Agent gracefully afterwards):

  ```cmd
  runnermesh-package.exe desktop-tray disable "%LOCALAPPDATA%\RunnerMesh"
  runnermesh-package.exe desktop-tray enable "%LOCALAPPDATA%\RunnerMesh"
  ```

### Uninstall

Close RunnerMesh Desktop from its tray menu, then run `Uninstall.cmd` (or `Uninstall.cmd "<install-root>"`). It requests a graceful Agent drain/exit (never force-killing Workers), removes only owned Startup entries, `desktop-tray.enabled`, and ledger-owned runtime slots, and preserves unrelated user files.

### Known preview scope & qualification status

- **Implemented & CI / isolated-verified (`0.6.0-rc.2`)**: Paired Agent + Desktop + CLI package, single-tray ownership, isolated mixed-identity Runner observation, honest multi-runner drain, Windows UTF-16LE credential compatibility, isolated upgrade/rollback, `v0.2-B` Windows native resource control (Job Object CPU hard cap, process priority, EcoQoS where supported, working-set memory monitoring & soft budget feedback with explicit `OBSERVE_ONLY` degradation for external Windows Service runners and zero hard-memory OOM kills), `v0.3` Intelligent Local Policy (opt-in Enhanced Auto preserving legacy Auto Lite by default, read-only workstation signals, exact non-Steam app rules, AC/battery & session-lock/resume freshness boundaries, hysteresis/cooldown, Desktop Auto Policy & dry-run simulator page, non-blocking revision-aware GitHub admission sync), `v0.4-A`/`v0.4-B` opt-in Headless Mesh Observation & Bounded Remote Management (scoped opaque runner keys, opt-in non-blocking outbound Agent publisher & command poller defaulting to disabled, viewer/manager Desktop Mesh controls & `runnermesh mesh` CLI; paired standalone Linux x64 headless Hub packaged separately), and `v0.5` opt-in Dynamic Capacity Coordination (bounded supply-side `CoordinationHint` soft leases, deterministic Hub coordinator, SQLite `v2 -> v3` migration, CLI & Desktop coordination controls preserving local sovereignty).
- **Not yet live-verified (`0.6.0-rc.2`)**: Live workstation activation of `0.6.0-rc.2`, live `0.6.0-rc.2` Linux Hub upgrade, and live multi-device capacity coordination remain **UNPROVEN** pending separate Owner authorization; historical `0.2.0-rc.7` live Gaming kernel readback and active-disable restoration remain `UNPROVEN`.
- **Deferred / Planned**: Demand-aware warm-target elasticity, quiet hours, Hub `/metrics`, opt-in guided updates, and Linux ARM64 cross-builds are planned for `v0.7`; no MSI/NSIS installer, no offline WebView2 bundling, no Web Console, and no cross-controller Runner handoff (D1 deferred).

---


### Managed admission (preview)

- CLI: `runnermesh runners configure-admission <key> --managed-admission on|off [--credential-key <opaque-key>]`
- Desktop: Runner detail card can attach/detach managed admission using an opaque Windows Credential Manager key name only (never paste a PAT).
- Ordinary `runners enroll` / Desktop Enroll never auto-authorizes live admission.

## 中文

### 包含文件

- `runnermesh-0.6.0-rc.2-windows-x64.zip` — 已校验的配对运行时压缩包（包含 `runnermesh.exe`、`runnermesh-agent.exe`、`runnermesh-agent.manifest`、`runnermesh-desktop.exe`、`PACKAGE-MANIFEST.json`、`SHA256SUMS`）。
- `runnermesh-package.exe` — 同一次构建生成的不可变操作辅助工具（负责校验安装、安全激活/回滚、托盘标记管理、当前用户开机启动与受控卸载）。
- `SHA256SUMS` — `runnermesh-package.exe` 与 `runnermesh-0.6.0-rc.2-windows-x64.zip` 的精确 SHA-256 校验值。
- `runnermesh-0.6.0-rc.2-windows-x64.provenance.json` — 构建来源元数据（版本、40 位完整提交哈希、通道、目标平台与校验值）。
- `Install.cmd` — 标准用户安装/升级薄脚本。
- `Uninstall.cmd` — 标准用户平滑排空并卸载的薄脚本。
- `Launch-Desktop.cmd` — 启动已安装的稳定入口 `%LOCALAPPDATA%\RunnerMesh\bin\runnermesh-desktop.exe`。

### 运行前提

- Windows 10 或 Windows 11 (x64)，普通标准用户会话即可（无需管理员提权 / UAC）。
- **Microsoft Edge WebView2 Runtime**（Evergreen）。桌面端依赖系统已安装的 WebView2 Runtime，不内置离线安装包。如果 `Install.cmd` 提示缺少 WebView2，请从微软官方页面安装：<https://developer.microsoft.com/en-us/microsoft-edge/webview2/>。
- 至少一个已完成官方注册配置的 GitHub Actions Runner（RunnerMesh 不会替代官方注册或重写 Actions 协议）。

### 未签名预览版与 SmartScreen 说明

`0.6.0-rc.2` 预览版二进制文件**尚未进行代码签名**，Windows Defender SmartScreen 可能会弹出未知发布者提示。请务必在运行前对照官方 GitHub Release 核对 `SHA256SUMS` 与 `runnermesh-0.6.0-rc.2-windows-x64.provenance.json`。

### 安装或从 `v0.2.0-rc.2` 升级

1. 将本分发压缩包解压到普通本地目录。
2. 以普通用户身份运行 `Install.cmd`（无需管理员权限）：
   - 默认安装目录为 `%LOCALAPPDATA%\RunnerMesh`（也可传入绝对路径：`Install.cmd "<install-root>"`）。
   - 如需跳过开机自启，可附带 `--no-autostart`。
   - 脚本会先校验 `SHA256SUMS` 并检测 WebView2 Runtime，随后委托 `runnermesh-package.exe` 安装 `versions\0.6.0-rc.2`、安全激活（若存在运行中的 Runner 任务会自动延期，绝不强杀 Worker）、写入 `state\agent\desktop-tray.enabled`，并配置当前用户开机启动稳定入口 `bin\runnermesh-agent.exe` 与 `bin\runnermesh-desktop.exe --start-in-tray`。
   - 从 `v0.2.0-rc.2` 升级时，原有的 `versions\0.2.0-rc.2` 槽位、配置、注册表和缓存都会完整保留。
3. 启动已安装的 Agent（`"%LOCALAPPDATA%\RunnerMesh\bin\runnermesh-agent.exe"`），并运行 `Launch-Desktop.cmd`。

### 安全激活、回滚与中断恢复

- 切换或回滚到已安装的已校验槽位（例如回滚到 `0.2.0-rc.2`）：

  ```cmd
  runnermesh-package.exe activate "%LOCALAPPDATA%\RunnerMesh" 0.2.0-rc.2
  ```

  回滚至旧版 `0.2.0-rc.2` 槽位时，仅会移除受控的 `bin\runnermesh-desktop.exe`、`state\agent\desktop-tray.enabled` 与 `RunnerMeshDesktop.vbs` 启动项，使 Agent 安全回退至内置托盘，绝不删除无关文件。

- 中断事务恢复：

  ```cmd
  runnermesh-package.exe reconcile "%LOCALAPPDATA%\RunnerMesh"
  ```

- 手动切换外部桌面托盘模式（切换后请平滑重启 Agent）：

  ```cmd
  runnermesh-package.exe desktop-tray disable "%LOCALAPPDATA%\RunnerMesh"
  runnermesh-package.exe desktop-tray enable "%LOCALAPPDATA%\RunnerMesh"
  ```

### 卸载

请先在托盘菜单中退出 RunnerMesh Desktop，然后运行 `Uninstall.cmd`（或 `Uninstall.cmd "<install-root>"`）。脚本会请求 Agent 平滑排空退出（绝不强杀 Worker），仅移除受控开机启动项、`desktop-tray.enabled` 和台账记录的运行时文件，并保留无关用户文件。

### 预览版范围边界与验证状态

- **已实现并经 CI / 隔离实测验证（`0.6.0-rc.2`）**：配对 Agent + Desktop + CLI 安装包、单托盘接管、混合身份单 Runner 隔离观测、诚实多 Runner 排空、Windows UTF-16LE 凭据兼容、隔离升级/回滚、`v0.2-B` Windows 原生资源控制（Job Object CPU 硬限额、进程优先级、EcoQoS 效率模式、内存工作集监测与软预算提醒；外部 Windows Service Runner 显式降级为仅监测，常规 Runner 禁用硬内存 OOM 限额）、`v0.3` 智能本机策略（默认保持 Auto Lite 且可主动开启的 Enhanced Auto、只读工作站信号、精确非 Steam 应用规则、AC/电池与锁屏/唤醒新鲜度边界、防抖/冷却、Desktop 自动策略与本地 Dry-Run 模拟页、非阻塞带版本号 GitHub 准入同步）、`v0.4-A`/`v0.4-B` 可选纯服务端集中观测与有界远程管理（作用域不透明 Runner 键、默认关闭的非阻塞出站 Agent 发布/指令轮询、只读/管理角色分离的 Desktop Mesh 视图与 `runnermesh mesh` CLI；配套独立 Linux x64 纯服务端 Hub 另行打包），以及 `v0.5` 可选多设备动态容量协同（有界供给侧 `CoordinationHint` 软租约、确定性 Hub 协调引擎、SQLite `v2 -> v3` 迁移、CLI 与 Desktop 协同控制并严守本地策略主权）。
- **尚未完成实机闭环（`0.6.0-rc.2`）**：`0.6.0-rc.2` 真实工作站激活、Linux Hub 实机升级与多设备真实协同仍为 **UNPROVEN**，需待独立 Owner 授权；历史 `0.2.0-rc.7` 的实机 Gaming 内核回读与活跃任务关闭恢复仍为 `UNPROVEN`。
- **延期 / 计划中**：队列需求弹性、静默时段、Hub `/metrics`、受控版本更新检查与 Linux ARM64 跨架构产物计划于 `v0.7` 交付；暂不包含 MSI/NSIS 安装包、离线 WebView2 捆绑、Web 控制台与跨控制器交接（D1 延后）。

### 受管准入（预览）

- CLI：`runnermesh runners configure-admission <key> --managed-admission on|off [--credential-key <opaque-key>]`
- Desktop：在 Runner 详情中仅填写 Windows 凭据管理器键名以启用/关闭受管准入（切勿粘贴 PAT）。
- 普通 `runners enroll` / Desktop 接管不会自动授权线上准入。
