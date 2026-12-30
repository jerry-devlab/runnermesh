# RunnerMesh

**把 Windows 工作站的空闲算力交给 GitHub Actions，同时让正在使用电脑的人始终掌握控制权。**

[English](README.md) · 简体中文

[正式版下载 (`v1.2.1`)](https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1) · [快速开始](#快速开始) · [v1.0 运维手册](docs/v1.0-operator-guide.md) · [v1.0 稳定契约](docs/v1.0-contracts.md) · [v1.0 基准报告](docs/v1.0-benchmarks.md) · [变更日志](CHANGELOG.md) · [产品路线图](docs/roadmap.md) · [执行台账](goals/RM-V0_1-EXECUTION-STATUS.md) · [MIT 许可证](LICENSE)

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
| `v1.1` 算力配额、`workflow audit`、官方模板与监控包（`1.1.0`） | **已实现并经 CI 验证（`SOURCE_CI_PASS`）** | 可选本机每日 CI 分钟配额与连续满载散热冷却（`runnermesh budget` + Desktop 自动策略 UI）、离线 GitHub Actions 静态安全与防 PR 洪峰审计（`runnermesh workflow audit`）、官方双轨开源 CI 与零 PAT 队列桥接模板（[`templates/workflows/`](templates/workflows/)）、[`monitoring/`](monitoring/) Grafana/Prometheus 监控包与 [`packaging/channel/stable.json`](packaging/channel/stable.json)。 |
| `v1.2` 用户会话引导、macOS Apple Silicon 节点与包管理器清单（`v1.2.1` 6 平台正式发布） | **已正式发布（6 平台 GitHub Release `v1.2.1`）** | 只读用户会话 Runner 预检与接入引导（`runnermesh runners onboarding` + Desktop 本机 Runner 引导卡片）、完整通过原生 CI 的 **macOS Apple Silicon（`aarch64-apple-darwin`）** 无头节点（`macos-workstation`、`LOCAL_PEERCRED` UDS、带 2 秒缓存的 `vm_stat` / `pmset` / `ps`、POSIX `nice`、[`packaging/macos-node/`](packaging/macos-node/) 与 6 平台产物）及已更新至精确 `v1.2.1` SHA-256 的 [`packaging/winget/`](packaging/winget/) + [`packaging/scoop/runnermesh.json`](packaging/scoop/runnermesh.json)（诚实注明未签名 SmartScreen 提示）；macOS 实机部署尚属 `LIVE_UNPROVEN`。 |
| `v1.3` `workflow init`、标准用户目录脚手架与本机/车队效能洞察（`1.3.0`，单机 + Hub 实机验证） | **已实现、CI 与单机+Hub 实机验证** | 离线 `runnermesh workflow init`（一键生成零告警双轨开源 CI 与零 PAT 需求桥接模板）与 `workflow audit --fix-hint` 具体 YAML 补丁提示、零 UAC 标准用户 `runnermesh runners setup` 与 Desktop 可回滚目录脚手架（默认 Dry-Run、可选 SHA-256 校验 `.zip` 安全解压、拒绝已有 `.runner`/符号链接/NTFS Junction/系统目录）、本机 `runnermesh insights` + Desktop 概览卡片，以及受认证脱敏 Hub `GET /api/v1/insights`（24h/7d 忙碌占比与编排缺口聚合）+ `runnermesh mesh insights` + Desktop 网格洞察卡片。 |
| `v1.4` 7 天持久化台账、Desktop 工作流安全页、Hub 脱敏 Webhook 与发布自动化（`1.4.0`，单机 + Hub 实机验证） | **已实现、CI 与单机+Hub 实机验证** | 原子落盘的 7 天本机贡献与保护台账（`budget-ledger.json` 重启不归零）、Desktop 双语「工作流安全」页面 + 零依赖内联 SVG 趋势图 + 配额/冷却提醒横幅、默认关闭的 Hub 脱敏出站 Webhook 告警（`NODE_OFFLINE`/`WARM_DEFICIT`/`COMMAND_FAILED`，含 HTTPS/SSRF/冷却防抖/HMAC-SHA256 与 `/api/v1/alerts/{status,test}`）、`Fast Gate` 单源版本号校验、CycloneDX 1.5 SBOM 生成器及手动 6 平台发布汇编工作流（`release-assemble.yml`）。 |
| `v1.5` 全息动效桌面 UI、GSAP 时间轴编排与快捷托盘面板（`1.5.1`） | **已实现并经 CI 验证（`SOURCE_CI_PASS`；`1.5.0` 已实机验证）** | 60fps `<canvas>` 三维等高线点云地形 + 多股动态光丝 + 旋转扫描环（隐藏或减弱动态时 `0%` CPU）、`gsap` 四阶段投影展开与解码动效、整行反色横扫光带、长按确认触发器、可选原生 Web Audio 交互合成微音效、7 分组导航与渐进式折叠抽屉（`v1.5.1` 全面恢复清晰直白的 RunnerMesh 业务文案，同时完整保留全部动效与零内联 `style=` CSP 合规）、圆环配额/负载仪表，以及支持一键切模式/Zen 的托盘快捷控制与 4× 超采样抗锯齿托盘图标。 |
| `v1.6` 运行拓扑 | **已实现** | 在概览查看本机 Runner 和 Hub 只读上报，搜索节点、分页浏览 Runner 并回放路径。窗口隐藏或最小化后，概览暂停刷新和动效。 |

## 快速开始

支持在 Windows 10/11 x64 工作站的普通标准用户会话中安装使用（无需永久管理员权限），也支持部署 Linux x64/ARM64 纯服务端 Hub 与无头节点包。

### 方式一：使用 AI Agent 引导安装（推荐）

将下方提示词复制发送给你的本地编程 Agent（`Antigravity`、`Claude Code`、`Codex`、`Cursor` 等）。提示词内置完整安全护栏：强制核验 `SHA256SUMS` 与 `*.provenance.json`、禁止明文凭据落盘或进入聊天、坚持普通用户运行且绝不强杀活跃 Worker，并在安装后自动执行 `doctor` 验收。

#### Windows 10/11 x64 工作站（Agent + Desktop + CLI）

```text
请在本台 Windows x64 工作站的当前普通用户会话中为我安装或升级 RunnerMesh v1.2.1（严禁请求管理员 / UAC 提权）：

1. 只读预检：
   - 检查是否存在正在运行的 `Runner.Worker` 进程。若存在活跃 CI 任务，请立刻停止并告知我，绝不强杀任何 Worker。
   - 严禁修改任何已有的官方 GitHub Actions Runner 注册、Windows 服务或工作目录。
2. 从官方 GitHub Release 下载并校验完整性：
   - 官方发布页：https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1
   - 下载 `runnermesh-desktop-1.2.1-windows-x64-dist.zip`、`SHA256SUMS` 与 `runnermesh-1.2.1-windows-x64.provenance.json` 到临时目录。
   - 校验 `runnermesh-desktop-1.2.1-windows-x64-dist.zip` 的精确 SHA-256 与 `SHA256SUMS` 一致，并确认 `provenance.version == "1.2.1"`、`provenance.channel == "stable"`；任意不匹配立即中止。
3. 安全安装 / 升级：
   - 解压 `runnermesh-desktop-1.2.1-windows-x64-dist.zip` 到临时目录。
   - 若本机已运行旧版 RunnerMesh Desktop / Agent，先平滑关闭 Desktop，再使用 `runnermesh-package.exe stop-after-drain "%LOCALAPPDATA%\RunnerMesh"` 平滑停止 Agent（确认无活跃 `Runner.Worker` 且受跨身份外部服务阻断时才附加 `--allow-observe-only-external-services`）；绝不强杀 `Runner.Listener` 或 `Runner.Worker`。
   - 以普通用户身份运行 `Install.cmd`（会自动二次校验内部 `SHA256SUMS`、检测 WebView2 Runtime、激活 `%LOCALAPPDATA%\RunnerMesh\versions\1.2.1`、保留旧版回滚槽并启用单托盘模式）。
4. 启动与验收：
   - 启动 `%LOCALAPPDATA%\RunnerMesh\bin\runnermesh-agent.exe` 与 `%LOCALAPPDATA%\RunnerMesh\bin\runnermesh-desktop.exe --start-in-tray`。
   - 运行 `"%LOCALAPPDATA%\RunnerMesh\versions\1.2.1\runnermesh.exe" version`、`status` 和 `doctor`，向我汇报结果摘要。
5. 安全红线：
   - 严禁向我索要 GitHub PAT 或 Mesh Hub Token 明文，严禁将任何令牌写入配置文件或命令行参数。后续如需接入 Mesh Hub 或受管准入，请引导我通过系统原生凭据弹窗或 `--bootstrap-stdin` / `--token-stdin` 完成。
```

<details>
<summary><strong>Linux x64 / ARM64 纯服务端 Hub 部署提示词</strong>（点击展开）</summary>

```text
请在这台 Linux 主机上为我安装或升级 RunnerMesh Headless Hub v1.2.1（根据 `uname -m` 自动选择 `linux-x64` 或 `linux-arm64`）：

1. 从 https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1 下载 `runnermesh-hub-1.2.1-<arch>.tar.gz`、`SHA256SUMS` 与 `runnermesh-hub-1.2.1-<arch>.provenance.json`。
2. 核对 `sha256sum` 与 `SHA256SUMS` 一致，并确认 `version == "1.2.1"`、`channel == "stable"`；不匹配立即中止。
3. 若为原地升级，先执行 `runnermesh-hub backup --config <config> --output <backup.db> --json` 做在线 SQLite 备份并备份旧版二进制。
4. 保持 `runnermesh-hub` 仅监听本机回环（`127.0.0.1`），由外部 HTTPS 反向代理终结 TLS；按 `packaging/linux-hub/README-HUB.md` 配置 systemd 服务。
5. 执行 `runnermesh-hub doctor --config <config> --json`，确认 `GET /api/v1/health` 返回 `200` 且未认证的 `GET /api/v1/metrics` 返回 `401`。
6. 严禁在日志或对话中打印或留存任何原始令牌明文。
```

</details>

<details>
<summary><strong>Linux x64 / ARM64 无头节点 / WSL2 接入提示词</strong>（点击展开）</summary>

```text
请在这台 Linux 主机或 WSL2 实例中为我安装 RunnerMesh 无头 Linux 节点 v1.2.1（根据 `uname -m` 自动选择 `linux-x64` 或 `linux-arm64`）：

1. 从 https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1 下载 `runnermesh-node-1.2.1-<arch>.tar.gz`、`SHA256SUMS` 与 `runnermesh-node-1.2.1-<arch>.provenance.json`。
2. 核对 `sha256sum` 与 `SHA256SUMS` 一致，并确认 `version == "1.2.1"`、`channel == "stable"`；不匹配立即中止。
3. 参照 `packaging/linux-node/README-LINUX-NODE.md`：使用非 root 用户运行，保持凭据库权限 `0700`/`0600`（或 systemd `LoadCredential`），设置 `Delegate=cpu memory`，严禁配置 `MemoryMax`，绝不强杀活跃 `Runner.Worker`。
4. 若为 WSL2 且需启用宿主状态桥接，将 `wsl_host_bridge.hint_file_path` 指向 `/mnt/c/Users/<user>/AppData/Local/RunnerMesh/state/agent/host-activity-hint.json`。
5. 运行 `runnermesh doctor` 与 `runnermesh status --json` 汇报结果；严禁在聊天或命令行参数中索要明文 PAT / Token（统一走 `--bootstrap-stdin`）。
```

</details>

<details>
<summary><strong>macOS Apple Silicon (ARM64) 无头节点接入提示词</strong>（点击展开）</summary>

```text
请在这台 Apple Silicon (`arm64`) Mac 的当前普通用户账号下为我安装 RunnerMesh 无头 macOS 节点 v1.2.1（严禁使用 `sudo`）：

1. 确认 `uname -m` 为 `arm64`。从 https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1 下载 `runnermesh-node-1.2.1-macos-arm64.tar.gz`、`SHA256SUMS` 与 `runnermesh-node-1.2.1-macos-arm64.provenance.json`。
2. 使用 `shasum -a 256` 核验与 `SHA256SUMS` 完全一致，并确认 `provenance.version == "1.2.1"`、`provenance.channel == "stable"`；不匹配立即中止。
3. 参照 `packaging/macos-node/README-MACOS-NODE.md`：解压到当前用户独立目录，保持凭据库权限 `0700`/`0600`，按需安装用户级 LaunchAgent（`com.runnermesh.agent.plist`），绝不强杀活跃 `Runner.Worker`。
4. 启动 `runnermesh-agent --node-profile macos-workstation`，运行 `runnermesh doctor` 与 `runnermesh status --json` 汇报结果；严禁在聊天或命令行参数中索要明文 PAT / Token。
```

</details>

### 方式二：手动校验安装（`v1.2.1`）

1. 从 [v1.2.1 正式发布页](https://github.com/jerry-devlab/runnermesh/releases/tag/v1.2.1) 下载 `runnermesh-desktop-1.2.1-windows-x64-dist.zip` 与 `SHA256SUMS`。
2. 在 PowerShell 中核验分发包 SHA-256、解压并以普通用户身份运行 `Install.cmd`：

```powershell
$dist = 'runnermesh-desktop-1.2.1-windows-x64-dist.zip'
$line = (Get-Content -LiteralPath '.\SHA256SUMS' -ErrorAction Stop) | Where-Object { $_ -match ('^[0-9a-f]{64}\s+\*?' + [regex]::Escape($dist) + '$') }
if ($line.Count -ne 1) { throw "Missing or ambiguous checksum for $dist" }
$expected = ($line -split '\s+', 2)[0]
$actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $dist -ErrorAction Stop).Hash
if ($actual -ine $expected) { throw "SHA-256 mismatch for $dist" }

Expand-Archive -LiteralPath $dist -DestinationPath '.\runnermesh-1.2.1' -Force
& '.\runnermesh-1.2.1\Install.cmd'
```

3. 启动已安装的 Agent 与 Desktop，并用 CLI 核对健康状态：

```powershell
$root = Join-Path $env:LOCALAPPDATA 'RunnerMesh'
Start-Process -FilePath (Join-Path $root 'bin\runnermesh-agent.exe') -WindowStyle Hidden
Start-Process -FilePath (Join-Path $root 'bin\runnermesh-desktop.exe') -ArgumentList '--start-in-tray'

$cli = Join-Path $root 'versions\1.2.1\runnermesh.exe'
& $cli doctor
& $cli status --json
```

Linux 纯服务端 Hub、Linux 无头节点、WSL2 桥接与完整运维排障请参见 [v1.0 运维手册](docs/v1.0-operator-guide.md)、[`packaging/windows/README-FIRST-USE.md`](packaging/windows/README-FIRST-USE.md)、[`packaging/linux-hub/README-HUB.md`](packaging/linux-hub/README-HUB.md) 与 [`packaging/linux-node/README-LINUX-NODE.md`](packaging/linux-node/README-LINUX-NODE.md)。

控制 Runner 需要额外配置并授权对应实例。切勿在配置文件或 UI 中直接粘贴 PAT；受管准入仅保存操作系统凭据库中的不透明凭据键名。参见 [Windows 工作站指南](docs/windows-workstation.md) 和 [GitHub 集成指南](docs/github-integration.md)。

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
