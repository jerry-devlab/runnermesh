//! Clean User-Session Runner Guided Onboarding & Preflight (v1.2).
//!
//! Strictly read-only: NEVER modifies Windows Services, NEVER deletes existing
//! GitHub Runner registrations, and NEVER accepts or prints raw PAT/token secrets.
//! Analyzes the live `AgentSnapshot` and enrolled `RunnerRecordView`s to produce
//! copy-pasteable, reversible onboarding instructions for setting up clean
//! standard-user-session runners side-by-side with (or instead of) elevated
//! `WindowsService` runners that degrade to `OBSERVE_ONLY`.

use serde::{Deserialize, Serialize};

use crate::{AgentSnapshot, EnrollmentState, ResourceEnforcementState, RunnerRecordView};

pub const RUNNER_ONBOARDING_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_SUGGESTED_ADMISSION_CREDENTIAL_KEY: &str = "runnermesh-github-admission";

/// High-level readiness classification for clean user-session runner management.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OnboardingReadiness {
    /// At least one standard user-session runner is enrolled and zero external
    /// service runners remain in observe-only mode.
    ReadyUserSession,
    /// Zero runners are enrolled yet; user should provision a fresh user-session runner.
    NeedsUserSessionRunner,
    /// Only external Windows Service (or cross-UID) runners are enrolled; they stay
    /// safely in `OBSERVE_ONLY` without UAC until a clean user-session runner is added.
    ExternalServiceObserveOnly,
    /// Both managed user-session runners and observe-only external service runners coexist.
    MixedObserveOnlyAndManaged,
}

impl OnboardingReadiness {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadyUserSession => "READY_USER_SESSION",
            Self::NeedsUserSessionRunner => "NEEDS_USER_SESSION_RUNNER",
            Self::ExternalServiceObserveOnly => "EXTERNAL_SERVICE_OBSERVE_ONLY",
            Self::MixedObserveOnlyAndManaged => "MIXED_OBSERVE_ONLY_AND_MANAGED",
        }
    }
}

/// One copy-pasteable, non-destructive step in a guided onboarding plan.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OnboardingStep {
    pub step_id: String,
    pub title_en: String,
    pub title_zh: String,
    pub description_en: String,
    pub description_zh: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reversible_note_en: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reversible_note_zh: Option<String>,
}

/// Privacy-safe, deterministic onboarding & preflight report produced by `AgentCore`.
/// Deliberately contains ZERO local usernames, hostnames, absolute user home paths,
/// service names, runner registration scopes, or secret values.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerOnboardingReport {
    pub schema_version: u32,
    pub host_os: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_environment: Option<String>,
    pub readiness: OnboardingReadiness,
    pub managed_user_session_count: usize,
    pub external_service_count: usize,
    pub observe_only_runner_count: usize,
    #[serde(default)]
    pub observe_only_reason_codes: Vec<String>,
    pub suggested_runner_root: String,
    pub suggested_credential_key: String,
    pub steps: Vec<OnboardingStep>,
}

/// Builds a deterministic, privacy-safe `RunnerOnboardingReport` from current Agent truth.
pub fn build_runner_onboarding_report(
    snapshot: &AgentSnapshot,
    records: &[RunnerRecordView],
    host_os: &str,
) -> RunnerOnboardingReport {
    let mut managed_user_session_count = 0usize;
    let mut external_service_count = 0usize;

    for record in records {
        if record.enrollment_state != EnrollmentState::Enrolled {
            continue;
        }
        match record.backend_kind.as_str() {
            "user-session" => managed_user_session_count += 1,
            "windows-service" => external_service_count += 1,
            _ => {}
        }
    }

    let mut observe_only_runner_count = 0usize;
    let mut observe_only_reasons = std::collections::BTreeSet::new();
    for status in &snapshot.runner_resource_controls {
        if status.effective_state == ResourceEnforcementState::ObserveOnly {
            observe_only_runner_count += 1;
            if let Some(ref code) = status.reason_code {
                observe_only_reasons.insert(code.as_str().to_owned());
            }
        }
    }

    let readiness = match (managed_user_session_count, external_service_count) {
        (m, 0) if m > 0 && observe_only_runner_count == 0 => OnboardingReadiness::ReadyUserSession,
        (m, _) if m > 0 => OnboardingReadiness::MixedObserveOnlyAndManaged,
        (0, e) if e > 0 || observe_only_runner_count > 0 => {
            OnboardingReadiness::ExternalServiceObserveOnly
        }
        _ => OnboardingReadiness::NeedsUserSessionRunner,
    };

    let is_windows = host_os.eq_ignore_ascii_case("windows");
    let is_macos = host_os.eq_ignore_ascii_case("macos");
    let suggested_runner_root = if is_windows {
        r"C:\runners\user-session".to_owned()
    } else {
        "~/runners/user-session".to_owned()
    };

    let steps = if is_windows {
        build_windows_steps(readiness, &suggested_runner_root)
    } else if is_macos {
        build_macos_steps(readiness, &suggested_runner_root)
    } else {
        build_linux_steps(readiness, &suggested_runner_root)
    };

    RunnerOnboardingReport {
        schema_version: RUNNER_ONBOARDING_SCHEMA_VERSION,
        host_os: host_os.to_owned(),
        host_environment: snapshot.host_environment.clone(),
        readiness,
        managed_user_session_count,
        external_service_count,
        observe_only_runner_count,
        observe_only_reason_codes: observe_only_reasons.into_iter().collect(),
        suggested_runner_root,
        suggested_credential_key: DEFAULT_SUGGESTED_ADMISSION_CREDENTIAL_KEY.to_owned(),
        steps,
    }
}

fn build_windows_steps(readiness: OnboardingReadiness, root: &str) -> Vec<OnboardingStep> {
    let mut steps = vec![
        OnboardingStep {
            step_id: "create-dedicated-dir".to_owned(),
            title_en: "1. Prepare a dedicated standard-user runner folder".to_owned(),
            title_zh: "1. 准备独立的用户态 Runner 目录".to_owned(),
            description_en: "Download the official GitHub actions/runner Windows x64 zip into a dedicated directory owned by your normal Windows user account. Never share a `_work` directory with an existing Windows Service runner.".to_owned(),
            description_zh: "将官方 GitHub actions/runner Windows x64 压缩包解压至当前普通用户拥有的独立目录。严禁与既有 Windows Service Runner 共用 `_work` 工作目录。".to_owned(),
            command: Some(format!("New-Item -ItemType Directory -Force -Path '{root}'")),
            reversible_note_en: Some("Zero impact on existing runners; delete the folder anytime to undo.".to_owned()),
            reversible_note_zh: Some("对既有 Runner 零影响；随时可删除该目录还原。".to_owned()),
        },
        OnboardingStep {
            step_id: "configure-user-session".to_owned(),
            title_en: "2. Register without --runasservice (standard user session)".to_owned(),
            title_zh: "2. 以普通用户会话注册（不加 --runasservice）".to_owned(),
            description_en: "Run official config.cmd in a non-elevated PowerShell window with a dedicated `_work` folder and the `runnermesh-admit` label so RunnerMesh can control CPU/priority/EcoQoS and admission without UAC.".to_owned(),
            description_zh: "在普通权限 PowerShell 中运行官方 config.cmd（不要安装为 Windows 服务），并附加 `runnermesh-admit` 标签，使 RunnerMesh 无需 UAC 即可执行完整 CPU 限额、EcoQoS 与准入编排。".to_owned(),
            command: Some(format!(
                r"cd '{root}'; .\config.cmd --url https://github.com/<OWNER>/<REPO> --token <REG_TOKEN> --labels self-hosted,Windows,X64,runnermesh-admit --work _work"
            )),
            reversible_note_en: Some(r"Reversible via `.\config.cmd remove --token <REMOVE_TOKEN>`.".to_owned()),
            reversible_note_zh: Some(r"可随时执行 `.\config.cmd remove --token <REMOVE_TOKEN>` 解除注册。".to_owned()),
        },
        OnboardingStep {
            step_id: "discover-and-enroll".to_owned(),
            title_en: "3. Discover and enroll into RunnerMesh".to_owned(),
            title_zh: "3. 扫描并纳管至 RunnerMesh".to_owned(),
            description_en: "Start the runner in user session (`run.cmd`) or discover its directory directly via RunnerMesh CLI/Desktop, then enroll it.".to_owned(),
            description_zh: "启动用户会话 Runner 或直接通过 RunnerMesh 扫描该目录并点击纳管。".to_owned(),
            command: Some("runnermesh runners discover && runnermesh runners enroll <DISCOVERY_KEY>".to_owned()),
            reversible_note_en: Some("Reversible via `runnermesh runners forget <RUNNER_KEY>` (never deletes GitHub registration).".to_owned()),
            reversible_note_zh: Some("可随时执行 `runnermesh runners forget <RUNNER_KEY>` 移出管理（绝不删除 GitHub 注册）。".to_owned()),
        },
        OnboardingStep {
            step_id: "bind-credential-ref".to_owned(),
            title_en: "4. Store GitHub PAT in OS Credential Manager and bind reference".to_owned(),
            title_zh: "4. 将 GitHub PAT 存入系统凭据管理器并绑定键名".to_owned(),
            description_en: "Save a fine-grained PAT (`Administration: Read & Write` on target repo) into Windows Credential Manager and pass only the opaque key name to RunnerMesh. Raw PATs never enter config files or Desktop UI.".to_owned(),
            description_zh: "将细粒度 PAT（目标仓库 Administration 读写权限）存入 Windows 凭据管理器，仅向 RunnerMesh 传递凭据键名；明文 PAT 绝不写入配置文件或前端界面。".to_owned(),
            command: Some(format!(
                "cmdkey /generic:{DEFAULT_SUGGESTED_ADMISSION_CREDENTIAL_KEY} /user:github-pat /pass && runnermesh runners configure-admission <RUNNER_KEY> --managed-admission on --credential-key {DEFAULT_SUGGESTED_ADMISSION_CREDENTIAL_KEY}"
            )),
            reversible_note_en: Some(format!("Remove anytime with `cmdkey /delete:{DEFAULT_SUGGESTED_ADMISSION_CREDENTIAL_KEY}`.")),
            reversible_note_zh: Some(format!("随时可执行 `cmdkey /delete:{DEFAULT_SUGGESTED_ADMISSION_CREDENTIAL_KEY}` 清除凭据。")),
        },
    ];

    if matches!(
        readiness,
        OnboardingReadiness::ExternalServiceObserveOnly
            | OnboardingReadiness::MixedObserveOnlyAndManaged
    ) {
        steps.push(OnboardingStep {
            step_id: "coexist-external-service".to_owned(),
            title_en: "5. Optional: coexist or retire legacy Windows Service runner manually".to_owned(),
            title_zh: "5. 可选：与旧版 Windows 服务 Runner 并存或手动退役".to_owned(),
            description_en: "Elevated Windows Service runners stay safely in `OBSERVE_ONLY` mode because RunnerMesh intentionally refuses silent UAC mutation. Keep both side-by-side while validating your new user-session runner, then retire the legacy service manually if desired.".to_owned(),
            description_zh: "既有高权限 Windows Service Runner 会安全保持 `OBSERVE_ONLY`（RunnerMesh 绝不静默申请 UAC 篡改系统服务）。验证新用户会话 Runner 稳定后，您可按需在管理员终端手动停止或卸载旧服务。".to_owned(),
            command: None,
            reversible_note_en: Some("RunnerMesh never stops or uninstalls existing Windows Services automatically.".to_owned()),
            reversible_note_zh: Some("RunnerMesh 绝不会自动停止、修改或卸载您既有的 Windows 服务。".to_owned()),
        });
    }

    steps
}

fn build_macos_steps(readiness: OnboardingReadiness, root: &str) -> Vec<OnboardingStep> {
    let mut steps = vec![
        OnboardingStep {
            step_id: "macos-runner-dir".to_owned(),
            title_en: "1. Prepare a dedicated user-owned macOS ARM64 runner folder".to_owned(),
            title_zh: "1. 准备当前用户拥有的 macOS ARM64 Runner 目录".to_owned(),
            description_en: "Extract the official GitHub actions/runner `osx-arm64` tarball into a dedicated directory under your user account (zero root required).".to_owned(),
            description_zh: "将官方 GitHub actions/runner `osx-arm64` 压缩包解压至当前用户独立目录（无需 root 权限）。".to_owned(),
            command: Some(format!("mkdir -p {root}")),
            reversible_note_en: Some("Delete the folder anytime after removing registration.".to_owned()),
            reversible_note_zh: Some("解除注册后随时可删除该目录。".to_owned()),
        },
        OnboardingStep {
            step_id: "macos-config-runner".to_owned(),
            title_en: "2. Register with ./config.sh (include runnermesh-admit label)".to_owned(),
            title_zh: "2. 使用 ./config.sh 注册并附带 runnermesh-admit 标签".to_owned(),
            description_en: "Configure the official runner in your normal user session with `self-hosted,macOS,ARM64,runnermesh-admit` labels.".to_owned(),
            description_zh: "在普通用户会话中配置官方 Runner，并附带 `self-hosted,macOS,ARM64,runnermesh-admit` 标签。".to_owned(),
            command: Some(format!(
                "cd {root} && ./config.sh --url https://github.com/<OWNER>/<REPO> --token <REG_TOKEN> --labels self-hosted,macOS,ARM64,runnermesh-admit --work _work"
            )),
            reversible_note_en: Some("Reversible via `./config.sh remove --token <REMOVE_TOKEN>`.".to_owned()),
            reversible_note_zh: Some("可随时执行 `./config.sh remove --token <REMOVE_TOKEN>` 解除注册。".to_owned()),
        },
        OnboardingStep {
            step_id: "macos-launch-agent".to_owned(),
            title_en: "3. Start runnermesh-agent via LaunchAgent (user session)".to_owned(),
            title_zh: "3. 通过用户级 LaunchAgent 启动 runnermesh-agent".to_owned(),
            description_en: "Run `runnermesh-agent --runner-home ~/runners/user-session --node-profile macos-workstation` or install the shipped `com.runnermesh.agent.plist` into `~/Library/LaunchAgents/`.".to_owned(),
            description_zh: "运行 `runnermesh-agent --runner-home ~/runners/user-session --node-profile macos-workstation`，或安装随包附带的 `com.runnermesh.agent.plist` 至 `~/Library/LaunchAgents/`。".to_owned(),
            command: Some(format!("runnermesh-agent --runner-home {root} --node-profile macos-workstation")),
            reversible_note_en: Some("Stop anytime with `launchctl bootout gui/$(id -u)/com.runnermesh.agent` or Ctrl-C.".to_owned()),
            reversible_note_zh: Some("可随时使用 `launchctl bootout gui/$(id -u)/com.runnermesh.agent` 或 Ctrl-C 优雅退出。".to_owned()),
        },
    ];
    if matches!(
        readiness,
        OnboardingReadiness::ExternalServiceObserveOnly
            | OnboardingReadiness::MixedObserveOnlyAndManaged
    ) {
        steps.push(OnboardingStep {
            step_id: "macos-cross-uid-note".to_owned(),
            title_en: "4. Verify matching UID ownership".to_owned(),
            title_zh: "4. 确认运行 UID 与目录属主一致".to_owned(),
            description_en: "Runners owned by another UID stay safely in `OBSERVE_ONLY`. Run both `runnermesh-agent` and `Runner.Listener` under the same standard user account.".to_owned(),
            description_zh: "其他 UID 拥有的 Runner 会安全降级为 `OBSERVE_ONLY`。请确保 `runnermesh-agent` 与 `Runner.Listener` 运行在同一普通用户下。".to_owned(),
            command: None,
            reversible_note_en: None,
            reversible_note_zh: None,
        });
    }
    steps
}

fn build_linux_steps(readiness: OnboardingReadiness, root: &str) -> Vec<OnboardingStep> {
    let mut steps = vec![
        OnboardingStep {
            step_id: "linux-runner-dir".to_owned(),
            title_en: "1. Prepare a dedicated same-UID Linux runner directory".to_owned(),
            title_zh: "1. 准备同 UID 拥有的独立 Linux Runner 目录".to_owned(),
            description_en: "Extract the official GitHub actions/runner Linux package into a directory owned by the exact same user account that runs `runnermesh-agent`.".to_owned(),
            description_zh: "将官方 GitHub actions/runner Linux 包解压至与 `runnermesh-agent` 同 UID 拥有的独立目录。".to_owned(),
            command: Some(format!("mkdir -p {root}")),
            reversible_note_en: Some("Delete the folder anytime after removing registration.".to_owned()),
            reversible_note_zh: Some("解除注册后随时可删除该目录。".to_owned()),
        },
        OnboardingStep {
            step_id: "linux-config-runner".to_owned(),
            title_en: "2. Register with ./config.sh and runnermesh-admit label".to_owned(),
            title_zh: "2. 使用 ./config.sh 注册并附带 runnermesh-admit 标签".to_owned(),
            description_en: "Register the official runner with a dedicated `_work` folder and `runnermesh-admit` label (never share `_work` across UIDs).".to_owned(),
            description_zh: "注册官方 Runner 并使用独立 `_work` 目录与 `runnermesh-admit` 标签（禁止跨 UID 复用 `_work`）。".to_owned(),
            command: Some(format!(
                "cd {root} && ./config.sh --url https://github.com/<OWNER>/<REPO> --token <REG_TOKEN> --labels self-hosted,Linux,X64,runnermesh-admit --work _work"
            )),
            reversible_note_en: Some("Reversible via `./config.sh remove --token <REMOVE_TOKEN>`.".to_owned()),
            reversible_note_zh: Some("可随时执行 `./config.sh remove --token <REMOVE_TOKEN>` 解除注册。".to_owned()),
        },
        OnboardingStep {
            step_id: "linux-systemd-delegate".to_owned(),
            title_en: "3. Start runnermesh-agent with delegated cgroup v2 (no MemoryMax)".to_owned(),
            title_zh: "3. 以委派 cgroup v2 启动 runnermesh-agent（禁用 MemoryMax）".to_owned(),
            description_en: "Use the shipped `runnermesh-node.service` (`Delegate=cpu memory`) so `cpu.max` and soft `memory.high` work cleanly without OOM-killing CI jobs.".to_owned(),
            description_zh: "使用随包提供的 `runnermesh-node.service`（含 `Delegate=cpu memory`），即可无 root 实施 `cpu.max` 限额与软内存约束，绝不触发 OOM 强杀。".to_owned(),
            command: Some(format!("runnermesh-agent --runner-home {root}")),
            reversible_note_en: Some("Stop cleanly via `systemctl stop runnermesh-node` or SIGTERM.".to_owned()),
            reversible_note_zh: Some("随时可通过 `systemctl stop runnermesh-node` 或 SIGTERM 优雅退出。".to_owned()),
        },
    ];
    if matches!(
        readiness,
        OnboardingReadiness::ExternalServiceObserveOnly
            | OnboardingReadiness::MixedObserveOnlyAndManaged
    ) {
        steps.push(OnboardingStep {
            step_id: "linux-cross-uid-note".to_owned(),
            title_en: "4. Resolve cross-UID observe-only ownership".to_owned(),
            title_zh: "4. 解除跨 UID 仅监测限制".to_owned(),
            description_en: "An existing runner owned by a different UID stays safely in `OBSERVE_ONLY`. Run both `runnermesh-agent` and `Runner.Listener` under the same dedicated non-root user.".to_owned(),
            description_zh: "跨 UID 的 Runner 会安全停留在 `OBSERVE_ONLY`。请让 `runnermesh-agent` 与 `Runner.Listener` 在同一个专用非 root 用户下运行。".to_owned(),
            command: None,
            reversible_note_en: None,
            reversible_note_zh: None,
        });
    }
    steps
}

/// Renders a concise human-readable text report for `runnermesh runners onboarding`.
pub fn render_runner_onboarding_text(report: &RunnerOnboardingReport) -> String {
    let mut lines = vec![
        format!(
            "runners onboarding readiness={} host_os={} env={}",
            report.readiness.as_str(),
            report.host_os,
            report.host_environment.as_deref().unwrap_or("unknown")
        ),
        format!(
            "counts user_session={} external_service={} observe_only={}",
            report.managed_user_session_count,
            report.external_service_count,
            report.observe_only_runner_count
        ),
    ];
    if !report.observe_only_reason_codes.is_empty() {
        lines.push(format!(
            "observe_only_reasons={}",
            report.observe_only_reason_codes.join(",")
        ));
    }
    lines.push(format!(
        "suggested_runner_root={} suggested_credential_key={}",
        report.suggested_runner_root, report.suggested_credential_key
    ));
    for step in &report.steps {
        lines.push(format!("--- {} ({})", step.title_en, step.step_id));
        lines.push(format!("    {}", step.description_en));
        if let Some(ref cmd) = step.command {
            lines.push(format!("    cmd: {cmd}"));
        }
        if let Some(ref note) = step.reversible_note_en {
            lines.push(format!("    reversible: {note}"));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AdmissionControlSnapshot, AdmissionDecision, AgentHealth, BuildProvenance,
        DesiredAdmissionState, NodeState, RunnerPhase, RunnerPresentationStatus, SystemPreferences,
        UiPreferences, UserMode, ZenOverride,
    };

    fn minimal_snapshot(env: &str) -> AgentSnapshot {
        AgentSnapshot {
            schema_version: 1,
            build: BuildProvenance {
                version: "1.2.0".to_owned(),
                commit: "0000000000000000000000000000000000000000".to_owned(),
                channel: "ci".to_owned(),
                target: "x86_64-pc-windows-msvc".to_owned(),
            },
            health: AgentHealth::Healthy,
            health_reason_code: None,
            zen: ZenOverride::Disabled,
            user_mode: UserMode::Auto,
            desired_node_state: NodeState::Full,
            achieved_node_state: Some(NodeState::Full),
            admission: AdmissionDecision {
                allow_new_work: true,
                drain_requested: false,
                desired_node_state: NodeState::Full,
                reason_code: crate::ReasonCode::new("auto-idle-admitting").unwrap(),
            },
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            runner_phase: RunnerPhase::Listening,
            links: Vec::new(),
            probes: Vec::new(),
            ui_preferences: UiPreferences::default(),
            effective_ui_preferences: UiPreferences::default()
                .resolve(SystemPreferences::default()),
            start_on_login_preference: false,
            auto_idle_threshold_seconds: 300,
            update_checks_enabled: false,
            resource_policy: Default::default(),
            resource_capabilities: Default::default(),
            active_resource_profile: Default::default(),
            active_resource_reason_code: None,
            runner_resource_controls: Vec::new(),
            auto_policy: Default::default(),
            auto_policy_status: Default::default(),
            policy_history: Vec::new(),
            admission_sync_statuses: Vec::new(),
            mesh_config: Default::default(),
            mesh_status: Default::default(),
            policy_revision: 1,
            host_metrics: None,
            host_environment: Some(env.to_owned()),
            parent_node_id: None,
            wsl_bridge_status: None,
            supply_budget: Default::default(),
            supply_budget_status: Default::default(),
        }
    }

    fn runner_view(key: &str, backend_kind: &str) -> RunnerRecordView {
        RunnerRecordView {
            local_runner_key: key.to_owned(),
            enrollment_state: EnrollmentState::Enrolled,
            backend_kind: backend_kind.to_owned(),
            runner_id: 1,
            expected_runner_name: key.to_owned(),
            desired_enabled: true,
            managed_admission: false,
            credential_ref_key: None,
            presentation_status: RunnerPresentationStatus::Enabled,
            memory_samples: Vec::new(),
            resource_samples: Vec::new(),
            item_applied: None,
            item_reason_code: None,
            observation: None,
        }
    }

    #[test]
    fn classifies_all_four_onboarding_readiness_states_and_never_emits_secrets() {
        let win_snap = minimal_snapshot("windows-workstation");

        let empty = build_runner_onboarding_report(&win_snap, &[], "windows");
        assert_eq!(empty.readiness, OnboardingReadiness::NeedsUserSessionRunner);
        assert_eq!(empty.steps.len(), 4);

        let ext_only = build_runner_onboarding_report(
            &win_snap,
            &[runner_view("svc-a", "windows-service")],
            "windows",
        );
        assert_eq!(
            ext_only.readiness,
            OnboardingReadiness::ExternalServiceObserveOnly
        );
        assert_eq!(ext_only.external_service_count, 1);
        assert_eq!(ext_only.steps.len(), 5);

        let mixed = build_runner_onboarding_report(
            &win_snap,
            &[
                runner_view("svc-a", "windows-service"),
                runner_view("user-a", "user-session"),
            ],
            "windows",
        );
        assert_eq!(
            mixed.readiness,
            OnboardingReadiness::MixedObserveOnlyAndManaged
        );

        let ready = build_runner_onboarding_report(
            &win_snap,
            &[runner_view("user-a", "user-session")],
            "windows",
        );
        assert_eq!(ready.readiness, OnboardingReadiness::ReadyUserSession);
        assert_eq!(ready.managed_user_session_count, 1);

        let mac =
            build_runner_onboarding_report(&minimal_snapshot("macos-workstation"), &[], "macos");
        assert_eq!(mac.host_os, "macos");
        assert!(mac.steps.iter().any(|s| s.step_id == "macos-launch-agent"));

        let text = render_runner_onboarding_text(&ext_only);
        assert!(text.contains("EXTERNAL_SERVICE_OBSERVE_ONLY"));
        assert!(!text.contains("ghp_"));
        assert!(!text.contains("github_pat_"));
        assert!(!text.contains("/pass:<"));

        // Verify the generated `runnermesh runners configure-admission ...` subcommand parses cleanly via parse_cli().
        let bind_step = ext_only
            .steps
            .iter()
            .find(|s| s.step_id == "bind-credential-ref")
            .expect("bind-credential-ref step");
        let cmd_str = bind_step.command.as_deref().expect("command present");
        let rm_part = cmd_str
            .split("&&")
            .nth(1)
            .expect("runnermesh subcommand after &&")
            .trim();
        let cli_args: Vec<String> = rm_part
            .split_whitespace()
            .skip(1) // drop `runnermesh`
            .map(str::to_owned)
            .collect();
        assert!(
            crate::parse_cli(&cli_args).is_ok(),
            "generated onboarding CLI command must parse cleanly: {cli_args:?}"
        );
    }
}
