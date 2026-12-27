use std::{fmt, thread::ThreadId};

use crate::{
    format_resource_estimate, AgentCommand, AgentResponse, AgentSnapshot, AgentTransport,
    DoctorReport, EffectiveLocale, IpcRequest, IpcResponseBody, IpcTransportError,
    LanguagePreference, LinkKind, LinkState, ProbeId, RunnerCommandReport,
    RunnerPresentationStatus, ThemePreference, UiPreferences, UserMode, ZenOverride,
    IPC_PROTOCOL_VERSION,
};

/// Stable identifiers for native tray actions. They are never localized.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TrayMenuId {
    Version,
    OpenDesktop,
    AgentHealth,
    Capacity,
    RunnerPhase,
    GithubLink,
    Zen,
    Mode(UserMode),
    ProbeToggle(ProbeId),
    RunnersRefresh,
    RunnersEnableAll,
    RunnersDisableAll,
    RunnerToggle(String),
    RunnerStatus(String),
    StatusDetails,
    Doctor,
    Logs,
    Theme(ThemePreference),
    Language(LanguagePreference),
    MenuHints,
    StartOnLogin,
    IdleThreshold(u64),
    UpdateChecks,
    OpenConfig,
    OpenDataDirectory,
    CheckForUpdates,
    ExitAfterDrain,
}

impl TrayMenuId {
    pub fn stable_id(&self) -> String {
        match self {
            Self::Version => "status.version".to_owned(),
            Self::OpenDesktop => "action.open-desktop".to_owned(),
            Self::AgentHealth => "status.agent-health".to_owned(),
            Self::Capacity => "status.capacity".to_owned(),
            Self::RunnerPhase => "status.runner-phase".to_owned(),
            Self::GithubLink => "status.github-link".to_owned(),
            Self::Zen => "control.zen".to_owned(),
            Self::Mode(mode) => format!("control.mode.{mode}"),
            Self::ProbeToggle(probe_id) => format!("control.probe.{probe_id}"),
            Self::RunnersRefresh => "control.runners.refresh".to_owned(),
            Self::RunnersEnableAll => "control.runners.enable-all".to_owned(),
            Self::RunnersDisableAll => "control.runners.disable-all".to_owned(),
            Self::RunnerToggle(key) => format!("control.runners.toggle.{key}"),
            Self::RunnerStatus(key) => format!("control.runners.status.{key}"),
            Self::StatusDetails => "action.status-details".to_owned(),
            Self::Doctor => "action.doctor".to_owned(),
            Self::Logs => "action.logs".to_owned(),
            Self::Theme(ThemePreference::System) => "settings.theme.system".to_owned(),
            Self::Theme(ThemePreference::Light) => "settings.theme.light".to_owned(),
            Self::Theme(ThemePreference::Dark) => "settings.theme.dark".to_owned(),
            Self::Language(LanguagePreference::System) => "settings.language.system".to_owned(),
            Self::Language(LanguagePreference::ZhCn) => "settings.language.zh-CN".to_owned(),
            Self::Language(LanguagePreference::EnUs) => "settings.language.en-US".to_owned(),
            Self::MenuHints => "settings.menu-hints".to_owned(),
            Self::StartOnLogin => "settings.start-on-login".to_owned(),
            Self::IdleThreshold(seconds) => format!("settings.idle-threshold.{seconds}"),
            Self::UpdateChecks => "settings.update-checks".to_owned(),
            Self::OpenConfig => "settings.open-config".to_owned(),
            Self::OpenDataDirectory => "settings.open-data-directory".to_owned(),
            Self::CheckForUpdates => "action.check-for-updates".to_owned(),
            Self::ExitAfterDrain => "action.exit-after-drain".to_owned(),
        }
    }
}

/// Stable, non-localized semantic keys for contextual tray descriptions.
/// They are presentation-only and never route Agent commands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TrayHelpKey {
    Zen,
    Mode,
    ModeChoice(UserMode),
    Probes,
    Probe(ProbeId),
    Runners,
}

impl TrayHelpKey {
    pub fn from_menu_id(id: &TrayMenuId) -> Option<Self> {
        match id {
            TrayMenuId::Zen => Some(Self::Zen),
            TrayMenuId::Mode(mode) => Some(Self::ModeChoice(*mode)),
            TrayMenuId::ProbeToggle(id) => Some(Self::Probe(id.clone())),
            TrayMenuId::RunnersRefresh
            | TrayMenuId::RunnerToggle(_)
            | TrayMenuId::RunnerStatus(_) => Some(Self::Runners),
            _ => None,
        }
    }
}

/// Maps semantic help keys to localized display text. Stable menu IDs and
/// Agent commands remain independent of this presentation mapping.
pub fn localized_menu_hint(key: &TrayHelpKey, locale: EffectiveLocale) -> Option<&'static str> {
    let chinese = locale == EffectiveLocale::ZhCn;
    match (chinese, key) {
        (false, TrayHelpKey::Zen) => Some("Pause new CI work; after current work finishes safely, CI exits. Leaving Zen restores the previously selected mode."),
        (true, TrayHelpKey::Zen) => Some("暂停新的 CI 任务；当前任务安全完成后退出 CI。退出 Zen 后恢复之前选择的模式。"),
        (false, TrayHelpKey::Mode) => Some("Choose how this computer currently offers capacity to CI."),
        (true, TrayHelpKey::Mode) => Some("选择这台电脑当前如何向 CI 提供计算能力。"),
        (false, TrayHelpKey::ModeChoice(UserMode::Auto)) => Some("Automatically decides from user activity and enabled probes. When evidence is insufficient, no new CI work is accepted."),
        (true, TrayHelpKey::ModeChoice(UserMode::Auto)) => Some("根据用户活动和启用的探针自动判断。证据不足时默认不接收新的 CI 任务。"),
        (false, TrayHelpKey::ModeChoice(UserMode::Work)) => Some("Prioritize foreground work; do not accept new CI work."),
        (true, TrayHelpKey::ModeChoice(UserMode::Work)) => Some("优先保证前台工作，不接收新的 CI 任务。"),
        (false, TrayHelpKey::ModeChoice(UserMode::Gaming)) => Some("Reserve the computer for low-latency use; do not accept new CI work."),
        (true, TrayHelpKey::ModeChoice(UserMode::Gaming)) => Some("为低延迟使用保留电脑，不接收新的 CI 任务。"),
        (false, TrayHelpKey::ModeChoice(UserMode::Idle)) => Some("Explicitly offer this computer to CI until the mode changes."),
        (true, TrayHelpKey::ModeChoice(UserMode::Idle)) => Some("明确将电脑提供给 CI，直到模式改变。"),
        (false, TrayHelpKey::ModeChoice(UserMode::Maintenance)) => Some("Take the CI node offline while keeping RunnerMesh diagnostics and configuration available."),
        (true, TrayHelpKey::ModeChoice(UserMode::Maintenance)) => Some("让 CI 节点离线，同时保留 RunnerMesh 诊断与配置能力。"),
        (false, TrayHelpKey::ModeChoice(UserMode::ForceCi)) => Some("Ignore ordinary activity probes and offer CI; hard safety checks still take priority."),
        (true, TrayHelpKey::ModeChoice(UserMode::ForceCi)) => Some("忽略普通活动探针并提供 CI；硬性安全检查仍然优先。"),
        (false, TrayHelpKey::Probes) => Some("Local signals used by Auto mode to decide whether this computer is suitable for CI."),
        (true, TrayHelpKey::Probes) => Some("Auto 模式用来判断电脑是否适合运行 CI 的本地信号。"),
        (false, TrayHelpKey::Probe(id)) if id.as_str() == "user-activity" => Some("Detects recent input, idle time, and user session state."),
        (true, TrayHelpKey::Probe(id)) if id.as_str() == "user-activity" => Some("检测最近输入、空闲时间和用户会话状态。"),
        (false, TrayHelpKey::Probe(id)) if id.as_str() == "steam-game" => Some("Detects when Steam has actually launched an app or game; the Steam client alone does not trigger it."),
        (true, TrayHelpKey::Probe(id)) if id.as_str() == "steam-game" => Some("检测 Steam 是否实际启动了应用/游戏；仅启动 Steam 客户端不会触发。"),
        (false, TrayHelpKey::Probe(id)) if id.as_str() == "process-list" => Some("Detects configured programs to protect games, simulation, rendering, or other latency-sensitive software."),
        (true, TrayHelpKey::Probe(id)) if id.as_str() == "process-list" => Some("检测配置的程序，可保护游戏、仿真、渲染或其他延迟敏感软件。"),
        (false, TrayHelpKey::Runners) => Some("Per-runner enable/disable intent. Resource numbers are estimates with timestamps, not exact savings."),
        (true, TrayHelpKey::Runners) => Some("按运行器启用/禁用意图。资源数字仅为带时间戳的估计，不是精确节省值。"),
        _ => None,
    }
}

/// A complete presentation model for a native menu backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TrayMenuEntry {
    Item(TrayMenuItem),
    Separator,
    Submenu {
        id: String,
        label: String,
        entries: Vec<TrayMenuEntry>,
    },
}

/// Visible state is separate from the stable menu identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrayMenuItem {
    pub id: TrayMenuId,
    pub label: String,
    pub checked: Option<bool>,
    pub enabled: bool,
}

/// Capacity glyph semantics. Color may supplement these glyphs but never carry
/// the state by itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrayIconGlyph {
    Full,
    Throttled,
    Drained,
    Offline,
}

impl TrayIconGlyph {
    pub fn marker(self) -> char {
        match self {
            Self::Full => 'F',
            Self::Throttled => 'T',
            Self::Drained => 'D',
            Self::Offline => 'O',
        }
    }
}

/// Rendered native-tray state. It has no policy authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrayRender {
    pub icon_glyph: TrayIconGlyph,
    /// The runtime-resolved locale used for labels and contextual help. The
    /// persisted language preference remains on [`AgentSnapshot`].
    pub locale: EffectiveLocale,
    /// Presentation-only user preference propagated to the native backend.
    pub menu_hints_enabled: bool,
    pub tooltip: String,
    pub entries: Vec<TrayMenuEntry>,
}

/// Typed message sent from background Agent/IPC work to the UI event-loop.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TrayUiUpdate {
    Snapshot(AgentSnapshot),
}

/// Result of a stable menu action after the Agent responds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TrayActionResult {
    Snapshot(Box<AgentSnapshot>),
    Doctor(DoctorReport),
    Runners(Box<RunnerCommandReport>),
    Rejected(crate::ReasonCode),
    NoOp,
}

#[derive(Debug)]
pub enum TrayError {
    WrongUiThread,
    Transport(IpcTransportError),
    ResponseCorrelation { expected: u64, received: u64 },
}

impl fmt::Display for TrayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongUiThread => {
                formatter.write_str("tray mutation must occur on its UI event-loop thread")
            }
            Self::Transport(error) => write!(formatter, "Agent IPC unavailable: {error}"),
            Self::ResponseCorrelation { expected, received } => {
                write!(
                    formatter,
                    "Agent response {received} did not match tray request {expected}"
                )
            }
        }
    }
}

impl std::error::Error for TrayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transport(error) => Some(error),
            Self::WrongUiThread | Self::ResponseCorrelation { .. } => None,
        }
    }
}

/// Native-lightweight event-loop adapter. A Windows native tray backend owns
/// OS widget mutation and calls these methods from its event-loop thread only.
/// Background Agent work communicates through [`TrayUiUpdate`] instead.
pub struct NativeTrayEventLoop<T> {
    transport: T,
    ui_thread: ThreadId,
    current_render: Option<TrayRender>,
    last_snapshot: Option<AgentSnapshot>,
    runners_report: Option<RunnerCommandReport>,
}

impl<T: AgentTransport> NativeTrayEventLoop<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            ui_thread: std::thread::current().id(),
            current_render: None,
            last_snapshot: None,
            runners_report: None,
        }
    }

    /// Replaces the full native menu/icon model from the one owning thread.
    pub fn apply(&mut self, update: TrayUiUpdate) -> Result<&TrayRender, TrayError> {
        self.require_ui_thread()?;
        let TrayUiUpdate::Snapshot(snapshot) = update;
        self.current_render = Some(render(&snapshot, self.runners_report.as_ref()));
        self.last_snapshot = Some(snapshot);
        Ok(self
            .current_render
            .as_ref()
            .expect("render was just assigned"))
    }

    pub fn current_render(&self) -> Option<&TrayRender> {
        self.current_render.as_ref()
    }

    pub fn runners_report(&self) -> Option<&RunnerCommandReport> {
        self.runners_report.as_ref()
    }

    /// Sends one typed Agent command for a stable menu identifier. The tray
    /// never decides runner, admission, or probe state locally.
    pub fn activate(
        &mut self,
        id: &TrayMenuId,
        snapshot: &AgentSnapshot,
    ) -> Result<TrayActionResult, TrayError> {
        self.require_ui_thread()?;
        let Some(command) = command_for(id, snapshot, self.runners_report.as_ref()) else {
            return Ok(TrayActionResult::NoOp);
        };
        let response = send(&self.transport, command)?;
        match response {
            AgentResponse::Snapshot(snapshot) | AgentResponse::Accepted { snapshot } => {
                self.current_render = Some(render(&snapshot, self.runners_report.as_ref()));
                self.last_snapshot = Some(snapshot.clone());
                Ok(TrayActionResult::Snapshot(Box::new(snapshot)))
            }
            AgentResponse::Doctor(report) => Ok(TrayActionResult::Doctor(report)),
            AgentResponse::Rejected { reason_code } => Ok(TrayActionResult::Rejected(reason_code)),
            AgentResponse::Runners(report) => {
                self.runners_report = Some(report.clone());
                if let Some(snapshot) = self.last_snapshot.as_ref().or(Some(snapshot)) {
                    self.current_render = Some(render(snapshot, Some(&report)));
                }
                Ok(TrayActionResult::Runners(Box::new(report)))
            }
            AgentResponse::OwnerAuthorization(_)
            | AgentResponse::RunnerLocations(_)
            | AgentResponse::RunnerInventory(_)
            | AgentResponse::InventoryStatuses(_)
            | AgentResponse::AutoPolicySimulation(_)
            | AgentResponse::NodeSnapshot(_)
            | AgentResponse::RunnerOnboarding(_)
            | AgentResponse::LocalInsights(_) => Ok(TrayActionResult::NoOp),
        }
    }

    fn require_ui_thread(&self) -> Result<(), TrayError> {
        if std::thread::current().id() == self.ui_thread {
            Ok(())
        } else {
            Err(TrayError::WrongUiThread)
        }
    }
}

fn command_for(
    id: &TrayMenuId,
    snapshot: &AgentSnapshot,
    runners: Option<&RunnerCommandReport>,
) -> Option<AgentCommand> {
    match id {
        TrayMenuId::Zen => Some(AgentCommand::SetZen {
            zen: match snapshot.zen {
                ZenOverride::Disabled => ZenOverride::Enabled,
                ZenOverride::Enabled => ZenOverride::Disabled,
            },
        }),
        TrayMenuId::Mode(mode) => Some(AgentCommand::SetMode { mode: *mode }),
        TrayMenuId::ProbeToggle(probe_id) => snapshot
            .probes
            .iter()
            .find(|probe| probe.id == *probe_id)
            .map(|probe| AgentCommand::SetProbeEnabled {
                probe_id: probe_id.clone(),
                enabled: !probe.enabled,
            }),
        TrayMenuId::RunnersRefresh => Some(AgentCommand::RunnersStatus {
            local_runner_key: None,
        }),
        TrayMenuId::RunnersEnableAll => Some(AgentCommand::RunnersEnableAll {
            prepare_only: false,
        }),
        TrayMenuId::RunnersDisableAll => Some(AgentCommand::RunnersDisableAll {
            when_idle: true,
            prepare_only: false,
        }),
        TrayMenuId::RunnerToggle(key) => {
            let enabled = runners
                .and_then(|report| {
                    report
                        .records
                        .iter()
                        .find(|record| record.local_runner_key == *key)
                })
                .map(|record| record.desired_enabled)
                .unwrap_or(true);
            if enabled {
                Some(AgentCommand::RunnersDisable {
                    local_runner_key: key.clone(),
                    when_idle: true,
                    prepare_only: false,
                })
            } else {
                Some(AgentCommand::RunnersEnable {
                    local_runner_key: key.clone(),
                    prepare_only: false,
                })
            }
        }
        TrayMenuId::RunnerStatus(key) => Some(AgentCommand::RunnersStatus {
            local_runner_key: Some(key.clone()),
        }),
        TrayMenuId::StatusDetails => Some(AgentCommand::GetSnapshot),
        TrayMenuId::Doctor => Some(AgentCommand::RunDoctor),
        TrayMenuId::Logs => Some(AgentCommand::OpenLogs),
        TrayMenuId::Theme(theme) => Some(AgentCommand::SetUiPreferences {
            ui_preferences: UiPreferences {
                theme: *theme,
                language: snapshot.ui_preferences.language,
                menu_hints_enabled: snapshot.ui_preferences.menu_hints_enabled,
            },
        }),
        TrayMenuId::Language(language) => Some(AgentCommand::SetUiPreferences {
            ui_preferences: UiPreferences {
                theme: snapshot.ui_preferences.theme,
                language: *language,
                menu_hints_enabled: snapshot.ui_preferences.menu_hints_enabled,
            },
        }),
        TrayMenuId::MenuHints => Some(AgentCommand::SetUiPreferences {
            ui_preferences: UiPreferences {
                theme: snapshot.ui_preferences.theme,
                language: snapshot.ui_preferences.language,
                menu_hints_enabled: !snapshot.ui_preferences.menu_hints_enabled,
            },
        }),
        TrayMenuId::StartOnLogin => Some(AgentCommand::SetStartOnLoginPreference {
            enabled: !snapshot.start_on_login_preference,
        }),
        TrayMenuId::IdleThreshold(seconds) => {
            Some(AgentCommand::SetAutoIdleThreshold { seconds: *seconds })
        }
        TrayMenuId::UpdateChecks => Some(AgentCommand::SetUpdateChecksEnabled {
            enabled: !snapshot.update_checks_enabled,
        }),
        TrayMenuId::OpenConfig => Some(AgentCommand::OpenConfig),
        TrayMenuId::OpenDataDirectory => Some(AgentCommand::OpenDataDirectory),
        TrayMenuId::CheckForUpdates => Some(AgentCommand::CheckForUpdates),
        TrayMenuId::ExitAfterDrain => Some(AgentCommand::ExitAfterDrain),
        TrayMenuId::Version
        | TrayMenuId::OpenDesktop
        | TrayMenuId::AgentHealth
        | TrayMenuId::Capacity
        | TrayMenuId::RunnerPhase
        | TrayMenuId::GithubLink => None,
    }
}

fn send(
    transport: &impl AgentTransport,
    command: AgentCommand,
) -> Result<AgentResponse, TrayError> {
    const REQUEST_ID: u64 = 1;
    let response = transport
        .call(IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: REQUEST_ID,
            command,
        })
        .map_err(TrayError::Transport)?;
    if response.request_id != REQUEST_ID {
        return Err(TrayError::ResponseCorrelation {
            expected: REQUEST_ID,
            received: response.request_id,
        });
    }
    match response.body {
        IpcResponseBody::Success(response) => Ok(*response),
        IpcResponseBody::Failure(error) => Ok(AgentResponse::Rejected {
            reason_code: error.reason_code,
        }),
    }
}

fn render(snapshot: &AgentSnapshot, runners: Option<&RunnerCommandReport>) -> TrayRender {
    let language = match snapshot.effective_ui_preferences.locale {
        EffectiveLocale::ZhCn => LanguagePreference::ZhCn,
        EffectiveLocale::EnUs => LanguagePreference::EnUs,
    };
    let github = snapshot
        .links
        .iter()
        .find(|link| link.kind == LinkKind::GithubActions)
        .map(|link| link.state)
        .unwrap_or(LinkState::Unknown);
    let displayed_capacity = snapshot
        .achieved_node_state
        .unwrap_or(snapshot.desired_node_state);
    let icon_glyph = match displayed_capacity {
        crate::NodeState::Full => TrayIconGlyph::Full,
        crate::NodeState::Throttled => TrayIconGlyph::Throttled,
        crate::NodeState::Drained => TrayIconGlyph::Drained,
        crate::NodeState::Offline => TrayIconGlyph::Offline,
    };
    TrayRender {
        icon_glyph,
        locale: snapshot.effective_ui_preferences.locale,
        menu_hints_enabled: snapshot.ui_preferences.menu_hints_enabled,
        tooltip: format!(
            "RunnerMesh {} · desired {} · {} · {}",
            icon_glyph.marker(),
            snapshot.desired_node_state,
            snapshot.admission_control.lifecycle,
            snapshot.user_mode
        ),
        entries: vec![
            item(
                TrayMenuId::OpenDesktop,
                if language == LanguagePreference::ZhCn {
                    "打开 RunnerMesh"
                } else {
                    "Open RunnerMesh"
                }
                .to_owned(),
                None,
                true,
            ),
            item(
                TrayMenuId::Version,
                format!(
                    "RunnerMesh {} · {}",
                    snapshot.build.version, snapshot.build.channel
                ),
                None,
                false,
            ),
            item(
                TrayMenuId::AgentHealth,
                format!("{}: {}", text(language, Text::Agent), snapshot.health),
                None,
                false,
            ),
            item(
                TrayMenuId::Capacity,
                format!(
                    "{}: desired {} · {} · {}",
                    text(language, Text::Capacity),
                    snapshot.desired_node_state,
                    snapshot.admission_control.lifecycle,
                    snapshot
                        .admission_control
                        .reason_code
                        .as_ref()
                        .map(|reason| reason.as_str())
                        .unwrap_or("none")
                ),
                None,
                false,
            ),
            item(
                TrayMenuId::RunnerPhase,
                format!(
                    "{}: {}",
                    text(language, Text::Runner),
                    snapshot.runner_phase
                ),
                None,
                false,
            ),
            item(
                TrayMenuId::GithubLink,
                format!("{}: {}", text(language, Text::Github), github),
                None,
                false,
            ),
            TrayMenuEntry::Separator,
            item(
                TrayMenuId::Zen,
                text(language, Text::Zen).to_owned(),
                Some(snapshot.zen == ZenOverride::Enabled),
                true,
            ),
            submenu(
                "control.mode",
                text(language, Text::Mode),
                mode_entries(snapshot, language),
            ),
            submenu(
                "control.probes",
                text(language, Text::Probes),
                probe_entries(snapshot, language),
            ),
            submenu(
                "control.runners",
                text(language, Text::Runners),
                runners_entries(runners, language),
            ),
            TrayMenuEntry::Separator,
            item(
                TrayMenuId::StatusDetails,
                text(language, Text::StatusDetails).to_owned(),
                None,
                true,
            ),
            item(
                TrayMenuId::Doctor,
                text(language, Text::Doctor).to_owned(),
                None,
                true,
            ),
            item(
                TrayMenuId::Logs,
                text(language, Text::Logs).to_owned(),
                None,
                true,
            ),
            submenu(
                "settings",
                text(language, Text::Settings),
                settings_entries(snapshot, language),
            ),
            TrayMenuEntry::Separator,
            item(
                TrayMenuId::CheckForUpdates,
                text(language, Text::CheckForUpdates).to_owned(),
                None,
                true,
            ),
            item(
                TrayMenuId::ExitAfterDrain,
                text(language, Text::ExitAfterDrain).to_owned(),
                None,
                true,
            ),
        ],
    }
}

fn mode_entries(snapshot: &AgentSnapshot, language: LanguagePreference) -> Vec<TrayMenuEntry> {
    [
        UserMode::Auto,
        UserMode::Work,
        UserMode::Gaming,
        UserMode::Idle,
        UserMode::Maintenance,
        UserMode::ForceCi,
    ]
    .into_iter()
    .map(|mode| {
        item(
            TrayMenuId::Mode(mode),
            mode_label(language, mode).to_owned(),
            Some(snapshot.user_mode == mode),
            true,
        )
    })
    .collect()
}

fn probe_entries(snapshot: &AgentSnapshot, language: LanguagePreference) -> Vec<TrayMenuEntry> {
    snapshot
        .probes
        .iter()
        .map(|probe| {
            item(
                TrayMenuId::ProbeToggle(probe.id.clone()),
                format!(
                    "{} · {}",
                    probe_label(language, &probe.id),
                    probe.runtime_state
                ),
                Some(probe.enabled),
                true,
            )
        })
        .collect()
}

fn runners_entries(
    runners: Option<&RunnerCommandReport>,
    language: LanguagePreference,
) -> Vec<TrayMenuEntry> {
    let mut entries = vec![
        item(
            TrayMenuId::RunnersRefresh,
            text(language, Text::RunnersRefresh).to_owned(),
            None,
            true,
        ),
        item(
            TrayMenuId::RunnersEnableAll,
            text(language, Text::RunnersEnableAll).to_owned(),
            None,
            true,
        ),
        item(
            TrayMenuId::RunnersDisableAll,
            text(language, Text::RunnersDisableAll).to_owned(),
            None,
            true,
        ),
    ];
    let Some(report) = runners else {
        entries.push(item(
            TrayMenuId::RunnerStatus("_empty".to_owned()),
            text(language, Text::RunnersEmpty).to_owned(),
            None,
            false,
        ));
        return entries;
    };
    if report.partial_failure {
        entries.push(item(
            TrayMenuId::RunnerStatus("_partial".to_owned()),
            text(language, Text::RunnersPartialFailure).to_owned(),
            None,
            false,
        ));
    }
    if let Some(aggregate) = &report.resource_aggregate {
        entries.push(item(
            TrayMenuId::RunnerStatus("_resources".to_owned()),
            format_resource_estimate(aggregate, language == LanguagePreference::ZhCn),
            None,
            false,
        ));
    }
    for record in &report.records {
        let status = presentation_label(language, record.presentation_status);
        let item_state = match record.item_applied {
            Some(true) => text(language, Text::ItemApplied),
            Some(false) => text(language, Text::ItemFailed),
            None => text(language, Text::ItemPending),
        };
        let intent = if record.desired_enabled {
            text(language, Text::IntentEnabled)
        } else {
            text(language, Text::IntentDisabled)
        };
        entries.push(item(
            TrayMenuId::RunnerToggle(record.local_runner_key.clone()),
            format!("{} · {intent}", record.local_runner_key),
            Some(record.desired_enabled),
            true,
        ));
        entries.push(item(
            TrayMenuId::RunnerStatus(record.local_runner_key.clone()),
            format!(
                "{} · {status} · {} · {item_state}",
                text(language, Text::RunnerStatus),
                record.backend_kind
            ),
            None,
            true,
        ));
    }
    entries
}

fn presentation_label(
    language: LanguagePreference,
    status: RunnerPresentationStatus,
) -> &'static str {
    match (language == LanguagePreference::ZhCn, status) {
        (false, RunnerPresentationStatus::Enabled) => "Enabled",
        (false, RunnerPresentationStatus::Disabled) => "Disabled",
        (false, RunnerPresentationStatus::Draining) => "Draining",
        (false, RunnerPresentationStatus::Busy) => "Busy",
        (false, RunnerPresentationStatus::Stopped) => "Stopped",
        (false, RunnerPresentationStatus::Unknown) => "Unknown",
        (false, RunnerPresentationStatus::Refused) => "Refused",
        (true, RunnerPresentationStatus::Enabled) => "已启用",
        (true, RunnerPresentationStatus::Disabled) => "已禁用",
        (true, RunnerPresentationStatus::Draining) => "排空中",
        (true, RunnerPresentationStatus::Busy) => "忙碌",
        (true, RunnerPresentationStatus::Stopped) => "已停止",
        (true, RunnerPresentationStatus::Unknown) => "未知",
        (true, RunnerPresentationStatus::Refused) => "已拒绝",
    }
}

fn settings_entries(snapshot: &AgentSnapshot, language: LanguagePreference) -> Vec<TrayMenuEntry> {
    vec![
        submenu(
            "settings.theme",
            text(language, Text::Appearance),
            [
                ThemePreference::System,
                ThemePreference::Light,
                ThemePreference::Dark,
            ]
            .into_iter()
            .map(|theme| {
                item(
                    TrayMenuId::Theme(theme),
                    theme_label(language, theme).to_owned(),
                    Some(snapshot.ui_preferences.theme == theme),
                    true,
                )
            })
            .collect(),
        ),
        submenu(
            "settings.language",
            text(language, Text::Language),
            [
                LanguagePreference::System,
                LanguagePreference::ZhCn,
                LanguagePreference::EnUs,
            ]
            .into_iter()
            .map(|choice| {
                item(
                    TrayMenuId::Language(choice),
                    language_label(language, choice).to_owned(),
                    Some(snapshot.ui_preferences.language == choice),
                    true,
                )
            })
            .collect(),
        ),
        item(
            TrayMenuId::StartOnLogin,
            text(language, Text::StartOnLogin).to_owned(),
            Some(snapshot.start_on_login_preference),
            true,
        ),
        submenu(
            "settings.idle-threshold",
            text(language, Text::IdleThreshold),
            [300_u64, 600, 900]
                .into_iter()
                .map(|seconds| {
                    item(
                        TrayMenuId::IdleThreshold(seconds),
                        format!("{} min", seconds / 60),
                        Some(snapshot.auto_idle_threshold_seconds == seconds),
                        true,
                    )
                })
                .collect(),
        ),
        item(
            TrayMenuId::UpdateChecks,
            text(language, Text::UpdateChecks).to_owned(),
            Some(snapshot.update_checks_enabled),
            true,
        ),
        item(
            TrayMenuId::MenuHints,
            text(language, Text::MenuHints).to_owned(),
            Some(snapshot.ui_preferences.menu_hints_enabled),
            true,
        ),
        item(
            TrayMenuId::OpenConfig,
            text(language, Text::OpenConfig).to_owned(),
            None,
            true,
        ),
        item(
            TrayMenuId::OpenDataDirectory,
            text(language, Text::OpenDataDirectory).to_owned(),
            None,
            true,
        ),
    ]
}

fn item(id: TrayMenuId, label: String, checked: Option<bool>, enabled: bool) -> TrayMenuEntry {
    TrayMenuEntry::Item(TrayMenuItem {
        id,
        label,
        checked,
        enabled,
    })
}

fn submenu(id: &str, label: &str, entries: Vec<TrayMenuEntry>) -> TrayMenuEntry {
    TrayMenuEntry::Submenu {
        id: id.to_owned(),
        label: label.to_owned(),
        entries,
    }
}

#[derive(Clone, Copy)]
enum Text {
    Agent,
    Capacity,
    Runner,
    Runners,
    RunnersRefresh,
    RunnersEnableAll,
    RunnersDisableAll,
    RunnersEmpty,
    RunnersPartialFailure,
    RunnerStatus,
    IntentEnabled,
    IntentDisabled,
    ItemApplied,
    ItemFailed,
    ItemPending,
    Github,
    Zen,
    Mode,
    Probes,
    StatusDetails,
    Doctor,
    Logs,
    Settings,
    Appearance,
    Language,
    StartOnLogin,
    IdleThreshold,
    UpdateChecks,
    MenuHints,
    OpenConfig,
    OpenDataDirectory,
    CheckForUpdates,
    ExitAfterDrain,
}

fn text(language: LanguagePreference, key: Text) -> &'static str {
    let chinese = language == LanguagePreference::ZhCn;
    match (chinese, key) {
        (false, Text::Agent) => "Agent",
        (false, Text::Capacity) => "Capacity",
        (false, Text::Runner) => "Runner",
        (false, Text::Runners) => "Runners",
        (false, Text::RunnersRefresh) => "Refresh runners",
        (false, Text::RunnersEnableAll) => "Enable all runners",
        (false, Text::RunnersDisableAll) => "Disable all runners",
        (false, Text::RunnersEmpty) => "No enrolled runners yet",
        (false, Text::RunnersPartialFailure) => "Partial failure — inspect item results",
        (false, Text::RunnerStatus) => "Observed",
        (false, Text::IntentEnabled) => "intent: enabled",
        (false, Text::IntentDisabled) => "intent: disabled",
        (false, Text::ItemApplied) => "applied",
        (false, Text::ItemFailed) => "failed",
        (false, Text::ItemPending) => "pending",
        (false, Text::Github) => "GitHub",
        (false, Text::Zen) => "Zen Mode",
        (false, Text::Mode) => "Mode",
        (false, Text::Probes) => "Probes",
        (false, Text::StatusDetails) => "Status details",
        (false, Text::Doctor) => "Doctor",
        (false, Text::Logs) => "Logs",
        (false, Text::Settings) => "Settings",
        (false, Text::Appearance) => "Appearance",
        (false, Text::Language) => "Language",
        (false, Text::StartOnLogin) => "Start on login",
        (false, Text::IdleThreshold) => "Auto idle threshold",
        (false, Text::UpdateChecks) => "Check for updates automatically",
        (false, Text::MenuHints) => "Show option descriptions",
        (false, Text::OpenConfig) => "Open config",
        (false, Text::OpenDataDirectory) => "Open data directory",
        (false, Text::CheckForUpdates) => "Check for updates",
        (false, Text::ExitAfterDrain) => "Exit after drain",
        (true, Text::Agent) => "代理",
        (true, Text::Capacity) => "容量",
        (true, Text::Runner) => "运行器",
        (true, Text::Runners) => "运行器列表",
        (true, Text::RunnersRefresh) => "刷新运行器",
        (true, Text::RunnersEnableAll) => "启用全部运行器",
        (true, Text::RunnersDisableAll) => "禁用全部运行器",
        (true, Text::RunnersEmpty) => "尚未登记运行器",
        (true, Text::RunnersPartialFailure) => "部分失败 — 请查看单项结果",
        (true, Text::RunnerStatus) => "观察状态",
        (true, Text::IntentEnabled) => "意图: 已启用",
        (true, Text::IntentDisabled) => "意图: 已禁用",
        (true, Text::ItemApplied) => "已应用",
        (true, Text::ItemFailed) => "失败",
        (true, Text::ItemPending) => "待处理",
        (true, Text::Github) => "GitHub",
        (true, Text::Zen) => "禅模式",
        (true, Text::Mode) => "模式",
        (true, Text::Probes) => "探针",
        (true, Text::StatusDetails) => "状态详情",
        (true, Text::Doctor) => "诊断",
        (true, Text::Logs) => "日志",
        (true, Text::Settings) => "设置",
        (true, Text::Appearance) => "外观",
        (true, Text::Language) => "语言",
        (true, Text::StartOnLogin) => "登录时启动",
        (true, Text::IdleThreshold) => "自动空闲阈值",
        (true, Text::UpdateChecks) => "自动检查更新",
        (true, Text::MenuHints) => "显示选项说明",
        (true, Text::OpenConfig) => "打开配置",
        (true, Text::OpenDataDirectory) => "打开数据目录",
        (true, Text::CheckForUpdates) => "检查更新",
        (true, Text::ExitAfterDrain) => "排空后退出",
    }
}

fn mode_label(language: LanguagePreference, mode: UserMode) -> &'static str {
    match (language == LanguagePreference::ZhCn, mode) {
        (false, UserMode::Auto) => "Auto",
        (false, UserMode::Work) => "Work",
        (false, UserMode::Gaming) => "Gaming",
        (false, UserMode::Idle) => "Idle",
        (false, UserMode::Maintenance) => "Maintenance",
        (false, UserMode::ForceCi) => "Force CI",
        (true, UserMode::Auto) => "自动",
        (true, UserMode::Work) => "工作",
        (true, UserMode::Gaming) => "游戏",
        (true, UserMode::Idle) => "空闲",
        (true, UserMode::Maintenance) => "维护",
        (true, UserMode::ForceCi) => "强制 CI",
    }
}

fn probe_label(language: LanguagePreference, id: &ProbeId) -> String {
    let known = match (language == LanguagePreference::ZhCn, id.as_str()) {
        (false, "user-activity") => Some("User activity"),
        (false, "steam-game") => Some("Steam game"),
        (false, "process-list") => Some("Process list"),
        (true, "user-activity") => Some("用户活动"),
        (true, "steam-game") => Some("Steam 游戏"),
        (true, "process-list") => Some("进程列表"),
        _ => None,
    };
    known.unwrap_or(id.as_str()).to_owned()
}

fn theme_label(language: LanguagePreference, theme: ThemePreference) -> &'static str {
    match (language == LanguagePreference::ZhCn, theme) {
        (false, ThemePreference::System) => "System",
        (false, ThemePreference::Light) => "Light",
        (false, ThemePreference::Dark) => "Dark",
        (true, ThemePreference::System) => "跟随系统",
        (true, ThemePreference::Light) => "浅色",
        (true, ThemePreference::Dark) => "深色",
    }
}

fn language_label(language: LanguagePreference, choice: LanguagePreference) -> &'static str {
    match (language == LanguagePreference::ZhCn, choice) {
        (false, LanguagePreference::System) => "System",
        (false, LanguagePreference::ZhCn) => "Simplified Chinese",
        (false, LanguagePreference::EnUs) => "English",
        (true, LanguagePreference::System) => "跟随系统",
        (true, LanguagePreference::ZhCn) => "简体中文",
        (true, LanguagePreference::EnUs) => "英语",
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, thread};

    use super::{
        localized_menu_hint, render, NativeTrayEventLoop, TrayActionResult, TrayError, TrayHelpKey,
        TrayMenuEntry, TrayMenuId, TrayUiUpdate,
    };
    use crate::{
        AdmissionControlSnapshot, AdmissionDecision, AdmissionLifecycleState,
        AdmissionSelectorState, AgentCommand, AgentHealth, AgentResponse, AgentSnapshot,
        AgentTransport, BuildProvenance, DesiredAdmissionState, EffectiveLocale,
        ExactRunnerIdentityState, IpcRequest, IpcResponse, IpcResponseBody, IpcTransportError,
        LanguagePreference, LinkKind, LinkSnapshot, LinkState, NodeState, ProbeId,
        ProbeRuntimeState, ProbeSnapshot, ReasonCode, ReservedLabelOwnershipState, RunnerPhase,
        ThemePreference, UiPreferences, UserMode, ZenOverride, IPC_PROTOCOL_VERSION,
    };

    #[test]
    fn render_contains_frozen_information_architecture_and_non_color_semantics() {
        let rendered = render(&sample_snapshot(), None);
        let ids = collect_ids(&rendered.entries);

        assert_eq!(rendered.icon_glyph.marker(), 'D');
        assert!(rendered.tooltip.contains("DRAINED"));
        for id in [
            TrayMenuId::Zen,
            TrayMenuId::Mode(UserMode::Auto),
            TrayMenuId::ProbeToggle(ProbeId::new("steam-game").unwrap()),
            TrayMenuId::Doctor,
            TrayMenuId::Theme(ThemePreference::Dark),
            TrayMenuId::Language(LanguagePreference::ZhCn),
            TrayMenuId::ExitAfterDrain,
        ] {
            assert!(ids.contains(&id.stable_id()), "missing {}", id.stable_id());
        }
    }

    #[test]
    fn language_and_theme_change_presentation_not_ids_or_admission() {
        let english_snapshot = sample_snapshot();
        let mut chinese_snapshot = english_snapshot.clone();
        chinese_snapshot.ui_preferences = UiPreferences {
            theme: ThemePreference::Dark,
            language: LanguagePreference::ZhCn,
            menu_hints_enabled: true,
        };
        let english = render(&english_snapshot, None);
        let chinese = render(&chinese_snapshot, None);

        assert_eq!(collect_ids(&english.entries), collect_ids(&chinese.entries));
        assert_ne!(english.entries, chinese.entries);
        assert_eq!(english_snapshot.admission, chinese_snapshot.admission);

        let transport = FakeTransport::new(AgentResponse::Accepted {
            snapshot: chinese_snapshot.clone(),
        });
        let mut tray = NativeTrayEventLoop::new(transport.clone());
        let result = tray
            .activate(&TrayMenuId::Theme(ThemePreference::Dark), &english_snapshot)
            .unwrap();
        assert!(matches!(result, TrayActionResult::Snapshot(_)));
        assert_eq!(
            transport.commands(),
            vec![AgentCommand::SetUiPreferences {
                ui_preferences: UiPreferences {
                    theme: ThemePreference::Dark,
                    language: LanguagePreference::System,
                    menu_hints_enabled: true,
                },
            }]
        );
        assert_eq!(english_snapshot.admission, chinese_snapshot.admission);
    }

    #[test]
    fn contextual_hints_are_localized_and_have_no_command_authority() {
        let snapshot = sample_snapshot();
        let command_before = super::command_for(&TrayMenuId::Mode(UserMode::Auto), &snapshot, None);
        assert_eq!(
            localized_menu_hint(&TrayHelpKey::Zen, EffectiveLocale::ZhCn),
            Some("暂停新的 CI 任务；当前任务安全完成后退出 CI。退出 Zen 后恢复之前选择的模式。")
        );
        assert!(localized_menu_hint(
            &TrayHelpKey::Probe(ProbeId::new("steam-game").unwrap()),
            EffectiveLocale::EnUs,
        )
        .unwrap()
        .contains("actually launched"));
        assert_eq!(
            super::command_for(&TrayMenuId::Mode(UserMode::Auto), &snapshot, None),
            command_before
        );
        assert_eq!(snapshot.admission, sample_snapshot().admission);
    }

    #[test]
    fn repeated_hint_preference_switches_keep_stable_ids_and_policy() {
        let mut snapshot = sample_snapshot();
        let baseline = render(&snapshot, None);
        let baseline_ids = collect_ids(&baseline.entries);
        let admission = snapshot.admission.clone();
        for enabled in [false, true, false, true] {
            snapshot.ui_preferences.menu_hints_enabled = enabled;
            let rendered = render(&snapshot, None);
            assert_eq!(collect_ids(&rendered.entries), baseline_ids);
            assert_eq!(snapshot.admission, admission);
        }
    }

    #[test]
    fn repeated_presentation_changes_keep_stable_ids_and_policy_unchanged() {
        let baseline = sample_snapshot();
        let expected_ids = collect_ids(&render(&baseline, None).entries);
        for (theme, language, mode, probe_enabled) in [
            (
                ThemePreference::Light,
                LanguagePreference::ZhCn,
                UserMode::Work,
                false,
            ),
            (
                ThemePreference::Dark,
                LanguagePreference::EnUs,
                UserMode::Gaming,
                true,
            ),
            (
                ThemePreference::System,
                LanguagePreference::ZhCn,
                UserMode::Auto,
                false,
            ),
        ]
        .into_iter()
        .cycle()
        .take(24)
        {
            let mut snapshot = baseline.clone();
            snapshot.ui_preferences = UiPreferences {
                theme,
                language,
                menu_hints_enabled: true,
            };
            snapshot.user_mode = mode;
            snapshot.probes[0].enabled = probe_enabled;
            let rendered = render(&snapshot, None);
            assert_eq!(collect_ids(&rendered.entries), expected_ids);
            assert_eq!(snapshot.admission, baseline.admission);
        }
    }

    #[test]
    fn mutation_from_a_non_ui_thread_is_rejected() {
        let snapshot = sample_snapshot();
        let tray = NativeTrayEventLoop::new(NopTransport);
        let result = thread::spawn(move || {
            let mut tray = tray;
            tray.apply(TrayUiUpdate::Snapshot(snapshot))
                .map(|_| ())
                .unwrap_err()
        })
        .join()
        .unwrap();
        assert!(matches!(result, TrayError::WrongUiThread));
    }

    #[derive(Clone)]
    struct FakeTransport {
        response: AgentResponse,
        commands: Rc<RefCell<Vec<AgentCommand>>>,
    }

    impl FakeTransport {
        fn new(response: AgentResponse) -> Self {
            Self {
                response,
                commands: Rc::new(RefCell::new(Vec::new())),
            }
        }

        fn commands(&self) -> Vec<AgentCommand> {
            self.commands.borrow().clone()
        }
    }

    impl AgentTransport for FakeTransport {
        fn call(&self, request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
            self.commands.borrow_mut().push(request.command);
            Ok(IpcResponse {
                protocol_version: IPC_PROTOCOL_VERSION,
                request_id: request.request_id,
                body: IpcResponseBody::Success(Box::new(self.response.clone())),
            })
        }
    }

    struct NopTransport;

    impl AgentTransport for NopTransport {
        fn call(&self, _request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
            unreachable!("rendering does not contact the Agent")
        }
    }

    fn collect_ids(entries: &[TrayMenuEntry]) -> Vec<String> {
        let mut ids = Vec::new();
        for entry in entries {
            match entry {
                TrayMenuEntry::Item(item) => ids.push(item.id.stable_id()),
                TrayMenuEntry::Separator => {}
                TrayMenuEntry::Submenu { id, entries, .. } => {
                    ids.push(id.clone());
                    ids.extend(collect_ids(entries));
                }
            }
        }
        ids
    }

    fn sample_snapshot() -> AgentSnapshot {
        AgentSnapshot {
            schema_version: 1,
            build: BuildProvenance {
                version: "0.1.0-dev".to_owned(),
                commit: "0123456789abcdef".to_owned(),
                channel: "dev".to_owned(),
                target: "synthetic".to_owned(),
            },
            health: AgentHealth::Healthy,
            health_reason_code: Some(ReasonCode::new("host-observed").unwrap()),
            zen: ZenOverride::Disabled,
            user_mode: UserMode::Auto,
            desired_node_state: NodeState::Drained,
            achieved_node_state: None,
            admission: AdmissionDecision {
                allow_new_work: false,
                desired_node_state: NodeState::Drained,
                reason_code: ReasonCode::new("awaiting-auto-policy").unwrap(),
                drain_requested: true,
            },
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            runner_phase: RunnerPhase::Unknown,
            links: vec![LinkSnapshot {
                kind: LinkKind::GithubActions,
                state: LinkState::Unknown,
                reason_code: Some(ReasonCode::new("not-observed").unwrap()),
            }],
            probes: vec![ProbeSnapshot {
                id: ProbeId::new("steam-game").unwrap(),
                enabled: true,
                health: crate::ProbeHealth::Healthy,
                runtime_state: ProbeRuntimeState::Unknown,
                reason_code: Some(ReasonCode::new("not-observed").unwrap()),
            }],
            ui_preferences: UiPreferences::default(),
            effective_ui_preferences: UiPreferences::default()
                .resolve(crate::SystemPreferences::default()),
            start_on_login_preference: false,
            auto_idle_threshold_seconds: 300,
            update_checks_enabled: true,
            resource_policy: crate::ResourcePolicyConfig::default(),
            resource_capabilities: crate::ResourceControlCapabilities::default(),
            active_resource_profile: crate::ResourcePolicyProfileKey::Work,
            active_resource_reason_code: None,
            runner_resource_controls: Vec::new(),
            auto_policy: crate::AutoPolicyConfig::default(),
            auto_policy_status: crate::AutoPolicyStatus::default(),
            policy_history: Vec::new(),
            admission_sync_statuses: Vec::new(),
            mesh_config: crate::MeshConnectorConfig::default(),
            mesh_status: crate::MeshConnectorStatus::default(),
            policy_revision: 1,
            host_metrics: None,
            host_environment: None,
            parent_node_id: None,
            wsl_bridge_status: None,
            supply_budget: crate::SupplyBudgetConfig::default(),
            supply_budget_status: crate::SupplyBudgetStatus::default(),
        }
    }

    #[test]
    fn runners_submenu_toggles_issue_typed_commands_and_localize_labels() {
        use crate::{
            EnrollmentState, ResourceSampleConfidence, RunnerCommandReport,
            RunnerPresentationStatus, RunnerRecordView, RunnerResourceAggregate,
        };

        let report = RunnerCommandReport {
            schema_version: 1,
            read_only: true,
            prepare_only: false,
            applied: false,
            reason_code: None,
            records: vec![RunnerRecordView {
                local_runner_key: "runner-a".to_owned(),
                runner_id: 1,
                expected_runner_name: "fixture".to_owned(),
                desired_enabled: true,
                enrollment_state: EnrollmentState::Enrolled,
                managed_admission: false,
                backend_kind: "user-session".to_owned(),
                presentation_status: RunnerPresentationStatus::Enabled,
                memory_samples: Vec::new(),
                resource_samples: Vec::new(),
                item_applied: None,
                item_reason_code: None,
                observation: None,
                credential_ref_key: None,
            }],
            discovered_keys: Vec::new(),
            same_scope_collisions: 0,
            resource_aggregate: Some(RunnerResourceAggregate {
                sampled_at_unix_ms: 42,
                listener_working_set_bytes: Some(10 * 1024 * 1024),
                worker_working_set_bytes: None,
                instance_count: 1,
                unknown_sample_count: 1,
                confidence: ResourceSampleConfidence::Unknown,
            }),
            partial_failure: false,
            discovered_candidates: Vec::new(),
        };
        let english_snapshot = sample_snapshot();
        let mut chinese_snapshot = sample_snapshot();
        chinese_snapshot.effective_ui_preferences.locale = EffectiveLocale::ZhCn;
        chinese_snapshot.ui_preferences.language = LanguagePreference::ZhCn;

        let english = render(&english_snapshot, Some(&report));
        let chinese = render(&chinese_snapshot, Some(&report));
        assert!(
            collect_ids(&english.entries).contains(&"control.runners.toggle.runner-a".to_owned())
        );
        assert_eq!(collect_ids(&english.entries), collect_ids(&chinese.entries));
        assert_ne!(english.entries, chinese.entries);

        let transport = FakeTransport::new(AgentResponse::Runners(report.clone()));
        let mut tray = NativeTrayEventLoop::new(transport.clone());
        tray.apply(TrayUiUpdate::Snapshot(english_snapshot.clone()))
            .unwrap();
        let result = tray
            .activate(
                &TrayMenuId::RunnerToggle("runner-a".to_owned()),
                &english_snapshot,
            )
            .unwrap();
        assert!(matches!(result, TrayActionResult::Runners(_)));
        assert_eq!(
            transport.commands(),
            vec![AgentCommand::RunnersDisable {
                local_runner_key: "runner-a".to_owned(),
                when_idle: true,
                prepare_only: false,
            }]
        );
        assert_eq!(english_snapshot.admission, sample_snapshot().admission);
        let _ = chinese_snapshot;
    }

    #[test]
    fn tray_multi_runner_entries_preserve_stable_ids_and_distinguish_service_and_session() {
        use crate::{
            EnrollmentState, RunnerCommandReport, RunnerPresentationStatus, RunnerRecordView,
        };

        let report = RunnerCommandReport {
            schema_version: 1,
            read_only: true,
            prepare_only: false,
            applied: false,
            reason_code: None,
            records: vec![
                RunnerRecordView {
                    local_runner_key: "svc-runner".to_owned(),
                    runner_id: 10,
                    expected_runner_name: "fixture-svc".to_owned(),
                    desired_enabled: false,
                    enrollment_state: EnrollmentState::Enrolled,
                    managed_admission: true,
                    backend_kind: "windows-service".to_owned(),
                    presentation_status: RunnerPresentationStatus::Disabled,
                    memory_samples: Vec::new(),
                    resource_samples: Vec::new(),
                    item_applied: None,
                    item_reason_code: None,
                    observation: None,
                    credential_ref_key: None,
                },
                RunnerRecordView {
                    local_runner_key: "sess-runner".to_owned(),
                    runner_id: 20,
                    expected_runner_name: "fixture-sess".to_owned(),
                    desired_enabled: true,
                    enrollment_state: EnrollmentState::Enrolled,
                    managed_admission: false,
                    backend_kind: "user-session".to_owned(),
                    presentation_status: RunnerPresentationStatus::Enabled,
                    memory_samples: Vec::new(),
                    resource_samples: Vec::new(),
                    item_applied: None,
                    item_reason_code: None,
                    observation: None,
                    credential_ref_key: None,
                },
            ],
            discovered_keys: Vec::new(),
            same_scope_collisions: 0,
            resource_aggregate: None,
            partial_failure: false,
            discovered_candidates: Vec::new(),
        };

        let english_snapshot = sample_snapshot();
        let mut chinese_snapshot = sample_snapshot();
        chinese_snapshot.effective_ui_preferences.locale = EffectiveLocale::ZhCn;
        chinese_snapshot.ui_preferences.language = LanguagePreference::ZhCn;

        let english = render(&english_snapshot, Some(&report));
        let chinese = render(&chinese_snapshot, Some(&report));

        assert_eq!(collect_ids(&english.entries), collect_ids(&chinese.entries));
        assert!(
            collect_ids(&english.entries).contains(&"control.runners.toggle.svc-runner".to_owned())
        );
        assert!(collect_ids(&english.entries)
            .contains(&"control.runners.toggle.sess-runner".to_owned()));

        let transport = FakeTransport::new(AgentResponse::Runners(report.clone()));
        let mut tray = NativeTrayEventLoop::new(transport.clone());
        tray.apply(TrayUiUpdate::Snapshot(english_snapshot.clone()))
            .unwrap();

        // 1. Initial refresh populates tray's cached runners report
        let refresh = tray
            .activate(&TrayMenuId::RunnersRefresh, &english_snapshot)
            .unwrap();
        assert!(matches!(refresh, TrayActionResult::Runners(_)));

        // 2. Activating disabled svc-runner issues RunnersEnable
        let action_enable = tray
            .activate(
                &TrayMenuId::RunnerToggle("svc-runner".to_owned()),
                &english_snapshot,
            )
            .unwrap();
        assert!(matches!(action_enable, TrayActionResult::Runners(_)));

        // 3. Activating enabled sess-runner issues RunnersDisable { when_idle: true }
        let action_disable = tray
            .activate(
                &TrayMenuId::RunnerToggle("sess-runner".to_owned()),
                &english_snapshot,
            )
            .unwrap();
        assert!(matches!(action_disable, TrayActionResult::Runners(_)));

        assert_eq!(
            transport.commands(),
            vec![
                AgentCommand::RunnersStatus {
                    local_runner_key: None,
                },
                AgentCommand::RunnersEnable {
                    local_runner_key: "svc-runner".to_owned(),
                    prepare_only: false,
                },
                AgentCommand::RunnersDisable {
                    local_runner_key: "sess-runner".to_owned(),
                    when_idle: true,
                    prepare_only: false,
                }
            ]
        );
    }

    #[test]
    fn runners_partial_failure_banner_and_item_failed_are_localized() {
        use crate::{
            EnrollmentState, RunnerCommandReport, RunnerPresentationStatus, RunnerRecordView,
        };

        let report = RunnerCommandReport {
            schema_version: 1,
            read_only: false,
            prepare_only: false,
            applied: true,
            reason_code: Some(ReasonCode::new("runners-partial-failure").unwrap()),
            records: vec![
                RunnerRecordView {
                    local_runner_key: "runner-a".to_owned(),
                    runner_id: 1,
                    expected_runner_name: "fixture-a".to_owned(),
                    desired_enabled: true,
                    enrollment_state: EnrollmentState::Enrolled,
                    managed_admission: false,
                    backend_kind: "user-session".to_owned(),
                    presentation_status: RunnerPresentationStatus::Enabled,
                    memory_samples: Vec::new(),
                    resource_samples: Vec::new(),
                    item_applied: Some(true),
                    item_reason_code: None,
                    observation: None,
                    credential_ref_key: None,
                },
                RunnerRecordView {
                    local_runner_key: "runner-b".to_owned(),
                    runner_id: 2,
                    expected_runner_name: "fixture-b".to_owned(),
                    desired_enabled: true,
                    enrollment_state: EnrollmentState::Enrolled,
                    managed_admission: false,
                    backend_kind: "user-session".to_owned(),
                    presentation_status: RunnerPresentationStatus::Enabled,
                    memory_samples: Vec::new(),
                    resource_samples: Vec::new(),
                    item_applied: Some(false),
                    item_reason_code: Some(ReasonCode::new("runners-item-failed").unwrap()),
                    observation: None,
                    credential_ref_key: None,
                },
            ],
            discovered_keys: Vec::new(),
            same_scope_collisions: 0,
            resource_aggregate: None,
            partial_failure: true,
            discovered_candidates: Vec::new(),
        };

        let english_snapshot = sample_snapshot();
        let mut chinese_snapshot = sample_snapshot();
        chinese_snapshot.effective_ui_preferences.locale = EffectiveLocale::ZhCn;
        chinese_snapshot.ui_preferences.language = LanguagePreference::ZhCn;

        let english = render(&english_snapshot, Some(&report));
        let chinese = render(&chinese_snapshot, Some(&report));
        assert_eq!(collect_ids(&english.entries), collect_ids(&chinese.entries));
        assert!(
            collect_ids(&english.entries).contains(&"control.runners.status._partial".to_owned())
        );

        fn find_label<'a>(entries: &'a [TrayMenuEntry], id: &TrayMenuId) -> Option<&'a str> {
            for entry in entries {
                match entry {
                    TrayMenuEntry::Item(item) if &item.id == id => {
                        return Some(item.label.as_str())
                    }
                    TrayMenuEntry::Submenu { entries, .. } => {
                        if let Some(label) = find_label(entries, id) {
                            return Some(label);
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        fn any_label(entries: &[TrayMenuEntry], needle: &str) -> bool {
            entries.iter().any(|entry| match entry {
                TrayMenuEntry::Item(item) => item.label.contains(needle),
                TrayMenuEntry::Submenu { entries, .. } => any_label(entries, needle),
                TrayMenuEntry::Separator => false,
            })
        }

        let partial_id = TrayMenuId::RunnerStatus("_partial".to_owned());
        assert_eq!(
            find_label(&english.entries, &partial_id),
            Some("Partial failure — inspect item results")
        );
        assert_eq!(
            find_label(&chinese.entries, &partial_id),
            Some("部分失败 — 请查看单项结果")
        );
        assert!(any_label(&english.entries, "failed"));
        assert!(any_label(&chinese.entries, "失败"));
    }

    #[test]
    fn tray_explains_withdrawal_blocked_without_claiming_achieved_drained() {
        let mut snapshot = sample_snapshot();
        snapshot.admission_control = AdmissionControlSnapshot {
            desired: DesiredAdmissionState::Drained,
            lifecycle: AdmissionLifecycleState::WithdrawalBlocked,
            selector: AdmissionSelectorState::Present,
            exact_runner_identity: ExactRunnerIdentityState::Verified,
            reserved_label_ownership: ReservedLabelOwnershipState::Verified,
            active_bound_worker: true,
            reason_code: Some(ReasonCode::new("admission-api-unavailable").unwrap()),
            retry: None,
        };
        snapshot.achieved_node_state = None;

        let rendered = render(&snapshot, None);
        assert!(rendered.tooltip.contains("WITHDRAWAL_BLOCKED"));
        let capacity = rendered
            .entries
            .iter()
            .find(|entry| {
                matches!(entry, TrayMenuEntry::Item(item) if item.id == TrayMenuId::Capacity)
            })
            .expect("capacity entry must be present");
        let TrayMenuEntry::Item(capacity) = capacity else {
            panic!("capacity entry must be an item");
        };
        assert!(capacity.label.contains("WITHDRAWAL_BLOCKED"));
        assert!(capacity.label.contains("admission-api-unavailable"));
    }
}
