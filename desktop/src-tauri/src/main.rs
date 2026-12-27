#![cfg_attr(windows, windows_subsystem = "windows")]

use runnermesh::{
    AgentCommand, AgentResponse, AutoPolicyConfig, AutoPolicySimulationInput, InventorySource,
    IpcClient, IpcEndpoint, IpcRequest, IpcResponseBody, MeshConnectorConfig, ProbeId,
    ResourcePolicyConfig, SupplyBudgetConfig, UiPreferences, UserMode, ZenOverride,
};
use serde::Deserialize;
use std::{path::PathBuf, time::Duration};
use tauri::Manager;

mod host_metrics;
mod mesh;
mod tray;
/// WebView commands are intentionally narrower than the Agent IPC protocol.
/// Owner authorization, service vouchers, and shell execution are absent.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
enum DesktopAction {
    Snapshot,
    Doctor,
    Registry,
    Runners,
    Discover {
        runner_home: Option<PathBuf>,
    },
    Inventory {
        directory: bool,
    },
    InventoryStatuses {
        directory: bool,
    },
    RegisteredServiceStatuses,
    RetryInventorySource {
        source: InventorySource,
    },
    Locations {
        key: String,
    },
    Enroll {
        key: String,
        prepare: bool,
    },
    Enable {
        key: String,
    },
    Disable {
        key: String,
    },
    DisableAll,
    Reconcile {
        key: String,
    },
    Forget {
        key: String,
    },
    ConfigureAdmission {
        key: String,
        managed_admission: bool,
        credential_key: Option<String>,
        credential_provider: Option<String>,
        prepare: bool,
    },
    Mode {
        mode: UserMode,
    },
    Zen {
        zen: ZenOverride,
    },
    Probe {
        probe_id: ProbeId,
        enabled: bool,
    },
    Preferences {
        ui_preferences: UiPreferences,
    },
    StartOnLogin {
        enabled: bool,
    },
    IdleThreshold {
        seconds: u64,
    },
    UpdateChecks {
        enabled: bool,
    },
    SetResourcePolicy {
        policy: ResourcePolicyConfig,
    },
    ResetResourcePolicy,
    ReverifyResourceControl,
    SetAutoPolicy {
        policy: AutoPolicyConfig,
    },
    ResetAutoPolicy,
    SimulateAutoPolicy {
        input: AutoPolicySimulationInput,
    },
    NodeSnapshot,
    SetMeshConfig {
        config: MeshConnectorConfig,
    },
    ResetMeshConfig,
    SetSupplyBudget {
        budget: SupplyBudgetConfig,
    },
    ResetSupplyBudgetCounters,
    RunnerOnboarding,
    LocalInsights,
    CheckUpdates,
    OpenConfig,
    OpenData,
    OpenLogs,
    ExitAfterDrain,
}

impl DesktopAction {
    fn into_agent_command(self) -> Result<AgentCommand, String> {
        Ok(match self {
            DesktopAction::Snapshot => AgentCommand::GetSnapshot,
            DesktopAction::Doctor => AgentCommand::RunDoctor,
            DesktopAction::Registry => AgentCommand::RunnersList,
            DesktopAction::Runners => AgentCommand::RunnersStatus {
                local_runner_key: None,
            },
            DesktopAction::Discover { runner_home: None } => AgentCommand::RunnersDiscover,
            DesktopAction::Discover {
                runner_home: Some(runner_home),
            } => AgentCommand::RunnersDiscoverAt { runner_home },
            DesktopAction::Inventory { directory } => {
                AgentCommand::GetRunnerInventory { directory }
            }
            DesktopAction::InventoryStatuses { directory } => {
                AgentCommand::GetInventoryStatuses { directory }
            }
            DesktopAction::RegisteredServiceStatuses => AgentCommand::GetRegisteredServiceStatuses,
            DesktopAction::RetryInventorySource { source } => {
                AgentCommand::RetryInventorySource { source }
            }
            DesktopAction::Locations { key } => AgentCommand::RunnersLocations {
                local_runner_key: key,
            },
            DesktopAction::Enroll { key, prepare } => AgentCommand::RunnersEnrollDisabled {
                local_runner_key: key,
                prepare_only: prepare,
            },
            DesktopAction::Enable { key } => AgentCommand::RunnersEnable {
                local_runner_key: key,
                prepare_only: false,
            },
            DesktopAction::Disable { key } => AgentCommand::RunnersDisable {
                local_runner_key: key,
                when_idle: true,
                prepare_only: false,
            },
            DesktopAction::DisableAll => AgentCommand::RunnersDisableAll {
                when_idle: true,
                prepare_only: false,
            },
            DesktopAction::Reconcile { key } => AgentCommand::RunnersReconcile {
                local_runner_key: key,
                prepare_only: false,
            },
            DesktopAction::Forget { key } => AgentCommand::RunnersForget {
                local_runner_key: key,
                prepare_only: false,
            },
            DesktopAction::ConfigureAdmission {
                key,
                managed_admission,
                credential_key,
                credential_provider,
                prepare,
            } => {
                // Reject any Some(_) on disable before trimming — empty/whitespace
                // must not slip past as "absent".
                if !managed_admission && (credential_key.is_some() || credential_provider.is_some())
                {
                    return Err(
                        "closing managed admission must not include credential fields".to_owned(),
                    );
                }
                let credential_ref = if managed_admission {
                    let key_name = credential_key
                        .as_ref()
                        .map(|value| value.trim())
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| "managed admission requires a credential key".to_owned())?;
                    if runnermesh::looks_like_secret_token(key_name) {
                        return Err(
                            "credential key looks like a secret token; use a credential manager name".to_owned(),
                        );
                    }
                    let provider = credential_provider.unwrap_or_else(|| {
                        runnermesh::WINDOWS_CREDENTIAL_MANAGER_PROVIDER.to_owned()
                    });
                    Some(
                        runnermesh::CredentialReference::new(provider, key_name.to_owned())
                            .map_err(|_| "credential reference is invalid".to_owned())?,
                    )
                } else {
                    None
                };
                AgentCommand::RunnersConfigureAdmission {
                    local_runner_key: key,
                    managed_admission,
                    credential_ref,
                    prepare_only: prepare,
                }
            }
            DesktopAction::Mode { mode } => AgentCommand::SetMode { mode },
            DesktopAction::Zen { zen } => AgentCommand::SetZen { zen },
            DesktopAction::Probe { probe_id, enabled } => {
                AgentCommand::SetProbeEnabled { probe_id, enabled }
            }
            DesktopAction::Preferences { ui_preferences } => {
                AgentCommand::SetUiPreferences { ui_preferences }
            }
            DesktopAction::StartOnLogin { enabled } => {
                AgentCommand::SetStartOnLoginPreference { enabled }
            }
            DesktopAction::IdleThreshold { seconds } => {
                AgentCommand::SetAutoIdleThreshold { seconds }
            }
            DesktopAction::UpdateChecks { enabled } => {
                AgentCommand::SetUpdateChecksEnabled { enabled }
            }
            DesktopAction::SetResourcePolicy { policy } => {
                AgentCommand::SetResourcePolicy { policy }
            }
            DesktopAction::ResetResourcePolicy => AgentCommand::ResetResourcePolicyDefaults,
            DesktopAction::ReverifyResourceControl => AgentCommand::ReverifyResourceControl,
            DesktopAction::SetAutoPolicy { policy } => AgentCommand::SetAutoPolicy { policy },
            DesktopAction::ResetAutoPolicy => AgentCommand::ResetAutoPolicyDefaults,
            DesktopAction::SimulateAutoPolicy { input } => {
                AgentCommand::SimulateAutoPolicy { input }
            }
            DesktopAction::NodeSnapshot => AgentCommand::GetNodeSnapshot,
            DesktopAction::SetMeshConfig { config } => AgentCommand::SetMeshConfig { config },
            DesktopAction::ResetMeshConfig => AgentCommand::ResetMeshConfig,
            DesktopAction::SetSupplyBudget { budget } => AgentCommand::SetSupplyBudget { budget },
            DesktopAction::ResetSupplyBudgetCounters => AgentCommand::ResetSupplyBudgetCounters,
            DesktopAction::RunnerOnboarding => AgentCommand::GetRunnerOnboarding,
            DesktopAction::LocalInsights => AgentCommand::GetLocalInsights,
            DesktopAction::CheckUpdates => AgentCommand::CheckForUpdates,
            DesktopAction::OpenConfig => AgentCommand::OpenConfig,
            DesktopAction::OpenData => AgentCommand::OpenDataDirectory,
            DesktopAction::OpenLogs => AgentCommand::OpenLogs,
            DesktopAction::ExitAfterDrain => AgentCommand::ExitAfterDrain,
        })
    }
}

pub(crate) struct DesktopConnection {
    endpoint: Option<IpcEndpoint>,
    pub(crate) sandbox: bool,
    start_in_tray: bool,
    owns_tray: bool,
}

#[cfg(windows)]
#[derive(Default)]
struct DesktopTrayOwnerState(std::sync::Mutex<Option<runnermesh::DesktopTrayOwnerGuard>>);

#[cfg(windows)]
impl DesktopTrayOwnerState {
    fn is_holding_tray(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .is_some()
    }
}

#[cfg(not(windows))]
#[derive(Default)]
struct DesktopTrayOwnerState;

#[cfg(not(windows))]
impl DesktopTrayOwnerState {
    fn is_holding_tray(&self) -> bool {
        false
    }
}

#[cfg(windows)]
fn acquire_desktop_tray_with_dekker(
    endpoint: &IpcEndpoint,
    wait_timeout: Duration,
) -> Result<Option<runnermesh::DesktopTrayOwnerGuard>, String> {
    let Some(guard) =
        runnermesh::DesktopTrayOwnerGuard::acquire(endpoint).map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    // Dekker mutual exclusion: Desktop has published its active event via
    // `guard`; now wait for any live Agent to tear down its native tray icon.
    // If Agent does not release within `wait_timeout`, drop `guard` and fall
    // back to window-only so two tray icons are never displayed.
    if !runnermesh::wait_for_agent_native_tray_release(endpoint, wait_timeout) {
        drop(guard);
        return Ok(None);
    }
    Ok(Some(guard))
}

fn should_create_desktop_tray(sandbox: bool, marker_enabled: bool) -> bool {
    sandbox || marker_enabled
}

fn installed_desktop_tray_enabled() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(install_root) = exe.parent().and_then(|bin| bin.parent()) else {
        return false;
    };
    runnermesh::Installation::new(install_root)
        .is_desktop_tray_enabled()
        .unwrap_or(false)
}

impl DesktopConnection {
    fn from_args() -> Result<Self, &'static str> {
        let mut args = std::env::args().skip(1);
        if let Some(flag) = args.next() {
            if flag == "--start-in-tray" && args.next().is_none() {
                let owns_tray = should_create_desktop_tray(false, installed_desktop_tray_enabled());
                return Ok(Self {
                    endpoint: None,
                    sandbox: false,
                    start_in_tray: true,
                    owns_tray,
                });
            }
            if cfg!(debug_assertions) && flag == "--sandbox" {
                let scope = args.next().ok_or("missing sandbox ID")?;
                if scope.len() == 32
                    && scope.bytes().all(|byte| byte.is_ascii_hexdigit())
                    && args.next().is_none()
                {
                    return Ok(Self {
                        endpoint: Some(IpcEndpoint::for_test_scope(format!(
                            "rm-ui-fixture-{scope}"
                        ))),
                        sandbox: true,
                        start_in_tray: false,
                        owns_tray: true,
                    });
                }
            }
            return Err("unexpected RunnerMesh Desktop arguments");
        }
        let owns_tray = should_create_desktop_tray(false, installed_desktop_tray_enabled());
        Ok(Self {
            endpoint: None,
            sandbox: false,
            start_in_tray: false,
            owns_tray,
        })
    }
}

#[tauri::command]
fn is_sandbox(connection: tauri::State<'_, DesktopConnection>) -> bool {
    connection.sandbox
}

#[tauri::command]
async fn cached_inventory(
    connection: tauri::State<'_, DesktopConnection>,
) -> Result<runnermesh::RunnerInventory, String> {
    if connection.sandbox {
        return Ok(runnermesh::RunnerInventory::default());
    }
    tauri::async_runtime::spawn_blocking(runnermesh::RunnerInventory::load_installed_cache)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn agent(
    action: DesktopAction,
    connection: tauri::State<'_, DesktopConnection>,
) -> Result<AgentResponse, String> {
    let endpoint = connection.resolve_endpoint()?;
    tauri::async_runtime::spawn_blocking(move || {
        let timeout = if matches!(
            &action,
            DesktopAction::Discover { .. }
                | DesktopAction::RetryInventorySource { .. }
                | DesktopAction::InventoryStatuses { .. }
                | DesktopAction::RegisteredServiceStatuses
        ) {
            15
        } else {
            3
        };
        request_agent(
            &endpoint,
            action.into_agent_command()?,
            Duration::from_secs(timeout),
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

impl DesktopConnection {
    pub(crate) fn resolve_endpoint(&self) -> Result<IpcEndpoint, String> {
        self.endpoint.clone().map_or_else(
            || IpcEndpoint::for_current_user().map_err(|error| error.to_string()),
            Ok,
        )
    }
}

pub(crate) fn request_agent(
    endpoint: &IpcEndpoint,
    command: AgentCommand,
    timeout: Duration,
) -> Result<AgentResponse, String> {
    let client = IpcClient::new(endpoint.clone(), timeout);
    let request = IpcRequest::new(command);
    let request_id = request.request_id;
    let response = client.call(request).map_err(|error| error.to_string())?;
    if response.request_id != request_id {
        return Err("unexpected Agent reply correlation".into());
    }
    match response.body {
        IpcResponseBody::Success(response) => Ok(*response),
        IpcResponseBody::Failure(error) => Err(error.reason_code.to_string()),
    }
}

#[tauri::command]
async fn check_for_updates(
    channel_url: Option<String>,
    allow_insecure_loopback: bool,
) -> Result<runnermesh::UpdateCheckResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        runnermesh::check_release_channel(channel_url.as_deref(), allow_insecure_loopback)
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
async fn runner_setup_scaffold(
    connection: tauri::State<'_, DesktopConnection>,
    target_dir: String,
    apply: bool,
) -> Result<runnermesh::RunnerSetupReport, String> {
    if apply && connection.sandbox {
        return Err("runner setup scaffold apply is disabled in sandbox mode".to_owned());
    }
    tauri::async_runtime::spawn_blocking(move || {
        runnermesh::prepare_or_apply_user_session_setup(&runnermesh::RunnerSetupRequest {
            target_dir: std::path::PathBuf::from(target_dir),
            runner_archive: None,
            expected_sha256: None,
            apply,
        })
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn workflow_audit_path(path: String) -> Result<runnermesh::WorkflowAuditReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        runnermesh::audit_workflow_path(std::path::Path::new(&path))
    })
    .await
    .map_err(|err| err.to_string())?
}

#[tauri::command]
async fn workflow_init_templates(
    connection: tauri::State<'_, DesktopConnection>,
    output_dir: String,
    preset: String,
    force: bool,
) -> Result<runnermesh::WorkflowInitReport, String> {
    if connection.sandbox {
        return Err("workflow init writes are disabled in sandbox mode".to_owned());
    }
    let parsed_preset = runnermesh::WorkflowInitPreset::parse(&preset)
        .ok_or_else(|| format!("unsupported workflow preset: {preset}"))?;
    tauri::async_runtime::spawn_blocking(move || {
        runnermesh::init_workflow_templates(std::path::Path::new(&output_dir), parsed_preset, force)
    })
    .await
    .map_err(|err| err.to_string())?
}

fn main() {
    let connection = DesktopConnection::from_args().expect("valid desktop arguments");
    let mut builder = tauri::Builder::default();
    if !connection.sandbox {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().skip(1).any(|arg| arg == "--start-in-tray") {
                let _ = tray::show_main(app, None);
            }
        }));
    }
    builder
        .manage(connection)
        .manage(DesktopTrayOwnerState::default())
        .manage(tray::TrayState::default())
        .manage(host_metrics::HostMetricsSource::default())
        .setup(|app| {
            let state = app.state::<DesktopConnection>();
            if state.owns_tray {
                #[cfg(windows)]
                let acquired_guard = if !state.sandbox {
                    let endpoint = match &state.endpoint {
                        Some(endpoint) => endpoint.clone(),
                        None => {
                            IpcEndpoint::for_current_user().map_err(|error| error.to_string())?
                        }
                    };
                    match acquire_desktop_tray_with_dekker(&endpoint, Duration::from_millis(1500))?
                    {
                        Some(guard) => Some(guard),
                        None => {
                            // Another live Desktop already owns the tray mutex OR a live
                            // Agent did not release its native tray within the timeout;
                            // fall back cleanly to window-only so 2 trays are never shown.
                            tray::show_main(app.handle(), None)?;
                            return Ok(());
                        }
                    }
                } else {
                    None
                };
                tray::create_tray(app.handle())?;
                #[cfg(windows)]
                if let Some(guard) = acquired_guard {
                    *app.state::<DesktopTrayOwnerState>()
                        .0
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner()) = Some(guard);
                }
                if !state.start_in_tray {
                    tray::show_main(app.handle(), None)?;
                }
            } else {
                // Marker disabled: never acquire the tray mutex or create a duplicate
                // second tray icon; open the main window cleanly even if --start-in-tray
                // was passed.
                tray::show_main(app.handle(), None)?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    let state = window.state::<DesktopConnection>();
                    let holding_tray = window.state::<DesktopTrayOwnerState>().is_holding_tray();
                    if !state.sandbox && holding_tray {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            agent,
            is_sandbox,
            cached_inventory,
            host_metrics::host_metrics,
            tray::tray_snapshot,
            tray::open_tray_destination,
            tray::take_navigation,
            tray::tray_bounds,
            tray::fit_tray,
            tray::close_tray,
            mesh::mesh_viewer_config,
            mesh::save_mesh_viewer_config,
            mesh::mesh_health,
            mesh::mesh_test_connection,
            mesh::mesh_prompt_import_viewer,
            mesh::mesh_prompt_import_manager,
            mesh::mesh_disconnect_viewer,
            mesh::mesh_prepare_node_identity,
            mesh::mesh_prompt_register_node,
            mesh::mesh_nodes,
            mesh::mesh_node_detail,
            mesh::mesh_node_history,
            mesh::mesh_node_commands,
            mesh::mesh_send_remote_command,
            mesh::mesh_coordination_status,
            mesh::mesh_update_coordination_policy,
            mesh::mesh_evaluate_coordination,
            mesh::mesh_insights,
            mesh::mesh_alerts_status,
            check_for_updates,
            runner_setup_scaffold,
            workflow_audit_path,
            workflow_init_templates
        ])
        .run(tauri::generate_context!())
        .expect("start RunnerMesh desktop");
}

#[cfg(test)]
mod tray_ownership_tests {
    use super::{should_create_desktop_tray, DesktopAction};

    #[test]
    fn desktop_only_creates_tray_when_marker_active_or_sandbox() {
        assert!(!should_create_desktop_tray(false, false));
        assert!(should_create_desktop_tray(false, true));
        assert!(should_create_desktop_tray(true, false));
        assert!(should_create_desktop_tray(true, true));
    }

    #[test]
    fn configure_admission_rejects_provider_only_disable_before_ipc() {
        let err = DesktopAction::ConfigureAdmission {
            key: "runner-a".to_owned(),
            managed_admission: false,
            credential_key: None,
            credential_provider: Some("windows-credential-manager".to_owned()),
            prepare: false,
        }
        .into_agent_command()
        .expect_err("provider-only disable must fail closed");
        assert!(err.contains("credential"));
    }

    #[test]
    fn configure_admission_rejects_empty_and_whitespace_credential_on_disable() {
        let empty = DesktopAction::ConfigureAdmission {
            key: "runner-a".to_owned(),
            managed_admission: false,
            credential_key: Some(String::new()),
            credential_provider: None,
            prepare: false,
        }
        .into_agent_command()
        .expect_err("empty credential_key on disable must fail before trim");
        assert!(empty.contains("credential"));

        let whitespace = DesktopAction::ConfigureAdmission {
            key: "runner-a".to_owned(),
            managed_admission: false,
            credential_key: Some("   ".to_owned()),
            credential_provider: None,
            prepare: false,
        }
        .into_agent_command()
        .expect_err("whitespace credential_key on disable must fail before trim");
        assert!(whitespace.contains("credential"));

        let empty_provider = DesktopAction::ConfigureAdmission {
            key: "runner-a".to_owned(),
            managed_admission: false,
            credential_key: None,
            credential_provider: Some(String::new()),
            prepare: false,
        }
        .into_agent_command()
        .expect_err("empty credential_provider on disable must fail before trim");
        assert!(empty_provider.contains("credential"));
    }

    #[test]
    fn configure_admission_rejects_pat_shaped_enable_key_before_ipc() {
        let err = DesktopAction::ConfigureAdmission {
            key: "runner-a".to_owned(),
            managed_admission: true,
            credential_key: Some(["ghp", "example_key"].join("_")),
            credential_provider: Some("windows-credential-manager".to_owned()),
            prepare: false,
        }
        .into_agent_command()
        .expect_err("PAT-shaped enable key must fail before Agent IPC");
        assert!(err.contains("secret token") || err.contains("credential"));
    }

    #[test]
    fn resource_policy_desktop_actions_map_to_agent_commands() {
        use super::{AgentCommand, ResourcePolicyConfig};
        let policy = ResourcePolicyConfig::default();
        let set_cmd = DesktopAction::SetResourcePolicy {
            policy: policy.clone(),
        }
        .into_agent_command()
        .expect("set-resource-policy must map cleanly");
        assert_eq!(set_cmd, AgentCommand::SetResourcePolicy { policy });
        assert_eq!(
            DesktopAction::ResetResourcePolicy
                .into_agent_command()
                .unwrap(),
            AgentCommand::ResetResourcePolicyDefaults
        );
        assert_eq!(
            DesktopAction::ReverifyResourceControl
                .into_agent_command()
                .unwrap(),
            AgentCommand::ReverifyResourceControl
        );
    }

    #[test]
    fn auto_policy_and_node_snapshot_desktop_actions_map_to_agent_commands() {
        use super::{AgentCommand, AutoPolicyConfig, AutoPolicySimulationInput};
        use runnermesh::{
            HardSafetyState, PowerSourceState, UserMode, WorkstationSessionState, ZenOverride,
        };
        let policy = AutoPolicyConfig::default();
        assert_eq!(
            DesktopAction::SetAutoPolicy {
                policy: policy.clone(),
            }
            .into_agent_command()
            .unwrap(),
            AgentCommand::SetAutoPolicy { policy }
        );
        assert_eq!(
            DesktopAction::ResetAutoPolicy.into_agent_command().unwrap(),
            AgentCommand::ResetAutoPolicyDefaults
        );
        let sim_input = AutoPolicySimulationInput {
            user_mode: UserMode::Auto,
            zen: ZenOverride::Disabled,
            hard_safety: HardSafetyState::Clear,
            idle_seconds: Some(360),
            foreground_executable: None,
            running_executables: Vec::new(),
            steam_app_active: Some(false),
            power_source: PowerSourceState::Ac,
            battery_percent: None,
            session_state: WorkstationSessionState::Unlocked,
            recently_resumed: false,
            evidence_stale: false,
            draft_auto_policy: None,
            simulated_unix_ms: None,
        };
        assert_eq!(
            DesktopAction::SimulateAutoPolicy {
                input: sim_input.clone(),
            }
            .into_agent_command()
            .unwrap(),
            AgentCommand::SimulateAutoPolicy { input: sim_input }
        );
        assert_eq!(
            DesktopAction::NodeSnapshot.into_agent_command().unwrap(),
            AgentCommand::GetNodeSnapshot
        );
    }

    #[cfg(windows)]
    #[test]
    fn dekker_wait_timeout_drops_desktop_guard_and_refuses_duplicate_tray() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let endpoint = runnermesh::IpcEndpoint::for_test_scope(format!("dekker-timeout-{nonce}"));
        let _agent_tray = runnermesh::AgentNativeTrayGuard::acquire(&endpoint).unwrap();

        let acquired =
            super::acquire_desktop_tray_with_dekker(&endpoint, Duration::from_millis(40)).unwrap();
        assert!(
            acquired.is_none(),
            "Desktop must refuse tray creation when Agent does not release within timeout"
        );
        assert!(
            !runnermesh::is_desktop_tray_owner_held(&endpoint),
            "Desktop must drop DesktopTrayOwnerGuard cleanly on timeout"
        );
    }
}
