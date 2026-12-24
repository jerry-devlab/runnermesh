# RunnerMesh Desktop `1.0.0-rc.1` (Windows x64 Preview) — First Use Guide / 首次使用指南

## English

### Included files

- `runnermesh-1.0.0-rc.1-windows-x64.zip` — Verified paired runtime archive (`runnermesh.exe`, `runnermesh-agent.exe`, `runnermesh-agent.manifest`, `runnermesh-desktop.exe`, `PACKAGE-MANIFEST.json`, `SHA256SUMS`).
- `runnermesh-package.exe` — Same-build immutable operator helper (performs verified install, safe activation/rollback, desktop-tray ownership, current-user startup, and owned uninstall).
- `SHA256SUMS` — Exact SHA-256 digests for `runnermesh-package.exe` and `runnermesh-1.0.0-rc.1-windows-x64.zip`.
- `runnermesh-1.0.0-rc.1-windows-x64.provenance.json` — Release identity (`version`, exact 40-character `commit`, `channel`, `target`) and archive/helper hashes.
- `Install.cmd` — Thin standard-user install/upgrade wrapper.
- `Uninstall.cmd` — Thin standard-user graceful drain and uninstall wrapper.
- `Launch-Desktop.cmd` — Thin launcher for the installed stable `%LOCALAPPDATA%\RunnerMesh\bin\runnermesh-desktop.exe`.

### Prerequisites

- Windows 10 or Windows 11 (x64), ordinary standard-user session (no administrator elevation required).
- **Microsoft Edge WebView2 Runtime** (Evergreen). RunnerMesh Desktop uses the system WebView2 Runtime and does not bundle an offline WebView2 installer. If `Install.cmd` reports WebView2 is missing, install it from Microsoft's official page: <https://developer.microsoft.com/en-us/microsoft-edge/webview2/>.
- One or more already-configured official GitHub Actions Runners (RunnerMesh does not register new GitHub Runners or reimplement the Actions protocol).

### Unsigned preview & SmartScreen notice

The preview binaries in `1.0.0-rc.1` are **not code-signed**. Windows Defender SmartScreen may display an unrecognized-publisher warning before execution. Always verify `SHA256SUMS` and `runnermesh-1.0.0-rc.1-windows-x64.provenance.json` against the official GitHub Release before running any binary.

### Install or upgrade from `v0.2.0-rc.2`

1. Extract this distribution ZIP into an ordinary local folder.
2. Run `Install.cmd` as a standard user (no elevation).
   - Default install root: `%LOCALAPPDATA%\RunnerMesh` (or pass an explicit absolute path: `Install.cmd "<install-root>"`).
   - Pass `--no-autostart` to skip current-user Startup registration.
   - `Install.cmd` verifies `SHA256SUMS`, checks WebView2 Runtime availability, installs `1.0.0-rc.1` into `versions\1.0.0-rc.1`, safely activates it (deferring automatically if an active Runner job is running — never force-killing Workers), enables owned `state\agent\desktop-tray.enabled`, and configures current-user Startup for stable `bin\runnermesh-agent.exe` and `bin\runnermesh-desktop.exe --start-in-tray`.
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

- **Implemented & CI / isolated-verified (`1.0.0-rc.1`)**: Full v1.0 workstation + cloud CI Mesh feature set including paired Agent + Desktop + CLI, single-tray ownership, Windows native resource control (Job Object CPU hard cap, priority, EcoQoS, memory monitoring without OOM kills), Enhanced Auto + P1 attribution-aware pressure + read-only GPU telemetry + Quiet Hours, Windows ↔ WSL2 offline read-only `host-activity-hint.json` bridge, opt-in Headless Mesh observation / bounded remote management / dynamic capacity coordination / demand elasticity / authenticated redacted `/metrics`, opt-in read-only release-channel update checker, actionable `doctor` remediation hints, and frozen v1 LTS contracts & migration matrices (see `docs/v1.0-contracts.md`, `docs/v1.0-operator-guide.md`, and `docs/v1.0-benchmarks.md`).
- **Not yet live-verified (`1.0.0-rc.1`)**: Live workstation activation of `1.0.0-rc.1`, live `1.0.0-rc.1` Linux Hub/Node (x64/ARM64) upgrades, live Windows ↔ WSL2 bridge, and live heterogeneous multi-device coordination remain **UNPROVEN** pending Owner Gate authorization.
- **Deferred beyond `v1.0`**: Cross-controller Runner handoff (D1), Headscale/Tailscale overlay automation, untrusted public-fork ephemeral VM/container execution, macOS Node, MSI/NSIS/MSIX code-signed installers, offline WebView2 bundling, Web Console, and non-GitHub CI backends.

---


### Managed admission (preview)

- CLI: `runnermesh runners configure-admission <key> --managed-admission on|off [--credential-key <opaque-key>]`
- Desktop: Runner detail card can attach/detach managed admission using an opaque Windows Credential Manager key name only (never paste a PAT).
- Ordinary `runners enroll` / Desktop Enroll never auto-authorizes live admission.

## 中文

### 包含文件

- `runnermesh-1.0.0-rc.1-windows-x64.zip` — 已校验的配对运行时压缩包（包含 `runnermesh.exe`、`runnermesh-agent.exe`、`runnermesh-agent.manifest`、`runnermesh-desktop.exe`、`PACKAGE-MANIFEST.json`、`SHA256SUMS`）。
- `runnermesh-package.exe` — 同一次构建生成的不可变操作辅助工具（负责校验安装、安全激活/回滚、托盘标记管理、当前用户开机启动与受控卸载）。
- `SHA256SUMS` — `runnermesh-package.exe` 与 `runnermesh-1.0.0-rc.1-windows-x64.zip` 的精确 SHA-256 校验值。
- `runnermesh-1.0.0-rc.1-windows-x64.provenance.json` — 构建来源元数据（版本、40 位完整提交哈希、通道、目标平台与校验值）。
- `Install.cmd` — 标准用户安装/升级薄脚本。
- `Uninstall.cmd` — 标准用户平滑排空并卸载的薄脚本。
- `Launch-Desktop.cmd` — 启动已安装的稳定入口 `%LOCALAPPDATA%\RunnerMesh\bin\runnermesh-desktop.exe`。

### 运行前提

- Windows 10 或 Windows 11 (x64)，普通标准用户会话即可（无需管理员提权 / UAC）。
- **Microsoft Edge WebView2 Runtime**（Evergreen）。桌面端依赖系统已安装的 WebView2 Runtime，不内置离线安装包。如果 `Install.cmd` 提示缺少 WebView2，请从微软官方页面安装：<https://developer.microsoft.com/en-us/microsoft-edge/webview2/>。
- 至少一个已完成官方注册配置的 GitHub Actions Runner（RunnerMesh 不会替代官方注册或重写 Actions 协议）。

### 未签名预览版与 SmartScreen 说明

`1.0.0-rc.1` 预览版二进制文件**尚未进行代码签名**，Windows Defender SmartScreen 可能会弹出未知发布者提示。请务必在运行前对照官方 GitHub Release 核对 `SHA256SUMS` 与 `runnermesh-1.0.0-rc.1-windows-x64.provenance.json`。

### 安装或从 `v0.2.0-rc.2` 升级

1. 将本分发压缩包解压到普通本地目录。
2. 以普通用户身份运行 `Install.cmd`（无需管理员权限）：
   - 默认安装目录为 `%LOCALAPPDATA%\RunnerMesh`（也可传入绝对路径：`Install.cmd "<install-root>"`）。
   - 如需跳过开机自启，可附带 `--no-autostart`。
   - 脚本会先校验 `SHA256SUMS` 并检测 WebView2 Runtime，随后委托 `runnermesh-package.exe` 安装 `versions\1.0.0-rc.1`、安全激活（若存在运行中的 Runner 任务会自动延期，绝不强杀 Worker）、写入 `state\agent\desktop-tray.enabled`，并配置当前用户开机启动稳定入口 `bin\runnermesh-agent.exe` 与 `bin\runnermesh-desktop.exe --start-in-tray`。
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

- **已实现并经 CI / 隔离实测验证（`1.0.0-rc.1`）**：完整 v1.0 工作站 + 云端 CI 网格能力，包括配对 Agent + Desktop + CLI、单托盘接管、Windows 原生资源控制（Job Object CPU 硬限额、优先级、EcoQoS、内存工作集监测且禁用硬内存 OOM 强杀）、Enhanced Auto 与 P1 归因感知压力 / 只读 GPU 观测 / 静默时段、Windows ↔ WSL2 离线只读 `host-activity-hint.json` 桥接、可选纯服务端 Mesh 观测 / 有界远程管理 / 动态容量协同 / 需求弹性 / 受认证脱敏 `/metrics`、只读更新检查与引导升级、可行动 `doctor` 修复建议以及冻结 v1 LTS 契约与迁移矩阵（详见 `docs/v1.0-contracts.md`、`docs/v1.0-operator-guide.md` 与 `docs/v1.0-benchmarks.md`）。
- **尚未完成实机闭环（`1.0.0-rc.1`）**：`1.0.0-rc.1` 真实工作站激活、Linux Hub/Node（x64/ARM64）实机升级、WSL2 实机桥接与异构多设备协同仍为 **UNPROVEN**，需待 Owner 门禁授权。
- **延后至 `v1.0` 之后**：跨控制器 Runner 交接（D1）、Headscale/Tailscale 覆盖网自动化、不可信公开 Fork 临时 VM/容器沙箱、macOS 节点、MSI/NSIS/MSIX 代码签名安装包、离线 WebView2 捆绑、Web 控制台与非 GitHub CI 后端。

### 受管准入（预览）

- CLI：`runnermesh runners configure-admission <key> --managed-admission on|off [--credential-key <opaque-key>]`
- Desktop：在 Runner 详情中仅填写 Windows 凭据管理器键名以启用/关闭受管准入（切勿粘贴 PAT）。
- 普通 `runners enroll` / Desktop 接管不会自动授权线上准入。
