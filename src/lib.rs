//! Stable domain contracts for RunnerMesh.

mod admission;
mod agent;
#[cfg(windows)]
pub mod agent_runtime;
mod async_admission;
mod auto_policy;
pub mod budget_guard;
pub mod budget_ledger;
mod cli;
mod credential;
mod github_transport;
pub mod gpu_probe;
mod h1_artifact;
mod h1_live;
mod host;
pub mod host_bridge;
mod host_metrics;
mod hux2_synthetic;
mod hux_sandbox;
pub mod insights;
mod installation;
mod ipc;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod linux_agent_runtime;
pub mod linux_credential;
pub mod linux_resource_control;
pub mod linux_runner_observer;
pub mod linux_workstation_probes;
pub mod linux_wsl_bridge;
mod lrm_integration;
mod mesh_client;
mod mesh_connector;
mod mesh_onboarding;
mod model;
pub mod node_profile;
mod node_snapshot;
mod observability;
mod package;
mod policy;
mod probe;
mod process_snapshot;
mod qualification;
mod resource_control;
mod resource_policy_probe;
mod runner_commands;
mod runner_discovery;
mod runner_inventory;
mod runners_admission_config;
#[cfg(windows)]
mod service_inventory;
pub use runner_inventory::{
    InventoryEntry, InventoryResource, InventoryRetryResult, InventoryServiceState,
    InventorySource, InventoryStatus, ProcessRetryEvidence, RunnerInventory,
};
mod runner_observer;
pub mod runner_onboarding;
mod runner_reconcile;
mod runner_registry;
mod runner_resource;
mod runner_service_backend;
mod runner_session_backend;
pub mod runner_setup;
mod runtime;
mod runtime_binding;
mod scoped_admission_sim;
mod service_control_contract;
mod supervisor;
mod tray;
#[cfg(unix)]
pub mod unix_tls;
mod update;
pub mod update_check;
#[cfg(windows)]
mod windows_github;
#[cfg(windows)]
pub mod windows_preferences;
mod windows_runner_discovery;
mod windows_scm_executor;
#[cfg(windows)]
pub mod windows_supervisor;
#[cfg(windows)]
pub mod windows_tray_theme;
pub mod workflow_audit;

pub use admission::{
    looks_like_secret_token, AdmissionAgentReconciler, AdmissionBackendError, AdmissionBinding,
    AdmissionControlBackend, AdmissionControlSnapshot, AdmissionController,
    AdmissionLifecycleState, AdmissionSelectorState, CredentialLease, CredentialProvider,
    CredentialReference, DesiredAdmissionState, ExactRunnerIdentityState, GithubHttpRequest,
    GithubHttpResponse, GithubHttpTransport, GithubRestAdmissionBackend, GithubTransportError,
    HttpMethod, LocalAdmissionEvidence, RegistrationScope, RemoteAdmissionObservation,
    ReservedLabelOwnership, ReservedLabelOwnershipState, RetryDirective, RetryPolicy,
    RESERVED_ADMISSION_LABEL,
};
pub use agent::{
    is_verified_idle_disabled_external_service, AdmissionBackendFactory,
    AdmissionCoordinatorFactory, AdmissionSelectorObservation, AgentConfig, AgentCore,
    AgentCoreError, AgentObservation, AgentObserver, AgentReconciler,
    AuthoritativeMultiRunnerLifecycleBackend, BoundRunnerAdmissionCoordinator, ConfigStore,
    ConfigStoreError, FileConfigStore, GatedUserSessionProcessTransport,
    InProcessAdmissionCoordinator, InertUserSessionProcessTransport, LiveSessionExecutionGate,
    MemoryConfigStore, MultiRunnerAdmissionCoordinator, MultiRunnerLifecycleBackend,
    MultiRunnerSessionCoordinator, SandboxMultiRunnerLifecycleBackend,
    SimulatedUserSessionProcessTransport, StandardSessionCoordinator, SyntheticSessionTestGrant,
    UserSessionProcessTransport, CONFIG_SCHEMA_VERSION,
};
#[cfg(windows)]
pub use agent_runtime::{
    finish_agent_session, handle_agent_entrypoint_result, AgentRunError, EntrypointExit,
    InstalledAgentRuntimeSession,
};
pub use async_admission::{
    scope_fingerprint, AdmissionSyncState, BackgroundAdmissionCoordinator, DesiredSelectorIntent,
    RunnerAdmissionSyncStatus,
};
pub use auto_policy::{
    simulate_auto_policy, AutoEngineMode, AutoPolicyConfig, AutoPolicySimulationInput,
    AutoPolicySimulationResult, AutoPolicyStatus, BatteryPolicyConfig, EffectiveActivityContext,
    HighPerformanceTarget, IntelligentAutoEngine, PolicyDecisionEvent, PolicyEvaluation,
    PowerContextSummary, PressurePolicyConfig, SessionContextSummary, MAX_EVIDENCE_STALE_SECONDS,
    MAX_GAME_EXIT_COOLDOWN_SECONDS, MAX_IDLE_ADMISSION_SECONDS, MAX_LOW_BATTERY_PERCENT,
    MAX_POLICY_HISTORY_EVENTS, MAX_PRESSURE_COOLDOWN_SECONDS, MAX_PRESSURE_THRESHOLD_PERCENT,
    MAX_PROTECT_DEBOUNCE_SECONDS, MAX_RESUME_REVERIFY_SECONDS, MIN_EVIDENCE_STALE_SECONDS,
    MIN_GAME_EXIT_COOLDOWN_SECONDS, MIN_IDLE_ADMISSION_SECONDS, MIN_LOW_BATTERY_PERCENT,
    MIN_PRESSURE_THRESHOLD_PERCENT, MIN_PROTECT_DEBOUNCE_SECONDS, MIN_RESUME_REVERIFY_SECONDS,
};
pub use budget_guard::{
    local_day_key, SupplyBudgetConfig, SupplyBudgetState, SupplyBudgetStatus, SupplyBudgetTracker,
    DEFAULT_COOLDOWN_MINUTES, DEFAULT_DAILY_CI_MINUTES_BUDGET, DEFAULT_MAX_CONTINUOUS_BUSY_MINUTES,
    MAX_CONTINUOUS_BUSY_MINUTES, MAX_COOLDOWN_MINUTES, MAX_DAILY_CI_MINUTES_BUDGET,
};
pub use budget_ledger::{
    load_budget_ledger, save_budget_ledger, DailyContributionRecord, LocalContributionLedger,
    BUDGET_LEDGER_SCHEMA_VERSION, MAX_LEDGER_DAYS,
};
pub use cli::{execute_cli, parse_cli, AgentTransport, CliCommand, CliError, LocalAgentTransport};
#[cfg(windows)]
pub(crate) use credential::WindowsCredentialManagerProvider;
pub use credential::{
    CredentialProviderAdapter, CredentialStore, CredentialStoreError,
    WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
};
#[cfg(windows)]
pub(crate) use github_transport::{
    GithubApiTransport, GithubWireClient, GithubWireError, GithubWireRequest, GithubWireResponse,
    GITHUB_API_HOST, GITHUB_API_USER_AGENT,
};
pub use gpu_probe::{
    aggregate_gpu_engine_samples, parse_drm_gpu_busy_percent, read_linux_drm_gpu_busy,
    GpuProbeSampler, GpuSample,
};
pub use h1_artifact::{assess_h1_artifacts, H1ArtifactAssessment};
pub use h1_live::{
    collect_h1_live_readiness, observe_github_admission_readiness, verify_h1_routing,
    verify_repository_runner_access, verify_trusted_workflow, ExactLocalBindingObservation,
    ExactLocalBindingSource, ExactLocalRunnerBinding, FilesystemExactLocalBindingSource,
    GithubAdmissionReadiness, H1LiveBinding, H1LiveReadinessCollection, H1LiveReadinessInputs,
    LocalIdentityOwnershipVerifier, OpaqueIdentityReference, RepositoryRunnerAccessObservation,
    RestoreReadinessBinding, RouteState, TrustedWorkflowBinding, TrustedWorkflowObservation,
    WorkflowPresence,
};
#[cfg(windows)]
pub(crate) use h1_live::{GithubRepositoryAccessClient, GithubWorkflowClient};
pub use host::{
    AdoptionRefusal, ExistingListenerAdoption, HostEvidence, HostHealth, HostSnapshot, HostSource,
    RecoveryDirective, RecoveryObservation, RecoveryReconstructor, RecoverySnapshot,
    RecoverySource, RecoveryTrigger, SessionState, WindowsHostSource,
};
pub use host_bridge::{
    write_host_activity_hint_atomic, HostActivityHint, DEFAULT_HOST_HINT_TTL_SECS,
    HOST_ACTIVITY_HINT_FILENAME, HOST_ACTIVITY_HINT_SCHEMA_VERSION, MAX_HOST_HINT_BYTES,
    MAX_HOST_HINT_TTL_SECS, MIN_HOST_HINT_TTL_SECS,
};
pub use host_metrics::{
    compute_cpu_utilization_percent, parse_macos_vm_stat_available_mib, parse_proc_loadavg_1m_x100,
    parse_proc_stat_cpu_line, HostMetricsSample, HostMetricsSampler,
};
pub use hux2_synthetic::{
    run_hux2_synthetic_failure_matrix, run_hux2_synthetic_happy_path, Hux2SyntheticReceipt,
    SyntheticDisposition,
};
pub use hux_sandbox::{
    assert_registry_intent_round_trip, prepare_two_runner_sandbox, HuxSandboxLayout,
};
pub use insights::{
    build_local_insights, build_local_insights_with_ledger, render_local_insights_text,
    LocalInsightsSummary, LOCAL_INSIGHTS_SCHEMA_VERSION,
};
#[cfg(windows)]
pub use installation::WindowsUserStartupBackend;
pub use installation::{
    manifest_for_payload, AutostartBackend, AutostartChange, AutostartEntry, InstallError,
    InstallReceipt, Installation, InstallationState, SandboxAutostartBackend, UninstallReceipt,
    VersionManifest, DESKTOP_TRAY_MARKER_BYTES, DESKTOP_TRAY_MARKER_FILE,
};
pub use ipc::{
    is_desktop_tray_owner_held, wait_for_agent_native_tray_release, wake_listener, IpcClient,
    IpcEndpoint, IpcError, IpcErrorCode, IpcRequest, IpcResponse, IpcResponseBody, IpcServer,
    IpcTransportError, IPC_LEGACY_READ_ONLY_PROTOCOL_VERSION, IPC_PROTOCOL_VERSION,
};
#[cfg(windows)]
pub use ipc::{AgentNativeTrayGuard, DesktopTrayOwnerGuard, VerifiedAgentConnection};
pub use linux_credential::{
    default_linux_credential_dir, validate_protected_credential_key, LinuxMeshCredentialStore,
    LinuxProtectedFileCredentialProvider, ProtectedFileCredentialStore,
    LINUX_PROTECTED_FILE_PROVIDER,
};
pub use linux_workstation_probes::{
    parse_loginctl_session_output, parse_macos_hid_idle_ns, parse_macos_pmset_batt,
    probe_linux_workstation_power, probe_linux_workstation_session, read_linux_power_supply_dir,
};
pub use linux_wsl_bridge::{
    evaluate_wsl_host_hint, read_host_activity_hint_readonly, WslHostBridgeConfig,
    WslHostBridgeEvaluation, WslHostBridgeStatus,
};
pub use lrm_integration::{
    run_lrm_synthetic_matrix, LrmOwnerPrepReceipt, LrmPrepDisposition, LrmSyntheticMatrixReport,
    LrmSyntheticMatrixRow, LRM_OWNER_PREP_SCHEMA_VERSION, LRM_SYNTHETIC_MATRIX_ID,
};
#[cfg(windows)]
pub use mesh_client::WindowsMeshTokenSource;
pub use mesh_client::{
    MeshClientError, MeshHttpClient, MeshTokenSource, SyntheticMeshTokenSource,
    DEFAULT_HUB_HTTP_TIMEOUT,
};
pub use mesh_connector::{
    BackgroundMeshConnector, InboundRemoteCommand, MeshConnectorConfig, MeshConnectorState,
    MeshConnectorStatus,
};
#[cfg(unix)]
pub use mesh_onboarding::read_secret_from_console_or_stdin;
pub use mesh_onboarding::{
    clear_viewer_config_file, default_viewer_config_path, enroll_node, import_manager_credential,
    import_viewer_credential, load_viewer_config_file, prepare_node_identity,
    read_secret_from_reader, save_viewer_config_file, validate_owned_mesh_credential_key,
    InMemoryMeshCredentialStore, MeshCredentialStore, MeshOnboardingError, MeshViewerConfig,
    NodeEnrollmentReceipt, NodeEnrollmentRequest, PreparedNodeIdentity, ViewerConnectionCheck,
    ViewerImportReceipt, DEFAULT_MESH_MANAGER_CREDENTIAL_KEY, DEFAULT_MESH_VIEWER_CREDENTIAL_KEY,
    MESH_CREDENTIAL_KEY_PREFIX,
};
#[cfg(windows)]
pub use mesh_onboarding::{
    prompt_windows_os_secret, read_secret_from_console_or_stdin, WindowsMeshCredentialStore,
};
pub use model::{NodeState, ParseUserModeError, UserMode};
pub use node_profile::{
    classify_linux_environment, detect_host_environment, DetectedHostEnvironment, NodeProfile,
    ServerCoLocationGuard, ServerGuardConfig, ServerGuardDecision, ENV_LINUX_SERVER,
    ENV_LINUX_WORKSTATION, ENV_LINUX_WSL2, ENV_MACOS_WORKSTATION, ENV_WINDOWS_WORKSTATION,
};
pub use node_snapshot::{
    build_mesh_snapshot_upload, find_scoped_sync_status, NodeActivitySummary, NodeHostSummary,
    NodePolicySummary, NodeRunnerSummary, NodeSnapshot, NODE_SNAPSHOT_SCHEMA_VERSION,
};
pub use observability::{
    compute_attributed_pressure, detect_sleep_resume_jump, evaluate_app_rules,
    extract_executable_basename, validate_app_rules, AppMatchScope, AppRule, AppRuleCategory,
    AppRuleMatchEvidence, ForegroundAppEvidence, ObservationValidity, PowerEvidence,
    PowerSourceState, PressureEvidence, SessionEvidence, SteamEvidence, UserInputEvidence,
    WindowsWorkstationObserver, WorkstationEvidence, WorkstationEvidenceSource,
    WorkstationSessionState, DEFAULT_RESUME_JUMP_MS, MAX_APP_RULES, MAX_RULE_FIELD_LEN,
};
pub use package::{
    PackageDoctor, PackageDoctorReport, PackageError, PackageInput, PackageManifest,
    PackageProvenance, PackageReceipt, PackageVerifier, ProductizationCheck,
    ProductizationCheckStatus, WINDOWS_X64_TARGET,
};
pub use policy::decide_admission;
pub use probe::{
    ActivityWorkloadProbe, ProbeReadError, ProcessListProbe, ProcessSource, SteamAppIdSource,
    SteamGameProbe, UserActivityProbe, UserActivitySource, WindowsProcessSource,
    WindowsSteamAppIdSource, WindowsUserActivitySource,
};
#[cfg(windows)]
pub use process_snapshot::is_exact_process_image_running;
pub use process_snapshot::{classify_process_image_presence, ProcessImage, ProcessImagePresence};
pub use qualification::{
    assess_h1_workflow_source, assess_h1_workflow_template, h1_workflow_template,
    verify_h1_readiness, BaselineAdmissionState, EvidenceProvenance, EvidenceState,
    H1LiveReadinessAttestation, H1ReadinessEvidence, H1ReadinessReceipt, H1RestoreBaseline,
    H1TransactionCheckpoint, H1TransactionError, H1TransactionEvent, H1TransactionModel,
    H1TransactionPhase, H1TransactionReceipt, H1TransactionResumeAttestation,
    H1WorkflowTemplateAssessment, QualificationDisposition, ReadinessBlocker, ReadinessCheck,
    ReadinessDisposition, RestoreDisposition, H1_READINESS_SCHEMA_VERSION,
    H1_TRANSACTION_FAMILY_ID, H1_TRANSACTION_SCHEMA_VERSION,
};
pub use resource_control::{
    probe_resource_control_capabilities, resolve_resource_policy, CapabilitySupport,
    IsolatedMemoryLimitContract, ModeResourcePolicy, ResolvedResourceTarget,
    ResourceControlCapabilities, ResourceEnforcementState, ResourcePolicyConfig,
    ResourcePolicyProfileKey, ResourcePriorityClass, RunnerResourceControlStatus,
    WindowsResourceController, MAX_CPU_MAX_PERCENT, MIN_CPU_MAX_PERCENT,
    MIN_MEMORY_SOFT_BUDGET_MIB,
};
pub use resource_policy_probe::{probe_resource_policy_capabilities, ResourcePolicyCapability};
pub use runner_commands::{
    handle_runners_command, DiscoveredCandidateView, RunnerCommandReport,
    RunnerObservationEvidence, RunnerPresentationStatus, RunnerRecordView,
};
pub use runner_discovery::{
    DiscoveredLifecycle, DiscoveredRunner, DiscoveredRunnerIdentity, DiscoveredServiceBinding,
    DiscoveredSessionBinding, DiscoveryCapabilities, DiscoveryDisposition,
    DiscoveryEnumerationStatus, DiscoveryIdentityFilter, DiscoveryRefusalReason, DiscoveryReport,
    EmptyServiceDiscoverySource, EmptySessionDiscoverySource, EmptyUnsupportedDiscoverySource,
    RunnerBackendKind, RunnerDiscoveryInventory, ServiceCandidateFact, ServiceDiscoverySource,
    SessionCandidateFact, SessionDiscoverySource, SyntheticServiceDiscoverySource,
    SyntheticSessionDiscoverySource, SyntheticUnsupportedDiscoverySource, UnsupportedCandidateFact,
    UnsupportedDiscoverySource, RUNNER_DISCOVERY_SCHEMA_VERSION,
};
pub use runner_observer::{
    current_user_owns_path, paths_have_matching_owner, verify_path_and_ancestor_ownership,
    ConnectionEvidence, ExecutionIdentityEvidence, OfficialRunnerObserver, OwnershipEvidence,
    RunnerLocalEvidence, RunnerObservation, RunnerSource, WindowsRunnerSource,
};
pub use runner_onboarding::{
    build_runner_onboarding_report, render_runner_onboarding_text, OnboardingReadiness,
    OnboardingStep, RunnerOnboardingReport, DEFAULT_SUGGESTED_ADMISSION_CREDENTIAL_KEY,
    RUNNER_ONBOARDING_SCHEMA_VERSION,
};
pub use runner_reconcile::{
    mark_same_scope_collisions, reconcile_multi_runners, reconcile_multi_runners_with_decision,
    GlobalPolicyInputs, MultiRunnerReconcileReport, PerRunnerAchieved, PerRunnerDesired,
    PerRunnerObservation, PerRunnerPlan, PerRunnerReconcileResult,
};
pub use runner_registry::{
    EnrollmentState, FileRegistryStore, MemoryRegistryStore, RegistryBackendBinding, RegistryError,
    RegistryStore, RunnerRecord, RunnerRegistry, RunnerRegistryEditor,
    RUNNER_REGISTRY_SCHEMA_VERSION,
};
pub use runner_resource::{
    aggregate_runner_memory, aggregate_runner_resources, format_resource_estimate,
    query_process_working_set, ProcessAttributionDisposition, ResourceSampleConfidence,
    RunnerAggregateSnapshot, RunnerCpuSample, RunnerMemorySample, RunnerResourceAggregate,
    RunnerResourceRole, RunnerResourceSample,
};
pub use runner_service_backend::{
    PreparedServiceAction, ServiceBackendRefusal, ServiceObservation, ServicePrepareOutcome,
    ServiceStartMode, SyntheticWindowsServiceBackend,
};
pub use runner_session_backend::{
    PreparedSessionAction, SessionBackendRefusal, SessionObservation, SessionPrepareOutcome,
    SyntheticUserSessionBackend,
};
pub use runner_setup::{
    prepare_or_apply_user_session_setup, render_runner_setup_text, RunnerSetupMode,
    RunnerSetupReport, RunnerSetupRequest, RUNNER_SETUP_SCHEMA_VERSION,
};
pub use runnermesh_protocol;
pub use runners_admission_config::{
    admission_binding_for_record, map_identity_probe_error, prove_credential_resolvable,
    prove_disable_withdrawal_complete, prove_local_control_evidence, validate_configure_admission,
    AdmissionIdentityProbe, ConfigureAdmissionLocalEvidence, LocalRunnerMetadataProbe,
};
#[cfg(windows)]
pub use runners_admission_config::{
    WindowsAdmissionIdentityProbe, WindowsLocalRunnerMetadataProbe,
};
pub use runtime::{
    doctor_remediation_hint, AdmissionDecision, AgentCommand, AgentHealth, AgentResponse,
    AgentSnapshot, BuildProvenance, DoctorCheck, DoctorReport, DoctorStatus, EffectiveLocale,
    EffectiveTheme, EffectiveUiPreferences, HardSafetyState, LanguagePreference, LinkKind,
    LinkSnapshot, LinkState, OwnerAuthorizationReport, ProbeHealth, ProbeId, ProbeRuntimeState,
    ProbeSnapshot, ReasonCode, RunnerPhase, SystemPreferences, ThemePreference, UiPreferences,
    ZenOverride,
};
#[cfg(windows)]
pub use runtime_binding::current_windows_identity_reference;
pub use runtime_binding::{
    InstalledRuntimeBinding, INSTALLED_RUNTIME_BINDING_SCHEMA_VERSION,
    WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
};
pub use scoped_admission_sim::{
    audit_workflow_job_routing, evaluate_v01_selector_compatibility,
    execute_synthetic_scoped_admission, plan_scoped_label_add, plan_scoped_label_remove,
    propose_scoped_selector_migration, ScopedAdmissionAction, ScopedAdmissionReceipt,
    ScopedAdmissionTransaction, ScopedAdmissionTransport, ScopedSelectorMigrationPlan,
    SelectorCompatibility, SimulatedAdmissionBinding, WorkflowRoutingAudit,
    WorkflowRoutingClassification, PROPOSED_SCOPED_SELECTOR_PREFIX,
};
pub use service_control_contract::{
    achieved_from_observation, capture_restore_plan, mutation_rights, next_control_phase,
    next_control_phase_with_admission, read_only_rights, AchievedServiceControl,
    DesiredServiceLifecycle, ServiceControlPhase, ServiceControlRight, ServicePrestateCapture,
    ServiceRestorePlan,
};
pub use supervisor::{
    ProcessOwnership, SupervisorAction, SupervisorCore, SupervisorError, SupervisorObservation,
    SupervisorOutcome, SupervisorRefusal, SupervisorRequest, SyntheticProcessBackend,
};
pub use tray::{
    localized_menu_hint, NativeTrayEventLoop, TrayActionResult, TrayError, TrayHelpKey,
    TrayIconGlyph, TrayMenuEntry, TrayMenuId, TrayMenuItem, TrayRender, TrayUiUpdate,
};
pub use update::{
    payload_sha256, HealthObservation, ReconcileReceipt, SafePointObservation, UpdateCoordinator,
    UpdateError, UpdateOutcome, UpdatePhase, UpdateReceipt, UpdateRequest, UpdateTransaction,
};
pub use update_check::{
    check_release_channel, check_release_channel_for, compare_semver_versions,
    evaluate_release_manifest_bytes, is_valid_sha256_hex, ReleaseCatalog, ReleaseCatalogArtifact,
    UpdateCheckConfig, UpdateCheckResult, UpdateCheckStatus, MAX_UPDATE_MANIFEST_BYTES,
    RELEASE_CATALOG_SCHEMA_VERSION,
};
#[cfg(windows)]
pub use windows_github::{
    windows_github_admission_backend, windows_github_repository_access_client,
    windows_github_workflow_client, WindowsGithubAdmissionBackend,
    WindowsGithubRepositoryAccessClient, WindowsGithubWorkflowClient,
};
pub use windows_runner_discovery::{
    classify_service_discovery_observation, discover_local_runners_read_only,
    host_service_discovery_source, hux1_zenbookduo_operator_card, intersect_stable_scm_services,
    observe_runner_processes_for_home, observe_runner_processes_for_service,
    observe_runner_processes_from_images, observe_runner_processes_with_pids,
    observe_runner_processes_with_pids_for_service, observe_runner_processes_with_pids_from_images,
    observe_runner_processes_with_pids_from_images_with_exclusions,
    observe_runner_processes_with_pids_from_images_with_identity, runner_home_from_image,
    service_image_path_token, sibling_excluded_runner_process_ids,
    ConfiguredSessionDiscoverySource, DiscoveredRunnerProcesses, PrivacySafeDiscoverySummary,
    ScmServiceRunState, SiblingServiceExclusion, WindowsServiceDiscoverySource,
};
pub use windows_scm_executor::{
    map_service_lifecycle_from_process_observation, opaque_image_token,
    reconcile_interrupted_scm_journal, runner_service_binary_path, runner_service_image_token,
    AdmissionSelectorObserver, DurableLedgerEntry, FakeGithubAdmissionBackend,
    GatedWindowsScmBackend, HostExecutionContext, LiveScmExecutionGate, MockClock, MockScmBackend,
    MockServiceRecord, OwnerAuthoritySecretProvider, OwnerAuthorizationScope,
    OwnerAuthorizationTargetKind, PrivilegedScmAction, PrivilegedScmHelper, PrivilegedScmReport,
    PrivilegedScmRequest, ScmActionKind, ScmApiError, ScmControlBackend, ScmControlExecutor,
    ScmExactSnapshot, ScmMutationArm, ScmTransactionJournal, ScmTransactionReceipt,
    ScmTransactionStage, SharedAuthorizationLedger, SyntheticScmTestGrant, SystemClock,
    TokenValidatingOwnerVerifier, TrustedClock, TrustedOwnerAuthorizationRequest,
    TrustedOwnerAuthorizationVerifier, UnissuedOwnerAuthorizationVerifier,
    WindowsCredentialManagerAuthorityProvider, WindowsScmBackend,
    DEFAULT_AUTHORIZATION_VALIDITY_SECONDS, DEFAULT_OWNER_AUTHORITY_CREDENTIAL_TARGET,
    SCM_TRANSACTION_JOURNAL_SCHEMA_VERSION,
};
#[cfg(windows)]
pub use windows_supervisor::{
    PreparedWindowsSupervisorAction, UserSessionLaunch, WindowsSupervisorReadiness,
    WindowsUserSessionSupervisorAdapter,
};
pub use workflow_audit::{
    audit_workflow_path, audit_workflow_yaml_str, init_workflow_templates,
    render_workflow_audit_text, render_workflow_audit_text_with_hints, render_workflow_init_text,
    WorkflowAuditFinding, WorkflowAuditReport, WorkflowAuditSeverity, WorkflowInitFileResult,
    WorkflowInitFileStatus, WorkflowInitPreset, WorkflowInitReport, WORKFLOW_AUDIT_SCHEMA_VERSION,
    WORKFLOW_INIT_SCHEMA_VERSION,
};

#[cfg(test)]
mod trusted_owner_auth_internal_tests;
