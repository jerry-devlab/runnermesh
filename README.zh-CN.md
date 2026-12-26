# RunnerMesh

**把 Windows 工作站的空闲算力交给 GitHub Actions，同时让正在使用电脑的人始终掌握控制权。**

[English](README.md) · 简体中文

[正式版下载 (`v1.0.0`)](https://github.com/jerry-devlab/runnermesh/releases/tag/v1.0.0) · [快速开始](#快速开始) · [v1.0 运维手册](docs/v1.0-operator-guide.md) · [v1.0 稳定契约](docs/v1.0-contracts.md) · [v1.0 基准报告](docs/v1.0-benchmarks.md) · [变更日志](CHANGELOG.md) · [产品路线图](docs/roadmap.md) · [执行台账](goals/RM-V0_1-EXECUTION-STATUS.md) · [MIT 许可证](LICENSE)

RunnerMesh 管理 Windows 工作站上官方 GitHub Actions 自托管 Runner 何时可以接收任务。本地 Windows Agent 是唯一策略与准入权威；桌面端（Desktop）、系统托盘和 CLI 通过本地命名管道读取 `AgentSnapshot` 并发送类型化命令。GitHub Actions 继续负责任务调度、日志和产物存储。

## 当前状态（已整合至单一 `main` 主线）

RunnerMesh 已结束历史双轨开发，将 Local Runner Manager（LRM）产品线整合至 `main` 作为后续唯一产品主线。独立的 `v0.1` 发行路线已退役，同时完整保留 v0.1 安全契约（`runnermesh-admit`、两阶段撤回、不强杀活跃 Worker、不可变版本槽安装）及历史 H1 实机准入证据。

| 能力 / 版本 | 状态 | 说明 |
| --- | --- | --- |
| Agent 核心、CLI、命名管道 IPC、活动探针与保守 Auto Lite | **已实现并经 CI 测试** | 完整保留的 v0.1 基础契约及 H1 实机准入验证证据 |
| Local Runner Manager（LRM）多 Runner 发现、注册表、单实例隔离观测与受管准入（rc.5 基础，`main` 当前 rc.7） | **已实现并经 CI 测试** | 包含混合身份隔离观测、诚实多 Runner 排空与 Windows UTF-16LE 凭据兼容；Owner 回执确认 rc.7 有界实机纳管、准入路由、撤回、任务自然完成；观测不完整时全局排空仍 fail-closed |
| 配对 Windows Desktop（Svelte + Tauri）与单托盘打包体系（`main` 当前 `0.4.0-rc.4`，`0.4.0-rc.3` 已完成单工作站实机激活） | **已实现并经 CI 测试** | 提供 `runnermesh-package.exe` 与 `Install.cmd` / `Uninstall.cmd` / `Launch-Desktop.cmd`；已完成隔离升级/回滚验证；Owner 回执确认单工作站实机激活、自启、单托盘/IPC 与 Hub 入网通过；`0.4.0-rc.4` 补强 IPC 瞬态重试、显式 `--allow-observe-only-external-services` 安全升级路径与只读宿主 CPU/内存观测 |
| 公开 GitHub 预发布版（`v0.2.0-rc.2`） | **已公开发布预发布版** | 历史 LRM 预发布版（不含桌面端）；源码层面已被 `main` 上的 `0.4.0-rc.4` 替代 |
| 跨控制器 Runner 交接（D1） | **已延期** | 保留在分支 `feat/lrm-d1-runner-handoff` 供后续重新评估，不包含在 `0.2.0-rc.5`–`0.4.0-rc.4` 中 |
| Windows 原生资源控制（v0.2-B：Job Objects、CPU 限额、优先级、EcoQoS、内存监测 — `0.2.0-rc.7` 收口加固，`0.3.0-rc.1` 新增 `Battery` 档位） | **已实现并经隔离实测验证** | 已完成 CPU 硬限额实测、模式切换、限额解除恢复、默认仅观察与关闭后不持续写入、子进程失败诚实降级、子进程继承、嵌套 Job、PID 复用拒绝、Agent 重启存活与桌面端资源策略页面；Owner 回执确认实机 Work 50% Job 回读、准入撤回与任务自然完成；Gaming 活跃任务内核回读及活跃任务关闭恢复**尚未捕获实机证据** |
| 智能本机策略（v0.3 — `0.3.0-rc.1` 已合并至 `main`） | **已实现并经 CI / 隔离测试** | 默认保持经典 Auto Lite、可主动开启的 Enhanced Auto；隐私安全只读观测（闲置、同用户前台基名、Steam `RunningAppID`、精确非 Steam 应用规则、AC/电池、锁屏与睡眠唤醒新鲜度）、确定性防抖与游戏退出冷却、Desktop 自动策略与本地 Dry-Run 模拟页、非阻塞带版本号 GitHub 准入同步与脱敏 `NodeSnapshot` v1 DTO；P1 压力/GPU 探针已显式延期，有界实机激活在只读预检阶段安全延期（`DEFERRED_SAFE_PRECONDITION`）。[v0.3 开发清单](goals/RM-V03-INTELLIGENT-LOCAL-POLICY-001.md) |
| 纯服务端集中观测与首用闭环（v0.4-A — `0.4.0-rc.2` 已合并至 `main`） | **已实现并经 CI / 合成沙箱验证** | 单仓库独立产出的 Windows 节点包与 Linux x64 纯服务端 Hub（`runnermesh-hub`）；共享可移植 `crates/protocol`、作用域不透明 Runner 键、单节点限时一次引导凭据与分离的 `rmn_`/`rmv_` 哈希令牌、Windows 凭据管理器自有前缀写入与原生 OS 安全输入引导（零明文进入 WebView/argv/环境变量）、默认关闭的非阻塞出站发布器、SQLite 7 天/12000 行有界历史与离线节点过期清理、Hub `SIGTERM` 平滑停止与在线 `backup` / 只读 `status`、支持无本地 Agent 管理模式的只读 Desktop Mesh 视图与 `runnermesh mesh` CLI。[v0.4-A 协议与威胁模型](docs/mesh-v0.4a.md) · [Linux Hub 部署指南](packaging/linux-hub/README-HUB.md) |
| 有界按需授权远程管理（v0.4-B — `0.4.0-rc.3` 已合入 `main`，`0.4.0-rc.4` GA 收口加固候选） | **已实现并经 CI 与单工作站实机闭环验证** | 独立的 `rmm_` 远程管理凭据作用域（`provision-manager`）、默认关闭的每节点本机远程管理授权（`remote_control_enabled = false`）、纯出站命令轮询与脱敏执行回执、严格白名单动作（`set-mode` / `set-zen` / `set-resource-control` / `suspend-admission` / `request-natural-drain`）、TTL/幂等键/乐观策略版本校验、本机 `HardSafety > Zen > 手动` 最高优先级、非破坏性自然排空（绝不强杀活跃 Worker）、SQLite `v1 -> v2` 事务迁移以及 Desktop/CLI 远程管理控件与审计记录。Owner 回执确认托管 Linux Hub 实机升级（`0.4.0-rc.2 -> 0.4.0-rc.3`）与单工作站 6/6 远程安全闭环通过；多设备入网仍待推进。[v0.4-B 协议与安全契约](docs/mesh-v0.4b.md) |
| 动态容量协同（v0.5 — `0.5.0-rc.1` 已合入 `main`） | **已实现、CI 验证并完成单机+Hub实机升级** | 节点侧默认关闭的 `MeshNodeSupplyProfile`（`coordination_enabled=false`）、纯确定性 Hub 协调引擎（Hub 时钟新鲜度、防抖冷却、每小时速率上限、忙碌 Worker 零干扰、优先级排序）、SQLite `v2 -> v3` 事务迁移、`/api/v1/coordination/{status,policy,evaluate}` API、带单调时钟 TTL 租约且严格服从 `HardSafety > 禅模式 > 手动 > 本地自动保护` 的 `CoordinationHint`、Desktop Mesh 协调面板与 `runnermesh mesh coordination` CLI；Owner 回执确认单工作站与托管 Linux Hub 已升级至 `0.5.0-rc.1` 并完成 HTTPS 回读，多设备实机联调尚待后续授权。[ADR 0009](docs/adr/0009-v05-dynamic-capacity-coordination.md) · [v0.5 协议契约](docs/mesh-v0.5.md) |
| 无头 Linux 节点与 Desktop 供给配置 UI（v0.6-A — `0.6.0-rc.1`） | **已实现并经 CI / 隔离测试（`SOURCE_CI_PASS`）** | Unix 纯 Rust `rustls` HTTPS（贯通 Hub API 与 GitHub REST `runnermesh-admit`，零 OpenSSL ABI 依赖）、`0700`/`0600` 与 systemd `LoadCredential` 受保护凭据库、Unix Domain Socket + `SO_PEERCRED` 同 UID IPC、无头 Linux `runnermesh-agent`（`/proc/stat` + `/proc/loadavg`、`/proc` Runner 观测、委派 `cgroup v2` `cpu.max`/`memory.high`/`nice` 且严禁 `memory.max`）、`linux-server` 同机共存护栏、Desktop Mesh 供给配置编辑与 OS 徽章及 `runnermesh-node-0.6.0-rc.1-linux-x64.tar.gz` 独立包；真实云服务器与 WSL2 实机部署尚属 `LIVE_UNPROVEN`。[ADR 0010](docs/adr/0010-linux-headless-node-and-wsl2-architecture.md) · [Linux 节点指南](packaging/linux-node/README-LINUX-NODE.md) |
| Windows ↔ WSL2 宿主桥接与 P1 归因/GPU 深度感知（v0.6-B — `0.6.0-rc.2`） | **已实现并经 CI / 隔离测试（`SOURCE_CI_PASS`）** | Windows 原子写出零秘密 TTL `host-activity-hint.json` + WSL2 可选只读 fail-closed 桥接、Hub `parent_node_id` 共享物理机协同与 Desktop 父子节点归组、P1 归因感知 CPU/内存压力（剔除自身 CI 占用防止振荡）、Windows PDH / Linux DRM 只读 GPU 观测（严禁 GPU 硬限额）及可选 Linux 工作站电源/会话探针；WSL2 与 GPU 实机部署尚属 `LIVE_UNPROVEN`。[v0.6-B 开发清单](goals/RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001.md) |
| 需求弹性、静默时段、Hub `/metrics`、引导升级与 Linux ARM64（v0.7 — `0.7.0-rc.1`） | **已实现并经 CI / 隔离测试（`SOURCE_CI_PASS`）** | 可选有界队列需求弹性（`min_warm`..`max_warm`、升降容冷却防抖、脱敏 `POST /api/v1/coordination/demand-signal`、SQLite `v3 -> v4`）、静默/错峰时段权重（本地与 Hub 协同 + Desktop 编辑器与 Dry-Run 预览）、受认证脱敏 Prometheus `GET /api/v1/metrics`、只读发布通道更新检查与引导式事务升级（`runnermesh update check` + Desktop 设置卡片，严禁静默覆盖）以及 Linux `aarch64` (ARM64) 跨架构 Hub 与 Node 制品包；真实 ARM64 与多机弹性联调尚属 `LIVE_UNPROVEN`。[v0.7 开发清单](goals/RM-V07-DEMAND-ELASTICITY-AND-OPS-001.md) |
| `v1.0` 正式版发布（`v1.0.0` stable） | **已正式发布（Windows 工作站 + 托管 Linux Hub 实机通过；Linux Node/WSL2 `SOURCE_CI_PASS`）** | 冻结 v1 LTS 公共契约（[`docs/v1.0-contracts.md`](docs/v1.0-contracts.md)）与 `0.2.0-rc.7 → 1.0` 配置 / SQLite `v1 → v4` 黄金迁移及在线备份恢复测试矩阵、Windows/Linux/Hub `doctor` 可行动修复建议、完整双语运维排障手册（[`docs/v1.0-operator-guide.md`](docs/v1.0-operator-guide.md)）与 [`CHANGELOG.md`](CHANGELOG.md)、可复现空载/IPC/限额基准套件与报告（[`docs/v1.0-benchmarks.md`](docs/v1.0-benchmarks.md)）、端到端独立安全终审通过、Owner 授权 Windows 工作站 + 托管 Linux x64 Hub 实机升级与 HTTPS/`/metrics` 验证通过，以及全套 5 平台 `v1.0.0` 稳定版托管制品；云端 Linux 节点与 WSL2 实机部署暂缓（仍为 `LIVE_UNPROVEN`）。[v1.0 开发清单](goals/RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001.md) |

## 快速开始

请在 Windows 10/11 x64 工作站的普通标准用户会话中使用（无需永久管理员权限），并提前配置好一个或多个官方 GitHub Actions 自托管 Runner。

- **正式版 `v1.0.0`（配对 Windows 桌面版、Linux x64/ARM64 纯服务端 Hub 与 Linux x64/ARM64 无头节点）**：从 [GitHub Releases (`v1.0.0`)](https://github.com/jerry-devlab/runnermesh/releases/tag/v1.0.0) 下载已校验托管制品，按 [v1.0 运维手册](docs/v1.0-operator-guide.md)、[`packaging/windows/README-FIRST-USE.md`](packaging/windows/README-FIRST-USE.md)、[`packaging/linux-hub/README-HUB.md`](packaging/linux-hub/README-HUB.md) 与 [`packaging/linux-node/README-LINUX-NODE.md`](packaging/linux-node/README-LINUX-NODE.md) 安装/升级。
- **使用当前公开 GitHub 预发布版（`v0.2.0-rc.2`，仅 Agent + 托盘 + CLI）**：

1. 从 [v0.2.0-rc.2 预发布页面](https://github.com/jerry-devlab/runnermesh/releases/tag/v0.2.0-rc.2)下载 `runnermesh-0.2.0-rc.2-windows-x64.zip`、`runnermesh-package.exe` 和 `SHA256SUMS`。
2. 在 PowerShell 中校验两个文件的 `SHA256SUMS` 并验证压缩包：

```powershell
$zipName = 'runnermesh-0.2.0-rc.2-windows-x64.zip'
$helperName = 'runnermesh-package.exe'
$sums = Get-Content -LiteralPath '.\SHA256SUMS' -ErrorAction Stop
$hashes = @{}
foreach ($name in @($zipName, $helperName)) {
    $pattern = '^[0-9a-f]{64}\s+\*?' + [regex]::Escape($name) + '$'
    $entries = @($sums | Where-Object { $_ -match $pattern })
    if ($entries.Count -ne 1) { throw "Missing or ambiguous checksum for $name" }
    $hashes[$name] = ($entries[0] -split '\s+', 2)[0]
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $name -ErrorAction Stop).Hash
    if ($actual -ine $hashes[$name]) { throw "SHA-256 mismatch for $name" }
}
$archive = (Resolve-Path -LiteralPath $zipName).Path
$helper = (Resolve-Path -LiteralPath $helperName).Path
& $helper verify $archive
if ($LASTEXITCODE -ne 0) { throw 'Package verification failed' }
```

3. 安装到 `%LOCALAPPDATA%\RunnerMesh`，启用当前用户登录自启并启动 Agent。如已有旧版安装，请先阅读[激活与恢复说明](docs/windows-workstation.md#autostart-and-recovery)。

```powershell
$root = Join-Path $env:LOCALAPPDATA 'RunnerMesh'
$stage = Join-Path $env:TEMP ('runnermesh-stage-' + [guid]::NewGuid().ToString('N'))
& $helper install $archive $hashes[$zipName] $stage $root
if ($LASTEXITCODE -ne 0) { throw 'Installation failed' }

& $helper autostart enable $root
if ($LASTEXITCODE -ne 0) { throw 'Autostart setup failed' }
Start-Process -FilePath (Join-Path $root 'bin\runnermesh-agent.exe')
```

4. 使用已安装的 CLI 核对运行状态：

```powershell
$cli = Join-Path $root 'versions\0.2.0-rc.2\runnermesh.exe'
& $cli status --json
```

控制 Runner 需要额外配置并授权对应实例。切勿在配置文件或 UI 中直接粘贴 PAT；受管准入仅保存 Windows 凭据管理器中的不透明凭据键名。参见 [Windows 工作站指南](docs/windows-workstation.md) 和 [GitHub 集成指南](docs/github-integration.md)。

## RunnerMesh 如何工作

- **使用者优先。** 前台工作优先。手动策略优先于自动感知，Zen 提供人工专属覆盖。安全证据不确定时暂停接纳新的 CI 任务。
- **排空后退出。** 撤回新任务容量时让正在运行的任务自然完成。只有选择器已撤回且没有精确绑定的活跃 Worker 时才报告 `DRAINED`，绝不强杀活跃 `Runner.Worker`。
- **沿用 GitHub Actions。** 工作流保持原生写法，队列、任务分配、官方 Runner 协议、日志、检查和产物均由 GitHub 管理。
- **本地且限定权限。** 每个用户配置由一个 Agent 控制，每个执行身份独立拥有自己的活动工作目录。普通用户会话无法安全修改的跨身份 Windows Service Runner 会失败关闭或降级为仅监测。

要使用 RunnerMesh 管理的算力，请在常规自托管平台标签之外加上保留选择器：

```yaml
runs-on:
  - self-hosted
  - Windows
  - X64
  - runnermesh-admit
```

RunnerMesh 只在已绑定的确切 Runner 上添加或移除 `runnermesh-admit`。参见[架构说明](docs/architecture.md)、[GitHub 集成指南](docs/github-integration.md)和[威胁模型](docs/threat-model.md)。

## 开发与路线图

[产品路线图](docs/roadmap.md)记录至 `v1.0.0` 正式发布的全部阶段进度（云端 Linux 节点与 WSL2 实机部署留待后续单独授权窗口）。[执行台账](goals/RM-V0_1-EXECUTION-STATUS.md)记录历史 v0.1 证据与主线整合后的资格状态。

```powershell
cargo check
cargo test
```

构建 Windows Desktop 前端（`desktop/`）：

```powershell
Set-Location desktop
npm ci
npm run build
```

公开贡献通过 GitHub 托管 CI 验证。开发流程见 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 许可证

RunnerMesh 以 [MIT 许可证](LICENSE)发布。
