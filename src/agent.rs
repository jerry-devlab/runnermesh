use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use serde::{Deserialize, Serialize};

use crate::{
    decide_admission, handle_runners_command, AdmissionControlSnapshot, AdmissionDecision,
    AdmissionLifecycleState, AdmissionSelectorState, AgentCommand, AgentHealth, AgentResponse,
    AgentSnapshot, BuildProvenance, DesiredAdmissionState, DiscoveredLifecycle, DiscoveryReport,
    DoctorCheck, DoctorReport, DoctorStatus, ExactRunnerIdentityState, ExecutionIdentityEvidence,
    GlobalPolicyInputs, HardSafetyState, LinkKind, LinkSnapshot, LinkState, MemoryRegistryStore,
    MultiRunnerReconcileReport, OwnershipEvidence, PerRunnerAchieved, PerRunnerDesired,
    PerRunnerObservation, PerRunnerPlan, PrivilegedScmAction, PrivilegedScmHelper,
    PrivilegedScmReport, PrivilegedScmRequest, ProbeId, ProbeRuntimeState, ProbeSnapshot,
    ReasonCode, RegistryBackendBinding, RegistryError, RegistryStore, ReservedLabelOwnershipState,
    RunnerPhase, RunnerPresentationStatus, RunnerRecord, RunnerRegistry, RunnerRegistryEditor,
    ScmControlBackend, SystemPreferences, UiPreferences, UserMode, ZenOverride,
};

/// Post-dispatch effective state for one active managed-admission runner.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ManagedRunnerEffectiveState {
    desired_enabled: bool,
    desired: PerRunnerDesired,
    worker_busy: bool,
    selector_present: Option<bool>,
    selector_unknown: bool,
    observation_complete: bool,
    refused_or_failed: bool,
    ownership_verified: bool,
}

/// Local monotonic v0.5 coordination lease held by `AgentCore`.
/// Expires automatically on partition or Hub disconnect without stranding admission.
#[derive(Clone, Debug)]
struct LocalCoordinationLease {
    admit_preferred: bool,
    expires_at: std::time::Instant,
    reason_code: ReasonCode,
}

/// Summary of one multi-runner observe/dispatch cycle used for aggregate snapshot truth.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MultiRunnerDispatchSummary {
    pub reports: Vec<PrivilegedScmReport>,
    managed: Vec<ManagedRunnerEffectiveState>,
}

/// The currently supported persisted Agent configuration schema.
pub const CONFIG_SCHEMA_VERSION: u32 = 1;

/// Positive, fail-closed proof that a runner record represents a disabled external
/// `windows-service` whose local process observation affirmatively confirms zero active Workers.
///
/// Rejects `observation == None`, `Refused`/`Busy`/`Draining`, missing or `Unknown`/`Busy`
/// `listener_state`, and incomplete/unavailable observation reason codes so `Unknown`/`Unavailable`
/// never masquerades as `Idle`.
pub fn is_verified_idle_disabled_external_service(record: &crate::RunnerRecordView) -> bool {
    if record.backend_kind != "windows-service"
        || record.desired_enabled
        || matches!(
            record.presentation_status,
            RunnerPresentationStatus::Busy
                | RunnerPresentationStatus::Draining
                | RunnerPresentationStatus::Refused
        )
    {
        return false;
    }
    let Some(obs) = record.observation.as_ref() else {
        return false;
    };
    if obs.worker_present {
        return false;
    }
    if !matches!(
        obs.listener_state,
        Some(DiscoveredLifecycle::Listening | DiscoveredLifecycle::Stopped)
    ) {
        return false;
    }
    if let Some(code) = obs.reason_code.as_ref().map(|r| r.as_str()) {
        if matches!(
            code,
            "runners-process-evidence-incomplete"
                | "runners-scm-query-unavailable"
                | "runners-scm-state-unknown"
                | "runners-service-binding-drift"
        ) {
            return false;
        }
    }
    true
}

/// Persistent user intent. Runtime process, link, probe, host, and derived
/// admission observations deliberately do not appear here.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AgentConfig {
    pub schema_version: u32,
    pub user_mode: UserMode,
    pub zen: ZenOverride,
    pub probe_enabled: BTreeMap<ProbeId, bool>,
    pub auto_idle_threshold_seconds: u64,
    pub ui_preferences: UiPreferences,
    pub start_on_login: bool,
    pub update_checks_enabled: bool,
    #[serde(default)]
    pub resource_policy: crate::ResourcePolicyConfig,
    #[serde(default)]
    pub auto_policy: crate::AutoPolicyConfig,
    #[serde(default)]
    pub mesh: crate::MeshConnectorConfig,
    /// Host runtime profile (`auto`, `linux-server`, `linux-wsl2`, `linux-workstation`, `windows-workstation`).
    #[serde(default)]
    pub node_profile: crate::NodeProfile,
    /// Co-location host pressure guard configuration (auto-enabled on `linux-server`).
    #[serde(default)]
    pub server_guard: crate::ServerGuardConfig,
    /// Opt-in WSL2 read-only Windows host activity hint bridge configuration (default disabled).
    #[serde(default)]
    pub wsl_host_bridge: crate::WslHostBridgeConfig,
    /// Opt-in read-only release-channel update checker configuration (default disabled).
    #[serde(default)]
    pub update_channel: crate::UpdateCheckConfig,
    /// Opt-in local Supply Budget & Thermal Cooldown guard configuration (default disabled).
    #[serde(default)]
    pub supply_budget: crate::SupplyBudgetConfig,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            user_mode: UserMode::Auto,
            zen: ZenOverride::Disabled,
            probe_enabled: BTreeMap::new(),
            auto_idle_threshold_seconds: 300,
            ui_preferences: UiPreferences::default(),
            start_on_login: false,
            update_checks_enabled: true,
            resource_policy: crate::ResourcePolicyConfig::default(),
            auto_policy: crate::AutoPolicyConfig::default(),
            mesh: crate::MeshConnectorConfig::default(),
            node_profile: crate::NodeProfile::default(),
            server_guard: crate::ServerGuardConfig::default(),
            wsl_host_bridge: crate::WslHostBridgeConfig::default(),
            update_channel: crate::UpdateCheckConfig::default(),
            supply_budget: crate::SupplyBudgetConfig::default(),
        }
    }
}

/// Reconstructable observation provided by a platform-specific observer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentObservation {
    pub health: AgentHealth,
    pub health_reason_code: Option<ReasonCode>,
    pub hard_safety: HardSafetyState,
    pub runner_phase: RunnerPhase,
    pub execution_identity: ExecutionIdentityEvidence,
    pub work_root: OwnershipEvidence,
    pub admission_control: AdmissionControlSnapshot,
    pub links: Vec<LinkSnapshot>,
    pub probes: Vec<ProbeSnapshot>,
    /// Current-user presentation facts gathered read-only by the platform
    /// observer. They remain reconstructable observation rather than intent.
    pub system_preferences: SystemPreferences,
    /// Optional enhanced workstation evidence collected by `WindowsWorkstationObserver`
    /// or synthetic v0.3 tests. When `None`, derived conservatively from `probes`.
    pub workstation_evidence: Option<crate::WorkstationEvidence>,
    /// Optional synthetic WSL2 host-activity-hint override for deterministic tests.
    pub wsl_host_hint_override: Option<Result<crate::HostActivityHint, String>>,
}

impl AgentObservation {
    pub fn unobserved() -> Self {
        Self {
            health: AgentHealth::Starting,
            health_reason_code: Some(static_reason("agent-starting")),
            hard_safety: HardSafetyState::Unknown,
            runner_phase: RunnerPhase::Unknown,
            execution_identity: ExecutionIdentityEvidence::Unknown,
            work_root: OwnershipEvidence::Unknown,
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            links: vec![LinkSnapshot {
                kind: LinkKind::GithubActions,
                state: LinkState::Unknown,
                reason_code: Some(static_reason("not-observed")),
            }],
            probes: Vec::new(),
            system_preferences: SystemPreferences::default(),
            workstation_evidence: None,
            wsl_host_hint_override: None,
        }
    }
}

/// Boundary for gathering reconstructable state. G03 implementations are
/// synthetic; platform observers are introduced by later Goals.
pub trait AgentObserver {
    fn observe(&mut self) -> Result<AgentObservation, String>;
}

/// Boundary for applying the Agent's desired admission intent. G03 uses only
/// synthetic implementations and does not control an official runner.
pub trait AgentReconciler {
    fn reconcile(
        &mut self,
        decision: &AdmissionDecision,
        observation: &AgentObservation,
    ) -> Result<AdmissionControlSnapshot, String>;
}

/// Persistent configuration storage boundary.
pub trait ConfigStore {
    fn load(&self) -> Result<Option<AgentConfig>, ConfigStoreError>;
    fn save(&self, config: &AgentConfig) -> Result<(), ConfigStoreError>;
}

/// Failures from schema-validated, atomic config persistence.
#[derive(Debug)]
pub enum ConfigStoreError {
    Io(io::Error),
    Json(serde_json::Error),
    IncompatibleSchema { found: u32, supported: u32 },
    InvalidConfig(ReasonCode),
}

impl fmt::Display for ConfigStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "configuration I/O failed: {error}"),
            Self::Json(error) => write!(formatter, "configuration JSON failed: {error}"),
            Self::IncompatibleSchema { found, supported } => {
                write!(
                    formatter,
                    "configuration schema {found} is incompatible with {supported}"
                )
            }
            Self::InvalidConfig(reason) => {
                write!(formatter, "configuration failed validation: {reason}")
            }
        }
    }
}

impl std::error::Error for ConfigStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::IncompatibleSchema { .. } | Self::InvalidConfig(_) => None,
        }
    }
}

/// Source-development file store. The caller chooses its path; no production
/// location is implied by this type.
#[derive(Clone, Debug)]
pub struct FileConfigStore {
    path: PathBuf,
}

impl FileConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl ConfigStore for FileConfigStore {
    fn load(&self) -> Result<Option<AgentConfig>, ConfigStoreError> {
        let guards = crate::installation::guard_existing_directories(&self.path)
            .map_err(|error| ConfigStoreError::Io(io::Error::other(error.to_string())))?;
        if crate::installation::is_reparse_point(&self.path)
            .map_err(|error| ConfigStoreError::Io(io::Error::other(error.to_string())))?
        {
            return Err(ConfigStoreError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "configuration path is a reparse point",
            )));
        }
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(ConfigStoreError::Io(error)),
        };
        guards
            .verify()
            .map_err(|error| ConfigStoreError::Io(io::Error::other(error.to_string())))?;
        let config: AgentConfig = serde_json::from_slice(&bytes).map_err(ConfigStoreError::Json)?;
        validate_schema(&config)?;
        Ok(Some(config))
    }

    fn save(&self, config: &AgentConfig) -> Result<(), ConfigStoreError> {
        validate_schema(config)?;
        let guards = crate::installation::guard_existing_directories(&self.path)
            .map_err(|error| ConfigStoreError::Io(io::Error::other(error.to_string())))?;
        if crate::installation::is_reparse_point(&self.path)
            .map_err(|error| ConfigStoreError::Io(io::Error::other(error.to_string())))?
        {
            return Err(ConfigStoreError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "configuration path is a reparse point",
            )));
        }
        let bytes = serde_json::to_vec_pretty(config).map_err(ConfigStoreError::Json)?;
        write_bytes_atomically_with(&self.path, &bytes, |_| {
            guards
                .verify()
                .map_err(|error| io::Error::other(error.to_string()))
        })
        .map_err(ConfigStoreError::Io)?;
        guards
            .verify()
            .map_err(|error| ConfigStoreError::Io(io::Error::other(error.to_string())))
    }
}

/// In-memory store for deterministic Agent Core tests and synthetic hosts.
#[derive(Debug, Default)]
pub struct MemoryConfigStore {
    config: RefCell<Option<AgentConfig>>,
}

impl MemoryConfigStore {
    pub fn new(initial: AgentConfig) -> Self {
        Self {
            config: RefCell::new(Some(initial)),
        }
    }

    pub fn persisted(&self) -> Option<AgentConfig> {
        self.config.borrow().clone()
    }
}

impl ConfigStore for MemoryConfigStore {
    fn load(&self) -> Result<Option<AgentConfig>, ConfigStoreError> {
        Ok(self.config.borrow().clone())
    }

    fn save(&self, config: &AgentConfig) -> Result<(), ConfigStoreError> {
        validate_schema(config)?;
        *self.config.borrow_mut() = Some(config.clone());
        Ok(())
    }
}

/// Pluggable multi-runner lifecycle backend driving runner observation,
/// admission selector withdrawal, and narrow privileged SCM dispatch.
pub trait MultiRunnerLifecycleBackend: Send + Sync {
    /// Gathers live or simulated observations for the enrolled runner keys.
    fn observe_runners(&self, local_runner_keys: &[String]) -> Vec<PerRunnerObservation>;

    /// Dispatches a single scoped SCM control action to the target runner's service.
    fn dispatch_scm(&self, request: &PrivilegedScmRequest) -> PrivilegedScmReport;

    /// Coordinates withdrawal of the reserved admission selector for the given scope and runner.
    /// Returns `(verified_absent, remote_busy)`.
    fn withdraw_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<(bool, Option<bool>), String>;

    /// Coordinates advertisement of the reserved admission selector for the given scope and runner.
    fn advertise_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<bool, String>;

    /// Dispatches an owned user-session action.
    fn dispatch_session(
        &self,
        record: &RunnerRecord,
        action: crate::runner_session_backend::PreparedSessionAction,
    ) -> Result<bool, String> {
        let _ = (record, action);
        Ok(false)
    }

    /// Observes the active user-session process state for a runner record.
    fn observe_session(&self, record: &RunnerRecord) -> Option<DiscoveredLifecycle> {
        let _ = record;
        None
    }

    /// Optional target registration so multi-runner observers can map local keys to remote scopes.
    fn register_runner_target(
        &self,
        local_runner_key: &str,
        scope: crate::RegistrationScope,
        runner_id: u64,
    ) {
        self.register_runner_target_with_service(local_runner_key, scope, runner_id, None);
    }

    /// Target registration including optional real service name so SCM queries use the real service name.
    fn register_runner_target_with_service(
        &self,
        local_runner_key: &str,
        scope: crate::RegistrationScope,
        runner_id: u64,
        service_name: Option<&str>,
    ) {
        self.register_runner_target_detailed(
            local_runner_key,
            scope,
            runner_id,
            service_name,
            None,
            false,
        );
    }

    /// Target registration directly from an enrolled RunnerRecord.
    fn register_runner_record(&self, record: &RunnerRecord) {
        let service_name = match &record.backend {
            RegistryBackendBinding::WindowsService { service_name } => Some(service_name.as_str()),
            _ => None,
        };
        let is_user_session = matches!(&record.backend, RegistryBackendBinding::UserSession);
        self.register_runner_target_detailed(
            &record.local_runner_key,
            record.registration_scope.clone(),
            record.runner_id,
            service_name,
            Some(&record.runner_home),
            is_user_session,
        );
    }

    /// Comprehensive target registration with home path and session kind.
    fn register_runner_target_detailed(
        &self,
        _local_runner_key: &str,
        _scope: crate::RegistrationScope,
        _runner_id: u64,
        _service_name: Option<&str>,
        _runner_home: Option<&Path>,
        _is_user_session: bool,
    ) {
    }

    /// Unregisters a runner target when forgotten.
    fn unregister_runner_target(&self, _local_runner_key: &str) {}

    /// Non-blocking snapshot of background admission synchronization statuses.
    fn admission_sync_statuses(&self) -> Vec<crate::RunnerAdmissionSyncStatus> {
        Vec::new()
    }

    /// Arms the mutation gate for SCM control on this backend.
    fn arm_scm_gate(
        &self,
        _gate: crate::windows_scm_executor::LiveScmExecutionGate,
    ) -> Result<(), crate::windows_scm_executor::ScmApiError> {
        Err(crate::windows_scm_executor::ScmApiError::GateClosed)
    }

    /// Arms the mutation gate for owned user session control on this backend.
    fn arm_session_gate(&self, _gate: LiveSessionExecutionGate) -> bool {
        false
    }

    /// Disarms all lifecycle mutation gates.
    fn disarm_lifecycle_gates(&self) {}

    /// Returns the target host token bound to this backend, if known.
    fn target_host_token(&self) -> Option<&str> {
        None
    }

    /// Returns the candidate commit bound to this backend, if known.
    fn candidate_commit(&self) -> Option<&str> {
        None
    }

    /// Returns the host execution context bound to this backend, if known.
    fn execution_context(&self) -> Option<crate::windows_scm_executor::HostExecutionContext> {
        if let (Some(h), Some(c)) = (self.target_host_token(), self.candidate_commit()) {
            crate::windows_scm_executor::HostExecutionContext::new(h, c).ok()
        } else {
            None
        }
    }

    /// Returns the active authorized transaction ID bound to the specified service, if any.
    fn active_transaction_id_for_service(&self, _service_name: &str) -> Option<String> {
        None
    }

    /// Returns the active authorized transaction ID bound to the specified user session runner, if any.
    fn active_transaction_id_for_session(&self, _runner_key: &str) -> Option<String> {
        None
    }
}

/// Thread-safe sandbox multi-runner lifecycle backend for tests and simulated qualification.
pub struct SandboxMultiRunnerLifecycleBackend<B> {
    helper: PrivilegedScmHelper<B>,
    observations: Arc<Mutex<Vec<PerRunnerObservation>>>,
    withdrawn_selectors: Arc<Mutex<Vec<(crate::RegistrationScope, u64)>>>,
    advertised_selectors: Arc<Mutex<Vec<(crate::RegistrationScope, u64)>>>,
    dispatched_session_actions:
        Arc<Mutex<Vec<(String, crate::runner_session_backend::PreparedSessionAction)>>>,
    armed_session_gate: Arc<Mutex<Option<LiveSessionExecutionGate>>>,
    /// When false, withdraw/advertise return Ok(false) (accepted but unverified).
    selector_dispatch_verified: Arc<AtomicBool>,
}

impl<B: ScmControlBackend + Send + Sync + 'static> SandboxMultiRunnerLifecycleBackend<B> {
    pub fn new(helper: PrivilegedScmHelper<B>) -> Self {
        Self {
            helper,
            observations: Arc::new(Mutex::new(Vec::new())),
            withdrawn_selectors: Arc::new(Mutex::new(Vec::new())),
            advertised_selectors: Arc::new(Mutex::new(Vec::new())),
            dispatched_session_actions: Arc::new(Mutex::new(Vec::new())),
            armed_session_gate: Arc::new(Mutex::new(None)),
            selector_dispatch_verified: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn set_selector_dispatch_verified(&self, verified: bool) {
        self.selector_dispatch_verified
            .store(verified, Ordering::Release);
    }

    pub fn helper(&self) -> &PrivilegedScmHelper<B> {
        &self.helper
    }

    pub fn armed_session_gate(&self) -> Option<LiveSessionExecutionGate> {
        self.armed_session_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_observations(&self, obs: Vec<PerRunnerObservation>) {
        *self.observations.lock().unwrap_or_else(|p| p.into_inner()) = obs;
    }

    pub fn withdrawn_selectors(&self) -> Vec<(crate::RegistrationScope, u64)> {
        self.withdrawn_selectors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn advertised_selectors(&self) -> Vec<(crate::RegistrationScope, u64)> {
        self.advertised_selectors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn dispatched_session_actions(
        &self,
    ) -> Vec<(String, crate::runner_session_backend::PreparedSessionAction)> {
        self.dispatched_session_actions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

impl<B: ScmControlBackend + Send + Sync + 'static> MultiRunnerLifecycleBackend
    for SandboxMultiRunnerLifecycleBackend<B>
{
    fn observe_runners(&self, _local_runner_keys: &[String]) -> Vec<PerRunnerObservation> {
        self.observations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn dispatch_scm(&self, request: &PrivilegedScmRequest) -> PrivilegedScmReport {
        self.helper.dispatch(request)
    }

    fn withdraw_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<(bool, Option<bool>), String> {
        self.withdrawn_selectors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((scope.clone(), runner_id));
        Ok((
            self.selector_dispatch_verified.load(Ordering::Acquire),
            None,
        ))
    }

    fn advertise_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<bool, String> {
        self.advertised_selectors
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((scope.clone(), runner_id));
        Ok(self.selector_dispatch_verified.load(Ordering::Acquire))
    }

    fn dispatch_session(
        &self,
        record: &RunnerRecord,
        action: crate::runner_session_backend::PreparedSessionAction,
    ) -> Result<bool, String> {
        self.dispatched_session_actions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((record.local_runner_key.clone(), action));
        Ok(true)
    }

    fn arm_scm_gate(
        &self,
        gate: crate::windows_scm_executor::LiveScmExecutionGate,
    ) -> Result<(), crate::windows_scm_executor::ScmApiError> {
        self.helper.arm_with_gate(gate)
    }

    fn arm_session_gate(&self, gate: LiveSessionExecutionGate) -> bool {
        *self
            .armed_session_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(gate);
        true
    }

    fn disarm_lifecycle_gates(&self) {
        self.helper.disarm();
        *self
            .armed_session_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = None;
    }

    fn target_host_token(&self) -> Option<&str> {
        Some(self.helper.target_host_token())
    }

    fn candidate_commit(&self) -> Option<&str> {
        Some(self.helper.candidate_commit())
    }

    fn active_transaction_id_for_service(&self, service_name: &str) -> Option<String> {
        self.helper.active_transaction_id_for_service(service_name)
    }

    fn active_transaction_id_for_session(&self, runner_key: &str) -> Option<String> {
        let guard = self
            .armed_session_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let gate = guard.as_ref()?;
        if let Some(ref bound_key) = gate.bound_runner_key {
            if !bound_key.eq_ignore_ascii_case(runner_key) {
                return None;
            }
        }
        gate.bound_transaction_id.clone()
    }
}

/// Selector observation including optional remote Worker busy evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AdmissionSelectorObservation {
    pub present: Option<bool>,
    pub remote_busy: Option<bool>,
}

/// Coordinator for observing and applying GitHub admission selectors for multiple runners.
pub trait MultiRunnerAdmissionCoordinator: Send + Sync {
    /// Observes the admission selector state for a runner. Returns Some(true) if present,
    /// Some(false) if absent, or None if unknown/unmanaged.
    fn observe_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<Option<bool>, String> {
        Ok(self.observe_selector_detail(scope, runner_id)?.present)
    }

    /// Observes selector presence plus GitHub exact-runner busy when available.
    fn observe_selector_detail(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<AdmissionSelectorObservation, String>;

    /// Advertises the admission selector for the given scope and runner.
    fn advertise_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<bool, String>;

    /// Withdraws the admission selector for the given scope and runner.
    /// Returns `(verified_absent, remote_busy)`.
    fn withdraw_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<(bool, Option<bool>), String>;

    /// Non-blocking snapshot of background admission synchronization statuses, if backed
    /// by a coalescing background dispatcher.
    fn sync_statuses(&self) -> Vec<crate::RunnerAdmissionSyncStatus> {
        Vec::new()
    }
}

/// Coordinator for owned user-session runners.
pub trait MultiRunnerSessionCoordinator: Send + Sync {
    /// Dispatches a prepared user-session action for the given runner record.
    fn dispatch_session(
        &self,
        record: &RunnerRecord,
        action: crate::runner_session_backend::PreparedSessionAction,
    ) -> Result<bool, String>;

    fn observe_session(&self, record: &RunnerRecord) -> Option<DiscoveredLifecycle> {
        self.observe_session_for_key(&record.local_runner_key)
    }

    fn observe_session_for_key(&self, _key: &str) -> Option<DiscoveredLifecycle> {
        None
    }

    fn arm_session_gate(&self, _gate: LiveSessionExecutionGate) -> bool {
        false
    }
    fn disarm_session_gate(&self) {}
}

/// Injectable process transport for owned user session runners.
pub trait UserSessionProcessTransport: Send + Sync {
    fn launch_listener(&self, record: &RunnerRecord) -> Result<bool, String>;
    fn request_graceful_stop(&self, record: &RunnerRecord) -> Result<bool, String>;

    fn observe_session(&self, record: &RunnerRecord) -> Option<DiscoveredLifecycle> {
        self.observe_session_for_key(&record.local_runner_key)
    }

    fn observe_session_for_key(&self, _key: &str) -> Option<DiscoveredLifecycle> {
        None
    }

    /// Production sealed-closed transports refuse mutation without consulting
    /// host process evidence. Deterministic contract tests rely on this.
    fn sealed_closed(&self) -> bool {
        false
    }

    fn arm_session_gate(&self, _gate: LiveSessionExecutionGate) -> bool {
        false
    }
    fn disarm_session_gate(&self) {}
}

/// Production default process transport for user session runners (sealed closed).
#[derive(Clone, Debug, Default)]
pub struct InertUserSessionProcessTransport;

impl UserSessionProcessTransport for InertUserSessionProcessTransport {
    fn launch_listener(&self, _record: &RunnerRecord) -> Result<bool, String> {
        Err("session.transport-closed-production-inert".to_owned())
    }

    fn request_graceful_stop(&self, _record: &RunnerRecord) -> Result<bool, String> {
        Err("session.transport-closed-production-inert".to_owned())
    }

    fn sealed_closed(&self) -> bool {
        true
    }
}

/// Execution gate for user session process operations.
///
/// Sealed closed by default in production; only explicit Owner authorization
/// opens the gate for bounded session process management.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SessionGrantKind {
    Closed,
    /// Forgeable; valid only for mock/synthetic qualification; refuses live OS process mutation.
    SyntheticTestOnly,
    /// Reserved for verified trusted Owner authorization (pub(crate) only).
    TrustedLive,
}

/// Explicitly forgeable synthetic session test grant.
/// Valid only for mock/synthetic qualification; NEVER authorizes live process execution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SyntheticSessionTestGrant {
    pub runner_key: String,
    pub execution_identity_token: String,
    pub transaction_id: String,
    pub expires_at_epoch_seconds: u64,
}

impl SyntheticSessionTestGrant {
    pub fn new(
        runner_key: impl Into<String>,
        execution_identity_token: impl Into<String>,
        transaction_id: impl Into<String>,
        expires_at_epoch_seconds: u64,
    ) -> Self {
        Self {
            runner_key: runner_key.into(),
            execution_identity_token: execution_identity_token.into(),
            transaction_id: transaction_id.into(),
            expires_at_epoch_seconds,
        }
    }
}

#[derive(Clone, Debug)]
pub struct LiveSessionExecutionGate {
    grant_kind: SessionGrantKind,
    bound_runner_key: Option<String>,
    bound_execution_identity_token: Option<String>,
    bound_transaction_id: Option<String>,
    expires_at_epoch_seconds: u64,
    is_open: Option<Arc<AtomicBool>>,
    allow_start: bool,
    allow_stop: bool,
}

impl Default for LiveSessionExecutionGate {
    fn default() -> Self {
        Self::CLOSED
    }
}

impl LiveSessionExecutionGate {
    pub const CLOSED: Self = Self {
        grant_kind: SessionGrantKind::Closed,
        bound_runner_key: None,
        bound_execution_identity_token: None,
        bound_transaction_id: None,
        expires_at_epoch_seconds: 0,
        is_open: None,
        allow_start: false,
        allow_stop: false,
    };

    /// Opens a synthetic test gate. Never authorizes live process execution.
    pub fn from_synthetic_test_grant(grant: &SyntheticSessionTestGrant) -> Self {
        Self {
            grant_kind: SessionGrantKind::SyntheticTestOnly,
            bound_runner_key: Some(grant.runner_key.clone()),
            bound_execution_identity_token: Some(grant.execution_identity_token.clone()),
            bound_transaction_id: Some(grant.transaction_id.clone()),
            expires_at_epoch_seconds: grant.expires_at_epoch_seconds,
            is_open: Some(Arc::new(AtomicBool::new(true))),
            allow_start: true,
            allow_stop: true,
        }
    }

    /// Live path: verifies an Owner authorization request using HMAC-SHA256 and mints a TrustedLive gate.
    pub fn from_trusted_owner_authorization<
        V: crate::windows_scm_executor::TrustedOwnerAuthorizationVerifier,
    >(
        verifier: &V,
        request: &crate::windows_scm_executor::TrustedOwnerAuthorizationRequest,
    ) -> Result<Self, crate::windows_scm_executor::ScmApiError> {
        let scm_gate = verifier.verify(request)?;
        if !scm_gate.is_trusted_live() || !scm_gate.allows_mutation() {
            return Err(crate::windows_scm_executor::ScmApiError::GateClosed);
        }
        if !request.allow_start && !request.allow_stop {
            return Err(crate::windows_scm_executor::ScmApiError::GateClosed);
        }
        Ok(Self::mint_trusted_live(
            &request.service_name,
            &request.execution_identity_token,
            &request.transaction_id,
            request.expires_at_epoch_seconds,
            request.allow_start,
            request.allow_stop,
        ))
    }

    pub(crate) fn mint_trusted_live(
        runner_key: &str,
        execution_identity_token: &str,
        transaction_id: &str,
        expires_at_epoch_seconds: u64,
        allow_start: bool,
        allow_stop: bool,
    ) -> Self {
        Self {
            grant_kind: SessionGrantKind::TrustedLive,
            bound_runner_key: Some(runner_key.to_string()),
            bound_execution_identity_token: Some(execution_identity_token.to_string()),
            bound_transaction_id: Some(transaction_id.to_string()),
            expires_at_epoch_seconds,
            is_open: Some(Arc::new(AtomicBool::new(true))),
            allow_start,
            allow_stop,
        }
    }

    pub fn bound_transaction_id(&self) -> Option<&str> {
        self.bound_transaction_id.as_deref()
    }

    pub fn allow_start(&self) -> bool {
        self.allow_start
    }

    pub fn allow_stop(&self) -> bool {
        self.allow_stop
    }

    pub fn allows_start(&self) -> bool {
        self.is_open() && self.allow_start
    }

    pub fn allows_stop(&self) -> bool {
        self.is_open() && self.allow_stop
    }

    pub fn is_trusted_live(&self) -> bool {
        self.grant_kind == SessionGrantKind::TrustedLive && self.is_open()
    }

    pub fn is_open(&self) -> bool {
        self.is_open
            .as_ref()
            .map(|b| b.load(Ordering::Acquire))
            .unwrap_or(false)
    }

    pub fn authorizes_runner(
        &self,
        record: &RunnerRecord,
        now_epoch_seconds: u64,
    ) -> Result<(), &'static str> {
        if !self.is_open() {
            return Err("session.gate-closed");
        }
        if now_epoch_seconds > self.expires_at_epoch_seconds {
            return Err("session.gate-expired");
        }
        if let Some(ref bound_key) = self.bound_runner_key {
            if bound_key != &record.local_runner_key {
                return Err("session.target-runner-mismatch");
            }
        } else {
            return Err("session.gate-unbound");
        }
        if let Some(ref bound_id) = self.bound_execution_identity_token {
            if bound_id != &record.execution_identity_ref.key {
                return Err("session.identity-mismatch");
            }
        } else {
            return Err("session.identity-unbound");
        }
        if self.bound_transaction_id.is_none() || self.bound_transaction_id.as_deref() == Some("") {
            return Err("session.transaction-unbound");
        }
        Ok(())
    }

    pub fn authorizes_start(
        &self,
        record: &RunnerRecord,
        now_epoch_seconds: u64,
    ) -> Result<(), &'static str> {
        self.authorizes_runner(record, now_epoch_seconds)?;
        if !self.allow_start {
            return Err("session.start-not-authorized");
        }
        Ok(())
    }

    pub fn authorizes_stop(
        &self,
        record: &RunnerRecord,
        now_epoch_seconds: u64,
    ) -> Result<(), &'static str> {
        self.authorizes_runner(record, now_epoch_seconds)?;
        if !self.allow_stop {
            return Err("session.stop-not-authorized");
        }
        Ok(())
    }

    pub fn close(&self) {
        if let Some(ref b) = self.is_open {
            b.store(false, Ordering::Release);
        }
    }
}

/// Gated authentic user-session process transport.
///
/// Sealed closed by default (`LiveSessionExecutionGate::CLOSED`).
/// When closed or synthetic, all live process mutation requests return an explicit error without
/// spawning processes or modifying workstation state.
#[derive(Clone, Debug, Default)]
pub struct GatedUserSessionProcessTransport {
    gate: Arc<Mutex<LiveSessionExecutionGate>>,
}

impl GatedUserSessionProcessTransport {
    pub fn closed() -> Self {
        Self {
            gate: Arc::new(Mutex::new(LiveSessionExecutionGate::CLOSED)),
        }
    }

    pub fn from_synthetic_test_grant(grant: &SyntheticSessionTestGrant) -> Self {
        Self {
            gate: Arc::new(Mutex::new(
                LiveSessionExecutionGate::from_synthetic_test_grant(grant),
            )),
        }
    }

    pub fn with_gate(gate: LiveSessionExecutionGate) -> Self {
        Self {
            gate: Arc::new(Mutex::new(gate)),
        }
    }

    pub fn arm_with_gate(&self, gate: LiveSessionExecutionGate) {
        *self.gate.lock().unwrap_or_else(|p| p.into_inner()) = gate;
    }

    pub fn close(&self) {
        *self.gate.lock().unwrap_or_else(|p| p.into_inner()) = LiveSessionExecutionGate::CLOSED;
    }

    pub fn current_gate(&self) -> LiveSessionExecutionGate {
        self.gate.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn gate(&self) -> LiveSessionExecutionGate {
        self.current_gate()
    }
}

impl UserSessionProcessTransport for GatedUserSessionProcessTransport {
    fn launch_listener(&self, record: &RunnerRecord) -> Result<bool, String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let gate = self.current_gate();
        gate.authorizes_start(record, now)
            .map_err(|e| format!("session.transport-refused: {e}"))?;

        if !gate.is_trusted_live() {
            return Err("session.synthetic-gate-refuses-live-mutation".to_owned());
        }

        let entrypoint = record.runner_home.join("run.cmd");
        if !entrypoint.is_file() {
            return Err("session.entrypoint-missing".to_owned());
        }
        if !crate::runner_observer::verify_path_and_ancestor_ownership(&record.runner_home) {
            return Err("session.runner-home-unverified".to_owned());
        }

        // Pre-side-effect: observe session state and verify worker is not busy
        let pre_obs = crate::windows_runner_discovery::observe_runner_processes_with_pids(
            &record.runner_home,
        );
        if !pre_obs.evidence_complete {
            return Err("session.incomplete-process-evidence".to_owned());
        }
        if pre_obs.worker_pid.is_some() || pre_obs.worker_present {
            return Err("session.worker-busy".to_owned());
        }
        if pre_obs.listener_pid.is_some() || pre_obs.listener_present {
            return Ok(true);
        }

        #[cfg(windows)]
        {
            let mut cmd = std::process::Command::new("cmd.exe");
            cmd.arg("/c")
                .arg(&entrypoint)
                .current_dir(&record.runner_home);
            cmd.spawn()
                .map(|_| true)
                .map_err(|e| format!("session.spawn-failed: {e}"))
        }
        #[cfg(not(windows))]
        {
            let _ = record;
            Err("session.unsupported-platform".to_owned())
        }
    }

    fn request_graceful_stop(&self, record: &RunnerRecord) -> Result<bool, String> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let gate = self.current_gate();
        gate.authorizes_stop(record, now)
            .map_err(|e| format!("session.transport-refused: {e}"))?;

        if !gate.is_trusted_live() {
            return Err("session.synthetic-gate-refuses-live-mutation".to_owned());
        }

        if !crate::runner_observer::verify_path_and_ancestor_ownership(&record.runner_home) {
            return Err("session.runner-home-unverified".to_owned());
        }

        // Pre-side-effect: observe session state and verify worker is not busy
        let pre_obs = crate::windows_runner_discovery::observe_runner_processes_with_pids(
            &record.runner_home,
        );
        if !pre_obs.evidence_complete {
            return Err("session.incomplete-process-evidence".to_owned());
        }
        if pre_obs.worker_pid.is_some() || pre_obs.worker_present {
            return Err("session.worker-busy".to_owned());
        }
        let Some(pid) = pre_obs.listener_pid else {
            return Ok(true);
        };

        #[cfg(windows)]
        {
            unsafe {
                use windows_sys::Win32::Foundation::{
                    CloseHandle, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
                };
                use windows_sys::Win32::System::Threading::{
                    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_TERMINATE,
                };
                const SYNCHRONIZE: u32 = 0x0010_0000;
                let handle = OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, 0, pid);
                if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                    return Err(format!("session.open-pid-{pid}-failed"));
                }
                let res = TerminateProcess(handle, 0);
                if res == 0 {
                    CloseHandle(handle);
                    return Err(format!("session.terminate-pid-{pid}-failed"));
                }
                let wait_res = WaitForSingleObject(handle, 5000);
                CloseHandle(handle);
                if wait_res != WAIT_OBJECT_0 {
                    return Err(format!("session.terminate-pid-{pid}-timeout"));
                }
            }
            // Strict post-action readback inside transport:
            let post_obs = self.observe_session(record);
            if post_obs != Some(DiscoveredLifecycle::Stopped) {
                return Err("session.stop-readback-unconfirmed".to_owned());
            }
            Ok(true)
        }
        #[cfg(not(windows))]
        {
            let _ = pid;
            Ok(true)
        }
    }

    fn observe_session(&self, record: &RunnerRecord) -> Option<DiscoveredLifecycle> {
        #[cfg(windows)]
        {
            let discovered = crate::windows_runner_discovery::observe_runner_processes_with_pids(
                &record.runner_home,
            );
            if !discovered.evidence_complete {
                Some(DiscoveredLifecycle::Unknown)
            } else if discovered.worker_pid.is_some() {
                Some(DiscoveredLifecycle::Busy)
            } else if discovered.listener_pid.is_some() {
                Some(DiscoveredLifecycle::Listening)
            } else {
                Some(DiscoveredLifecycle::Stopped)
            }
        }
        #[cfg(not(windows))]
        {
            let _ = record;
            None
        }
    }

    fn arm_session_gate(&self, gate: LiveSessionExecutionGate) -> bool {
        self.arm_with_gate(gate);
        true
    }

    fn disarm_session_gate(&self) {
        self.close();
    }
}

/// Simulated user session process transport for tests and qualification.
#[derive(Clone, Debug, Default)]
pub struct SimulatedUserSessionProcessTransport {
    pub launched: Arc<Mutex<Vec<String>>>,
    pub stopped: Arc<Mutex<Vec<String>>>,
    pub active: Arc<Mutex<BTreeMap<String, DiscoveredLifecycle>>>,
}

impl SimulatedUserSessionProcessTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_active_session(self, key: &str, state: DiscoveredLifecycle) -> Self {
        self.active.lock().unwrap().insert(key.to_string(), state);
        self
    }
}

impl UserSessionProcessTransport for SimulatedUserSessionProcessTransport {
    fn launch_listener(&self, record: &RunnerRecord) -> Result<bool, String> {
        self.launched
            .lock()
            .unwrap()
            .push(record.local_runner_key.clone());
        self.active.lock().unwrap().insert(
            record.local_runner_key.clone(),
            DiscoveredLifecycle::Listening,
        );
        Ok(true)
    }

    fn request_graceful_stop(&self, record: &RunnerRecord) -> Result<bool, String> {
        self.stopped
            .lock()
            .unwrap()
            .push(record.local_runner_key.clone());
        self.active.lock().unwrap().insert(
            record.local_runner_key.clone(),
            DiscoveredLifecycle::Stopped,
        );
        Ok(true)
    }

    fn observe_session_for_key(&self, key: &str) -> Option<DiscoveredLifecycle> {
        // Synthetic transports always supply complete evidence and never fall
        // through to volatile host process snapshots.
        Some(
            self.active
                .lock()
                .unwrap()
                .get(key)
                .copied()
                .unwrap_or(DiscoveredLifecycle::Stopped),
        )
    }
}

/// Standard fail-closed user session coordinator that verifies execution identity,
/// home directory, run.cmd entrypoint, work root ownership, and process state.
pub struct StandardSessionCoordinator {
    transport: Arc<dyn UserSessionProcessTransport>,
}

impl Default for StandardSessionCoordinator {
    fn default() -> Self {
        Self {
            transport: Arc::new(InertUserSessionProcessTransport),
        }
    }
}

impl StandardSessionCoordinator {
    pub fn new(transport: Arc<dyn UserSessionProcessTransport>) -> Self {
        Self { transport }
    }

    pub fn inert() -> Self {
        Self::default()
    }

    pub fn transport(&self) -> &Arc<dyn UserSessionProcessTransport> {
        &self.transport
    }
}

impl MultiRunnerSessionCoordinator for StandardSessionCoordinator {
    fn dispatch_session(
        &self,
        record: &RunnerRecord,
        action: crate::runner_session_backend::PreparedSessionAction,
    ) -> Result<bool, String> {
        if !matches!(record.backend, RegistryBackendBinding::UserSession) {
            return Err("session.not-user-session-backend".to_owned());
        }
        if !record.runner_home.is_dir() {
            return Err("session.runner-home-missing".to_owned());
        }
        let entrypoint = record.runner_home.join("run.cmd");
        if !entrypoint.is_file() {
            return Err("session.entrypoint-missing".to_owned());
        }
        if !record.work_root.exists()
            && !record
                .work_root
                .parent()
                .map(|p| p.is_dir())
                .unwrap_or(false)
        {
            return Err("session.work-root-not-owned".to_owned());
        }

        // Sealed-closed production transport: refuse mutation without probing
        // volatile host process evidence (keeps the contract host-independent).
        if self.transport.sealed_closed() {
            return match action {
                crate::runner_session_backend::PreparedSessionAction::RequestGracefulStop => {
                    self.transport.request_graceful_stop(record)
                }
                crate::runner_session_backend::PreparedSessionAction::LaunchOwnedListener => {
                    self.transport.launch_listener(record)
                }
                crate::runner_session_backend::PreparedSessionAction::AdoptVerifiedListener => {
                    Err("session.transport-closed-production-inert".to_owned())
                }
            };
        }

        // Reparse point and ownership boundary checks (fail-closed)
        #[cfg(windows)]
        {
            if crate::installation::is_reparse_point(&record.runner_home).unwrap_or(true) {
                return Err("session.runner-home-reparse-point".to_owned());
            }
            if crate::runner_observer::current_user_owns_path(&record.runner_home) != Ok(true) {
                return Err("session.runner-home-not-owned".to_owned());
            }
            if record.work_root.exists()
                && crate::installation::is_reparse_point(&record.work_root).unwrap_or(true)
            {
                return Err("session.work-root-reparse-point".to_owned());
            }
            if !crate::runner_observer::verify_path_and_ancestor_ownership(&record.work_root) {
                return Err("session.work-root-not-owned".to_owned());
            }
        }

        // Fresh process observation
        let (listener_active, worker_active, obs_ok) = if let Some(transport_obs) =
            self.transport.observe_session(record)
        {
            match transport_obs {
                DiscoveredLifecycle::Listening => (true, false, true),
                DiscoveredLifecycle::Busy => (true, true, true),
                DiscoveredLifecycle::Stopped => (false, false, true),
                DiscoveredLifecycle::Unknown => (false, false, false),
            }
        } else {
            crate::windows_runner_discovery::observe_runner_processes_for_home(&record.runner_home)
        };

        if !obs_ok {
            return Err("session.process-evidence-incomplete".to_owned());
        }

        match action {
            crate::runner_session_backend::PreparedSessionAction::RequestGracefulStop => {
                if worker_active {
                    return Err("session.busy-worker".to_owned());
                }
                if !listener_active {
                    return Ok(true);
                }
                let stopped = self.transport.request_graceful_stop(record)?;
                if stopped {
                    let after = self.transport.observe_session(record);
                    if after != Some(DiscoveredLifecycle::Stopped) {
                        return Err("session.stop-readback-unconfirmed".to_owned());
                    }
                }
                Ok(stopped)
            }
            crate::runner_session_backend::PreparedSessionAction::LaunchOwnedListener => {
                if worker_active {
                    return Err("session.busy-worker".to_owned());
                }
                if listener_active {
                    return Ok(true);
                }
                #[cfg(windows)]
                {
                    let supervisor = crate::WindowsUserSessionSupervisorAdapter::for_runner_home(
                        &record.runner_home,
                    );
                    if supervisor.readiness() != crate::WindowsSupervisorReadiness::Ready {
                        return Err("session.readiness-check-failed".to_owned());
                    }
                }
                let launched = self.transport.launch_listener(record)?;
                if launched {
                    let after = self.transport.observe_session(record);
                    if !matches!(
                        after,
                        Some(DiscoveredLifecycle::Listening) | Some(DiscoveredLifecycle::Busy)
                    ) {
                        return Err("session.launch-readback-unconfirmed".to_owned());
                    }
                }
                Ok(launched)
            }
            crate::runner_session_backend::PreparedSessionAction::AdoptVerifiedListener => {
                if worker_active {
                    return Err("session.busy-worker".to_owned());
                }
                if !listener_active {
                    return Err("session.no-listener-to-adopt".to_owned());
                }
                Ok(true)
            }
        }
    }

    fn observe_session_for_key(&self, key: &str) -> Option<DiscoveredLifecycle> {
        self.transport.observe_session_for_key(key)
    }

    fn arm_session_gate(&self, gate: LiveSessionExecutionGate) -> bool {
        self.transport.arm_session_gate(gate)
    }

    fn disarm_session_gate(&self) {
        self.transport.disarm_session_gate();
    }
}

/// Multi-runner admission coordinator bound to an authentic AdmissionControlBackend.
pub struct BoundRunnerAdmissionCoordinator<B> {
    scope: crate::RegistrationScope,
    runner_id: u64,
    backend: Arc<Mutex<B>>,
}

impl<B: crate::AdmissionControlBackend> BoundRunnerAdmissionCoordinator<B> {
    pub fn new(scope: crate::RegistrationScope, runner_id: u64, backend: B) -> Self {
        Self {
            scope,
            runner_id,
            backend: Arc::new(Mutex::new(backend)),
        }
    }
}

impl<B: crate::AdmissionControlBackend + Send + Sync> MultiRunnerAdmissionCoordinator
    for BoundRunnerAdmissionCoordinator<B>
{
    fn observe_selector_detail(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<AdmissionSelectorObservation, String> {
        if *scope != self.scope || runner_id != self.runner_id {
            return Err(format!(
                "admission.scope-or-runner-id-mismatch: expected ({:?}, {}), got ({scope:?}, {runner_id})",
                self.scope, self.runner_id
            ));
        }
        let mut guard = self.backend.lock().map_err(|e| e.to_string())?;
        match guard.observe_admission_selector() {
            Ok(obs) => Ok(AdmissionSelectorObservation {
                present: match obs.selector {
                    crate::AdmissionSelectorState::Present => Some(true),
                    crate::AdmissionSelectorState::Absent => Some(false),
                    crate::AdmissionSelectorState::Unknown => None,
                },
                remote_busy: Some(obs.runner_busy),
            }),
            Err(e) => Err(e.to_string()),
        }
    }

    fn advertise_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<bool, String> {
        if *scope != self.scope || runner_id != self.runner_id {
            return Err("admission.scope-or-runner-id-mismatch".to_owned());
        }
        let mut guard = self.backend.lock().map_err(|e| e.to_string())?;
        match guard.advertise_capacity() {
            Ok(obs) => Ok(obs.selector == crate::AdmissionSelectorState::Present),
            Err(e) => Err(e.to_string()),
        }
    }

    fn withdraw_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<(bool, Option<bool>), String> {
        if *scope != self.scope || runner_id != self.runner_id {
            return Err("admission.scope-or-runner-id-mismatch".to_owned());
        }
        let mut guard = self.backend.lock().map_err(|e| e.to_string())?;
        match guard.withdraw_capacity() {
            Ok(obs) => Ok((
                obs.selector == crate::AdmissionSelectorState::Absent,
                Some(obs.runner_busy),
            )),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// In-process stateful admission coordinator for testing, qualification, and sandbox environments.
#[derive(Clone, Default)]
pub struct InProcessAdmissionCoordinator {
    selectors: Arc<Mutex<BTreeMap<(crate::RegistrationScope, u64), bool>>>,
    fail_advertise: Arc<Mutex<bool>>,
}

impl InProcessAdmissionCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_fail_advertise(&self, fail: bool) {
        *self.fail_advertise.lock().unwrap() = fail;
    }

    pub fn with_selector(
        self,
        scope: crate::RegistrationScope,
        runner_id: u64,
        present: bool,
    ) -> Self {
        self.selectors
            .lock()
            .unwrap()
            .insert((scope, runner_id), present);
        self
    }

    pub fn set_selector(&self, scope: crate::RegistrationScope, runner_id: u64, present: bool) {
        self.selectors
            .lock()
            .unwrap()
            .insert((scope, runner_id), present);
    }
}

impl MultiRunnerAdmissionCoordinator for InProcessAdmissionCoordinator {
    fn observe_selector_detail(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<AdmissionSelectorObservation, String> {
        Ok(AdmissionSelectorObservation {
            present: self
                .selectors
                .lock()
                .unwrap()
                .get(&(scope.clone(), runner_id))
                .copied(),
            remote_busy: None,
        })
    }

    fn advertise_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<bool, String> {
        if *self.fail_advertise.lock().unwrap() {
            return Err("admission.network-failure-simulated".to_owned());
        }
        self.selectors
            .lock()
            .unwrap()
            .insert((scope.clone(), runner_id), true);
        Ok(true)
    }

    fn withdraw_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<(bool, Option<bool>), String> {
        self.selectors
            .lock()
            .unwrap()
            .insert((scope.clone(), runner_id), false);
        Ok((true, None))
    }
}

/// Registration info for an enrolled runner target.
#[derive(Clone, Debug)]
pub struct RunnerTargetRegistration {
    pub scope: crate::RegistrationScope,
    pub runner_id: u64,
    pub service_name: Option<String>,
    pub runner_home: Option<PathBuf>,
    pub is_user_session: bool,
    expected_service: Option<RegisteredServiceIdentity>,
}

#[derive(Clone, Debug)]
struct RegisteredServiceIdentity {
    image_token: String,
    execution_identity_token: String,
}

type RunnerAdmissionMap =
    BTreeMap<(crate::RegistrationScope, u64), Arc<dyn MultiRunnerAdmissionCoordinator>>;

pub type AdmissionCoordinatorFactory =
    Arc<dyn Fn(&RunnerRecord) -> Option<Arc<dyn MultiRunnerAdmissionCoordinator>> + Send + Sync>;

pub type AdmissionBackendFactory = Arc<
    dyn Fn(
            &crate::AdmissionBinding,
        ) -> Result<Box<dyn crate::AdmissionControlBackend + Send + Sync>, String>
        + Send
        + Sync,
>;

/// Builds the authentic exact BoundRunnerAdmissionCoordinator for an active enrolled record
/// that requests managed admission and has a valid credential reference.
#[cfg(any(windows, unix))]
pub fn default_runner_admission_coordinator(
    record: &RunnerRecord,
) -> Option<Arc<dyn MultiRunnerAdmissionCoordinator>> {
    if !record.managed_admission || !record.is_active_enrollment() {
        return None;
    }
    let cred_ref = record.credential_ref.as_ref()?;
    let ownership = Some(crate::ReservedLabelOwnership {
        scope: record.registration_scope.clone(),
        runner_id: record.runner_id,
        label: crate::RESERVED_ADMISSION_LABEL.to_owned(),
    });
    let binding = crate::AdmissionBinding::new(
        record.registration_scope.clone(),
        record.runner_id,
        record.expected_runner_name.clone(),
        cred_ref.clone(),
        ownership,
    )
    .ok()?;
    #[cfg(windows)]
    let bound = {
        let backend = crate::windows_github_admission_backend(binding).ok()?;
        crate::BoundRunnerAdmissionCoordinator::new(
            record.registration_scope.clone(),
            record.runner_id,
            backend,
        )
    };
    #[cfg(unix)]
    let bound = {
        let backend = crate::unix_tls::unix_github_admission_backend(binding).ok()?;
        crate::BoundRunnerAdmissionCoordinator::new(
            record.registration_scope.clone(),
            record.runner_id,
            backend,
        )
    };
    // Wrap real GitHub admission I/O in a non-blocking coalescing background worker
    // so slow HTTP calls never stall Mutex<AgentCore>, local policy, or local IPC.
    Some(Arc::new(crate::BackgroundAdmissionCoordinator::spawn(
        bound,
    )))
}

#[cfg(not(any(windows, unix)))]
pub fn default_runner_admission_coordinator(
    _record: &RunnerRecord,
) -> Option<Arc<dyn MultiRunnerAdmissionCoordinator>> {
    None
}

/// Authoritative multi-runner lifecycle backend for installed production runtime.
///
/// Obtains fresh observations from the Windows SCM and runner processes for each enrolled runner key,
/// dispatches narrow SCM actions through PrivilegedScmHelper (sealed closed in production),
/// and coordinates admission label advertisement and withdrawal with fail-closed semantics.
pub struct AuthoritativeMultiRunnerLifecycleBackend<B> {
    helper: PrivilegedScmHelper<B>,
    admission: Option<Arc<dyn MultiRunnerAdmissionCoordinator>>,
    admission_coordinators: Arc<Mutex<RunnerAdmissionMap>>,
    session: Option<Arc<dyn MultiRunnerSessionCoordinator>>,
    runner_targets: Arc<Mutex<BTreeMap<String, RunnerTargetRegistration>>>,
    coordinator_factory: Option<AdmissionCoordinatorFactory>,
    admission_backend_factory: Option<AdmissionBackendFactory>,
}

impl<B: ScmControlBackend + Send + Sync + 'static> AuthoritativeMultiRunnerLifecycleBackend<B> {
    pub fn new(helper: PrivilegedScmHelper<B>) -> Self {
        Self {
            helper,
            admission: None,
            admission_coordinators: Arc::new(Mutex::new(BTreeMap::new())),
            session: None,
            runner_targets: Arc::new(Mutex::new(BTreeMap::new())),
            coordinator_factory: None,
            admission_backend_factory: None,
        }
    }

    pub fn with_coordinator_factory(mut self, factory: AdmissionCoordinatorFactory) -> Self {
        self.coordinator_factory = Some(factory);
        self
    }

    pub fn with_admission_backend_factory(mut self, factory: AdmissionBackendFactory) -> Self {
        self.admission_backend_factory = Some(factory);
        self
    }

    pub fn with_admission_coordinator(
        mut self,
        coordinator: Arc<dyn MultiRunnerAdmissionCoordinator>,
    ) -> Self {
        self.admission = Some(coordinator);
        self
    }

    pub fn register_runner_admission_coordinator(
        &self,
        scope: crate::RegistrationScope,
        runner_id: u64,
        coordinator: Arc<dyn MultiRunnerAdmissionCoordinator>,
    ) {
        let previous = self
            .admission_coordinators
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert((scope, runner_id), coordinator);
        drop(previous);
    }

    pub fn get_runner_admission_coordinator(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Option<Arc<dyn MultiRunnerAdmissionCoordinator>> {
        self.get_admission_coordinator(scope, runner_id)
    }

    fn get_admission_coordinator(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Option<Arc<dyn MultiRunnerAdmissionCoordinator>> {
        let coords = self
            .admission_coordinators
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(coord) = coords.get(&(scope.clone(), runner_id)) {
            return Some(Arc::clone(coord));
        }
        if coords.is_empty() {
            return self.admission.as_ref().map(Arc::clone);
        }
        None
    }

    pub fn with_session_coordinator(
        mut self,
        coordinator: Arc<dyn MultiRunnerSessionCoordinator>,
    ) -> Self {
        self.session = Some(coordinator);
        self
    }

    pub fn helper(&self) -> &PrivilegedScmHelper<B> {
        &self.helper
    }

    pub fn session(&self) -> Option<&Arc<dyn MultiRunnerSessionCoordinator>> {
        self.session.as_ref()
    }
}

impl<B: ScmControlBackend + Send + Sync + 'static> MultiRunnerLifecycleBackend
    for AuthoritativeMultiRunnerLifecycleBackend<B>
{
    fn register_runner_target(
        &self,
        local_runner_key: &str,
        scope: crate::RegistrationScope,
        runner_id: u64,
    ) {
        self.register_runner_target_with_service(local_runner_key, scope, runner_id, None);
    }

    fn register_runner_target_with_service(
        &self,
        local_runner_key: &str,
        scope: crate::RegistrationScope,
        runner_id: u64,
        service_name: Option<&str>,
    ) {
        self.register_runner_target_detailed(
            local_runner_key,
            scope,
            runner_id,
            service_name,
            None,
            false,
        );
    }

    fn register_runner_target_detailed(
        &self,
        local_runner_key: &str,
        scope: crate::RegistrationScope,
        runner_id: u64,
        service_name: Option<&str>,
        runner_home: Option<&Path>,
        is_user_session: bool,
    ) {
        self.runner_targets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                local_runner_key.to_string(),
                RunnerTargetRegistration {
                    scope,
                    runner_id,
                    service_name: service_name.map(|s| s.to_string()),
                    runner_home: runner_home.map(|p| p.to_path_buf()),
                    is_user_session,
                    expected_service: None,
                },
            );
    }

    fn register_runner_record(&self, record: &RunnerRecord) {
        if !record.is_active_enrollment() {
            return;
        }
        let service_name = match &record.backend {
            RegistryBackendBinding::WindowsService { service_name } => Some(service_name.as_str()),
            _ => None,
        };
        let is_user_session = matches!(&record.backend, RegistryBackendBinding::UserSession);
        self.runner_targets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                record.local_runner_key.clone(),
                RunnerTargetRegistration {
                    scope: record.registration_scope.clone(),
                    runner_id: record.runner_id,
                    service_name: service_name.map(str::to_owned),
                    runner_home: Some(record.runner_home.clone()),
                    is_user_session,
                    expected_service: service_name.map(|_| RegisteredServiceIdentity {
                        image_token: crate::runner_service_image_token(&record.runner_home),
                        execution_identity_token: record.execution_identity_ref.key.clone(),
                    }),
                },
            );
        if record.managed_admission {
            let coord = if let Some(ref factory) = self.coordinator_factory {
                factory(record)
            } else if let Some(ref backend_factory) = self.admission_backend_factory {
                if let Some(cred_ref) = record.credential_ref.as_ref() {
                    let ownership = Some(crate::ReservedLabelOwnership {
                        scope: record.registration_scope.clone(),
                        runner_id: record.runner_id,
                        label: crate::RESERVED_ADMISSION_LABEL.to_owned(),
                    });
                    if let Ok(binding) = crate::AdmissionBinding::new(
                        record.registration_scope.clone(),
                        record.runner_id,
                        record.expected_runner_name.clone(),
                        cred_ref.clone(),
                        ownership,
                    ) {
                        if let Ok(backend) = backend_factory(&binding) {
                            Some(Arc::new(crate::BoundRunnerAdmissionCoordinator::new(
                                record.registration_scope.clone(),
                                record.runner_id,
                                backend,
                            ))
                                as Arc<dyn MultiRunnerAdmissionCoordinator>)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                default_runner_admission_coordinator(record)
            };
            if let Some(coord) = coord {
                self.register_runner_admission_coordinator(
                    record.registration_scope.clone(),
                    record.runner_id,
                    coord,
                );
            }
        }
    }

    fn unregister_runner_target(&self, local_runner_key: &str) {
        let removed = self
            .runner_targets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(local_runner_key);
        if let Some(reg) = removed {
            let previous = self
                .admission_coordinators
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&(reg.scope, reg.runner_id));
            drop(previous);
        }
    }

    fn admission_sync_statuses(&self) -> Vec<crate::RunnerAdmissionSyncStatus> {
        let mut out = Vec::new();
        let coords = self
            .admission_coordinators
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        for coord in coords.values() {
            out.extend(coord.sync_statuses());
        }
        if out.is_empty() {
            if let Some(ref coord) = self.admission {
                out.extend(coord.sync_statuses());
            }
        }
        out
    }

    fn observe_runners(&self, local_runner_keys: &[String]) -> Vec<PerRunnerObservation> {
        let mut observations = Vec::new();
        let targets = self
            .runner_targets
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();

        for key in local_runner_keys {
            let target_reg = targets.get(key);
            let is_user_session = target_reg
                .as_ref()
                .map(|r| r.is_user_session)
                .unwrap_or(false);
            let runner_home = target_reg.as_ref().and_then(|r| r.runner_home.as_deref());

            let mut scm_state = None;
            let mut listener_state = None;
            let mut reason_code = None;
            let (lifecycle, ownership, worker_present, process_evidence_complete) =
                if is_user_session {
                    if let Some(transport_obs) = self
                        .session
                        .as_ref()
                        .and_then(|s| s.observe_session_for_key(key))
                    {
                        let busy = matches!(transport_obs, DiscoveredLifecycle::Busy);
                        let valid_obs = !matches!(transport_obs, DiscoveredLifecycle::Unknown);
                        listener_state = Some(transport_obs);
                        if !valid_obs {
                            reason_code = Some("runners-session-observation-unknown");
                        }
                        (transport_obs, valid_obs, busy, valid_obs)
                    } else if let Some(home) = runner_home {
                        let (listener_active, worker_active, obs_ok) =
                            crate::windows_runner_discovery::observe_runner_processes_for_home(
                                home,
                            );
                        if worker_active {
                            // Preserve busy even when process evidence is incomplete.
                            listener_state = Some(DiscoveredLifecycle::Busy);
                            if !obs_ok {
                                reason_code = Some("runners-process-evidence-incomplete");
                            }
                            (DiscoveredLifecycle::Busy, obs_ok, true, obs_ok)
                        } else if !obs_ok {
                            reason_code = Some("runners-process-evidence-incomplete");
                            (DiscoveredLifecycle::Unknown, false, false, false)
                        } else if listener_active {
                            listener_state = Some(DiscoveredLifecycle::Listening);
                            (DiscoveredLifecycle::Listening, true, false, true)
                        } else {
                            listener_state = Some(DiscoveredLifecycle::Stopped);
                            (DiscoveredLifecycle::Stopped, true, false, true)
                        }
                    } else {
                        reason_code = Some("runners-session-home-unregistered");
                        (DiscoveredLifecycle::Unknown, false, false, false)
                    }
                } else {
                    let service_query = target_reg
                        .and_then(|r| r.service_name.as_deref())
                        .unwrap_or(key.as_str());

                    let snap = self.helper.backend().query_exact(service_query);
                    match snap {
                        Ok(s) => {
                            scm_state = Some(s.observation.state);
                            listener_state = s.listener_state;
                            let effective_lifecycle =
                                s.listener_state.unwrap_or(s.observation.state);
                            let busy = s.worker_present.unwrap_or(false)
                                || matches!(effective_lifecycle, DiscoveredLifecycle::Busy);
                            let evidence_complete = s.process_evidence_complete.unwrap_or(
                                !matches!(effective_lifecycle, DiscoveredLifecycle::Unknown)
                                    && !matches!(s.observation.state, DiscoveredLifecycle::Unknown),
                            );
                            // Refuse drift while planning, before the Agent can write the
                            // selector or request a change through the SCM helper.
                            let binding_matches = target_reg
                                .and_then(|target| target.expected_service.as_ref())
                                .is_none_or(|expected| {
                                    s.observation
                                        .service_name
                                        .eq_ignore_ascii_case(service_query)
                                        && s.image_token.eq_ignore_ascii_case(&expected.image_token)
                                        && s.execution_identity_token.eq_ignore_ascii_case(
                                            &expected.execution_identity_token,
                                        )
                                });
                            if !binding_matches {
                                reason_code = Some("runners-service-binding-drift");
                            } else if !s.observation.ownership_verified {
                                reason_code = Some("runners-ownership-unverified");
                            } else if matches!(s.observation.state, DiscoveredLifecycle::Unknown) {
                                reason_code = Some("runners-scm-state-unknown");
                            } else if !evidence_complete
                                || matches!(effective_lifecycle, DiscoveredLifecycle::Unknown)
                            {
                                reason_code = Some("runners-process-evidence-incomplete");
                            }
                            (
                                effective_lifecycle,
                                s.observation.ownership_verified
                                    && s.observation.image_path_matches
                                    && binding_matches,
                                busy,
                                evidence_complete && binding_matches,
                            )
                        }
                        Err(_) => {
                            reason_code = Some("runners-scm-query-unavailable");
                            (DiscoveredLifecycle::Unknown, false, false, false)
                        }
                    }
                };

            let (selector_present, selector_unknown, remote_busy) = match target_reg {
                Some(reg) => {
                    if let Some(coord) = self.get_admission_coordinator(&reg.scope, reg.runner_id) {
                        match coord.observe_selector_detail(&reg.scope, reg.runner_id) {
                            Ok(detail) => match detail.present {
                                Some(present) => (Some(present), false, detail.remote_busy),
                                None => {
                                    if reason_code.is_none() {
                                        reason_code = Some("runners-selector-observation-empty");
                                    }
                                    (None, true, detail.remote_busy)
                                }
                            },
                            Err(_) => {
                                if reason_code.is_none() {
                                    reason_code = Some("runners-selector-observation-failed");
                                }
                                (None, true, None)
                            }
                        }
                    } else {
                        if reason_code.is_none() {
                            reason_code = Some("runners-admission-coordinator-missing");
                        }
                        (None, true, None)
                    }
                }
                None => {
                    if reason_code.is_none() {
                        reason_code = Some("runners-target-unregistered");
                    }
                    (None, true, None)
                }
            };

            observations.push(PerRunnerObservation {
                local_runner_key: key.clone(),
                ownership_verified: ownership,
                lifecycle,
                worker_present,
                selector_present,
                selector_observation_unknown: selector_unknown,
                remote_busy,
                process_evidence_complete,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state,
                listener_state,
                reason_code,
            });
        }
        observations
    }

    fn dispatch_scm(&self, request: &PrivilegedScmRequest) -> PrivilegedScmReport {
        self.helper.dispatch(request)
    }

    fn withdraw_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<(bool, Option<bool>), String> {
        let coord = self
            .get_admission_coordinator(scope, runner_id)
            .ok_or_else(|| format!("admission.no-coordinator-for-runner:{scope:?}:{runner_id}"))?;
        coord.withdraw_selector(scope, runner_id)
    }

    fn advertise_selector(
        &self,
        scope: &crate::RegistrationScope,
        runner_id: u64,
    ) -> Result<bool, String> {
        let coord = self
            .get_admission_coordinator(scope, runner_id)
            .ok_or_else(|| format!("admission.no-coordinator-for-runner:{scope:?}:{runner_id}"))?;
        coord.advertise_selector(scope, runner_id)
    }

    fn dispatch_session(
        &self,
        record: &RunnerRecord,
        action: crate::runner_session_backend::PreparedSessionAction,
    ) -> Result<bool, String> {
        match &self.session {
            Some(coord) => coord.dispatch_session(record, action),
            None => StandardSessionCoordinator::default().dispatch_session(record, action),
        }
    }

    fn observe_session(&self, record: &RunnerRecord) -> Option<DiscoveredLifecycle> {
        match &self.session {
            Some(coord) => coord.observe_session(record),
            None => StandardSessionCoordinator::default().observe_session(record),
        }
    }

    fn arm_scm_gate(
        &self,
        gate: crate::windows_scm_executor::LiveScmExecutionGate,
    ) -> Result<(), crate::windows_scm_executor::ScmApiError> {
        self.helper.arm_with_gate(gate)
    }

    fn arm_session_gate(&self, gate: LiveSessionExecutionGate) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.arm_session_gate(gate))
    }

    fn disarm_lifecycle_gates(&self) {
        self.helper.disarm();
        if let Some(session) = &self.session {
            session.disarm_session_gate();
        }
    }

    fn target_host_token(&self) -> Option<&str> {
        Some(self.helper.target_host_token())
    }

    fn candidate_commit(&self) -> Option<&str> {
        Some(self.helper.candidate_commit())
    }

    fn active_transaction_id_for_service(&self, service_name: &str) -> Option<String> {
        self.helper.active_transaction_id_for_service(service_name)
    }

    fn active_transaction_id_for_session(&self, _runner_key: &str) -> Option<String> {
        None
    }
}

/// In-process single authority for `Observe -> Decide -> Reconcile`.
pub struct AgentCore<O, R, S> {
    observer: O,
    reconciler: R,
    store: S,
    config: AgentConfig,
    build: BuildProvenance,
    observation: AgentObservation,
    decision: AdmissionDecision,
    admission_control: AdmissionControlSnapshot,
    runner_registry: RunnerRegistryEditor,
    registry_store: Box<dyn RegistryStore>,
    last_runner_discovery: Option<DiscoveryReport>,
    inventory: crate::RunnerInventory,
    directory_inventory: crate::RunnerInventory,
    inventory_cache: Option<std::path::PathBuf>,
    discovery_generation: u64,
    #[cfg(windows)]
    service_inventory_counters: crate::service_inventory::ServiceCounters,
    runner_discovery_override: bool,
    multi_runner_backend: Option<Arc<dyn MultiRunnerLifecycleBackend>>,
    last_runner_reports: Vec<PrivilegedScmReport>,
    owner_authorization_ledger_path: Option<std::path::PathBuf>,
    #[cfg(test)]
    authority_provider: Option<Arc<dyn crate::windows_scm_executor::OwnerAuthoritySecretProvider>>,
    #[cfg(test)]
    authority_clock: Option<Arc<dyn crate::windows_scm_executor::TrustedClock>>,
    execution_context: Option<crate::windows_scm_executor::HostExecutionContext>,
    resource_controller: crate::WindowsResourceController,
    resource_capabilities: crate::ResourceControlCapabilities,
    auto_engine: crate::IntelligentAutoEngine,
    last_auto_eval: Option<crate::PolicyEvaluation>,
    started_instant: std::time::Instant,
    mesh_token_source: Option<Arc<dyn crate::MeshTokenSource>>,
    mesh_connector: Option<crate::BackgroundMeshConnector>,
    mesh_connector_error: Option<ReasonCode>,
    policy_revision: u64,
    zen_locally_enabled: bool,
    processed_remote_commands: VecDeque<(String, runnermesh_protocol::CommandReceiptRequest)>,
    last_remote_command_id: Option<String>,
    host_metrics_sampler: crate::HostMetricsSampler,
    coordination_lease: Option<LocalCoordinationLease>,
    node_profile_override: Option<crate::NodeProfile>,
    server_colocation_guard: crate::ServerCoLocationGuard,
    external_resource_statuses: Vec<crate::RunnerResourceControlStatus>,
    host_hint_output_path: Option<std::path::PathBuf>,
    last_host_hint_written: Option<(crate::HostActivityHint, std::time::Instant)>,
    last_wsl_bridge_eval: crate::WslHostBridgeEvaluation,
    supply_budget_tracker: crate::SupplyBudgetTracker,
    budget_ledger_path: Option<std::path::PathBuf>,
    budget_ledger: crate::LocalContributionLedger,
    last_budget_ledger_flush: Option<std::time::Instant>,
    last_budget_state: Option<crate::SupplyBudgetState>,
    last_allow_new_work: Option<bool>,
}

impl<O, R, S> AgentCore<O, R, S>
where
    O: AgentObserver,
    R: AgentReconciler,
    S: ConfigStore,
{
    pub fn new(
        observer: O,
        reconciler: R,
        store: S,
        build: BuildProvenance,
    ) -> Result<Self, AgentCoreError> {
        Self::with_registry_store(
            observer,
            reconciler,
            store,
            build,
            Box::new(MemoryRegistryStore::default()),
        )
    }

    /// Constructs an Agent with an explicit RegistryStore (sandbox file or memory).
    pub fn with_registry_store(
        observer: O,
        reconciler: R,
        store: S,
        build: BuildProvenance,
        registry_store: Box<dyn RegistryStore>,
    ) -> Result<Self, AgentCoreError> {
        let config = store.load()?.unwrap_or_default();
        validate_schema(&config)?;
        let loaded = registry_store.load().map_err(AgentCoreError::Registry)?;
        let runner_registry = match loaded {
            Some(registry) => {
                RunnerRegistryEditor::new(registry).map_err(AgentCoreError::Registry)?
            }
            None => RunnerRegistryEditor::empty(),
        };
        let observation = AgentObservation::unobserved();
        let decision = decide(&config, &observation);
        let admission_control = observation
            .admission_control
            .clone()
            .with_desired(DesiredAdmissionState::from_decision(&decision));
        let execution_context =
            crate::windows_scm_executor::HostExecutionContext::resolve_for_installed_runtime(
                &build,
            )
            .ok();
        let mut resource_controller = crate::WindowsResourceController::new();
        let resource_capabilities = resource_controller.capabilities();

        let initial_zen_local = config.zen == ZenOverride::Enabled;
        let mut core = Self {
            observer,
            reconciler,
            store,
            config,
            build,
            observation,
            decision,
            admission_control,
            runner_registry,
            registry_store,
            last_runner_discovery: None,
            inventory: crate::RunnerInventory::default(),
            directory_inventory: crate::RunnerInventory::default(),
            inventory_cache: None,
            discovery_generation: 0,
            #[cfg(windows)]
            service_inventory_counters: crate::service_inventory::ServiceCounters::default(),
            runner_discovery_override: false,
            multi_runner_backend: None,
            last_runner_reports: Vec::new(),
            owner_authorization_ledger_path: None,
            #[cfg(test)]
            authority_provider: None,
            #[cfg(test)]
            authority_clock: None,
            execution_context,
            resource_controller,
            resource_capabilities,
            auto_engine: crate::IntelligentAutoEngine::new(),
            last_auto_eval: None,
            started_instant: std::time::Instant::now(),
            mesh_token_source: None,
            mesh_connector: None,
            mesh_connector_error: None,
            policy_revision: 1,
            zen_locally_enabled: initial_zen_local,
            processed_remote_commands: VecDeque::new(),
            last_remote_command_id: None,
            host_metrics_sampler: crate::HostMetricsSampler::new(),
            coordination_lease: None,
            node_profile_override: None,
            server_colocation_guard: crate::ServerCoLocationGuard::new(),
            external_resource_statuses: Vec::new(),
            host_hint_output_path: None,
            last_host_hint_written: None,
            last_wsl_bridge_eval: crate::WslHostBridgeEvaluation::inactive(),
            supply_budget_tracker: crate::SupplyBudgetTracker::new(),
            budget_ledger_path: None,
            budget_ledger: crate::LocalContributionLedger::default(),
            last_budget_ledger_flush: None,
            last_budget_state: None,
            last_allow_new_work: None,
        };
        core.reconfigure_mesh_connector();
        Ok(core)
    }

    /// Attaches a persistent 7-day budget ledger file path and hydrates today's busy seconds.
    /// Fails closed on corrupt/symlink/newer-schema files by leaving `budget_ledger_path = None`
    /// so unrecognized files on disk are NEVER overwritten.
    pub fn attach_budget_ledger_path(&mut self, path: std::path::PathBuf) {
        match crate::load_budget_ledger(&path) {
            Ok(Some(loaded)) => {
                let wall_unix_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let today_key = crate::local_day_key(
                    wall_unix_ms,
                    self.config.supply_budget.reset_utc_offset_minutes,
                );
                let used_secs = loaded.daily_used_secs_for(today_key);
                if used_secs > 0 {
                    self.supply_budget_tracker
                        .restore_daily_usage(today_key, used_secs);
                }
                self.budget_ledger = loaded;
                self.budget_ledger_path = Some(path);
            }
            Ok(None) => {
                self.budget_ledger_path = Some(path);
            }
            Err(_) => {
                // Fail closed: do NOT attach path so corrupt/newer-schema/symlink files are preserved untouched.
                self.budget_ledger_path = None;
            }
        }
    }

    /// Best-effort atomic flush of the persisted 7-day contribution ledger (e.g. on shutdown).
    pub fn flush_budget_ledger(&mut self) {
        if let Some(ref path) = self.budget_ledger_path {
            let _ = crate::save_budget_ledger(path, &self.budget_ledger);
            self.last_budget_ledger_flush = Some(std::time::Instant::now());
        }
    }

    /// Attaches an explicit `MeshTokenSource` (used by isolated loopback E2E tests and Windows runtime).
    pub fn with_mesh_token_source(mut self, source: Arc<dyn crate::MeshTokenSource>) -> Self {
        self.mesh_token_source = Some(source);
        self.reconfigure_mesh_connector();
        self
    }

    /// Overrides the active `NodeProfile` at runtime (e.g. CLI `--node-profile`) without mutating config.
    pub fn set_runtime_node_profile_override(&mut self, profile: crate::NodeProfile) {
        self.node_profile_override = Some(profile);
    }

    pub fn config_node_profile(&self) -> crate::NodeProfile {
        self.config.node_profile
    }

    /// Updates externally reconciled runner resource statuses (used by Linux `cgroup v2` runtime).
    pub fn set_external_resource_statuses(
        &mut self,
        statuses: Vec<crate::RunnerResourceControlStatus>,
    ) {
        self.external_resource_statuses = statuses;
    }

    /// Binds the atomic Windows -> WSL2 `host-activity-hint.json` output path inside `state_root`.
    pub fn bind_host_activity_hint(&mut self, state_root: &Path) {
        self.host_hint_output_path = Some(state_root.join(crate::HOST_ACTIVITY_HINT_FILENAME));
    }

    fn publish_host_activity_hint_if_bound(&mut self, snapshot: &AgentSnapshot, wall_unix_ms: u64) {
        let Some(ref path) = self.host_hint_output_path else {
            return;
        };
        let parent_id = self
            .config
            .mesh
            .node_id
            .clone()
            .filter(|id| runnermesh_protocol::validate_node_id(id).is_ok());
        let hint = crate::HostActivityHint::from_agent_snapshot(
            snapshot,
            parent_id,
            wall_unix_ms.max(1),
            crate::DEFAULT_HOST_HINT_TTL_SECS,
        );
        let now = std::time::Instant::now();
        let should_write = match &self.last_host_hint_written {
            None => true,
            Some((prev, prev_instant)) => {
                let state_changed = prev.parent_node_id != hint.parent_node_id
                    || prev.effective_activity != hint.effective_activity
                    || prev.power_context != hint.power_context
                    || prev.user_mode != hint.user_mode
                    || prev.zen != hint.zen
                    || prev.allow_new_work != hint.allow_new_work;
                state_changed
                    || now.duration_since(*prev_instant) >= std::time::Duration::from_secs(10)
            }
        };
        if should_write && crate::write_host_activity_hint_atomic(path, &hint).is_ok() {
            self.last_host_hint_written = Some((hint, now));
        }
    }

    fn effective_host_environment(&self) -> &'static str {
        let profile = self
            .node_profile_override
            .unwrap_or(self.config.node_profile);
        crate::detect_host_environment(profile).environment
    }

    fn resolve_mesh_token_source(&self) -> Option<Arc<dyn crate::MeshTokenSource>> {
        if let Some(ref src) = self.mesh_token_source {
            return Some(Arc::clone(src));
        }
        #[cfg(windows)]
        {
            Some(Arc::new(crate::WindowsMeshTokenSource))
        }
        #[cfg(unix)]
        {
            Some(Arc::new(crate::LinuxMeshCredentialStore))
        }
        #[cfg(not(any(windows, unix)))]
        {
            None
        }
    }

    fn reconfigure_mesh_connector(&mut self) {
        let prev_seq_floor = self
            .mesh_connector
            .as_ref()
            .map(|c| c.next_sequence_floor())
            .unwrap_or(1);
        let old = self.mesh_connector.take();
        drop(old);
        self.mesh_connector_error = None;
        if !self.config.mesh.enabled {
            return;
        }
        let Some(token_source) = self.resolve_mesh_token_source() else {
            self.mesh_connector_error = Some(static_reason("mesh-credential-store-unavailable"));
            return;
        };
        match crate::BackgroundMeshConnector::spawn_with_initial_sequence(
            self.config.mesh.clone(),
            token_source,
            prev_seq_floor,
        ) {
            Ok(connector) => {
                self.mesh_connector = Some(connector);
            }
            Err(code) => {
                self.mesh_connector_error = Some(code);
            }
        }
    }

    fn publish_mesh_snapshot_if_enabled(
        &self,
        snapshot: &AgentSnapshot,
        wall_unix_ms: u64,
        urgent: bool,
    ) {
        let Some(ref connector) = self.mesh_connector else {
            return;
        };
        let Some(node_id) = self.config.mesh.node_id.as_deref() else {
            return;
        };
        let node_salt = self.config.mesh.node_salt.as_deref().unwrap_or(node_id);
        let upload = crate::build_mesh_snapshot_upload(
            snapshot,
            &self.runner_registry.registry().records,
            &snapshot.admission_sync_statuses,
            node_id,
            node_salt,
            self.config.mesh.display_alias.clone(),
            self.config.mesh.session_epoch,
            1,
            wall_unix_ms,
        );
        connector.submit_snapshot(upload, urgent);
    }

    /// Evaluates and optionally executes a single allowlisted v0.4-B remote management command
    /// under strict local authority: local consent (`remote_control_enabled`), exact `node_id`,
    /// bounded deduplication, TTL expiry, optimistic `expected_policy_revision`, and local
    /// `HardSafety > Zen > manual` precedence always win. Never kills active Worker processes.
    pub fn execute_remote_command(
        &mut self,
        cmd: runnermesh_protocol::MeshRemoteCommandRecord,
        now_unix_ms: u64,
    ) -> runnermesh_protocol::CommandReceiptRequest {
        let expired = cmd.expires_at_unix_ms <= now_unix_ms;
        self.execute_remote_command_inner(cmd, now_unix_ms, expired)
    }

    fn execute_remote_command_inner(
        &mut self,
        cmd: runnermesh_protocol::MeshRemoteCommandRecord,
        now_unix_ms: u64,
        is_expired: bool,
    ) -> runnermesh_protocol::CommandReceiptRequest {
        const MAX_PROCESSED_REMOTE_COMMANDS: usize = 128;

        if let Some((_, cached)) = self
            .processed_remote_commands
            .iter()
            .find(|(id, _)| id == &cmd.command_id)
        {
            return cached.clone();
        }

        let make_receipt =
            |core: &Self, status: runnermesh_protocol::MeshCommandStatus, reason_code: &str| {
                runnermesh_protocol::CommandReceiptRequest {
                    schema_version: runnermesh_protocol::MESH_PROTOCOL_SCHEMA_VERSION,
                    command_id: cmd.command_id.clone(),
                    status,
                    reason_code: reason_code.to_owned(),
                    observed_policy_revision: Some(core.policy_revision),
                    observed_user_mode: Some(core.config.user_mode.to_string()),
                    observed_allow_new_work: Some(core.decision.allow_new_work),
                    executed_at_unix_ms: now_unix_ms,
                }
            };

        let receipt = if !self.config.mesh.remote_control_enabled {
            make_receipt(
                self,
                runnermesh_protocol::MeshCommandStatus::Rejected,
                "remote-control-disabled-locally",
            )
        } else if self.config.mesh.node_id.as_deref() != Some(cmd.target_node_id.as_str()) {
            make_receipt(
                self,
                runnermesh_protocol::MeshCommandStatus::Rejected,
                "remote-command-node-mismatch",
            )
        } else if is_expired {
            make_receipt(
                self,
                runnermesh_protocol::MeshCommandStatus::Expired,
                "remote-command-expired",
            )
        } else if cmd
            .expected_policy_revision
            .is_some_and(|expected| expected != self.policy_revision)
        {
            make_receipt(
                self,
                runnermesh_protocol::MeshCommandStatus::Rejected,
                "remote-policy-revision-mismatch",
            )
        } else {
            match cmd.kind {
                runnermesh_protocol::MeshRemoteCommandKind::SetMode { mode } => {
                    match mode.parse::<UserMode>() {
                        Err(_) => make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Rejected,
                            "remote-command-invalid-mode",
                        ),
                        Ok(parsed_mode) => {
                            let admission_enabling = matches!(
                                parsed_mode,
                                UserMode::ForceCi | UserMode::Idle | UserMode::Auto
                            );
                            if self.observation.hard_safety != HardSafetyState::Clear
                                && admission_enabling
                            {
                                make_receipt(
                                    self,
                                    runnermesh_protocol::MeshCommandStatus::Rejected,
                                    "local-hard-safety-precedence",
                                )
                            } else if self.config.zen == ZenOverride::Enabled {
                                make_receipt(
                                    self,
                                    runnermesh_protocol::MeshCommandStatus::Rejected,
                                    "local-zen-precedence",
                                )
                            } else {
                                match self.update_config(|cfg| cfg.user_mode = parsed_mode) {
                                    Ok(()) => make_receipt(
                                        self,
                                        runnermesh_protocol::MeshCommandStatus::Applied,
                                        "remote-mode-applied",
                                    ),
                                    Err(_) => make_receipt(
                                        self,
                                        runnermesh_protocol::MeshCommandStatus::Failed,
                                        "remote-command-config-save-failed",
                                    ),
                                }
                            }
                        }
                    }
                }
                runnermesh_protocol::MeshRemoteCommandKind::SetZen { enabled } => {
                    if !enabled
                        && self.config.zen == ZenOverride::Enabled
                        && self.zen_locally_enabled
                    {
                        make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Rejected,
                            "local-zen-precedence",
                        )
                    } else {
                        let target_zen = if enabled {
                            ZenOverride::Enabled
                        } else {
                            ZenOverride::Disabled
                        };
                        match self.update_config(|cfg| cfg.zen = target_zen) {
                            Ok(()) => {
                                if !enabled {
                                    self.zen_locally_enabled = false;
                                }
                                make_receipt(
                                    self,
                                    runnermesh_protocol::MeshCommandStatus::Applied,
                                    if enabled {
                                        "remote-zen-enabled"
                                    } else {
                                        "remote-zen-disabled"
                                    },
                                )
                            }
                            Err(_) => make_receipt(
                                self,
                                runnermesh_protocol::MeshCommandStatus::Failed,
                                "remote-command-config-save-failed",
                            ),
                        }
                    }
                }
                runnermesh_protocol::MeshRemoteCommandKind::SetResourceControl { enabled } => {
                    match self.update_config(|cfg| cfg.resource_policy.enabled = enabled) {
                        Ok(()) => make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Applied,
                            if enabled {
                                "remote-resource-control-enabled"
                            } else {
                                "remote-resource-control-disabled"
                            },
                        ),
                        Err(_) => make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Failed,
                            "remote-command-config-save-failed",
                        ),
                    }
                }
                runnermesh_protocol::MeshRemoteCommandKind::SuspendAdmission { reason_code: _ } => {
                    // Non-destructive admission withdrawal: switches to Maintenance mode so
                    // selectors are withdrawn while any active Worker finishes naturally.
                    match self.update_config(|cfg| cfg.user_mode = UserMode::Maintenance) {
                        Ok(()) => make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Applied,
                            "remote-admission-suspended",
                        ),
                        Err(_) => make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Failed,
                            "remote-command-config-save-failed",
                        ),
                    }
                }
                runnermesh_protocol::MeshRemoteCommandKind::RequestNaturalDrain => {
                    // Non-destructive natural drain: withdraws new admission and allows active
                    // jobs to finish without killing Worker processes.
                    match self.update_config(|cfg| cfg.user_mode = UserMode::Maintenance) {
                        Ok(()) => make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Applied,
                            "remote-natural-drain-requested",
                        ),
                        Err(_) => make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Failed,
                            "remote-command-config-save-failed",
                        ),
                    }
                }
                runnermesh_protocol::MeshRemoteCommandKind::CoordinationHint {
                    admit_preferred,
                    lease_ttl_secs,
                    reason_code,
                } => {
                    if !self.config.mesh.coordination_enabled {
                        make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Rejected,
                            "coordination-disabled-locally",
                        )
                    } else if self.observation.hard_safety != HardSafetyState::Clear {
                        make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Rejected,
                            "local-hard-safety-precedence",
                        )
                    } else if self.zen_locally_enabled || self.config.zen == ZenOverride::Enabled {
                        make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Rejected,
                            "local-zen-precedence",
                        )
                    } else if self.config.user_mode != UserMode::Auto {
                        make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Rejected,
                            "local-manual-mode-precedence",
                        )
                    } else {
                        let parsed_reason = ReasonCode::new(&reason_code)
                            .unwrap_or_else(|_| static_reason("coordination-hint-applied"));
                        if admit_preferred {
                            // Clearing a surplus pause restores pure local Auto sovereignty.
                            self.coordination_lease = None;
                        } else {
                            let ttl = lease_ttl_secs.clamp(
                                runnermesh_protocol::MIN_COORDINATION_LEASE_TTL_SECS,
                                runnermesh_protocol::MAX_COORDINATION_LEASE_TTL_SECS,
                            );
                            self.coordination_lease = Some(LocalCoordinationLease {
                                admit_preferred: false,
                                expires_at: std::time::Instant::now()
                                    + std::time::Duration::from_secs(ttl),
                                reason_code: parsed_reason,
                            });
                        }
                        self.policy_revision = self.policy_revision.saturating_add(1);
                        make_receipt(
                            self,
                            runnermesh_protocol::MeshCommandStatus::Applied,
                            if admit_preferred {
                                "coordination-admit-resumed"
                            } else {
                                "coordination-surplus-paused"
                            },
                        )
                    }
                }
            }
        };

        self.last_remote_command_id = Some(cmd.command_id.clone());
        if self.processed_remote_commands.len() >= MAX_PROCESSED_REMOTE_COMMANDS {
            self.processed_remote_commands.pop_front();
        }
        self.processed_remote_commands
            .push_back((cmd.command_id, receipt.clone()));
        receipt
    }

    /// Seeds inventory without enabling the discovery override used by enroll fixtures.
    #[cfg(test)]
    pub(crate) fn seed_inventory_for_test(&mut self, inventory: crate::RunnerInventory) {
        self.inventory = inventory;
        self.runner_discovery_override = false;
    }

    /// Commits a synthetic process retry and invalidates any in-flight full scan.
    #[cfg(test)]
    pub(crate) fn commit_process_retry_for_test(
        &mut self,
        evidence: crate::runner_inventory::ProcessRetryEvidence,
    ) {
        self.inventory
            .record_process_retry(evidence.status(), Some(evidence));
        self.bump_discovery_generation();
    }

    #[cfg(test)]
    pub(crate) fn discovery_generation_for_test(&self) -> u64 {
        self.discovery_generation
    }

    /// Installs a discovery report for enroll/inspect tests without wiping live
    /// inventory evidence or enabling the discovery override latch.
    #[cfg(test)]
    pub(crate) fn set_last_discovery_for_test(&mut self, report: DiscoveryReport) {
        self.last_runner_discovery = Some(report);
        self.runner_discovery_override = false;
    }

    #[cfg(test)]
    pub(crate) fn session_homes_for_test(&self) -> Vec<std::path::PathBuf> {
        self.inventory_session_homes()
    }

    /// Attaches an authority secret provider for owner authorization verification in tests.
    #[cfg(test)]
    pub fn with_authority_provider_for_test(
        mut self,
        provider: Arc<dyn crate::windows_scm_executor::OwnerAuthoritySecretProvider>,
    ) -> Self {
        self.authority_provider = Some(provider);
        self
    }

    /// Attaches an authority secret provider on an existing AgentCore for tests.
    #[cfg(test)]
    pub fn set_authority_provider_for_test(
        &mut self,
        provider: Arc<dyn crate::windows_scm_executor::OwnerAuthoritySecretProvider>,
        clock: Option<Arc<dyn crate::windows_scm_executor::TrustedClock>>,
    ) {
        self.authority_provider = Some(provider);
        self.authority_clock = clock;
    }

    /// Overrides hard safety state on an existing AgentCore for tests.
    #[cfg(test)]
    pub fn set_hard_safety_for_test(&mut self, safety: crate::HardSafetyState) {
        self.observation.hard_safety = safety;
    }

    #[cfg(windows)]
    pub(crate) fn bind_owner_authorization_ledger(&mut self, state_root: &std::path::Path) {
        self.owner_authorization_ledger_path =
            Some(state_root.join("owner-authorization-ledger.json"));
    }

    pub fn set_execution_context(
        &mut self,
        context: crate::windows_scm_executor::HostExecutionContext,
    ) {
        self.execution_context = Some(context);
    }

    pub fn execution_context(&self) -> Option<&crate::windows_scm_executor::HostExecutionContext> {
        self.execution_context.as_ref()
    }

    pub fn build(&self) -> &BuildProvenance {
        &self.build
    }

    /// Attaches a multi-runner lifecycle backend for runner observation,
    /// admission selector withdrawal, and SCM dispatch.
    pub fn set_multi_runner_backend(&mut self, backend: Arc<dyn MultiRunnerLifecycleBackend>) {
        for record in self.runner_registry.registry().records.iter() {
            backend.register_runner_record(record);
        }
        if self.execution_context.is_none() {
            if let Some(ctx) = backend.execution_context() {
                self.execution_context = Some(ctx);
            }
        }
        self.multi_runner_backend = Some(backend);
    }

    pub fn multi_runner_backend(&self) -> Option<&Arc<dyn MultiRunnerLifecycleBackend>> {
        self.multi_runner_backend.as_ref()
    }

    pub fn last_runner_reports(&self) -> &[PrivilegedScmReport] {
        &self.last_runner_reports
    }

    /// Reconciles all enrolled runners and dispatches necessary SCM actions via the attached backend.
    pub fn reconcile_and_dispatch_multi_runners(
        &mut self,
        transaction_id: &str,
    ) -> MultiRunnerDispatchSummary {
        let Some(backend) = self.multi_runner_backend.as_ref().cloned() else {
            return MultiRunnerDispatchSummary::default();
        };

        let keys: Vec<String> = self
            .runner_registry
            .registry()
            .active_records()
            .map(|r| r.local_runner_key.clone())
            .collect();
        if keys.is_empty() {
            return MultiRunnerDispatchSummary::default();
        }

        let observations = backend.observe_runners(&keys);
        let reconcile_report = self.reconcile_runners(&observations);
        let mut reports = Vec::new();
        let mut managed = Vec::new();

        for result in &reconcile_report.results {
            let Some(record) = self
                .runner_registry
                .registry()
                .get(&result.local_runner_key)
            else {
                continue;
            };

            let obs = observations
                .iter()
                .find(|o| o.local_runner_key == result.local_runner_key);

            // Step 1: If plan requires selector withdrawal or advertisement, coordinate it
            let advertise_result = if result.plan == PerRunnerPlan::AdvertiseSelector {
                backend.advertise_selector(&record.registration_scope, record.runner_id)
            } else {
                Ok(false)
            };

            let mut dispatch_failed = false;
            if let Err(ref err) = advertise_result {
                dispatch_failed = true;
                reports.push(PrivilegedScmReport {
                    service_name: format!("admission:{}", record.local_runner_key),
                    transaction_id: transaction_id.to_string(),
                    applied: false,
                    achieved_state: result.observed_lifecycle,
                    achieved_start_mode: crate::ServiceStartMode::Disabled,
                    refusal_reason: Some(format!("admission.advertise-failed:{err}")),
                });
            }

            let withdraw_result = if result.plan == PerRunnerPlan::WithdrawSelector {
                match backend.withdraw_selector(&record.registration_scope, record.runner_id) {
                    Ok((verified, remote_busy)) => Ok((verified, remote_busy)),
                    Err(err) => {
                        dispatch_failed = true;
                        reports.push(PrivilegedScmReport {
                            service_name: format!("admission:{}", record.local_runner_key),
                            transaction_id: transaction_id.to_string(),
                            applied: false,
                            achieved_state: result.observed_lifecycle,
                            achieved_start_mode: crate::ServiceStartMode::Disabled,
                            refusal_reason: Some(format!("admission.withdraw-failed:{err}")),
                        });
                        Err(())
                    }
                }
            } else {
                Ok((false, None))
            };

            // Prefer post-dispatch verified selector readback when the backend proved it.
            let mut remote_busy = obs.and_then(|o| o.remote_busy);
            let (selector_present, selector_unknown) =
                if result.plan == PerRunnerPlan::AdvertiseSelector {
                    match advertise_result {
                        Ok(true) => (Some(true), false),
                        Ok(false) => obs
                            .map(|o| (o.selector_present, o.selector_observation_unknown))
                            .unwrap_or((None, true)),
                        Err(_) => (None, true),
                    }
                } else if result.plan == PerRunnerPlan::WithdrawSelector {
                    match withdraw_result {
                        Ok((true, withdraw_busy)) => {
                            remote_busy = withdraw_busy.or(remote_busy);
                            (Some(false), false)
                        }
                        Ok((false, withdraw_busy)) => {
                            remote_busy = withdraw_busy.or(remote_busy);
                            obs.map(|o| (o.selector_present, o.selector_observation_unknown))
                                .unwrap_or((None, true))
                        }
                        Err(()) => (None, true),
                    }
                } else {
                    obs.map(|o| (o.selector_present, o.selector_observation_unknown))
                        .unwrap_or((None, true))
                };

            // Step 2: Strictly verify dispatch guards before issuing Stop or Start
            let selector_confirmed_absent = selector_present == Some(false) && !selector_unknown;
            let selector_confirmed_present = selector_present == Some(true) && !selector_unknown;

            // Never combine a pre-withdrawal Worker sample with a just-confirmed
            // selector-absent result. Re-observe local + remote busy evidence first.
            let mut worker_present = obs.map(|o| o.worker_present).unwrap_or(false);
            let mut observed_lifecycle = result.observed_lifecycle;
            let mut ownership_verified = obs.map(|o| o.ownership_verified).unwrap_or(false);
            let mut process_evidence_complete =
                obs.map(|o| o.process_evidence_complete).unwrap_or(false);
            let mut post_withdraw_refresh: Option<PerRunnerObservation> = None;
            let withdrew_this_cycle =
                result.plan == PerRunnerPlan::WithdrawSelector && selector_confirmed_absent;
            let mut post_withdraw_defer = false;
            if withdrew_this_cycle {
                let refreshed =
                    backend.observe_runners(std::slice::from_ref(&result.local_runner_key));
                if let Some(fresh) = refreshed
                    .iter()
                    .find(|o| o.local_runner_key == result.local_runner_key)
                {
                    worker_present = fresh.worker_present;
                    observed_lifecycle = fresh.lifecycle;
                    remote_busy = fresh.remote_busy.or(remote_busy);
                    ownership_verified = fresh.ownership_verified;
                    process_evidence_complete = fresh.process_evidence_complete;
                    let refresh_contradicts =
                        fresh.selector_present != Some(false) || fresh.selector_observation_unknown;
                    let refresh_busy = fresh.worker_present
                        || fresh.remote_busy == Some(true)
                        || fresh.lifecycle == DiscoveredLifecycle::Busy;
                    if refresh_contradicts
                        || !fresh.process_evidence_complete
                        || !fresh.ownership_verified
                        || refresh_busy
                    {
                        post_withdraw_defer = true;
                    }
                    post_withdraw_refresh = Some(fresh.clone());
                } else {
                    // Missing/unmatched refresh: sibling observations must not satisfy the target.
                    post_withdraw_defer = true;
                    process_evidence_complete = false;
                    ownership_verified = false;
                }
            }
            let worker_busy = observed_lifecycle == DiscoveredLifecycle::Busy
                || worker_present
                || remote_busy == Some(true)
                || post_withdraw_defer;
            let worker_idle = !worker_busy;

            let plan_allows_stop = result.plan == PerRunnerPlan::Noop
                && (result.achieved == PerRunnerAchieved::Drained
                    || result.achieved == PerRunnerAchieved::Offline
                    || result.reason_code.as_str() == "runners-listener-stop-unproven");

            let reports_before = reports.len();
            match &record.backend {
                RegistryBackendBinding::WindowsService { service_name } => {
                    let action = if (!record.desired_enabled
                        || result.desired == PerRunnerDesired::Offline)
                        && result.observed_lifecycle != DiscoveredLifecycle::Stopped
                        && selector_confirmed_absent
                        && worker_idle
                        && plan_allows_stop
                    {
                        Some(PrivilegedScmAction::StopService)
                    } else if record.desired_enabled
                        && result.desired == PerRunnerDesired::Full
                        && result.observed_lifecycle == DiscoveredLifecycle::Stopped
                        && selector_confirmed_present
                    {
                        Some(PrivilegedScmAction::StartService)
                    } else {
                        None
                    };

                    if let Some(action) = action {
                        let expected_image_token =
                            crate::runner_service_image_token(&record.runner_home);
                        let expected_execution_identity_token =
                            record.execution_identity_ref.key.clone();

                        let (target_host_token, candidate_commit) = self
                            .execution_context
                            .as_ref()
                            .map(|ctx| {
                                (ctx.target_host_token.clone(), ctx.candidate_commit.clone())
                            })
                            .unwrap_or_default();

                        let effective_tx =
                            if transaction_id == "agent-cycle-tx" || transaction_id.is_empty() {
                                backend
                                    .active_transaction_id_for_service(service_name)
                                    .unwrap_or_else(|| transaction_id.to_string())
                            } else {
                                transaction_id.to_string()
                            };

                        let request = PrivilegedScmRequest {
                            action,
                            service_name: service_name.clone(),
                            expected_image_token,
                            expected_execution_identity_token,
                            target_host_token,
                            candidate_commit,
                            transaction_id: effective_tx,
                        };
                        reports.push(backend.dispatch_scm(&request));
                    }
                }
                RegistryBackendBinding::UserSession => {
                    let session_action = if (!record.desired_enabled
                        || result.desired == PerRunnerDesired::Offline)
                        && result.observed_lifecycle != DiscoveredLifecycle::Stopped
                        && selector_confirmed_absent
                        && worker_idle
                        && plan_allows_stop
                    {
                        Some(crate::runner_session_backend::PreparedSessionAction::RequestGracefulStop)
                    } else if record.desired_enabled
                        && result.desired == PerRunnerDesired::Full
                        && result.observed_lifecycle == DiscoveredLifecycle::Stopped
                        && selector_confirmed_present
                    {
                        Some(crate::runner_session_backend::PreparedSessionAction::LaunchOwnedListener)
                    } else {
                        None
                    };

                    if let Some(action) = session_action {
                        let effective_tx =
                            if transaction_id == "agent-cycle-tx" || transaction_id.is_empty() {
                                backend
                                    .active_transaction_id_for_session(&record.local_runner_key)
                                    .unwrap_or_else(|| transaction_id.to_string())
                            } else {
                                transaction_id.to_string()
                            };
                        let res = backend.dispatch_session(record, action.clone());
                        let rep = match res {
                            Ok(applied) => PrivilegedScmReport {
                                service_name: format!("session:{}", record.local_runner_key),
                                transaction_id: effective_tx,
                                applied,
                                achieved_state: if applied {
                                    backend
                                        .observe_session(record)
                                        .unwrap_or(result.observed_lifecycle)
                                } else {
                                    result.observed_lifecycle
                                },
                                achieved_start_mode: crate::ServiceStartMode::Disabled,
                                refusal_reason: None,
                            },
                            Err(err) => PrivilegedScmReport {
                                service_name: format!("session:{}", record.local_runner_key),
                                transaction_id: transaction_id.to_string(),
                                applied: false,
                                achieved_state: result.observed_lifecycle,
                                achieved_start_mode: crate::ServiceStartMode::Disabled,
                                refusal_reason: Some(err),
                            },
                        };
                        reports.push(rep);
                    }
                }
            }

            let scm_or_session_failed = reports[reports_before..]
                .iter()
                .any(|report| report.refusal_reason.is_some() || !report.applied);
            let evidence_for_complete = post_withdraw_refresh.as_ref().or(obs);
            let local_observation_complete = evidence_for_complete.is_some_and(|o| {
                o.ownership_verified
                    && o.process_evidence_complete
                    && o.lifecycle != DiscoveredLifecycle::Unknown
                    && o.reason_code.is_none_or(|code| {
                        !matches!(
                            code,
                            "runners-process-evidence-incomplete"
                                | "runners-scm-state-unknown"
                                | "runners-scm-query-unavailable"
                                | "runners-session-observation-unknown"
                                | "runners-selector-observation-failed"
                                | "runners-selector-observation-empty"
                                | "runners-admission-coordinator-missing"
                                | "runners-target-unregistered"
                                | "runners-session-home-unregistered"
                                | "runners-service-binding-drift"
                                | "runners-ownership-unverified"
                        )
                    })
            }) && process_evidence_complete
                && ownership_verified
                && !post_withdraw_defer;
            let observation_complete =
                local_observation_complete && !selector_unknown && selector_present.is_some();
            let refused_or_failed = dispatch_failed
                || scm_or_session_failed
                || matches!(
                    result.achieved,
                    PerRunnerAchieved::Unknown | PerRunnerAchieved::Refused
                )
                || result.plan == PerRunnerPlan::Refuse
                || !observation_complete;

            if record.managed_admission && record.is_active_enrollment() {
                managed.push(ManagedRunnerEffectiveState {
                    desired_enabled: record.desired_enabled,
                    desired: result.desired,
                    worker_busy,
                    selector_present,
                    selector_unknown,
                    observation_complete,
                    refused_or_failed,
                    ownership_verified,
                });
            }
        }

        self.last_runner_reports = reports.clone();
        MultiRunnerDispatchSummary { reports, managed }
    }

    /// True when at least one active enrolled managed-admission runner is present.
    pub fn has_active_managed_runners(&self) -> bool {
        self.runner_registry
            .registry()
            .active_records()
            .any(|record| record.managed_admission)
    }

    /// Runner-control authority for ExitAfterDrain / stop-after-drain.
    ///
    /// When the multi-runner backend is attached, only active managed registry
    /// records count — a stale legacy `RuntimeReconciler::Configured` after the
    /// last managed runner is detached must not keep ExitAfterDrain hanging.
    pub fn has_runner_control_authority(&self, legacy_runner_control_configured: bool) -> bool {
        if self.multi_runner_backend.is_some() {
            self.has_active_managed_runners()
        } else {
            legacy_runner_control_configured
        }
    }

    /// Defense-in-depth server-side check for `ExitForUpgrade { allow_observe_only_external_services: true }`.
    ///
    /// Fails closed unless the Agent is healthy, zero active bound Workers exist, admission
    /// lifecycle is not busy/draining/refused/withdrawal-blocked, and EVERY active enrolled
    /// runner is strictly a disabled external `windows-service` with positive process-backed
    /// idle observation (`worker_present == false`, `listener_state` `Listening|Stopped`, no
    /// incomplete/unavailable observation reason code). Any enabled or user-session runner
    /// falls through to standard `ExitAfterDrain` (`SetMode(Work)` + verified withdrawal).
    pub fn can_exit_with_observe_only_external_services(
        &mut self,
        snapshot: &AgentSnapshot,
    ) -> bool {
        if snapshot.health != AgentHealth::Healthy || snapshot.admission_control.active_bound_worker
        {
            return false;
        }
        if matches!(
            snapshot.admission_control.lifecycle,
            AdmissionLifecycleState::Busy
                | AdmissionLifecycleState::DrainPending
                | AdmissionLifecycleState::WithdrawRequested
                | AdmissionLifecycleState::Withdrawing
                | AdmissionLifecycleState::Refused
                | AdmissionLifecycleState::WithdrawalBlocked
        ) {
            return false;
        }
        if matches!(
            snapshot.runner_phase,
            RunnerPhase::Busy | RunnerPhase::DrainPending | RunnerPhase::Stopping
        ) {
            return false;
        }
        if self.multi_runner_backend.is_none() {
            return false;
        }
        let Ok(AgentResponse::Runners(report)) = self.handle_command(AgentCommand::RunnersStatus {
            local_runner_key: None,
        }) else {
            return false;
        };
        let active_records: Vec<_> = report
            .records
            .iter()
            .filter(|r| r.enrollment_state == crate::EnrollmentState::Enrolled)
            .collect();
        if active_records.is_empty() {
            return false;
        }
        active_records
            .into_iter()
            .all(is_verified_idle_disabled_external_service)
    }

    fn derive_multi_runner_admission_control(
        &self,
        desired: DesiredAdmissionState,
        managed: &[ManagedRunnerEffectiveState],
    ) -> AdmissionControlSnapshot {
        if managed.is_empty() {
            return AdmissionControlSnapshot::not_configured(desired);
        }

        let any_worker_busy = managed.iter().any(|state| state.worker_busy);
        let any_selector_present = managed
            .iter()
            .any(|state| state.selector_present == Some(true));
        let any_unknown_or_refused = managed.iter().any(|state| state.refused_or_failed);
        let all_selector_confirmed_absent = managed
            .iter()
            .all(|state| state.selector_present == Some(false) && !state.selector_unknown);
        let all_observation_complete_and_idle = managed.iter().all(|state| {
            state.observation_complete && !state.worker_busy && !state.refused_or_failed
        });
        let all_ownership_verified = managed.iter().all(|state| state.ownership_verified);
        let any_enabled = managed.iter().any(|state| state.desired_enabled);
        let drain_desired = desired == DesiredAdmissionState::Drained
            || managed
                .iter()
                .all(|state| !state.desired_enabled || state.desired != PerRunnerDesired::Full);
        let enabled_selectors_converged = managed.iter().all(|state| {
            if state.desired_enabled && state.desired == PerRunnerDesired::Full {
                state.selector_present == Some(true) && !state.selector_unknown
            } else {
                state.selector_present == Some(false) && !state.selector_unknown
            }
        });

        let selector = if any_selector_present {
            AdmissionSelectorState::Present
        } else if all_selector_confirmed_absent {
            AdmissionSelectorState::Absent
        } else {
            AdmissionSelectorState::Unknown
        };
        let identity = if all_ownership_verified && !any_unknown_or_refused {
            ExactRunnerIdentityState::Verified
        } else {
            ExactRunnerIdentityState::Unknown
        };
        let ownership = if all_ownership_verified && !any_unknown_or_refused {
            ReservedLabelOwnershipState::Verified
        } else {
            ReservedLabelOwnershipState::Unknown
        };

        let (lifecycle, reason_code) = if any_worker_busy {
            if drain_desired {
                if any_selector_present {
                    (
                        AdmissionLifecycleState::Withdrawing,
                        Some(static_reason("multi-runner-draining-active-worker")),
                    )
                } else {
                    (
                        AdmissionLifecycleState::DrainPending,
                        Some(static_reason("multi-runner-draining-active-worker")),
                    )
                }
            } else {
                (AdmissionLifecycleState::Busy, None)
            }
        } else if any_unknown_or_refused {
            (
                AdmissionLifecycleState::Unknown,
                Some(static_reason("multi-runner-observation-incomplete")),
            )
        } else if drain_desired {
            if any_selector_present {
                (
                    AdmissionLifecycleState::Withdrawing,
                    Some(static_reason("multi-runner-withdrawing-selector")),
                )
            } else if all_selector_confirmed_absent && all_observation_complete_and_idle {
                (
                    AdmissionLifecycleState::Drained,
                    Some(static_reason("multi-runner-drained")),
                )
            } else {
                (
                    AdmissionLifecycleState::Unknown,
                    Some(static_reason("multi-runner-observation-incomplete")),
                )
            }
        } else if any_enabled {
            if enabled_selectors_converged {
                (AdmissionLifecycleState::Listening, None)
            } else {
                (
                    AdmissionLifecycleState::Advertising,
                    Some(static_reason("multi-runner-reconciling")),
                )
            }
        } else {
            (
                AdmissionLifecycleState::Withdrawing,
                Some(static_reason("multi-runner-withdrawing-selector")),
            )
        };

        AdmissionControlSnapshot {
            desired,
            lifecycle,
            selector,
            exact_runner_identity: identity,
            reserved_label_ownership: ownership,
            active_bound_worker: any_worker_busy,
            reason_code,
            retry: None,
        }
    }

    /// Injects a read-only discovery report for subsequent enroll/inspect flows.
    /// Discovery itself remains non-mutating.
    pub fn set_runner_discovery(&mut self, report: DiscoveryReport) {
        self.inventory = crate::RunnerInventory::from_report(&report);
        self.last_runner_discovery = Some(report);
        self.runner_discovery_override = true;
    }

    #[cfg(any(windows, test))]
    pub(crate) fn bind_inventory_cache(&mut self, state: &std::path::Path) {
        let path = state.join("runner-inventory.json");
        self.inventory = crate::RunnerInventory::read(&path).unwrap_or_default();
        self.inventory_cache = Some(path);
    }

    fn inventory_session_homes(&self) -> Vec<std::path::PathBuf> {
        self.runner_registry
            .registry()
            .records
            .iter()
            .filter(|record| {
                record.is_active_enrollment()
                    && matches!(record.backend, RegistryBackendBinding::UserSession)
            })
            .map(|record| record.runner_home.clone())
            .collect()
    }

    pub(crate) fn inventory_discovery_input(
        &self,
    ) -> Option<crate::runner_inventory::InventoryScanInput> {
        (!self.runner_discovery_override).then(|| crate::runner_inventory::InventoryScanInput {
            generation: self.discovery_generation,
            session_homes: self.inventory_session_homes(),
            previous: self.inventory.clone(),
        })
    }

    pub(crate) fn finish_inventory_scan(
        &mut self,
        scan: crate::runner_inventory::InventoryScan,
    ) -> crate::runner_inventory::InventoryScanOutcome {
        use crate::runner_inventory::InventoryScanOutcome;
        if self.runner_discovery_override {
            return InventoryScanOutcome::Ignored;
        }
        if scan.generation != self.discovery_generation {
            // A concurrent retry or inspected-candidate change owns the live
            // evidence. Keep that receipt and ask the scheduler to rescan.
            return InventoryScanOutcome::Superseded;
        }
        let mut inventory = scan.inventory;
        if let Some(path) = &self.inventory_cache {
            // An unwritable cache must not discard a valid live read.
            inventory.cache_write_failed = inventory.save(path).is_err();
        }
        self.discovery_generation = self.discovery_generation.wrapping_add(1);
        self.inventory = inventory;
        self.last_runner_discovery = Some(scan.discovery);
        InventoryScanOutcome::Applied
    }

    fn refresh_runner_discovery(&mut self) {
        if let Some(input) = self.inventory_discovery_input() {
            let _ = self.finish_inventory_scan(input.collect());
        }
    }

    fn bump_discovery_generation(&mut self) {
        self.discovery_generation = self.discovery_generation.wrapping_add(1);
    }

    fn retry_inventory_source(&mut self, source: crate::InventorySource) -> AgentResponse {
        use crate::InventorySource;
        if self.runner_discovery_override {
            return AgentResponse::Rejected {
                reason_code: static_reason("inventory-retry-unavailable"),
            };
        }
        if source == InventorySource::Processes {
            let evidence = crate::runner_inventory::ProcessRetryEvidence::observe(
                &self.inventory.entries,
                #[cfg(windows)]
                &mut self.service_inventory_counters,
            );
            self.inventory
                .record_process_retry(evidence.status(), Some(evidence));
        } else {
            let report = if source == InventorySource::Services {
                crate::windows_runner_discovery::retry_service_discovery()
            } else {
                crate::windows_runner_discovery::retry_session_discovery(
                    self.inventory_session_homes(),
                    &self.inventory,
                )
            };
            self.inventory
                .merge_retry(source, crate::RunnerInventory::from_report(&report));
            self.last_runner_discovery = None;
        }
        // Invalidate any in-flight full scan so its obsolete result cannot
        // overwrite this retry receipt or a changed observation scope.
        self.bump_discovery_generation();
        if let Some(path) = &self.inventory_cache {
            self.inventory.cache_write_failed = self.inventory.save(path).is_err();
        }
        AgentResponse::RunnerInventory(self.inventory.clone())
    }

    fn inventory_statuses(&mut self, directory: bool) -> Vec<crate::InventoryStatus> {
        let inventory = if directory {
            &self.directory_inventory
        } else {
            &self.inventory
        };
        crate::windows_runner_discovery::observe_inventory_statuses(
            &inventory.entries,
            #[cfg(windows)]
            &mut self.service_inventory_counters,
        )
    }

    fn registered_service_statuses(&mut self) -> Vec<crate::InventoryStatus> {
        #[cfg(windows)]
        {
            let records = &self.runner_registry.registry().records;
            if !records.iter().any(|record| {
                record.is_active_enrollment()
                    && matches!(
                        record.backend,
                        RegistryBackendBinding::WindowsService { .. }
                    )
            }) {
                return Vec::new();
            }
            let Some(snapshot) = crate::service_inventory::ServiceSnapshot::read() else {
                return Vec::new();
            };
            records
                .iter()
                .filter(|record| record.is_active_enrollment())
                .filter_map(|record| {
                    let RegistryBackendBinding::WindowsService { service_name } = &record.backend
                    else {
                        return None;
                    };
                    let location = crate::runtime::RunnerLocations {
                        runner_name: Some(record.expected_runner_name.clone()),
                        runner_home: record.runner_home.clone(),
                        work_root: Some(record.work_root.clone()),
                        entrypoint: Some(record.runner_home.join("bin").join("RunnerService.exe")),
                        service_name: Some(service_name.clone()),
                    };
                    let (lifecycle, service_state, resources) = snapshot
                        .observe_bound(
                            &location,
                            &record.execution_identity_ref,
                            &mut self.service_inventory_counters,
                        )
                        .ok()?;
                    Some(crate::InventoryStatus {
                        key: record.local_runner_key.clone(),
                        lifecycle,
                        checked_at_unix_ms: crate::runner_inventory::unix_ms(),
                        reason: (lifecycle == DiscoveredLifecycle::Unknown)
                            .then(|| "process-state-unverified".to_owned()),
                        service_state: Some(service_state),
                        resources,
                    })
                })
                .collect()
        }
        #[cfg(not(windows))]
        Vec::new()
    }

    pub fn runner_registry(&self) -> &RunnerRegistry {
        self.runner_registry.registry()
    }

    /// Reconciles all enrolled local runners against the single authoritative
    /// Agent policy (legacy Auto Lite or v0.3 Enhanced Auto decision).
    pub fn reconcile_runners(
        &self,
        observations: &[PerRunnerObservation],
    ) -> MultiRunnerReconcileReport {
        if self.config.auto_policy.enhanced_enabled
            || self.decision.reason_code.as_str() == "coordination-surplus-paused"
        {
            return crate::reconcile_multi_runners_with_decision(
                self.runner_registry.registry(),
                &self.decision,
                observations,
            );
        }
        let globals = GlobalPolicyInputs {
            user_mode: self.config.user_mode,
            zen: self.config.zen,
            hard_safety: self.observation.hard_safety,
            probes: self.effective_probes(),
        };
        crate::reconcile_multi_runners(self.runner_registry.registry(), &globals, observations)
    }

    /// Reconciles all enrolled runners and dispatches necessary SCM actions via the privileged helper.
    ///
    /// Multi-runner isolation invariant:
    /// Disabling Runner A dispatches control actions strictly for Runner A's bound service,
    /// while leaving Runner B's service completely untouched with zero dispatched actions.
    pub fn reconcile_and_dispatch_runners<B: ScmControlBackend>(
        &self,
        observations: &[PerRunnerObservation],
        helper: &PrivilegedScmHelper<B>,
        transaction_id: &str,
    ) -> Vec<PrivilegedScmReport> {
        let reconcile_report = self.reconcile_runners(observations);
        let mut reports = Vec::new();

        for result in &reconcile_report.results {
            let Some(record) = self
                .runner_registry
                .registry()
                .get(&result.local_runner_key)
            else {
                continue;
            };

            let service_name = match &record.backend {
                RegistryBackendBinding::WindowsService { service_name } => service_name.clone(),
                RegistryBackendBinding::UserSession => continue,
            };

            let obs = observations
                .iter()
                .find(|o| o.local_runner_key == result.local_runner_key);

            let selector_confirmed_absent = obs
                .map(|o| o.selector_present == Some(false) && !o.selector_observation_unknown)
                .unwrap_or(false);

            let worker_idle = result.observed_lifecycle != DiscoveredLifecycle::Busy
                && !obs.map(|o| o.worker_present).unwrap_or(false)
                && obs.map(|o| o.remote_busy) != Some(Some(true));

            let plan_allows_stop = result.plan == PerRunnerPlan::Noop
                && (result.achieved == PerRunnerAchieved::Drained
                    || result.achieved == PerRunnerAchieved::Offline
                    || result.reason_code.as_str() == "runners-listener-stop-unproven");

            let selector_confirmed_present = obs
                .map(|o| o.selector_present == Some(true) && !o.selector_observation_unknown)
                .unwrap_or(false);

            let action = if (!record.desired_enabled || result.desired == PerRunnerDesired::Offline)
                && result.observed_lifecycle != DiscoveredLifecycle::Stopped
                && selector_confirmed_absent
                && worker_idle
                && plan_allows_stop
            {
                Some(PrivilegedScmAction::StopService)
            } else if record.desired_enabled
                && result.desired == PerRunnerDesired::Full
                && result.observed_lifecycle == DiscoveredLifecycle::Stopped
                && selector_confirmed_present
            {
                Some(PrivilegedScmAction::StartService)
            } else {
                None
            };

            if let Some(action) = action {
                let expected_image_token = crate::runner_service_image_token(&record.runner_home);
                let expected_execution_identity_token = record.execution_identity_ref.key.clone();

                let (target_host_token, candidate_commit) = self
                    .execution_context
                    .as_ref()
                    .map(|ctx| (ctx.target_host_token.clone(), ctx.candidate_commit.clone()))
                    .unwrap_or_default();

                let effective_tx =
                    if transaction_id == "agent-cycle-tx" || transaction_id.is_empty() {
                        helper
                            .active_transaction_id_for_service(&service_name)
                            .unwrap_or_else(|| transaction_id.to_string())
                    } else {
                        transaction_id.to_string()
                    };

                let request = PrivilegedScmRequest {
                    action,
                    service_name,
                    expected_image_token,
                    expected_execution_identity_token,
                    target_host_token,
                    candidate_commit,
                    transaction_id: effective_tx,
                };
                reports.push(helper.dispatch(&request));
            }
        }

        reports
    }

    /// Migrates the optional v0.1 single binding into the registry and persists.
    pub fn migrate_v01_binding_if_needed(
        &mut self,
        binding: &crate::InstalledRuntimeBinding,
        service_name: Option<&str>,
    ) -> Result<Option<String>, AgentCoreError> {
        if self
            .runner_registry
            .registry()
            .legacy_v01_binding_key
            .is_some()
        {
            return Ok(self
                .runner_registry
                .registry()
                .legacy_v01_binding_key
                .clone());
        }
        let record = self
            .runner_registry
            .migrate_v01_binding(binding, service_name)
            .map_err(AgentCoreError::Registry)?
            .clone();
        let key = record.local_runner_key.clone();
        self.persist_registry()?;
        if let Some(backend) = &self.multi_runner_backend {
            backend.register_runner_record(&record);
        }
        Ok(Some(key))
    }

    fn persist_registry(&mut self) -> Result<(), AgentCoreError> {
        self.registry_store
            .save(self.runner_registry.registry())
            .map_err(AgentCoreError::Registry)
    }

    pub fn config(&self) -> &AgentConfig {
        &self.config
    }

    pub fn snapshot(&self) -> AgentSnapshot {
        let effective_probes = self.effective_probes();
        let resolved_resource = self
            .last_auto_eval
            .as_ref()
            .map(|e| e.resource_target.clone())
            .unwrap_or_else(|| {
                crate::resolve_resource_policy(
                    &self.config.resource_policy,
                    self.config.user_mode,
                    self.config.zen,
                    self.observation.hard_safety,
                    &effective_probes,
                )
            });
        let auto_policy_status = self
            .last_auto_eval
            .as_ref()
            .map(|e| e.status.clone())
            .unwrap_or_default();
        let mut admission_sync_statuses = self
            .multi_runner_backend
            .as_ref()
            .map(|b| b.admission_sync_statuses())
            .unwrap_or_default();
        // Enrich admission sync statuses with exact local_runner_key via (scope_fingerprint, runner_id)
        // so identical numeric runner_ids across different scopes never cross-associate in Desktop/UI.
        let records = &self.runner_registry.registry().records;
        for sync in &mut admission_sync_statuses {
            if sync.local_runner_key.is_none() {
                if let Some(record) = records.iter().find(|r| {
                    r.is_active_enrollment()
                        && r.runner_id == sync.runner_id
                        && sync.scope_fingerprint.as_deref()
                            == Some(crate::scope_fingerprint(&r.registration_scope).as_str())
                }) {
                    sync.local_runner_key = Some(record.local_runner_key.clone());
                }
            }
        }
        let active_coordination_lease = self.coordination_lease.as_ref().and_then(|lease| {
            let now = std::time::Instant::now();
            if now >= lease.expires_at {
                None
            } else {
                Some(runnermesh_protocol::MeshCoordinationLeaseView {
                    admit_preferred: lease.admit_preferred,
                    remaining_secs: lease.expires_at.saturating_duration_since(now).as_secs(),
                    reason_code: lease.reason_code.as_str().to_owned(),
                })
            }
        });
        let mesh_status = if !self.config.mesh.enabled {
            crate::MeshConnectorStatus {
                remote_control_enabled: self.config.mesh.remote_control_enabled,
                last_remote_command_id: self.last_remote_command_id.clone(),
                coordination_enabled: self.config.mesh.coordination_enabled,
                active_coordination_lease,
                ..crate::MeshConnectorStatus::default()
            }
        } else if let Some(ref connector) = self.mesh_connector {
            let mut st = connector.status();
            st.remote_control_enabled = self.config.mesh.remote_control_enabled;
            st.coordination_enabled = self.config.mesh.coordination_enabled;
            st.active_coordination_lease = active_coordination_lease;
            if st.last_remote_command_id.is_none() {
                st.last_remote_command_id = self.last_remote_command_id.clone();
            }
            st
        } else {
            crate::MeshConnectorStatus {
                enabled: true,
                state: crate::MeshConnectorState::ConfigInvalid,
                node_id: self.config.mesh.node_id.clone(),
                session_epoch: self.config.mesh.session_epoch,
                last_published_sequence: 0,
                last_published_unix_ms: None,
                last_hub_received_unix_ms: None,
                consecutive_failures: 0,
                reason_code: self.mesh_connector_error.clone(),
                remote_control_enabled: self.config.mesh.remote_control_enabled,
                last_remote_command_id: self.last_remote_command_id.clone(),
                coordination_enabled: self.config.mesh.coordination_enabled,
                active_coordination_lease,
            }
        };
        let mut probes = effective_probes;
        if self.config.zen == ZenOverride::Enabled {
            for probe in probes.iter_mut().filter(|probe| probe.enabled) {
                probe.runtime_state = ProbeRuntimeState::Suspended;
                probe.reason_code = Some(static_reason("zen-suspended"));
            }
        }

        AgentSnapshot {
            schema_version: self.config.schema_version,
            build: self.build.clone(),
            health: self.observation.health,
            health_reason_code: self.observation.health_reason_code.clone(),
            zen: self.config.zen,
            user_mode: self.config.user_mode,
            desired_node_state: self.decision.desired_node_state,
            achieved_node_state: self.admission_control.achieved_node_state(
                self.decision.desired_node_state,
                self.observation.runner_phase,
            ),
            admission: self.decision.clone(),
            admission_control: self.admission_control.clone(),
            runner_phase: self.observation.runner_phase,
            links: self.observation.links.clone(),
            probes,
            ui_preferences: self.config.ui_preferences.clone(),
            effective_ui_preferences: self
                .config
                .ui_preferences
                .resolve(self.observation.system_preferences),
            start_on_login_preference: self.config.start_on_login,
            auto_idle_threshold_seconds: self.config.auto_idle_threshold_seconds,
            update_checks_enabled: self.config.update_checks_enabled,
            resource_policy: self.config.resource_policy.clone(),
            resource_capabilities: self.resource_capabilities.clone(),
            active_resource_profile: resolved_resource.profile,
            active_resource_reason_code: Some(resolved_resource.reason_code),
            runner_resource_controls: if !self.external_resource_statuses.is_empty() {
                self.external_resource_statuses.clone()
            } else {
                self.resource_controller.statuses()
            },
            auto_policy: self.config.auto_policy.clone(),
            auto_policy_status,
            policy_history: self.auto_engine.history(),
            admission_sync_statuses,
            mesh_config: self.config.mesh.clone(),
            mesh_status,
            policy_revision: self.policy_revision,
            host_metrics: Some(self.host_metrics_sampler.last_sample()),
            host_environment: Some(self.effective_host_environment().to_owned()),
            parent_node_id: self.last_wsl_bridge_eval.parent_node_id.clone(),
            wsl_bridge_status: if self.config.wsl_host_bridge.enabled {
                Some(self.last_wsl_bridge_eval.to_status(true))
            } else {
                None
            },
            supply_budget: self.config.supply_budget.clone(),
            supply_budget_status: self.supply_budget_tracker.last_status(),
        }
    }

    /// Builds a portable, sanitized v0.4-ready `NodeSnapshot` DTO with zero private paths or secrets.
    pub fn node_snapshot(&self) -> crate::NodeSnapshot {
        let snap = self.snapshot();
        let now_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        crate::NodeSnapshot::from_agent_snapshot(
            &snap,
            &self.runner_registry.registry().records,
            &snap.admission_sync_statuses,
            now_unix_ms,
        )
    }

    fn reconcile_resource_controls(&mut self) {
        let probes = self.effective_probes();
        let resolved = self
            .last_auto_eval
            .as_ref()
            .map(|e| e.resource_target.clone())
            .unwrap_or_else(|| {
                crate::resolve_resource_policy(
                    &self.config.resource_policy,
                    self.config.user_mode,
                    self.config.zen,
                    self.observation.hard_safety,
                    &probes,
                )
            });
        let now_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let records = self.runner_registry.registry().records.clone();
        self.resource_controller.reconcile_enrolled_runners(
            &records,
            &self.config.resource_policy,
            &resolved,
            now_unix_ms,
        );
    }

    /// Runs the complete G03 synthetic loop in its fixed architectural order.
    pub fn observe_decide_reconcile(&mut self) -> Result<AgentSnapshot, AgentCoreError> {
        let observation = self.observer.observe().map_err(AgentCoreError::Observer)?;
        let _ = self.host_metrics_sampler.sample();
        let elapsed_ms = self.started_instant.elapsed().as_millis() as u64;
        let wall_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let now_ms = observation
            .workstation_evidence
            .as_ref()
            .map_or(elapsed_ms, |ev| ev.observed_at_ms.max(elapsed_ms));
        self.observation = observation;

        // v0.4-B: Drain any remote commands fetched by the background outbound Mesh connector
        // and evaluate them under strict local authority BEFORE deciding and reconciling.
        // Monotonic deadlines are derived from Hub's server_time_unix_ms to stay immune to wall-clock skew.
        let pending_remote = self
            .mesh_connector
            .as_ref()
            .map(|c| c.take_pending_commands())
            .unwrap_or_default();
        let now_instant = std::time::Instant::now();
        let mut any_remote_applied = false;
        let mut pending_receipts = Vec::with_capacity(pending_remote.len());
        for inbound in pending_remote {
            let is_expired = now_instant >= inbound.deadline;
            let receipt =
                self.execute_remote_command_inner(inbound.record, wall_unix_ms, is_expired);
            if receipt.status == runnermesh_protocol::MeshCommandStatus::Applied {
                any_remote_applied = true;
            }
            pending_receipts.push(receipt);
        }

        let effective_probes = self.effective_probes();
        let mut evidence = self
            .observation
            .workstation_evidence
            .clone()
            .unwrap_or_else(|| crate::WorkstationEvidence::unavailable(now_ms));
        // Enrich PressureEvidence with attribution-aware non-Runner CPU/memory & read-only GPU
        // when the platform observer did not already provide synthetic/explicit pressure evidence.
        if evidence.pressure.validity == crate::ObservationValidity::Unavailable
            && evidence.pressure.gpu_validity == crate::ObservationValidity::Unavailable
        {
            let active_records: Vec<&RunnerRecord> = self
                .runner_registry
                .registry()
                .records
                .iter()
                .filter(|r| r.is_active_enrollment())
                .collect();
            let has_external_service = active_records.iter().any(|r| {
                matches!(
                    r.backend,
                    crate::RegistryBackendBinding::WindowsService { .. }
                )
            }) || self.observation.execution_identity
                == ExecutionIdentityEvidence::Mismatch;
            let mut owned_worker_pids = Vec::new();
            let mut runner_mem_mib: u64 = 0;
            let mut has_unattributed_tree = false;
            let statuses = if !self.external_resource_statuses.is_empty() {
                self.external_resource_statuses.clone()
            } else {
                self.resource_controller.statuses()
            };
            for st in &statuses {
                if let Some(pid) = st.tracked_worker_pid {
                    owned_worker_pids.push(pid);
                    // Only single-process worker trees are fully covered by PID-only delta ticks;
                    // if descendant build processes exist or enforcement is ObserveOnly/Refused,
                    // report attribution incomplete truthfully rather than under-counting CI CPU.
                    if st.tracked_process_count > 1
                        || matches!(
                            st.effective_state,
                            crate::ResourceEnforcementState::ObserveOnly
                                | crate::ResourceEnforcementState::Refused
                        )
                    {
                        has_unattributed_tree = true;
                    }
                }
                if let Some(bytes) = st.memory_working_set_bytes {
                    runner_mem_mib = runner_mem_mib.saturating_add(bytes >> 20);
                }
            }
            if self.observation.runner_phase == RunnerPhase::Busy && owned_worker_pids.is_empty() {
                has_unattributed_tree = true;
            }
            let can_attribute = !has_external_service && !has_unattributed_tree;
            let (runner_cpu_pct, all_readable) = self
                .host_metrics_sampler
                .sample_runner_cpu_attribution(&owned_worker_pids, can_attribute);
            let sample = self.host_metrics_sampler.last_sample();
            let gpu_sample = self.host_metrics_sampler.last_gpu_sample();
            evidence.pressure = crate::compute_attributed_pressure(
                sample.cpu_utilization_percent,
                sample.memory_total_mib,
                sample.memory_available_mib,
                runner_cpu_pct,
                Some(runner_mem_mib),
                can_attribute && all_readable,
                gpu_sample.validity,
                gpu_sample.utilization_percent,
                now_ms,
            );
        } else {
            self.host_metrics_sampler
                .apply_pressure_evidence(&evidence.pressure);
        }
        let mut eval = self.auto_engine.evaluate(
            &self.config.auto_policy,
            &self.config.resource_policy,
            self.config.user_mode,
            self.config.zen,
            self.observation.hard_safety,
            &effective_probes,
            &evidence,
            now_ms,
            wall_unix_ms,
        );
        let mut decision = eval.admission.clone();
        // v0.6-B opt-in Windows <-> WSL2 offline read-only host activity bridge:
        let wsl_eval = if self.config.wsl_host_bridge.enabled {
            let hint_res = match self.observation.wsl_host_hint_override.clone() {
                Some(Ok(h)) => Ok(h),
                Some(Err(_)) => Err("wsl-host-hint-unreadable"),
                None => match self.config.wsl_host_bridge.hint_file_path.as_deref() {
                    Some(p) => crate::read_host_activity_hint_readonly(p),
                    None => Err("wsl-host-hint-unreadable"),
                },
            };
            crate::evaluate_wsl_host_hint(&self.config.wsl_host_bridge, hint_res, wall_unix_ms)
        } else {
            crate::WslHostBridgeEvaluation::inactive()
        };
        self.last_wsl_bridge_eval = wsl_eval.clone();
        // v0.6-A linux-server baseline & co-location host pressure guard:
        // In `linux-server` mode under `Auto` with Clear HardSafety & Zen disabled, human
        // desktop/Steam probes are intentionally absent; baseline allows new work unless
        // sustained co-location host pressure withdraws `runnermesh-admit` (never killing Workers).
        let host_env = self.effective_host_environment();
        let last_metrics = self.host_metrics_sampler.last_sample();
        let guard_eval = self.server_colocation_guard.evaluate(
            &self.config.server_guard,
            host_env,
            last_metrics
                .non_runner_cpu_percent
                .or(last_metrics.cpu_utilization_percent),
            last_metrics.memory_available_mib,
            now_ms,
        );
        if self.config.user_mode == UserMode::Auto
            && self.config.zen == ZenOverride::Disabled
            && self.observation.hard_safety == HardSafetyState::Clear
        {
            if wsl_eval.active && wsl_eval.protecting {
                decision.allow_new_work = false;
                decision.drain_requested = true;
                decision.desired_node_state = crate::NodeState::Drained;
                let wsl_reason = wsl_eval
                    .reason_code
                    .clone()
                    .unwrap_or_else(|| static_reason("wsl-host-busy-protect"));
                decision.reason_code = wsl_reason.clone();
                eval.status.effective_activity = wsl_eval
                    .host_activity
                    .unwrap_or(crate::EffectiveActivityContext::Unknown);
                if let Some(power) = wsl_eval.host_power {
                    eval.status.power_context = power;
                }
                eval.status.evidence_fresh = wsl_eval.fresh;
                eval.status.reason_code = Some(wsl_reason.clone());
                if let Some(profile) = wsl_eval.recommended_resource_profile {
                    eval.resource_target = crate::ResolvedResourceTarget {
                        profile,
                        policy: self.config.resource_policy.profile(profile).clone(),
                        reason_code: wsl_reason,
                    };
                }
            } else if guard_eval.active && guard_eval.protecting {
                decision.allow_new_work = false;
                decision.drain_requested = true;
                decision.desired_node_state = crate::NodeState::Drained;
                decision.reason_code = guard_eval
                    .reason_code
                    .unwrap_or_else(|| static_reason("server-colocation-host-pressure"));
            } else if host_env == crate::ENV_LINUX_SERVER
                && !self.config.auto_policy.enhanced_enabled
            {
                let any_active_probe = effective_probes
                    .iter()
                    .any(|p| p.enabled && p.runtime_state == crate::ProbeRuntimeState::Active);
                if !any_active_probe {
                    decision.allow_new_work = true;
                    decision.drain_requested = false;
                    decision.desired_node_state = crate::NodeState::Full;
                    decision.reason_code = static_reason("linux-server-baseline-admit");
                }
            } else if wsl_eval.active
                && wsl_eval.fresh
                && !wsl_eval.protecting
                && host_env == crate::ENV_LINUX_WSL2
                && !self.config.auto_policy.enhanced_enabled
            {
                // Fresh WSL2 host-idle hint clears admission AND synchronizes Idle activity/profile.
                let any_active_probe = effective_probes
                    .iter()
                    .any(|p| p.enabled && p.runtime_state == crate::ProbeRuntimeState::Active);
                if !any_active_probe {
                    decision.allow_new_work = true;
                    decision.drain_requested = false;
                    decision.desired_node_state = crate::NodeState::Full;
                    decision.reason_code = static_reason("wsl-host-idle-clear");
                    eval.status.effective_activity = crate::EffectiveActivityContext::Idle;
                    eval.status.power_context = wsl_eval
                        .host_power
                        .unwrap_or(crate::PowerContextSummary::Ac);
                    eval.status.evidence_fresh = true;
                    eval.status.reason_code = Some(static_reason("wsl-host-idle-clear"));
                    eval.resource_target = crate::ResolvedResourceTarget {
                        profile: crate::ResourcePolicyProfileKey::Idle,
                        policy: self
                            .config
                            .resource_policy
                            .profile(crate::ResourcePolicyProfileKey::Idle)
                            .clone(),
                        reason_code: static_reason("resource-auto-idle"),
                    };
                }
            }
        }
        // v1.1 Supply Budget & Thermal Cooldown guard:
        // Tracks cumulative daily busy CI time & continuous busy stretches; withdraws new
        // `runnermesh-admit` capacity non-destructively when Auto mode is active (never killing
        // Workers and always subordinate to HardSafety > Zen > Manual/ForceCI).
        let active_resource_statuses = if !self.external_resource_statuses.is_empty() {
            &self.external_resource_statuses
        } else {
            &self.resource_controller.statuses()
        };
        let is_ci_busy = self.observation.runner_phase == RunnerPhase::Busy
            || active_resource_statuses
                .iter()
                .any(|s| s.tracked_worker_pid.is_some());
        let budget_status = self.supply_budget_tracker.evaluate(
            &self.config.supply_budget,
            is_ci_busy,
            now_ms,
            wall_unix_ms,
        );
        if self.config.user_mode == UserMode::Auto
            && self.config.zen == ZenOverride::Disabled
            && self.observation.hard_safety == HardSafetyState::Clear
            && budget_status.protecting
            && decision.allow_new_work
        {
            decision.allow_new_work = false;
            decision.drain_requested = true;
            decision.desired_node_state = crate::NodeState::Drained;
            decision.reason_code = budget_status
                .reason_code
                .clone()
                .unwrap_or_else(|| static_reason("supply-daily-budget-exhausted"));
        }

        // v0.5 local coordination lease expiry & strict local sovereignty:
        // - Expire lease automatically on monotonic clock (partition safety).
        // - Clear lease if user leaves Auto, enables Zen, hits HardSafety, or opts out.
        // - ONLY suppress `allow_new_work` from true -> false when lease requests surplus pause;
        //   NEVER force `allow_new_work = true` against local Auto/HardSafety/Zen protection.
        if let Some(ref lease) = self.coordination_lease {
            if now_instant >= lease.expires_at
                || !self.config.mesh.enabled
                || !self.config.mesh.remote_control_enabled
                || !self.config.mesh.coordination_enabled
                || self.config.user_mode != UserMode::Auto
                || self.config.zen == ZenOverride::Enabled
                || self.observation.hard_safety != HardSafetyState::Clear
                || !decision.allow_new_work
            {
                self.coordination_lease = None;
            } else if !lease.admit_preferred && decision.allow_new_work {
                decision.allow_new_work = false;
                decision.drain_requested = true;
                decision.desired_node_state = crate::NodeState::Drained;
                decision.reason_code = static_reason("coordination-surplus-paused");
            }
        }
        let desired = DesiredAdmissionState::from_decision(&decision);
        self.last_auto_eval = Some(eval);

        // v1.4 persistent 7-day local contribution & protection ledger updates:
        let ledger_usage_changed = self.budget_ledger.record_day_usage(
            budget_status.day_key,
            budget_status.daily_used_secs,
            wall_unix_ms,
        );
        let entered_protected = self.last_allow_new_work == Some(true) && !decision.allow_new_work;
        let entered_cooldown = matches!(
            self.last_budget_state,
            Some(prev) if prev != crate::SupplyBudgetState::ThermalCooldown
        ) && budget_status.state
            == crate::SupplyBudgetState::ThermalCooldown;
        let entered_exhausted = matches!(
            self.last_budget_state,
            Some(prev) if prev != crate::SupplyBudgetState::BudgetExhausted
        ) && budget_status.state
            == crate::SupplyBudgetState::BudgetExhausted;
        let ledger_event_changed = entered_protected || entered_cooldown || entered_exhausted;
        if ledger_event_changed {
            self.budget_ledger.record_event(
                budget_status.day_key,
                u32::from(entered_protected),
                u32::from(entered_cooldown),
                u32::from(entered_exhausted),
                wall_unix_ms,
            );
        }
        self.last_allow_new_work = Some(decision.allow_new_work);
        self.last_budget_state = Some(budget_status.state);
        if let Some(ref path) = self.budget_ledger_path {
            let flush_due = ledger_event_changed
                || (ledger_usage_changed
                    && self
                        .last_budget_ledger_flush
                        .map(|t| t.elapsed() >= std::time::Duration::from_secs(30))
                        .unwrap_or(true));
            if flush_due {
                let _ = crate::save_budget_ledger(path, &self.budget_ledger);
                self.last_budget_ledger_flush = Some(now_instant);
            }
        }

        self.decision = decision;

        // Refresh receipt observed_allow_new_work from authoritative post-auto_engine decision, then submit.
        if let Some(ref connector) = self.mesh_connector {
            for mut receipt in pending_receipts {
                receipt.observed_allow_new_work = Some(self.decision.allow_new_work);
                if let Some((_, cached)) = self
                    .processed_remote_commands
                    .iter_mut()
                    .find(|(id, _)| id == &receipt.command_id)
                {
                    cached.observed_allow_new_work = receipt.observed_allow_new_work;
                }
                connector.submit_receipt(receipt);
            }
        }

        if self.multi_runner_backend.is_some() {
            // Multi-runner backend owns selector/SCM mutation. Aggregate admission
            // truth comes from post-dispatch managed-runner evidence — never from
            // the skipped legacy reconciler's NotConfigured placeholder.
            let summary = self.reconcile_and_dispatch_multi_runners("agent-cycle-tx");
            self.admission_control =
                self.derive_multi_runner_admission_control(desired, &summary.managed);
        } else {
            self.admission_control = self
                .reconciler
                .reconcile(&self.decision, &self.observation)
                .map_err(AgentCoreError::Reconciler)?;
        }

        // Failure-isolated resource coexistence reconciliation: never aborts
        // runner admission or lifecycle reconciliation.
        self.reconcile_resource_controls();

        let snap = self.snapshot();
        // Non-blocking atomic Windows -> WSL2 read-only host activity hint export (if bound).
        self.publish_host_activity_hint_if_bound(&snap, wall_unix_ms);
        // Non-blocking outbound Mesh observation publish (default disabled; never blocks local control).
        self.publish_mesh_snapshot_if_enabled(&snap, wall_unix_ms, any_remote_applied);

        Ok(snap)
    }

    /// Handles typed frontend commands while retaining all policy and state
    /// authority in the Agent Core.
    pub fn handle_command(
        &mut self,
        command: AgentCommand,
    ) -> Result<AgentResponse, AgentCoreError> {
        match command {
            AgentCommand::GetOwnerAuthorizationSnapshot
            | AgentCommand::GetSnapshot
            | AgentCommand::GetRunnerStatus
            | AgentCommand::GetVersion => Ok(AgentResponse::Snapshot(self.snapshot())),
            AgentCommand::RunDoctor => Ok(AgentResponse::Doctor(self.doctor_report())),
            AgentCommand::SetMode { mode } => {
                self.update_config(|config| config.user_mode = mode)?;
                self.accept_after_reconcile()
            }
            AgentCommand::SetZen { zen } => {
                self.update_config(|config| config.zen = zen)?;
                self.zen_locally_enabled = zen == ZenOverride::Enabled;
                self.accept_after_reconcile()
            }
            AgentCommand::SetProbeEnabled { probe_id, enabled } => {
                self.update_config(|config| {
                    config.probe_enabled.insert(probe_id, enabled);
                })?;
                self.accept_after_reconcile()
            }
            AgentCommand::SetUiPreferences { ui_preferences } => {
                self.update_config(|config| config.ui_preferences = ui_preferences)?;
                self.accept_after_reconcile()
            }
            AgentCommand::SetStartOnLoginPreference { enabled } => {
                self.update_config(|config| config.start_on_login = enabled)?;
                self.accept_after_reconcile()
            }
            AgentCommand::SetAutoIdleThreshold { seconds } => {
                self.update_config(|config| {
                    config.auto_idle_threshold_seconds = seconds;
                    if (crate::MIN_IDLE_ADMISSION_SECONDS..=crate::MAX_IDLE_ADMISSION_SECONDS)
                        .contains(&seconds)
                    {
                        config.auto_policy.idle_admission_seconds = seconds;
                    }
                })?;
                self.accept_after_reconcile()
            }
            AgentCommand::SetUpdateChecksEnabled { enabled } => {
                self.update_config(|config| config.update_checks_enabled = enabled)?;
                self.accept_after_reconcile()
            }
            AgentCommand::SetResourcePolicy { policy } => {
                if let Err(reason_code) = policy.validate() {
                    return Ok(AgentResponse::Rejected { reason_code });
                }
                self.update_config(|config| config.resource_policy = policy)?;
                self.accept_after_reconcile()
            }
            AgentCommand::ResetResourcePolicyDefaults => {
                self.update_config(|config| {
                    config.resource_policy = crate::ResourcePolicyConfig::default();
                })?;
                self.accept_after_reconcile()
            }
            AgentCommand::ReverifyResourceControl => {
                self.resource_capabilities = self.resource_controller.reverify_capabilities();
                self.accept_after_reconcile()
            }
            AgentCommand::SetAutoPolicy { policy } => {
                if let Err(reason_code) = policy.validate() {
                    return Ok(AgentResponse::Rejected { reason_code });
                }
                self.update_config(|config| {
                    config.auto_idle_threshold_seconds = policy.idle_admission_seconds;
                    config.auto_policy = policy;
                })?;
                self.accept_after_reconcile()
            }
            AgentCommand::ResetAutoPolicyDefaults => {
                self.update_config(|config| {
                    config.auto_policy = crate::AutoPolicyConfig::default();
                    config.auto_idle_threshold_seconds = config.auto_policy.idle_admission_seconds;
                })?;
                self.accept_after_reconcile()
            }
            AgentCommand::SimulateAutoPolicy { input } => {
                match crate::simulate_auto_policy(
                    &self.config.auto_policy,
                    &self.config.resource_policy,
                    &input,
                ) {
                    Ok(result) => Ok(AgentResponse::AutoPolicySimulation(result)),
                    Err(reason_code) => Ok(AgentResponse::Rejected { reason_code }),
                }
            }
            AgentCommand::GetNodeSnapshot => Ok(AgentResponse::NodeSnapshot(self.node_snapshot())),
            AgentCommand::SetMeshConfig { mut config } => {
                // Ensure stable local-only node_salt exists when a node_id is configured.
                if config.node_id.is_some() && config.node_salt.is_none() {
                    let existing_salt = self.config.mesh.node_salt.clone();
                    config.node_salt = match existing_salt {
                        Some(s) => Some(s),
                        None => crate::MeshConnectorConfig::generate_random_node_salt().ok(),
                    };
                }
                if let Err(reason_code) = config.validate() {
                    return Ok(AgentResponse::Rejected { reason_code });
                }
                self.update_config(|cfg| {
                    cfg.mesh = config;
                })?;
                self.reconfigure_mesh_connector();
                self.accept_after_reconcile()
            }
            AgentCommand::SetSupplyBudget { budget } => {
                if let Err(code) = budget.validate() {
                    return Ok(AgentResponse::Rejected {
                        reason_code: static_reason(code),
                    });
                }
                self.update_config(|cfg| {
                    cfg.supply_budget = budget;
                })?;
                self.accept_after_reconcile()
            }
            AgentCommand::ResetSupplyBudgetCounters => {
                let wall_unix_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let today_key = crate::local_day_key(
                    wall_unix_ms,
                    self.config.supply_budget.reset_utc_offset_minutes,
                );
                self.supply_budget_tracker.reset_counters(
                    wall_unix_ms,
                    self.config.supply_budget.reset_utc_offset_minutes,
                );
                self.budget_ledger.reset_day_usage(today_key, wall_unix_ms);
                self.flush_budget_ledger();
                self.accept_after_reconcile()
            }
            AgentCommand::ResetMeshConfig => {
                self.update_config(|cfg| {
                    cfg.mesh = crate::MeshConnectorConfig::default();
                })?;
                self.reconfigure_mesh_connector();
                self.accept_after_reconcile()
            }
            AgentCommand::CheckForUpdates
            | AgentCommand::OpenConfig
            | AgentCommand::OpenDataDirectory
            | AgentCommand::OpenLogs
            | AgentCommand::ExitAfterDrain
            | AgentCommand::ExitForUpgrade { .. } => Ok(AgentResponse::Rejected {
                reason_code: static_reason("not-implemented"),
            }),
            AgentCommand::RunnersLocations { local_runner_key } => {
                Ok(self.runner_locations(&local_runner_key))
            }
            AgentCommand::GetRunnerInventory { directory } => Ok(AgentResponse::RunnerInventory(
                self.inventory_for(directory).clone(),
            )),
            AgentCommand::GetInventoryStatuses { directory } => Ok(
                AgentResponse::InventoryStatuses(self.inventory_statuses(directory)),
            ),
            AgentCommand::GetRegisteredServiceStatuses => Ok(AgentResponse::InventoryStatuses(
                self.registered_service_statuses(),
            )),
            AgentCommand::RetryInventorySource { source } => {
                Ok(self.retry_inventory_source(source))
            }
            AgentCommand::RunnersList
            | AgentCommand::RunnersDiscover
            | AgentCommand::RunnersDiscoverAt { .. }
            | AgentCommand::RunnersInspect { .. }
            | AgentCommand::RunnersEnroll { .. }
            | AgentCommand::RunnersEnrollDisabled { .. }
            | AgentCommand::RunnersEnable { .. }
            | AgentCommand::RunnersDisable { .. }
            | AgentCommand::RunnersDisableAll { .. }
            | AgentCommand::RunnersEnableAll { .. }
            | AgentCommand::RunnersReconcile { .. }
            | AgentCommand::RunnersForget { .. }
            | AgentCommand::RunnersStatus { .. } => self.handle_runners_command(command),
            AgentCommand::RunnersConfigureAdmission { .. } => {
                self.handle_configure_admission(command)
            }
            AgentCommand::GetRunnerOnboarding => {
                let snapshot = self.snapshot();
                let records = match self.handle_runners_command(AgentCommand::RunnersList)? {
                    AgentResponse::Runners(report) => report.records,
                    _ => Vec::new(),
                };
                Ok(AgentResponse::RunnerOnboarding(
                    crate::build_runner_onboarding_report(
                        &snapshot,
                        &records,
                        std::env::consts::OS,
                    ),
                ))
            }
            AgentCommand::GetLocalInsights => {
                let snapshot = self.snapshot();
                Ok(AgentResponse::LocalInsights(
                    crate::build_local_insights_with_ledger(&snapshot, &self.budget_ledger),
                ))
            }
            AgentCommand::AuthorizeOwnerMutation { request } => {
                self.handle_authorize_owner_mutation(request)
            }
        }
    }

    fn handle_authorize_owner_mutation(
        &mut self,
        request: crate::windows_scm_executor::TrustedOwnerAuthorizationRequest,
    ) -> Result<AgentResponse, AgentCoreError> {
        #[cfg(test)]
        use crate::windows_scm_executor::DEFAULT_OWNER_AUTHORITY_CREDENTIAL_TARGET;
        use crate::windows_scm_executor::{
            OwnerAuthorizationScope, TokenValidatingOwnerVerifier,
            TrustedOwnerAuthorizationVerifier,
        };

        // 1. Candidate commit verification against the trusted execution context
        let trusted_commit = self
            .execution_context
            .as_ref()
            .map(|c| c.candidate_commit.as_str())
            .unwrap_or(self.build.commit.as_str());

        if trusted_commit.trim().is_empty()
            || trusted_commit.eq_ignore_ascii_case("unspecified")
            || request.candidate_commit.trim().is_empty()
            || request.candidate_commit.eq_ignore_ascii_case("unspecified")
            || !request
                .candidate_commit
                .trim()
                .eq_ignore_ascii_case(trusted_commit.trim())
        {
            return Ok(AgentResponse::OwnerAuthorization(
                crate::OwnerAuthorizationReport {
                    authorized: false,
                    transaction_id: request.transaction_id,
                    service_name: request.service_name,
                    expires_at_epoch_seconds: 0,
                    reason_code: Some(
                        ReasonCode::new("owner-auth-candidate-commit-mismatch").unwrap(),
                    ),
                },
            ));
        }

        // 2. Target host token verification against the trusted execution context
        let trusted_host = self
            .execution_context
            .as_ref()
            .map(|c| c.target_host_token.as_str())
            .or_else(|| {
                self.multi_runner_backend
                    .as_ref()
                    .and_then(|b| b.target_host_token())
            });

        let host_token_valid = if let Some(expected) = trusted_host {
            !expected.trim().is_empty()
                && !expected.eq_ignore_ascii_case("unspecified")
                && !request.target_host_token.trim().is_empty()
                && !request
                    .target_host_token
                    .eq_ignore_ascii_case("unspecified")
                && request
                    .target_host_token
                    .trim()
                    .eq_ignore_ascii_case(expected.trim())
        } else {
            false
        };

        if !host_token_valid {
            return Ok(AgentResponse::OwnerAuthorization(
                crate::OwnerAuthorizationReport {
                    authorized: false,
                    transaction_id: request.transaction_id,
                    service_name: request.service_name,
                    expires_at_epoch_seconds: 0,
                    reason_code: Some(ReasonCode::new("owner-auth-target-host-mismatch").unwrap()),
                },
            ));
        }

        let scope = OwnerAuthorizationScope {
            service_name: request.service_name.clone(),
            image_token: request.image_token.clone(),
            execution_identity_token: request.execution_identity_token.clone(),
            target_host_token: request.target_host_token.clone(),
            candidate_commit: request.candidate_commit.clone(),
            transaction_id: request.transaction_id.clone(),
            allow_start: request.allow_start,
            allow_stop: request.allow_stop,
            allow_change_config: request.allow_change_config,
        };

        let Some(backend) = self.multi_runner_backend.as_ref() else {
            return Ok(AgentResponse::OwnerAuthorization(
                crate::OwnerAuthorizationReport {
                    authorized: false,
                    transaction_id: request.transaction_id,
                    service_name: request.service_name,
                    expires_at_epoch_seconds: 0,
                    reason_code: Some(ReasonCode::new("owner-auth-arm-failed").unwrap()),
                },
            ));
        };

        let mut targets = self
            .runner_registry
            .registry()
            .records
            .iter()
            .filter(|record| {
                record.enrollment_state == crate::EnrollmentState::Enrolled
                    && match &record.backend {
                        RegistryBackendBinding::WindowsService { service_name } => {
                            service_name.eq_ignore_ascii_case(&request.service_name)
                        }
                        RegistryBackendBinding::UserSession => record
                            .local_runner_key
                            .eq_ignore_ascii_case(&request.service_name),
                    }
            });
        let Some(target) = targets.next().filter(|target| {
            targets.next().is_none()
                && matches!(
                    (&target.backend, request.target_kind),
                    (
                        RegistryBackendBinding::WindowsService { .. },
                        crate::OwnerAuthorizationTargetKind::WindowsService
                    ) | (
                        RegistryBackendBinding::UserSession,
                        crate::OwnerAuthorizationTargetKind::UserSession
                    )
                )
                && target.execution_identity_ref.key == request.execution_identity_token
                && (!matches!(target.backend, RegistryBackendBinding::UserSession)
                    || target.local_runner_key == request.service_name)
        }) else {
            return Ok(AgentResponse::OwnerAuthorization(
                crate::OwnerAuthorizationReport {
                    authorized: false,
                    transaction_id: request.transaction_id,
                    service_name: request.service_name,
                    expires_at_epoch_seconds: 0,
                    reason_code: Some(
                        ReasonCode::new("owner-auth-target-unbound-or-ambiguous").unwrap(),
                    ),
                },
            ));
        };

        let production_verifier = || {
            let path = self
                .owner_authorization_ledger_path
                .as_deref()
                .ok_or(crate::windows_scm_executor::ScmApiError::AuthorizationNotIssued)?;
            TokenValidatingOwnerVerifier::from_credential_manager(scope.clone(), path)
        };

        #[cfg(test)]
        let verifier_result = if let Some(ref provider) = self.authority_provider {
            let clock = self
                .authority_clock
                .clone()
                .unwrap_or_else(|| Arc::new(crate::windows_scm_executor::SystemClock));
            if let Some(ledger_path) = &self.owner_authorization_ledger_path {
                provider
                    .read_authority_secret(DEFAULT_OWNER_AUTHORITY_CREDENTIAL_TARGET)
                    .and_then(|key| {
                        TokenValidatingOwnerVerifier::with_durable_ledger(
                            key,
                            scope.clone(),
                            clock,
                            ledger_path,
                        )
                        .map_err(|_| crate::windows_scm_executor::ScmApiError::AccessDenied)
                    })
            } else {
                crate::windows_scm_executor::test_support::create_test_verifier_with_provider_and_clock(
                    scope.clone(),
                    DEFAULT_OWNER_AUTHORITY_CREDENTIAL_TARGET,
                    provider.as_ref(),
                    clock,
                )
            }
        } else {
            production_verifier()
        };

        #[cfg(not(test))]
        let verifier_result = production_verifier();

        let verifier = match verifier_result {
            Ok(v) => v,
            Err(_) => {
                return Ok(AgentResponse::OwnerAuthorization(
                    crate::OwnerAuthorizationReport {
                        authorized: false,
                        transaction_id: request.transaction_id,
                        service_name: request.service_name,
                        expires_at_epoch_seconds: 0,
                        reason_code: Some(ReasonCode::new("owner-auth-not-issued").unwrap()),
                    },
                ));
            }
        };

        match verifier.verify(&request) {
            Ok(gate) => {
                let armed = match target.backend {
                    RegistryBackendBinding::WindowsService { .. } => {
                        backend.arm_scm_gate(gate).is_ok()
                    }
                    RegistryBackendBinding::UserSession => {
                        backend.arm_session_gate(LiveSessionExecutionGate::mint_trusted_live(
                            &request.service_name,
                            &request.execution_identity_token,
                            &request.transaction_id,
                            request.expires_at_epoch_seconds,
                            request.allow_start,
                            request.allow_stop,
                        ))
                    }
                };
                if !armed {
                    return Ok(AgentResponse::OwnerAuthorization(
                        crate::OwnerAuthorizationReport {
                            authorized: false,
                            transaction_id: request.transaction_id,
                            service_name: request.service_name,
                            expires_at_epoch_seconds: 0,
                            reason_code: Some(ReasonCode::new("owner-auth-arm-failed").unwrap()),
                        },
                    ));
                }
                Ok(AgentResponse::OwnerAuthorization(
                    crate::OwnerAuthorizationReport {
                        authorized: true,
                        transaction_id: request.transaction_id,
                        service_name: request.service_name,
                        expires_at_epoch_seconds: request.expires_at_epoch_seconds,
                        reason_code: None,
                    },
                ))
            }
            Err(err) => {
                let reason = match err {
                    crate::windows_scm_executor::ScmApiError::AccessDenied => {
                        "owner-auth-access-denied"
                    }
                    crate::windows_scm_executor::ScmApiError::NameDrift => "owner-auth-name-drift",
                    crate::windows_scm_executor::ScmApiError::IdentityMismatch => {
                        "owner-auth-identity-mismatch"
                    }
                    _ => "owner-auth-verification-failed",
                };
                Ok(AgentResponse::OwnerAuthorization(
                    crate::OwnerAuthorizationReport {
                        authorized: false,
                        transaction_id: request.transaction_id,
                        service_name: request.service_name,
                        expires_at_epoch_seconds: 0,
                        reason_code: Some(ReasonCode::new(reason).unwrap()),
                    },
                ))
            }
        }
    }

    fn handle_runners_command(
        &mut self,
        command: AgentCommand,
    ) -> Result<AgentResponse, AgentCoreError> {
        let directory_report = match &command {
            AgentCommand::RunnersDiscover => {
                self.refresh_runner_discovery();
                None
            }
            AgentCommand::RunnersDiscoverAt { runner_home } => {
                if self.runner_discovery_override || !is_explicit_runner_home(runner_home) {
                    return Ok(AgentResponse::Rejected {
                        reason_code: static_reason("runners-discovery-invalid-home"),
                    });
                }
                let mut report =
                    crate::windows_runner_discovery::discover_runner_directory(runner_home.clone());
                for candidate in &mut report.candidates {
                    // Exact directory inspection cannot establish host-wide
                    // uniqueness for admission.
                    candidate.capabilities.enrollment_eligible = false;
                }
                self.directory_inventory = crate::RunnerInventory::from_report(&report);
                Some(report)
            }
            _ => None,
        };
        // Snapshot intent and scan scope before mutation so a failed disk write
        // cannot leave memory pretending the change was durable, and so session
        // home diffs are measured against the pre-mutation scope.
        let registry_before = self.runner_registry.clone();
        let session_homes_before = self.inventory_session_homes();
        match handle_runners_command(
            &mut self.runner_registry,
            directory_report
                .as_ref()
                .or(self.last_runner_discovery.as_ref()),
            &command,
        ) {
            Ok(mut report) => {
                if report.applied {
                    if let Err(error) = self.persist_registry() {
                        self.runner_registry = registry_before;
                        return Err(error);
                    }
                    if let AgentCommand::RunnersEnroll {
                        local_runner_key, ..
                    }
                    | AgentCommand::RunnersEnrollDisabled {
                        local_runner_key, ..
                    } = &command
                    {
                        if let Some(record) = self.runner_registry.registry().get(local_runner_key)
                        {
                            if let Some(backend) = &self.multi_runner_backend {
                                backend.register_runner_record(record);
                            }
                        }
                    }
                    if let AgentCommand::RunnersForget {
                        local_runner_key, ..
                    } = &command
                    {
                        if let Some(backend) = &self.multi_runner_backend {
                            backend.unregister_runner_target(local_runner_key);
                        }
                    }
                    // Session enrollment changes the inspected candidate set for
                    // the next full scan; supersede any collection still in flight.
                    if session_homes_before != self.inventory_session_homes() {
                        self.bump_discovery_generation();
                    }
                }
                if matches!(command, AgentCommand::RunnersStatus { .. }) {
                    if let Some(backend) = &self.multi_runner_backend {
                        let keys: Vec<String> = report
                            .records
                            .iter()
                            .map(|r| r.local_runner_key.clone())
                            .collect();
                        let observations = backend.observe_runners(&keys);
                        let now_unix_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);

                        for record_view in &mut report.records {
                            if let Some(obs) = observations
                                .iter()
                                .find(|o| o.local_runner_key == record_view.local_runner_key)
                            {
                                record_view.presentation_status = if !obs.ownership_verified
                                    || obs.lifecycle == DiscoveredLifecycle::Unknown
                                {
                                    RunnerPresentationStatus::Unknown
                                } else if obs.worker_present
                                    || obs.lifecycle == DiscoveredLifecycle::Busy
                                {
                                    RunnerPresentationStatus::Busy
                                } else if !record_view.desired_enabled
                                    && obs.lifecycle != DiscoveredLifecycle::Stopped
                                {
                                    RunnerPresentationStatus::Draining
                                } else if obs.lifecycle == DiscoveredLifecycle::Stopped {
                                    RunnerPresentationStatus::Stopped
                                } else if record_view.desired_enabled {
                                    RunnerPresentationStatus::Enabled
                                } else {
                                    RunnerPresentationStatus::Disabled
                                };
                                record_view.observation = Some(crate::RunnerObservationEvidence {
                                    scm_state: obs.scm_state,
                                    listener_state: obs.listener_state,
                                    worker_present: obs.worker_present,
                                    ownership_verified: obs.ownership_verified,
                                    selector_present: obs.selector_present,
                                    selector_observation_unknown: obs.selector_observation_unknown,
                                    reason_code: obs
                                        .reason_code
                                        .and_then(|code| ReasonCode::new(code).ok()),
                                    observed_at_unix_ms: now_unix_ms,
                                });
                            }

                            let bound_service = self
                                .runner_registry
                                .registry()
                                .get(&record_view.local_runner_key)
                                .and_then(|rec| match &rec.backend {
                                    RegistryBackendBinding::WindowsService { service_name } => {
                                        Some(service_name.clone())
                                    }
                                    _ => None,
                                });

                            // Record partial failure and refusal from last reports if applicable
                            if let Some(last_report) = self.last_runner_reports.iter().find(|r| {
                                r.service_name == record_view.local_runner_key
                                    || bound_service.as_deref() == Some(&r.service_name)
                                    || r.service_name
                                        .ends_with(&format!(":{}", record_view.local_runner_key))
                            }) {
                                if !last_report.applied && last_report.refusal_reason.is_some() {
                                    record_view.item_applied = Some(false);
                                    let code = last_report
                                        .refusal_reason
                                        .as_deref()
                                        .and_then(|r| ReasonCode::new(r.replace('.', "-")).ok())
                                        .unwrap_or_else(|| static_reason("runners-command-failed"));
                                    record_view.item_reason_code = Some(code);
                                    report.partial_failure = true;
                                }
                            }
                        }

                        // Attach live read-only resource samples with point-in-time process memory facts, exact PIDs, and TTL
                        let mut full_samples_by_key: Vec<(
                            String,
                            Vec<crate::runner_resource::RunnerResourceSample>,
                        )> = Vec::new();
                        let images = if keys.is_empty() {
                            Vec::new()
                        } else {
                            crate::windows_runner_discovery::sampleable_runner_images()
                        };
                        for record in keys
                            .iter()
                            .filter_map(|key| self.runner_registry.registry().get(key))
                        {
                            let procs = crate::observe_runner_processes_with_pids_from_images(
                                &record.runner_home,
                                &images,
                            );
                            let mut samples = Vec::new();
                            if procs.listener_present {
                                let working_set = procs
                                    .listener_pid
                                    .and_then(crate::runner_resource::query_process_working_set);
                                samples.push(crate::runner_resource::RunnerResourceSample {
                                    local_runner_key: record.local_runner_key.clone(),
                                    role: crate::runner_resource::RunnerResourceRole::Listener,
                                    pid: procs.listener_pid,
                                    working_set_bytes: working_set,
                                    cpu: None,
                                    sampled_at_unix_ms: now_unix_ms,
                                    ttl_ms:
                                        crate::runner_resource::RunnerResourceSample::DEFAULT_TTL_MS,
                                    attribution: if working_set.is_some() {
                                        crate::runner_resource::ProcessAttributionDisposition::DirectVerified
                                    } else {
                                        crate::runner_resource::ProcessAttributionDisposition::Uncertain
                                    },
                                    confidence: if working_set.is_some() {
                                        crate::runner_resource::ResourceSampleConfidence::Estimate
                                    } else {
                                        crate::runner_resource::ResourceSampleConfidence::Unknown
                                    },
                                });
                            }
                            if procs.worker_present {
                                let working_set = procs
                                    .worker_pid
                                    .and_then(crate::runner_resource::query_process_working_set);
                                samples.push(crate::runner_resource::RunnerResourceSample {
                                    local_runner_key: record.local_runner_key.clone(),
                                    role: crate::runner_resource::RunnerResourceRole::Worker,
                                    pid: procs.worker_pid,
                                    working_set_bytes: working_set,
                                    cpu: None,
                                    sampled_at_unix_ms: now_unix_ms,
                                    ttl_ms:
                                        crate::runner_resource::RunnerResourceSample::DEFAULT_TTL_MS,
                                    attribution: if working_set.is_some() {
                                        crate::runner_resource::ProcessAttributionDisposition::DirectVerified
                                    } else {
                                        crate::runner_resource::ProcessAttributionDisposition::Uncertain
                                    },
                                    confidence: if working_set.is_some() {
                                        crate::runner_resource::ResourceSampleConfidence::Estimate
                                    } else {
                                        crate::runner_resource::ResourceSampleConfidence::Unknown
                                    },
                                });
                            }
                            if !samples.is_empty() {
                                full_samples_by_key
                                    .push((record.local_runner_key.clone(), samples));
                            }
                        }
                        report =
                            report.with_full_resource_samples(&full_samples_by_key, now_unix_ms);
                    }
                }
                Ok(AgentResponse::Runners(report))
            }
            Err(error) => Ok(AgentResponse::Rejected {
                reason_code: registry_error_reason(error),
            }),
        }
    }

    fn handle_configure_admission(
        &mut self,
        command: AgentCommand,
    ) -> Result<AgentResponse, AgentCoreError> {
        let AgentCommand::RunnersConfigureAdmission {
            local_runner_key,
            managed_admission,
            credential_ref,
            prepare_only,
        } = command
        else {
            return Ok(AgentResponse::Rejected {
                reason_code: static_reason("runners-command-failed"),
            });
        };

        #[cfg(windows)]
        {
            let mut credentials = crate::WindowsCredentialManagerProvider::new();
            let mut identity = crate::WindowsAdmissionIdentityProbe;
            let mut local_metadata = crate::WindowsLocalRunnerMetadataProbe;
            self.configure_admission_with(
                &local_runner_key,
                managed_admission,
                credential_ref,
                prepare_only,
                &mut credentials,
                &mut identity,
                &mut local_metadata,
            )
        }
        #[cfg(not(windows))]
        {
            let _ = (
                local_runner_key,
                managed_admission,
                credential_ref,
                prepare_only,
            );
            Ok(AgentResponse::Rejected {
                reason_code: static_reason("runners-admission-probe-unavailable"),
            })
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg(any(windows, test))]
    pub(crate) fn configure_admission_with(
        &mut self,
        local_runner_key: &str,
        managed_admission: bool,
        credential_ref: Option<crate::CredentialReference>,
        prepare_only: bool,
        credentials: &mut dyn crate::CredentialProvider,
        identity: &mut dyn crate::AdmissionIdentityProbe,
        local_metadata: &mut dyn crate::LocalRunnerMetadataProbe,
    ) -> Result<AgentResponse, AgentCoreError> {
        use crate::{
            validate_configure_admission, RunnerCommandReport, RUNNER_REGISTRY_SCHEMA_VERSION,
        };

        let observation = self
            .multi_runner_backend
            .as_ref()
            .map(|backend| backend.observe_runners(&[local_runner_key.to_owned()]))
            .and_then(|observations| {
                observations
                    .into_iter()
                    .find(|o| o.local_runner_key == local_runner_key)
            })
            .map(|obs| crate::ConfigureAdmissionLocalEvidence {
                scm_state: obs.scm_state,
                listener_state: obs.listener_state,
                worker_present: obs.worker_present,
                ownership_verified: obs.ownership_verified,
                process_evidence_complete: obs.process_evidence_complete,
                selector_present: obs.selector_present,
                selector_observation_unknown: obs.selector_observation_unknown,
                remote_busy: obs.remote_busy,
            });

        if let Err(error) = validate_configure_admission(
            &self.runner_registry,
            local_runner_key,
            managed_admission,
            &credential_ref,
            observation.as_ref(),
            credentials,
            identity,
            local_metadata,
        ) {
            return Ok(AgentResponse::Rejected {
                reason_code: registry_error_reason(error),
            });
        }

        if prepare_only {
            let mut report = RunnerCommandReport {
                schema_version: RUNNER_REGISTRY_SCHEMA_VERSION,
                read_only: false,
                prepare_only: true,
                applied: false,
                reason_code: Some(static_reason("runners-configure-admission-prepared")),
                records: self
                    .runner_registry
                    .registry()
                    .records
                    .iter()
                    .map(crate::RunnerRecordView::from)
                    .collect(),
                discovered_keys: vec![local_runner_key.to_owned()],
                same_scope_collisions: 0,
                resource_aggregate: None,
                partial_failure: false,
                discovered_candidates: Vec::new(),
            };
            if let Some(record) = report
                .records
                .iter_mut()
                .find(|row| row.local_runner_key == local_runner_key)
            {
                record.item_applied = Some(true);
                record.item_reason_code =
                    Some(static_reason("runners-configure-admission-prepared"));
            }
            return Ok(AgentResponse::Runners(report));
        }

        let registry_before = self.runner_registry.clone();
        if let Err(error) = self.runner_registry.configure_managed_admission(
            local_runner_key,
            managed_admission,
            credential_ref,
        ) {
            self.runner_registry = registry_before;
            return Ok(AgentResponse::Rejected {
                reason_code: registry_error_reason(error),
            });
        }
        if let Err(error) = self.persist_registry() {
            self.runner_registry = registry_before;
            return Err(error);
        }

        if let Some(backend) = &self.multi_runner_backend {
            if let Some(record) = self.runner_registry.registry().get(local_runner_key) {
                if managed_admission {
                    backend.register_runner_record(record);
                } else {
                    backend.unregister_runner_target(local_runner_key);
                    backend.register_runner_record(record);
                }
            }
        }

        let reason = if managed_admission {
            "runners-configure-admission-enabled"
        } else {
            "runners-configure-admission-disabled"
        };
        let mut report = RunnerCommandReport {
            schema_version: RUNNER_REGISTRY_SCHEMA_VERSION,
            read_only: false,
            prepare_only: false,
            applied: true,
            reason_code: Some(static_reason(reason)),
            records: self
                .runner_registry
                .registry()
                .records
                .iter()
                .map(crate::RunnerRecordView::from)
                .collect(),
            discovered_keys: vec![local_runner_key.to_owned()],
            same_scope_collisions: 0,
            resource_aggregate: None,
            partial_failure: false,
            discovered_candidates: Vec::new(),
        };
        if let Some(record) = report
            .records
            .iter_mut()
            .find(|row| row.local_runner_key == local_runner_key)
        {
            record.item_applied = Some(true);
            record.item_reason_code = Some(static_reason(reason));
        }
        Ok(AgentResponse::Runners(report))
    }

    fn runner_locations(&self, key: &str) -> AgentResponse {
        use crate::runtime::RunnerLocations;
        let discovered = self.last_runner_discovery.as_ref();
        if let Some(record) = self.runner_registry.registry().get(key) {
            let (entrypoint, service_name) = match &record.backend {
                RegistryBackendBinding::UserSession => {
                    (Some(record.runner_home.join("run.cmd")), None)
                }
                RegistryBackendBinding::WindowsService { service_name } => {
                    let image = crate::windows_runner_discovery::registered_service_entrypoint(
                        service_name,
                        &record.runner_home,
                    );
                    (image, Some(service_name.clone()))
                }
            };
            return AgentResponse::RunnerLocations(RunnerLocations {
                runner_name: Some(record.expected_runner_name.clone()),
                runner_home: record.runner_home.clone(),
                work_root: Some(record.work_root.clone()),
                entrypoint,
                service_name,
            });
        }
        if let Some(candidate) = discovered.and_then(|report| {
            report
                .candidates
                .iter()
                .find(|candidate| candidate.local_discovery_key == key)
        }) {
            let (entrypoint, service_name) = if let Some(service) = &candidate.service {
                (
                    service.image_path.clone(),
                    Some(service.service_name.clone()),
                )
            } else if candidate.session.is_some() {
                (Some(candidate.identity.runner_home.join("run.cmd")), None)
            } else {
                (None, None)
            };
            return AgentResponse::RunnerLocations(RunnerLocations {
                runner_name: candidate.identity.expected_runner_name.clone(),
                runner_home: candidate.identity.runner_home.clone(),
                work_root: candidate.identity.work_root.clone(),
                entrypoint,
                service_name,
            });
        }
        if let Some(entry) = self
            .directory_inventory
            .entries
            .iter()
            .chain(&self.inventory.entries)
            .find(|entry| entry.candidate.local_discovery_key == key)
        {
            return AgentResponse::RunnerLocations(entry.locations.clone());
        }
        AgentResponse::Rejected {
            reason_code: static_reason("runners-not-found"),
        }
    }

    fn inventory_for(&self, directory: bool) -> &crate::RunnerInventory {
        if directory {
            &self.directory_inventory
        } else {
            &self.inventory
        }
    }

    fn accept_after_reconcile(&mut self) -> Result<AgentResponse, AgentCoreError> {
        let snapshot = self.observe_decide_reconcile()?;
        Ok(AgentResponse::Accepted { snapshot })
    }

    fn update_config(
        &mut self,
        update: impl FnOnce(&mut AgentConfig),
    ) -> Result<(), AgentCoreError> {
        let mut next = self.config.clone();
        update(&mut next);
        self.store.save(&next)?;
        self.config = next;
        self.policy_revision = self.policy_revision.saturating_add(1);
        self.decision = decide(&self.config, &self.observation);
        Ok(())
    }

    fn effective_probes(&self) -> Vec<ProbeSnapshot> {
        let mut probes = self.observation.probes.clone();
        for probe in &mut probes {
            if let Some(enabled) = self.config.probe_enabled.get(&probe.id) {
                probe.enabled = *enabled;
            }
        }
        probes
    }

    fn doctor_report(&self) -> DoctorReport {
        let (status, fallback_reason) = match self.observation.health {
            AgentHealth::Healthy => (DoctorStatus::Pass, None),
            AgentHealth::Degraded => (DoctorStatus::Warn, Some(static_reason("agent-degraded"))),
            AgentHealth::Unhealthy => (DoctorStatus::Fail, Some(static_reason("agent-unhealthy"))),
            AgentHealth::Starting => (DoctorStatus::Unknown, Some(static_reason("agent-starting"))),
        };

        let health_reason = self
            .observation
            .health_reason_code
            .clone()
            .or(fallback_reason);
        let mut checks = vec![DoctorCheck {
            id: static_reason("agent-health"),
            status,
            remediation_hint: crate::doctor_remediation_hint(
                "agent-health",
                status,
                health_reason.as_ref().map(ReasonCode::as_str),
            ),
            reason_code: health_reason,
        }];

        let registry = self.runner_registry.registry();
        let registry_status = if registry
            .records
            .iter()
            .any(|r| r.local_runner_key.is_empty())
        {
            DoctorStatus::Fail
        } else {
            DoctorStatus::Pass
        };
        let migration_reason = if registry_status == DoctorStatus::Fail {
            Some(static_reason("registry-corrupt-entry"))
        } else if registry.legacy_v01_binding_key.is_some() {
            Some(static_reason("registry-v01-migrated"))
        } else {
            None
        };
        checks.push(DoctorCheck {
            id: static_reason("runner-registry"),
            status: registry_status,
            remediation_hint: crate::doctor_remediation_hint(
                "runner-registry",
                registry_status,
                migration_reason.as_ref().map(ReasonCode::as_str),
            ),
            reason_code: migration_reason,
        });

        if self.config.mesh.enabled {
            let mesh_status = self.snapshot().mesh_status;
            let (mesh_doc_status, mesh_reason) = match mesh_status.state {
                crate::MeshConnectorState::Connected => (DoctorStatus::Pass, None),
                crate::MeshConnectorState::Connecting => (
                    DoctorStatus::Unknown,
                    Some(static_reason("mesh-connecting")),
                ),
                crate::MeshConnectorState::Disconnected => (
                    DoctorStatus::Warn,
                    mesh_status
                        .reason_code
                        .clone()
                        .or_else(|| Some(static_reason("mesh-hub-unreachable"))),
                ),
                crate::MeshConnectorState::AuthFailed => (
                    DoctorStatus::Fail,
                    mesh_status
                        .reason_code
                        .clone()
                        .or_else(|| Some(static_reason("mesh-auth-failed"))),
                ),
                crate::MeshConnectorState::SessionSuperseded => (
                    DoctorStatus::Fail,
                    mesh_status
                        .reason_code
                        .clone()
                        .or_else(|| Some(static_reason("mesh-session-superseded"))),
                ),
                crate::MeshConnectorState::ConfigInvalid => (
                    DoctorStatus::Fail,
                    mesh_status
                        .reason_code
                        .clone()
                        .or_else(|| Some(static_reason("mesh-config-invalid"))),
                ),
                crate::MeshConnectorState::Disabled => (DoctorStatus::Pass, None),
            };
            checks.push(DoctorCheck {
                id: static_reason("mesh-connector"),
                status: mesh_doc_status,
                remediation_hint: crate::doctor_remediation_hint(
                    "mesh-connector",
                    mesh_doc_status,
                    mesh_reason.as_ref().map(ReasonCode::as_str),
                ),
                reason_code: mesh_reason,
            });
        }

        if self.config.wsl_host_bridge.enabled {
            let bridge = self.last_wsl_bridge_eval.to_status(true);
            let (bridge_status, bridge_reason) = if bridge.fresh {
                (DoctorStatus::Pass, None)
            } else {
                (
                    DoctorStatus::Warn,
                    bridge
                        .reason_code
                        .clone()
                        .or_else(|| Some(static_reason("wsl-host-hint-stale"))),
                )
            };
            checks.push(DoctorCheck {
                id: static_reason("wsl-host-bridge"),
                status: bridge_status,
                remediation_hint: crate::doctor_remediation_hint(
                    "wsl-host-bridge",
                    bridge_status,
                    bridge_reason.as_ref().map(ReasonCode::as_str),
                ),
                reason_code: bridge_reason,
            });
        }

        DoctorReport { checks }
    }
}

/// Agent Core failure categories. These are internal errors, not localized
/// frontend strings or stable JSON response payloads.
#[derive(Debug)]
pub enum AgentCoreError {
    Config(ConfigStoreError),
    Registry(RegistryError),
    Observer(String),
    Reconciler(String),
}

impl fmt::Display for AgentCoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(error) => write!(formatter, "{error}"),
            Self::Registry(error) => write!(formatter, "runner registry failed: {error}"),
            Self::Observer(error) => write!(formatter, "observer failed: {error}"),
            Self::Reconciler(error) => write!(formatter, "reconciler failed: {error}"),
        }
    }
}

impl std::error::Error for AgentCoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Config(error) => Some(error),
            Self::Registry(error) => Some(error),
            Self::Observer(_) | Self::Reconciler(_) => None,
        }
    }
}

impl From<ConfigStoreError> for AgentCoreError {
    fn from(error: ConfigStoreError) -> Self {
        Self::Config(error)
    }
}

fn validate_schema(config: &AgentConfig) -> Result<(), ConfigStoreError> {
    if config.schema_version != CONFIG_SCHEMA_VERSION {
        return Err(ConfigStoreError::IncompatibleSchema {
            found: config.schema_version,
            supported: CONFIG_SCHEMA_VERSION,
        });
    }
    config
        .resource_policy
        .validate()
        .map_err(ConfigStoreError::InvalidConfig)?;
    config
        .auto_policy
        .validate()
        .map_err(ConfigStoreError::InvalidConfig)?;
    config
        .mesh
        .validate()
        .map_err(ConfigStoreError::InvalidConfig)?;
    config
        .server_guard
        .validate()
        .map_err(ConfigStoreError::InvalidConfig)?;
    config
        .wsl_host_bridge
        .validate()
        .map_err(ConfigStoreError::InvalidConfig)?;
    config.update_channel.validate().map_err(|code| {
        ConfigStoreError::InvalidConfig(
            ReasonCode::new(code).expect("static update channel reason code"),
        )
    })?;
    config.supply_budget.validate().map_err(|code| {
        ConfigStoreError::InvalidConfig(
            ReasonCode::new(code).expect("static supply budget reason code"),
        )
    })?;
    Ok(())
}

fn decide(config: &AgentConfig, observation: &AgentObservation) -> AdmissionDecision {
    let mut probes = observation.probes.clone();
    for probe in &mut probes {
        if let Some(enabled) = config.probe_enabled.get(&probe.id) {
            probe.enabled = *enabled;
        }
    }
    decide_admission(
        config.user_mode,
        config.zen,
        observation.hard_safety,
        &probes,
    )
}

#[cfg(windows)]
fn is_explicit_runner_home(path: &std::path::Path) -> bool {
    use std::path::{Component, Prefix};
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return false;
    }
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) {
        return false;
    }
    path.is_dir() && crate::installation::guard_existing_directories(path).is_ok()
}

#[cfg(not(windows))]
fn is_explicit_runner_home(_path: &std::path::Path) -> bool {
    false
}

fn registry_error_reason(error: RegistryError) -> ReasonCode {
    match error {
        RegistryError::NotFound => static_reason("runners-not-found"),
        RegistryError::NotEnrollmentEligible => static_reason("runners-not-enrollment-eligible"),
        RegistryError::ProcessEvidenceIncomplete => {
            static_reason("runners-process-evidence-incomplete")
        }
        RegistryError::SameScopeManagedAdmissionCollision => {
            static_reason("runners-same-scope-collision")
        }
        RegistryError::Forgotten => static_reason("runners-forgotten"),
        RegistryError::AdmissionCredentialMissing => {
            static_reason("runners-admission-credential-missing")
        }
        RegistryError::AdmissionCredentialInvalid => {
            static_reason("runners-admission-credential-invalid")
        }
        RegistryError::AdmissionScopeMismatch => static_reason("runners-admission-scope-mismatch"),
        RegistryError::AdmissionWithdrawalPending => {
            static_reason("runners-admission-withdrawal-pending")
        }
        RegistryError::AdmissionProbeUnavailable => {
            static_reason("runners-admission-probe-unavailable")
        }
        RegistryError::OwnershipUnverified => static_reason("runners-ownership-unverified"),
        _ => static_reason("runners-command-failed"),
    }
}

fn static_reason(value: &'static str) -> ReasonCode {
    ReasonCode::new(value).expect("static reason codes must be valid")
}

fn write_bytes_atomically_with(
    path: &Path,
    bytes: &[u8],
    before_replace: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = next_temporary_path(path);
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        before_replace(&temporary)?;
        replace_existing_file(&temporary, path)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn next_temporary_path(path: &Path) -> PathBuf {
    static NEXT_TEMPORARY_ID: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("config");
    let id = NEXT_TEMPORARY_ID.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".{name}.{}.{}.tmp", process::id(), id))
}

#[cfg(not(windows))]
fn replace_existing_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

#[cfg(windows)]
fn replace_existing_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let from_wide = from
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let to_wide = to
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let result = unsafe {
        MoveFileExW(
            from_wide.as_ptr(),
            to_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };

    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        collections::BTreeMap,
        fs, io,
        path::PathBuf,
        process,
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::*;
    use crate::*;

    #[test]
    fn observe_decide_reconcile_keeps_manual_policy_in_agent_authority() {
        let observer = QueueObserver::new(vec![healthy_observation()]);
        let reconciler = RecordingReconciler::default();
        let store = MemoryConfigStore::default();
        let mut core = AgentCore::new(observer, reconciler, store, build()).unwrap();

        let response = core
            .handle_command(AgentCommand::SetMode {
                mode: UserMode::Work,
            })
            .unwrap();

        let AgentResponse::Accepted { snapshot } = response else {
            panic!("mode changes must be acknowledged with an Agent snapshot");
        };
        assert_eq!(snapshot.desired_node_state, NodeState::Drained);
        assert_eq!(snapshot.achieved_node_state, None);
        assert!(!snapshot.admission.allow_new_work);
        assert_eq!(snapshot.admission.reason_code.as_str(), "manual-work");
        assert!(snapshot.admission.drain_requested);
        assert_eq!(core.config().user_mode, UserMode::Work);
        assert_eq!(core.reconciler.decisions.len(), 1);
    }

    #[test]
    fn zen_precedes_an_explicit_force_ci_mode() {
        let observer = QueueObserver::new(vec![healthy_observation(), healthy_observation()]);
        let reconciler = RecordingReconciler::default();
        let store = MemoryConfigStore::default();
        let mut core = AgentCore::new(observer, reconciler, store, build()).unwrap();

        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::ForceCi,
        })
        .unwrap();
        let response = core
            .handle_command(AgentCommand::SetZen {
                zen: ZenOverride::Enabled,
            })
            .unwrap();

        let AgentResponse::Accepted { snapshot } = response else {
            panic!("Zen changes must be acknowledged with an Agent snapshot");
        };
        assert_eq!(snapshot.user_mode, UserMode::ForceCi);
        assert_eq!(snapshot.zen, ZenOverride::Enabled);
        assert_eq!(snapshot.desired_node_state, NodeState::Offline);
        assert_eq!(snapshot.admission.reason_code.as_str(), "zen-enabled");
        assert!(snapshot.admission.drain_requested);
    }

    #[test]
    fn probe_enablement_is_persisted_intent_and_runtime_state_is_reconstructed() {
        let observation = AgentObservation {
            health: AgentHealth::Healthy,
            health_reason_code: Some(ReasonCode::new("host-observed").unwrap()),
            hard_safety: crate::HardSafetyState::Clear,
            runner_phase: RunnerPhase::Listening,
            execution_identity: ExecutionIdentityEvidence::Unknown,
            work_root: OwnershipEvidence::Unknown,
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            links: vec![LinkSnapshot {
                kind: LinkKind::GithubActions,
                state: LinkState::Unknown,
                reason_code: None,
            }],
            probes: vec![ProbeSnapshot {
                id: ProbeId::new("steam-game").unwrap(),
                enabled: true,
                health: crate::ProbeHealth::Healthy,
                runtime_state: ProbeRuntimeState::Unknown,
                reason_code: Some(ReasonCode::new("not-observed").unwrap()),
            }],
            system_preferences: SystemPreferences::default(),
            workstation_evidence: None,
            wsl_host_hint_override: None,
        };
        let observer = QueueObserver::new(vec![observation]);
        let reconciler = RecordingReconciler::default();
        let store = MemoryConfigStore::default();
        let mut core = AgentCore::new(observer, reconciler, store, build()).unwrap();

        let response = core
            .handle_command(AgentCommand::SetProbeEnabled {
                probe_id: ProbeId::new("steam-game").unwrap(),
                enabled: false,
            })
            .unwrap();
        let AgentResponse::Accepted { snapshot } = response else {
            panic!("probe changes must be acknowledged with an Agent snapshot");
        };

        assert!(!snapshot.probes[0].enabled);
        assert_eq!(snapshot.probes[0].runtime_state, ProbeRuntimeState::Unknown);
        assert_eq!(
            core.config()
                .probe_enabled
                .get(&ProbeId::new("steam-game").unwrap()),
            Some(&false)
        );
    }

    #[test]
    fn presentation_preferences_persist_without_changing_admission_policy() {
        let observer = QueueObserver::new(vec![healthy_observation(), healthy_observation()]);
        let reconciler = RecordingReconciler::default();
        let store = MemoryConfigStore::default();
        let mut core = AgentCore::new(observer, reconciler, store, build()).unwrap();
        core.observe_decide_reconcile().unwrap();
        let admission_before = core.snapshot().admission;

        let response = core
            .handle_command(AgentCommand::SetUiPreferences {
                ui_preferences: UiPreferences {
                    theme: ThemePreference::Dark,
                    language: crate::LanguagePreference::ZhCn,
                    menu_hints_enabled: true,
                },
            })
            .unwrap();
        let AgentResponse::Accepted { snapshot } = response else {
            panic!("presentation preference updates must return an Agent snapshot");
        };

        assert_eq!(snapshot.ui_preferences.theme, ThemePreference::Dark);
        assert_eq!(
            snapshot.ui_preferences.language,
            crate::LanguagePreference::ZhCn
        );
        assert_eq!(snapshot.admission, admission_before);
        assert_eq!(core.config().ui_preferences, snapshot.ui_preferences);
    }

    #[test]
    fn host_health_reason_is_preserved_in_snapshot_and_doctor() {
        let mut observation = healthy_observation();
        observation.health = AgentHealth::Degraded;
        observation.health_reason_code =
            Some(ReasonCode::new("host-observation-incomplete").unwrap());
        let observer = QueueObserver::new(vec![observation]);
        let reconciler = RecordingReconciler::default();
        let store = MemoryConfigStore::default();
        let mut core = AgentCore::new(observer, reconciler, store, build()).unwrap();

        let snapshot = core.observe_decide_reconcile().unwrap();
        assert_eq!(snapshot.health, AgentHealth::Degraded);
        assert_eq!(
            snapshot.health_reason_code.unwrap().as_str(),
            "host-observation-incomplete"
        );

        let AgentResponse::Doctor(report) = core.handle_command(AgentCommand::RunDoctor).unwrap()
        else {
            panic!("doctor command must return the Agent health report");
        };
        assert_eq!(
            report.checks[0].reason_code.as_ref().unwrap().as_str(),
            "host-observation-incomplete"
        );
    }

    #[test]
    fn zen_suspends_enabled_probe_runtime_without_disabling_configuration() {
        let observation = AgentObservation {
            health: AgentHealth::Healthy,
            health_reason_code: Some(ReasonCode::new("host-observed").unwrap()),
            hard_safety: crate::HardSafetyState::Clear,
            runner_phase: RunnerPhase::Listening,
            execution_identity: ExecutionIdentityEvidence::Unknown,
            work_root: OwnershipEvidence::Unknown,
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            links: Vec::new(),
            probes: vec![ProbeSnapshot {
                id: ProbeId::new("user-activity").unwrap(),
                enabled: true,
                health: crate::ProbeHealth::Healthy,
                runtime_state: ProbeRuntimeState::Active,
                reason_code: Some(ReasonCode::new("user-input-recent").unwrap()),
            }],
            system_preferences: SystemPreferences::default(),
            workstation_evidence: None,
            wsl_host_hint_override: None,
        };
        let observer = QueueObserver::new(vec![observation]);
        let reconciler = RecordingReconciler::default();
        let store = MemoryConfigStore::default();
        let mut core = AgentCore::new(observer, reconciler, store, build()).unwrap();

        let response = core
            .handle_command(AgentCommand::SetZen {
                zen: ZenOverride::Enabled,
            })
            .unwrap();
        let AgentResponse::Accepted { snapshot } = response else {
            panic!("Zen changes must return an Agent snapshot");
        };

        assert!(snapshot.probes[0].enabled);
        assert_eq!(
            snapshot.probes[0].runtime_state,
            ProbeRuntimeState::Suspended
        );
        assert_eq!(snapshot.admission.reason_code.as_str(), "zen-enabled");
    }

    #[test]
    fn file_store_rejects_unknown_schema_and_atomic_staging_preserves_existing_bytes() {
        let root = temporary_root();
        let path = root.join("config.json");
        fs::write(&path, b"old-config").unwrap();

        let error = write_bytes_atomically_with(&path, b"new-config", |_| {
            Err(io::Error::other("simulated interruption before replace"))
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(fs::read(&path).unwrap(), b"old-config");
        assert_eq!(
            fs::read_dir(&root)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
                .count(),
            0
        );

        let store = FileConfigStore::new(&path);
        let config = AgentConfig::default();
        store.save(&config).unwrap();
        assert_eq!(store.load().unwrap(), Some(config));

        let unknown_schema = AgentConfig {
            schema_version: CONFIG_SCHEMA_VERSION + 1,
            ..AgentConfig::default()
        };
        fs::write(&path, serde_json::to_vec(&unknown_schema).unwrap()).unwrap();
        assert!(matches!(
            store.load(),
            Err(ConfigStoreError::IncompatibleSchema { .. })
        ));

        // Corrupt durable bytes must fail closed rather than inventing defaults.
        fs::write(&path, b"{not-json").unwrap();
        assert!(matches!(store.load(), Err(ConfigStoreError::Json(_))));
        // Residue beside the durable file must not resurrect a valid load.
        fs::write(root.join("config.json.tmp"), b"{\"schema_version\":1}").unwrap();
        assert!(matches!(store.load(), Err(ConfigStoreError::Json(_))));

        fs::remove_dir_all(root).unwrap();
    }

    fn build() -> BuildProvenance {
        BuildProvenance {
            version: "0.1.0-dev".to_owned(),
            commit: "0123456789abcdef".to_owned(),
            channel: "dev".to_owned(),
            target: "synthetic".to_owned(),
        }
    }

    fn healthy_observation() -> AgentObservation {
        AgentObservation {
            health: AgentHealth::Healthy,
            health_reason_code: Some(ReasonCode::new("host-observed").unwrap()),
            hard_safety: crate::HardSafetyState::Clear,
            runner_phase: RunnerPhase::Listening,
            execution_identity: ExecutionIdentityEvidence::Unknown,
            work_root: OwnershipEvidence::Unknown,
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Full,
            ),
            links: vec![LinkSnapshot {
                kind: LinkKind::GithubActions,
                state: LinkState::Unknown,
                reason_code: Some(ReasonCode::new("not-observed").unwrap()),
            }],
            probes: Vec::new(),
            system_preferences: SystemPreferences::default(),
            workstation_evidence: None,
            wsl_host_hint_override: None,
        }
    }

    #[derive(Default)]
    struct RecordingReconciler {
        decisions: Vec<AdmissionDecision>,
    }

    impl AgentReconciler for RecordingReconciler {
        fn reconcile(
            &mut self,
            decision: &AdmissionDecision,
            observation: &AgentObservation,
        ) -> Result<AdmissionControlSnapshot, String> {
            self.decisions.push(decision.clone());
            Ok(observation
                .admission_control
                .clone()
                .with_desired(DesiredAdmissionState::from_decision(decision)))
        }
    }

    struct QueueObserver {
        observations: RefCell<Vec<AgentObservation>>,
    }

    impl QueueObserver {
        fn new(observations: Vec<AgentObservation>) -> Self {
            Self {
                observations: RefCell::new(observations.into_iter().rev().collect()),
            }
        }
    }

    impl AgentObserver for QueueObserver {
        fn observe(&mut self) -> Result<AgentObservation, String> {
            self.observations
                .borrow_mut()
                .pop()
                .ok_or_else(|| "no synthetic observation available".to_owned())
        }
    }

    fn temporary_root() -> PathBuf {
        static NEXT_ROOT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ROOT_ID.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("runnermesh-g03-{}-{id}", process::id()));
        fs::create_dir(&root).unwrap();
        root
    }

    #[test]
    fn runner_enable_disable_persists_across_agent_restart_in_sandbox() {
        use crate::{
            DiscoveredLifecycle, DiscoveredRunner, DiscoveredRunnerIdentity,
            DiscoveredServiceBinding, DiscoveryCapabilities, DiscoveryDisposition, DiscoveryReport,
            EnrollmentState, FileRegistryStore, OpaqueIdentityReference, RegistrationScope,
            RunnerBackendKind, WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
        };

        let root = temporary_root();
        let registry_path = root.join("runners-registry.json");
        let identity = OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        )
        .unwrap();
        let candidate = |key: &str, repo: &str, id: u64| DiscoveredRunner {
            local_discovery_key: key.to_owned(),
            disposition: DiscoveryDisposition::ObservedOnly,
            refusal: None,
            backend: RunnerBackendKind::UserSession,
            identity: DiscoveredRunnerIdentity {
                registration_scope: Some(RegistrationScope::Repository {
                    owner: "fixture-owner".to_owned(),
                    repository: repo.to_owned(),
                }),
                runner_id: Some(id),
                expected_runner_name: Some(format!("fixture-{id}")),
                runner_home: root.join(key),
                work_root: Some(root.join(key).join("_work")),
                execution_identity_ref: Some(identity.clone()),
            },
            service: None as Option<DiscoveredServiceBinding>,
            session: None,
            capabilities: DiscoveryCapabilities {
                service_control_contract: false,
                user_session_control_contract: true,
                enrollment_eligible: true,
            },
            same_scope_collision: false,
            observed_lifecycle: DiscoveredLifecycle::Stopped,
            process_evidence_complete: true,
        };

        {
            let store = MemoryConfigStore::default();
            let mut core = AgentCore::with_registry_store(
                QueueObserver::new(vec![healthy_observation()]),
                RecordingReconciler::default(),
                store,
                build(),
                Box::new(FileRegistryStore::new(&registry_path)),
            )
            .unwrap();
            core.set_runner_discovery(DiscoveryReport {
                schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
                read_only: true,
                exhaustive: false,
                service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
                session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
                process_observation: crate::DiscoveryEnumerationStatus::Ok,
                candidates: vec![
                    candidate("runner-a", "repo-a", 1),
                    candidate("runner-b", "repo-b", 2),
                ],
            });
            for key in ["runner-a", "runner-b"] {
                let response = core
                    .handle_command(AgentCommand::RunnersEnroll {
                        local_runner_key: key.to_owned(),
                        prepare_only: false,
                    })
                    .unwrap();
                assert!(matches!(response, AgentResponse::Runners(_)));
            }
            let disabled = core
                .handle_command(AgentCommand::RunnersDisable {
                    local_runner_key: "runner-a".to_owned(),
                    when_idle: true,
                    prepare_only: false,
                })
                .unwrap();
            assert!(matches!(disabled, AgentResponse::Runners(_)));
            // Force-CI must not overwrite persisted disable intent.
            core.handle_command(AgentCommand::SetMode {
                mode: UserMode::ForceCi,
            })
            .unwrap();
            assert!(
                !core
                    .runner_registry()
                    .get("runner-a")
                    .unwrap()
                    .desired_enabled
            );
            assert!(
                core.runner_registry()
                    .get("runner-b")
                    .unwrap()
                    .desired_enabled
            );
        }

        let store = MemoryConfigStore::default();
        let reloaded = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation()]),
            RecordingReconciler::default(),
            store,
            build(),
            Box::new(FileRegistryStore::new(&registry_path)),
        )
        .unwrap();
        let a = reloaded.runner_registry().get("runner-a").unwrap();
        let b = reloaded.runner_registry().get("runner-b").unwrap();
        assert!(!a.desired_enabled);
        assert!(b.desired_enabled);
        assert_eq!(a.enrollment_state, EnrollmentState::Enrolled);
        assert_eq!(b.enrollment_state, EnrollmentState::Enrolled);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn agent_entrypoint_runner_a_disable_preserves_runner_b_intent_and_active_execution() {
        use crate::{
            DiscoveredLifecycle, DiscoveredRunner, DiscoveredRunnerIdentity,
            DiscoveredServiceBinding, DiscoveryCapabilities, DiscoveryDisposition, DiscoveryReport,
            FileRegistryStore, OpaqueIdentityReference, PerRunnerAchieved, PerRunnerDesired,
            PerRunnerObservation, PerRunnerPlan, RegistrationScope, RunnerBackendKind,
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
        };

        let root = temporary_root();
        let registry_path = root.join("runners-registry.json");
        let identity = OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        )
        .unwrap();

        let make_candidate = |key: &str, repo: &str, id: u64, same_scope: bool| DiscoveredRunner {
            local_discovery_key: key.to_owned(),
            disposition: DiscoveryDisposition::ObservedOnly,
            refusal: None,
            backend: RunnerBackendKind::UserSession,
            identity: DiscoveredRunnerIdentity {
                registration_scope: Some(RegistrationScope::Repository {
                    owner: "fixture-owner".to_owned(),
                    repository: repo.to_owned(),
                }),
                runner_id: Some(id),
                expected_runner_name: Some(format!("fixture-{id}")),
                runner_home: root.join(key),
                work_root: Some(root.join(key).join("_work")),
                execution_identity_ref: Some(identity.clone()),
            },
            service: None as Option<DiscoveredServiceBinding>,
            session: None,
            capabilities: DiscoveryCapabilities {
                service_control_contract: false,
                user_session_control_contract: true,
                enrollment_eligible: true,
            },
            same_scope_collision: same_scope,
            observed_lifecycle: DiscoveredLifecycle::Stopped,
            process_evidence_complete: true,
        };

        // 1. Initialize AgentCore with persistent file store
        let store = MemoryConfigStore::default();
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 16]),
            RecordingReconciler::default(),
            store,
            build(),
            Box::new(FileRegistryStore::new(&registry_path)),
        )
        .unwrap();

        // 2. Discover two distinct runners across different scopes (repo-a and repo-b)
        // plus runner-c sharing repo-b (colliding under ADR 0004).
        core.set_runner_discovery(DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            process_observation: crate::DiscoveryEnumerationStatus::Ok,
            candidates: vec![
                make_candidate("runner-a", "repo-a", 101, false),
                make_candidate("runner-b", "repo-b", 102, false),
                make_candidate("runner-c", "repo-b", 103, true),
            ],
        });

        // 3. Enroll runner-a and runner-b via regular Agent command entrypoint
        for key in ["runner-a", "runner-b"] {
            let resp = core
                .handle_command(AgentCommand::RunnersEnroll {
                    local_runner_key: key.to_owned(),
                    prepare_only: false,
                })
                .unwrap();
            assert!(matches!(resp, AgentResponse::Runners(_)));
        }

        // Verify initial intent via regular Agent entrypoint: both enabled
        let status1 = core
            .handle_command(AgentCommand::RunnersStatus {
                local_runner_key: None,
            })
            .unwrap();
        let AgentResponse::Runners(report1) = status1 else {
            panic!("expected runners report");
        };
        let view_a1 = report1
            .records
            .iter()
            .find(|r| r.local_runner_key == "runner-a")
            .unwrap();
        let view_b1 = report1
            .records
            .iter()
            .find(|r| r.local_runner_key == "runner-b")
            .unwrap();
        assert!(view_a1.desired_enabled);
        assert!(view_b1.desired_enabled);

        // Set baseline user mode to Idle via regular Agent command entrypoint
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::Idle,
        })
        .unwrap();

        // 4. Initial multi-runner reconciliation: both listening and idle -> Full capacity
        let obs_both_listening = vec![
            PerRunnerObservation {
                local_runner_key: "runner-a".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-b".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];
        let rep1 = core.reconcile_runners(&obs_both_listening);
        assert_eq!(rep1.results.len(), 2);
        assert_eq!(rep1.results[0].desired, PerRunnerDesired::Full);
        assert_eq!(rep1.results[0].achieved, PerRunnerAchieved::Full);
        assert_eq!(rep1.results[1].desired, PerRunnerDesired::Full);
        assert_eq!(rep1.results[1].achieved, PerRunnerAchieved::Full);

        // 5. Disable runner-a via regular Agent command entrypoint
        let disable_resp = core
            .handle_command(AgentCommand::RunnersDisable {
                local_runner_key: "runner-a".to_owned(),
                when_idle: true,
                prepare_only: false,
            })
            .unwrap();
        let AgentResponse::Runners(disable_report) = disable_resp else {
            panic!("expected runners report on disable");
        };
        assert!(disable_report.applied);

        // 6. Verify Intent Independence: runner-a is Disabled, runner-b remains Enabled!
        let status2 = core
            .handle_command(AgentCommand::RunnersStatus {
                local_runner_key: None,
            })
            .unwrap();
        let AgentResponse::Runners(report2) = status2 else {
            panic!("expected runners report");
        };
        let view_a2 = report2
            .records
            .iter()
            .find(|r| r.local_runner_key == "runner-a")
            .unwrap();
        let view_b2 = report2
            .records
            .iter()
            .find(|r| r.local_runner_key == "runner-b")
            .unwrap();
        assert!(!view_a2.desired_enabled, "runner-a must be disabled");
        assert!(
            view_b2.desired_enabled,
            "runner-b intent must remain enabled and unaffected"
        );

        // 7. Verify Execution Independence:
        // Runner A is draining/withdrawing selector, while Runner B is actively executing a CI job!
        let obs_a_draining_b_busy = vec![
            PerRunnerObservation {
                local_runner_key: "runner-a".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-b".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Busy,
                worker_present: true,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];
        let rep2 = core.reconcile_runners(&obs_a_draining_b_busy);
        let res_a2 = rep2
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-a")
            .unwrap();
        let res_b2 = rep2
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-b")
            .unwrap();
        // Runner A plans selector withdrawal:
        assert_eq!(res_a2.desired, PerRunnerDesired::Drained);
        assert_eq!(res_a2.plan, PerRunnerPlan::WithdrawSelector);
        // Runner B remains desired Full; active worker execution continues (plan is Noop, never interrupted):
        assert_eq!(res_b2.desired, PerRunnerDesired::Full);
        assert_eq!(res_b2.plan, PerRunnerPlan::Noop);
        assert_eq!(res_b2.achieved, PerRunnerAchieved::Full);

        // 8. Runner A finishes withdrawal & stops; Runner B completes CI job & returns to Listening:
        let obs_a_stopped_b_completed = vec![
            PerRunnerObservation {
                local_runner_key: "runner-a".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Stopped,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(false),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-b".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];
        let rep3 = core.reconcile_runners(&obs_a_stopped_b_completed);
        let res_a3 = rep3
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-a")
            .unwrap();
        let res_b3 = rep3
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-b")
            .unwrap();
        assert_eq!(res_a3.desired, PerRunnerDesired::Drained);
        assert_eq!(res_a3.achieved, PerRunnerAchieved::Drained);
        assert_eq!(res_a3.plan, PerRunnerPlan::Noop);
        // Runner B is Full and completely unimpeded:
        assert_eq!(res_b3.desired, PerRunnerDesired::Full);
        assert_eq!(res_b3.achieved, PerRunnerAchieved::Full);
        assert_eq!(res_b3.plan, PerRunnerPlan::Noop);

        // 9. Simulate Agent Restart: construct fresh AgentCore from disk store
        drop(core);
        let store2 = MemoryConfigStore::default();
        let mut reloaded = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 16]),
            RecordingReconciler::default(),
            store2,
            build(),
            Box::new(FileRegistryStore::new(&registry_path)),
        )
        .unwrap();

        let status_reloaded = reloaded
            .handle_command(AgentCommand::RunnersStatus {
                local_runner_key: None,
            })
            .unwrap();
        let AgentResponse::Runners(report_reloaded) = status_reloaded else {
            panic!("expected runners report");
        };
        let view_a_rel = report_reloaded
            .records
            .iter()
            .find(|r| r.local_runner_key == "runner-a")
            .unwrap();
        let view_b_rel = report_reloaded
            .records
            .iter()
            .find(|r| r.local_runner_key == "runner-b")
            .unwrap();
        assert!(!view_a_rel.desired_enabled, "runner-a remains disabled");
        assert!(view_b_rel.desired_enabled, "runner-b remains enabled");

        // 10. Ineligible candidate is rejected fail-closed at regular Agent entrypoint
        let mut ineligible_candidate = make_candidate("runner-ineligible", "repo-b", 103, true);
        ineligible_candidate.capabilities.enrollment_eligible = false;
        reloaded.set_runner_discovery(DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            process_observation: crate::DiscoveryEnumerationStatus::Ok,
            candidates: vec![ineligible_candidate],
        });
        let ineligible_resp = reloaded
            .handle_command(AgentCommand::RunnersEnroll {
                local_runner_key: "runner-ineligible".to_owned(),
                prepare_only: false,
            })
            .unwrap();
        assert_eq!(
            ineligible_resp,
            AgentResponse::Rejected {
                reason_code: super::static_reason("runners-not-enrollment-eligible")
            }
        );

        // 11. ADR 0004 same-scope managed collision guard during multi-runner reconciliation
        let obs_collision = vec![
            PerRunnerObservation {
                local_runner_key: "runner-a".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Stopped,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(false),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-b".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: true, // collision detected!
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];
        let rep_coll = reloaded.reconcile_runners(&obs_collision);
        let res_coll = rep_coll
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-b")
            .unwrap();
        assert_eq!(res_coll.desired, PerRunnerDesired::Drained);
        assert_eq!(res_coll.plan, PerRunnerPlan::WithdrawSelector);
        assert_eq!(res_coll.achieved, PerRunnerAchieved::Transitional);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn agent_core_single_authority_reconciles_multi_runners_with_complete_precedence_matrix() {
        use crate::{
            DiscoveredLifecycle, DiscoveredRunner, DiscoveredRunnerIdentity,
            DiscoveredServiceBinding, DiscoveryCapabilities, DiscoveryDisposition, DiscoveryReport,
            OpaqueIdentityReference, PerRunnerAchieved, PerRunnerDesired, PerRunnerObservation,
            PerRunnerPlan, RegistrationScope, RunnerBackendKind,
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
        };

        let root = temporary_root();
        let identity = OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        )
        .unwrap();

        let mut core = AgentCore::new(
            QueueObserver::new(vec![healthy_observation(); 16]),
            RecordingReconciler::default(),
            MemoryConfigStore::default(),
            build(),
        )
        .unwrap();

        let svc_exe = root.join("svc").join("RunnerService.exe");
        core.set_runner_discovery(DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            process_observation: crate::DiscoveryEnumerationStatus::Ok,
            candidates: vec![
                DiscoveredRunner {
                    local_discovery_key: "runner-svc".to_owned(),
                    disposition: DiscoveryDisposition::ObservedOnly,
                    refusal: None,
                    backend: RunnerBackendKind::WindowsService,
                    identity: DiscoveredRunnerIdentity {
                        registration_scope: Some(RegistrationScope::Repository {
                            owner: "owner".to_owned(),
                            repository: "repo-svc".to_owned(),
                        }),
                        runner_id: Some(101),
                        expected_runner_name: Some("fixture-svc".to_owned()),
                        runner_home: root.join("svc"),
                        work_root: Some(root.join("svc").join("_work")),
                        execution_identity_ref: Some(identity.clone()),
                    },
                    service: Some(DiscoveredServiceBinding {
                        service_name: "actions.runner.svc".to_owned(),
                        display_name: Some("Service Runner".to_owned()),
                        image_path: Some(svc_exe),
                        state: DiscoveredLifecycle::Listening,
                    }),
                    session: None,
                    capabilities: DiscoveryCapabilities {
                        service_control_contract: true,
                        user_session_control_contract: false,
                        enrollment_eligible: true,
                    },
                    same_scope_collision: false,
                    observed_lifecycle: DiscoveredLifecycle::Listening,
                    process_evidence_complete: true,
                },
                DiscoveredRunner {
                    local_discovery_key: "runner-sess".to_owned(),
                    disposition: DiscoveryDisposition::ObservedOnly,
                    refusal: None,
                    backend: RunnerBackendKind::UserSession,
                    identity: DiscoveredRunnerIdentity {
                        registration_scope: Some(RegistrationScope::Repository {
                            owner: "owner".to_owned(),
                            repository: "repo-sess".to_owned(),
                        }),
                        runner_id: Some(102),
                        expected_runner_name: Some("fixture-sess".to_owned()),
                        runner_home: root.join("sess"),
                        work_root: Some(root.join("sess").join("_work")),
                        execution_identity_ref: Some(identity.clone()),
                    },
                    service: None,
                    session: None,
                    capabilities: DiscoveryCapabilities {
                        service_control_contract: false,
                        user_session_control_contract: true,
                        enrollment_eligible: true,
                    },
                    same_scope_collision: false,
                    observed_lifecycle: DiscoveredLifecycle::Listening,
                    process_evidence_complete: true,
                },
            ],
        });

        // 1. Enroll both runners.
        for key in ["runner-svc", "runner-sess"] {
            core.handle_command(AgentCommand::RunnersEnroll {
                local_runner_key: key.to_owned(),
                prepare_only: false,
            })
            .unwrap();
        }

        // Set baseline user mode to Idle.
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::Idle,
        })
        .unwrap();

        // 2. Observations: both listening, selector present. Both should achieve Full.
        let obs_both_full = vec![
            PerRunnerObservation {
                local_runner_key: "runner-svc".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-sess".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];

        let rep1 = core.reconcile_runners(&obs_both_full);
        assert_eq!(rep1.results.len(), 2);
        assert_eq!(rep1.results[0].desired, PerRunnerDesired::Full);
        assert_eq!(rep1.results[0].achieved, PerRunnerAchieved::Full);
        assert_eq!(rep1.results[1].desired, PerRunnerDesired::Full);
        assert_eq!(rep1.results[1].achieved, PerRunnerAchieved::Full);

        // 3. Disable runner-svc while runner-sess remains enabled.
        // Proves A/B independence: runner-sess remains desired Full and achieved Full.
        core.handle_command(AgentCommand::RunnersDisable {
            local_runner_key: "runner-svc".to_owned(),
            when_idle: true,
            prepare_only: false,
        })
        .unwrap();

        let rep2 = core.reconcile_runners(&obs_both_full);
        let svc2 = rep2
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-svc")
            .unwrap();
        let sess2 = rep2
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-sess")
            .unwrap();
        assert_eq!(svc2.desired, PerRunnerDesired::Drained);
        assert_eq!(svc2.plan, PerRunnerPlan::WithdrawSelector);
        assert_eq!(sess2.desired, PerRunnerDesired::Full);
        assert_eq!(sess2.achieved, PerRunnerAchieved::Full);
        assert_eq!(sess2.plan, PerRunnerPlan::Noop);

        // 4. Precedence: Force-CI mode set on AgentCore.
        // Explicit disable on runner-svc OUTRANKS Force-CI: runner-svc stays Drained!
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::ForceCi,
        })
        .unwrap();

        let rep3 = core.reconcile_runners(&obs_both_full);
        let svc3 = rep3
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-svc")
            .unwrap();
        let sess3 = rep3
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-sess")
            .unwrap();
        assert_eq!(svc3.desired, PerRunnerDesired::Drained);
        assert_eq!(sess3.desired, PerRunnerDesired::Full);

        // 5. Precedence: Zen override enabled on AgentCore.
        // Zen outranks Force-CI: all runners drain/offline, but registry desired_enabled is never mutated.
        core.handle_command(AgentCommand::SetZen {
            zen: ZenOverride::Enabled,
        })
        .unwrap();

        let rep4 = core.reconcile_runners(&obs_both_full);
        let svc4 = rep4
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-svc")
            .unwrap();
        let sess4 = rep4
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-sess")
            .unwrap();
        // Explicitly disabled runner desires Drained; enabled runner under Zen desires Offline:
        assert_eq!(svc4.desired, PerRunnerDesired::Drained);
        assert_eq!(svc4.plan, PerRunnerPlan::WithdrawSelector);
        assert_eq!(sess4.desired, PerRunnerDesired::Offline);
        assert_eq!(sess4.plan, PerRunnerPlan::WithdrawSelector);
        // Desired enabled in registry unchanged by Zen:
        assert!(
            !core
                .runner_registry()
                .get("runner-svc")
                .unwrap()
                .desired_enabled
        );
        assert!(
            core.runner_registry()
                .get("runner-sess")
                .unwrap()
                .desired_enabled
        );

        // 6. Worker busy preservation:
        // When runner-svc is busy with active worker, withdrawal plan must be HoldBusy, never killing worker.
        let obs_busy = vec![
            PerRunnerObservation {
                local_runner_key: "runner-svc".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Busy,
                worker_present: true,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(false),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-sess".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Stopped,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(false),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];
        let rep5 = core.reconcile_runners(&obs_busy);
        let svc5 = rep5
            .results
            .iter()
            .find(|r| r.local_runner_key == "runner-svc")
            .unwrap();
        assert_eq!(svc5.plan, PerRunnerPlan::HoldBusy);
        assert_eq!(svc5.achieved, PerRunnerAchieved::Transitional);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn agent_core_handles_registry_store_corruption_fail_closed() {
        use super::AgentCoreError;
        use crate::FileRegistryStore;

        let root = temporary_root();
        let registry_path = root.join("corrupt-runners-registry.json");
        fs::write(
            &registry_path,
            b"{\"schema_version\": 9999, \"invalid_syntax\": true}",
        )
        .unwrap();

        let store = MemoryConfigStore::default();
        let result = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation()]),
            RecordingReconciler::default(),
            store,
            build(),
            Box::new(FileRegistryStore::new(&registry_path)),
        );

        assert!(matches!(result, Err(AgentCoreError::Registry(_))));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn agent_cycle_multi_runner_disable_a_leaves_b_zero_control_actions() {
        use crate::{
            DiscoveredLifecycle, DiscoveredRunner, DiscoveredRunnerIdentity,
            DiscoveredServiceBinding, DiscoveryCapabilities, DiscoveryDisposition, DiscoveryReport,
            LiveScmExecutionGate, MockScmBackend, MockServiceRecord, OpaqueIdentityReference,
            PerRunnerObservation, PrivilegedScmHelper, RegistrationScope, RunnerBackendKind,
            ScmApiError, ServiceObservation, ServiceStartMode, SyntheticScmTestGrant,
            WindowsScmBackend, WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
        };

        let root = temporary_root();
        let home_a = root.join("runner-a");
        let home_b = root.join("runner-b");
        fs::create_dir_all(&home_a).unwrap();
        fs::create_dir_all(&home_b).unwrap();

        let identity = OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "1111111111111111111111111111111111111111111111111111111111111111",
        )
        .unwrap();

        let mut core = AgentCore::new(
            QueueObserver::new(vec![healthy_observation(); 16]),
            RecordingReconciler::default(),
            MemoryConfigStore::default(),
            build(),
        )
        .unwrap();

        // 1. Discover Runner A and Runner B as Windows services
        core.set_runner_discovery(DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            process_observation: crate::DiscoveryEnumerationStatus::Ok,
            candidates: vec![
                DiscoveredRunner {
                    local_discovery_key: "runner-a".to_owned(),
                    disposition: DiscoveryDisposition::ObservedOnly,
                    refusal: None,
                    backend: RunnerBackendKind::WindowsService,
                    identity: DiscoveredRunnerIdentity {
                        registration_scope: Some(RegistrationScope::Repository {
                            owner: "fixture-org".to_owned(),
                            repository: "repo-a".to_owned(),
                        }),
                        runner_id: Some(101),
                        expected_runner_name: Some("runner-a".to_owned()),
                        runner_home: home_a.clone(),
                        work_root: Some(home_a.join("_work")),
                        execution_identity_ref: Some(identity.clone()),
                    },
                    service: Some(DiscoveredServiceBinding {
                        service_name: "actions.runner.a".to_owned(),
                        display_name: Some("Runner A Service".to_owned()),
                        image_path: Some(home_a.join("bin").join("RunnerService.exe")),
                        state: DiscoveredLifecycle::Listening,
                    }),
                    session: None,
                    capabilities: DiscoveryCapabilities {
                        service_control_contract: true,
                        user_session_control_contract: false,
                        enrollment_eligible: true,
                    },
                    same_scope_collision: false,
                    observed_lifecycle: DiscoveredLifecycle::Listening,
                    process_evidence_complete: true,
                },
                DiscoveredRunner {
                    local_discovery_key: "runner-b".to_owned(),
                    disposition: DiscoveryDisposition::ObservedOnly,
                    refusal: None,
                    backend: RunnerBackendKind::WindowsService,
                    identity: DiscoveredRunnerIdentity {
                        registration_scope: Some(RegistrationScope::Repository {
                            owner: "fixture-org".to_owned(),
                            repository: "repo-b".to_owned(),
                        }),
                        runner_id: Some(102),
                        expected_runner_name: Some("runner-b".to_owned()),
                        runner_home: home_b.clone(),
                        work_root: Some(home_b.join("_work")),
                        execution_identity_ref: Some(identity.clone()),
                    },
                    service: Some(DiscoveredServiceBinding {
                        service_name: "actions.runner.b".to_owned(),
                        display_name: Some("Runner B Service".to_owned()),
                        image_path: Some(home_b.join("bin").join("RunnerService.exe")),
                        state: DiscoveredLifecycle::Listening,
                    }),
                    session: None,
                    capabilities: DiscoveryCapabilities {
                        service_control_contract: true,
                        user_session_control_contract: false,
                        enrollment_eligible: true,
                    },
                    same_scope_collision: false,
                    observed_lifecycle: DiscoveredLifecycle::Listening,
                    process_evidence_complete: true,
                },
            ],
        });

        // 2. Enroll both runners via regular Agent command entrypoint
        for key in ["runner-a", "runner-b"] {
            core.handle_command(AgentCommand::RunnersEnroll {
                local_runner_key: key.to_owned(),
                prepare_only: false,
            })
            .unwrap();
        }

        // Set baseline user mode to Idle via regular Agent command entrypoint
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::Idle,
        })
        .unwrap();

        // 3. Set up mock SCM backend with initial state for both runners
        let image_token_a = crate::runner_service_image_token(&home_a);
        let image_token_b = crate::runner_service_image_token(&home_b);

        let mock_scm = MockScmBackend::new();
        mock_scm.insert(MockServiceRecord {
            observation: ServiceObservation {
                service_name: "actions.runner.a".to_owned(),
                state: DiscoveredLifecycle::Listening,
                start_mode: ServiceStartMode::Manual,
                image_path_matches: true,
                ownership_verified: true,
            },
            worker_busy: false,
            image_token: image_token_a.clone(),
            execution_identity_token: identity.key.clone(),
        });
        mock_scm.insert(MockServiceRecord {
            observation: ServiceObservation {
                service_name: "actions.runner.b".to_owned(),
                state: DiscoveredLifecycle::Listening,
                start_mode: ServiceStartMode::Manual,
                image_path_matches: true,
                ownership_verified: true,
            },
            worker_busy: true, // Runner B is actively executing a CI job
            image_token: image_token_b.clone(),
            execution_identity_token: identity.key.clone(),
        });

        // Synthetic gate authorized for actions.runner.a Stop
        let gate_a = LiveScmExecutionGate::from_synthetic_test_grant(&SyntheticScmTestGrant::new(
            "actions.runner.a",
            &image_token_a,
            false,
            true,
            false,
        ))
        .unwrap();
        let helper_a = PrivilegedScmHelper::new(mock_scm.clone(), gate_a);

        // 4. Initial cycle: both runners are enabled.
        // Runner A: Listening, Runner B: Listening & Busy with job
        let obs_cycle1 = vec![
            PerRunnerObservation {
                local_runner_key: "runner-a".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-b".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: true,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];

        // Before any disable, dispatch produces ZERO actions (both enabled and running)
        let reports1 = core.reconcile_and_dispatch_runners(&obs_cycle1, &helper_a, "tx-cycle-1");
        assert!(reports1.is_empty());
        assert_eq!(mock_scm.stop_calls(), 0);
        assert_eq!(mock_scm.service_stop_calls("actions.runner.a"), 0);
        assert_eq!(mock_scm.service_stop_calls("actions.runner.b"), 0);
        assert!(mock_scm.service_actions("actions.runner.a").is_empty());
        assert!(mock_scm.service_actions("actions.runner.b").is_empty());

        // 5. Disable Runner A via regular AgentCommand entrypoint
        let disable_resp = core
            .handle_command(AgentCommand::RunnersDisable {
                local_runner_key: "runner-a".to_owned(),
                when_idle: true,
                prepare_only: false,
            })
            .unwrap();
        assert!(matches!(disable_resp, AgentResponse::Runners(_)));

        // Verify Runner A is disabled, Runner B remains enabled
        assert!(
            !core
                .runner_registry()
                .get("runner-a")
                .unwrap()
                .desired_enabled
        );
        assert!(
            core.runner_registry()
                .get("runner-b")
                .unwrap()
                .desired_enabled
        );

        // 6. Regular Agent cycle with Runner A disabled.
        // Phase 1: Selector still present (withdrawing) -> MUST NOT stop A!
        let obs_selector_present = vec![
            PerRunnerObservation {
                local_runner_key: "runner-a".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-b".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: true,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];
        let rep_sel =
            core.reconcile_and_dispatch_runners(&obs_selector_present, &helper_a, "tx-sel");
        assert!(
            rep_sel.is_empty(),
            "MUST NOT stop A while selector is still present"
        );
        assert_eq!(mock_scm.service_stop_calls("actions.runner.a"), 0);

        // Phase 2: Withdrawal status is unknown -> MUST NOT stop A!
        let obs_selector_unknown = vec![
            PerRunnerObservation {
                local_runner_key: "runner-a".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: None,
                selector_observation_unknown: true,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-b".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: true,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];
        let rep_unk =
            core.reconcile_and_dispatch_runners(&obs_selector_unknown, &helper_a, "tx-unk");
        assert!(
            rep_unk.is_empty(),
            "MUST NOT stop A while selector status is unknown"
        );
        assert_eq!(mock_scm.service_stop_calls("actions.runner.a"), 0);

        // Phase 3: Selector confirmed absent, but Worker is still busy executing a job -> MUST NOT stop A!
        let obs_worker_busy = vec![
            PerRunnerObservation {
                local_runner_key: "runner-a".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Busy,
                worker_present: true,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(false),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-b".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: true,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];
        let rep_busy = core.reconcile_and_dispatch_runners(&obs_worker_busy, &helper_a, "tx-busy");
        assert!(rep_busy.is_empty(), "MUST NOT stop A while Worker is busy");
        assert_eq!(mock_scm.service_stop_calls("actions.runner.a"), 0);

        // Phase 4: Independent readback confirms selector absent AND Worker idle AND plan allows stop
        let obs_drained = vec![
            PerRunnerObservation {
                local_runner_key: "runner-a".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(false),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "runner-b".to_owned(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Listening,
                worker_present: true,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ];
        let rep_drain = core.reconcile_and_dispatch_runners(&obs_drained, &helper_a, "tx-drain");
        assert_eq!(rep_drain.len(), 1);
        assert_eq!(rep_drain[0].service_name, "actions.runner.a");
        assert!(rep_drain[0].applied);
        assert_eq!(rep_drain[0].achieved_state, DiscoveredLifecycle::Stopped);

        // Runner A service was stopped exactly once (in Phase 4)
        assert_eq!(mock_scm.service_stop_calls("actions.runner.a"), 1);
        assert_eq!(
            mock_scm.service_actions("actions.runner.a"),
            vec!["stop".to_string()]
        );

        // CRUCIAL ISOLATION PROOF: Runner B received ZERO control actions across all phases
        assert_eq!(mock_scm.service_stop_calls("actions.runner.b"), 0);
        assert_eq!(mock_scm.service_start_calls("actions.runner.b"), 0);
        assert!(mock_scm.service_actions("actions.runner.b").is_empty());

        // 7. Defense-in-depth: Live Windows SCM backend unconditionally refuses mutation (GateClosed)
        let inert_helper = PrivilegedScmHelper::new(
            WindowsScmBackend::mutation_inert(),
            LiveScmExecutionGate::CLOSED,
        );
        let reports_inert =
            core.reconcile_and_dispatch_runners(&obs_drained, &inert_helper, "tx-inert");
        assert_eq!(reports_inert.len(), 1);
        assert!(!reports_inert[0].applied);
        assert_eq!(
            reports_inert[0].refusal_reason.as_deref(),
            Some(ScmApiError::GateClosed.as_str())
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn regression_c2_authoritative_backend_exact_scm_readback_and_fail_closed() {
        let mock_scm = crate::MockScmBackend::new();
        mock_scm.insert(crate::MockServiceRecord {
            observation: crate::ServiceObservation {
                service_name: "actions.runner.live-1".to_string(),
                state: DiscoveredLifecycle::Listening,
                start_mode: crate::ServiceStartMode::Manual,
                image_path_matches: true,
                ownership_verified: true,
            },
            worker_busy: false,
            image_token: "tok-1".to_string(),
            execution_identity_token: "ident-1".to_string(),
        });

        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let backend = AuthoritativeMultiRunnerLifecycleBackend::new(helper);

        // 1. Exact observation readback
        let obs = backend.observe_runners(&[
            "actions.runner.live-1".to_string(),
            "actions.runner.unknown".to_string(),
        ]);
        assert_eq!(obs.len(), 2);
        assert_eq!(obs[0].local_runner_key, "actions.runner.live-1");
        assert_eq!(obs[0].lifecycle, DiscoveredLifecycle::Listening);
        assert!(obs[0].ownership_verified);
        assert!(!obs[0].worker_present);

        assert_eq!(obs[1].local_runner_key, "actions.runner.unknown");
        assert_eq!(obs[1].lifecycle, DiscoveredLifecycle::Unknown);
        assert!(!obs[1].ownership_verified);

        // 2. Fail-closed selector actions without live admission authorization
        let scope = crate::RegistrationScope::Repository {
            owner: "org".to_string(),
            repository: "repo".to_string(),
        };
        assert!(backend.withdraw_selector(&scope, 101).is_err());
        assert!(backend.advertise_selector(&scope, 101).is_err());
    }

    #[test]
    fn regression_c2_reconcile_dispatches_advertise_selector() {
        let root = std::env::temp_dir().join(format!("test-adv-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let mock_scm = crate::MockScmBackend::new();
        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let sandbox_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper));

        let store = MemoryConfigStore::new(AgentConfig::default());
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 10]),
            RecordingReconciler::default(),
            store,
            BuildProvenance {
                version: "0.1.0".to_string(),
                commit: "test".to_string(),
                channel: "dev".to_string(),
                target: "win".to_string(),
            },
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();
        core.set_multi_runner_backend(sandbox_backend.clone());

        let identity = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        )
        .unwrap();

        // Enroll a runner
        let discovery = DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            process_observation: crate::DiscoveryEnumerationStatus::Ok,
            candidates: vec![crate::DiscoveredRunner {
                local_discovery_key: "runner-adv".to_string(),
                disposition: crate::DiscoveryDisposition::ObservedOnly,
                refusal: None,
                backend: crate::RunnerBackendKind::WindowsService,
                identity: crate::DiscoveredRunnerIdentity {
                    registration_scope: Some(crate::RegistrationScope::Repository {
                        owner: "org-a".to_string(),
                        repository: "repo-a".to_string(),
                    }),
                    runner_id: Some(555),
                    expected_runner_name: Some("runner-adv".to_string()),
                    runner_home: root.join("home"),
                    work_root: Some(root.join("work")),
                    execution_identity_ref: Some(identity.clone()),
                },
                service: Some(crate::DiscoveredServiceBinding {
                    service_name: "actions.runner.adv".to_string(),
                    display_name: None,
                    image_path: None,
                    state: DiscoveredLifecycle::Listening,
                }),
                session: None,
                capabilities: crate::DiscoveryCapabilities {
                    service_control_contract: true,
                    user_session_control_contract: false,
                    enrollment_eligible: true,
                },
                same_scope_collision: false,
                observed_lifecycle: DiscoveredLifecycle::Listening,
                process_evidence_complete: true,
            }],
        };
        core.set_runner_discovery(discovery);
        core.handle_command(AgentCommand::RunnersEnroll {
            local_runner_key: "runner-adv".to_string(),
            prepare_only: false,
        })
        .unwrap();

        // Runner is enabled, mode is ForceCi -> Reconcile will plan AdvertiseSelector
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::ForceCi,
        })
        .unwrap();

        sandbox_backend.set_observations(vec![PerRunnerObservation {
            local_runner_key: "runner-adv".to_string(),
            ownership_verified: true,
            lifecycle: DiscoveredLifecycle::Listening,
            worker_present: false,
            remote_busy: None,
            process_evidence_complete: true,
            selector_present: Some(false), // Needs to be advertised!
            selector_observation_unknown: false,
            legacy_generic_label_routing: false,
            same_scope_managed_collision: false,
            scm_state: None,
            listener_state: None,
            reason_code: None,
        }]);

        let _ = core.observe_decide_reconcile().unwrap();

        let adv = sandbox_backend.advertised_selectors();
        assert_eq!(
            adv.len(),
            1,
            "AdvertiseSelector must be dispatched to backend"
        );
        assert_eq!(adv[0].1, 555);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn regression_c3_reconcile_dispatches_user_session_action() {
        let root = std::env::temp_dir().join(format!("test-session-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let mock_scm = crate::MockScmBackend::new();
        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let sandbox_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper));

        let store = MemoryConfigStore::new(AgentConfig::default());
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 10]),
            RecordingReconciler::default(),
            store,
            BuildProvenance {
                version: "0.1.0".to_string(),
                commit: "test".to_string(),
                channel: "dev".to_string(),
                target: "win".to_string(),
            },
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();
        core.set_multi_runner_backend(sandbox_backend.clone());

        let identity = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        )
        .unwrap();

        // Enroll a UserSession runner
        let discovery = DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            process_observation: crate::DiscoveryEnumerationStatus::Ok,
            candidates: vec![crate::DiscoveredRunner {
                local_discovery_key: "runner-sess".to_string(),
                disposition: crate::DiscoveryDisposition::ObservedOnly,
                refusal: None,
                backend: crate::RunnerBackendKind::UserSession,
                identity: crate::DiscoveredRunnerIdentity {
                    registration_scope: Some(crate::RegistrationScope::Repository {
                        owner: "org-sess".to_string(),
                        repository: "repo-sess".to_string(),
                    }),
                    runner_id: Some(777),
                    expected_runner_name: Some("runner-sess".to_string()),
                    runner_home: root.join("home"),
                    work_root: Some(root.join("work")),
                    execution_identity_ref: Some(identity.clone()),
                },
                service: None,
                session: Some(crate::DiscoveredSessionBinding {
                    current_user_owned: true,
                    listener_present: true,
                    worker_present: false,
                }),
                capabilities: crate::DiscoveryCapabilities {
                    service_control_contract: false,
                    user_session_control_contract: true,
                    enrollment_eligible: true,
                },
                same_scope_collision: false,
                observed_lifecycle: DiscoveredLifecycle::Listening,
                process_evidence_complete: true,
            }],
        };
        core.set_runner_discovery(discovery);
        core.handle_command(AgentCommand::RunnersEnroll {
            local_runner_key: "runner-sess".to_string(),
            prepare_only: false,
        })
        .unwrap();

        // Disable runner -> should dispatch RequestGracefulStop
        core.handle_command(AgentCommand::RunnersDisable {
            local_runner_key: "runner-sess".to_string(),
            when_idle: true,
            prepare_only: false,
        })
        .unwrap();

        sandbox_backend.set_observations(vec![PerRunnerObservation {
            local_runner_key: "runner-sess".to_string(),
            ownership_verified: true,
            lifecycle: DiscoveredLifecycle::Listening,
            worker_present: false,
            remote_busy: None,
            process_evidence_complete: true,
            selector_present: Some(false),
            selector_observation_unknown: false,
            legacy_generic_label_routing: false,
            same_scope_managed_collision: false,
            scm_state: None,
            listener_state: None,
            reason_code: None,
        }]);

        let _ = core.observe_decide_reconcile().unwrap();

        let actions = sandbox_backend.dispatched_session_actions();
        assert_eq!(
            actions.len(),
            1,
            "Graceful stop must be dispatched for user session runner"
        );
        assert_eq!(actions[0].0, "runner-sess");
        assert_eq!(
            actions[0].1,
            crate::runner_session_backend::PreparedSessionAction::RequestGracefulStop
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    #[cfg(windows)]
    fn regression_c3_v01_binding_migration_is_idempotent_and_persisted() {
        let root = std::env::temp_dir().join(format!("test-mig-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let reg_path = root.join("reg.json");

        let store = MemoryConfigStore::new(AgentConfig::default());
        let mut core = AgentCore::with_registry_store(
            crate::agent_runtime::RuntimeObserver::new(None, Vec::new()),
            crate::agent_runtime::RuntimeReconciler::Unconfigured(
                crate::agent_runtime::NoRunnerControl::new(),
            ),
            store,
            BuildProvenance {
                version: "0.1.0".to_string(),
                commit: "test".to_string(),
                channel: "dev".to_string(),
                target: "win".to_string(),
            },
            Box::new(crate::FileRegistryStore::new(reg_path.clone())),
        )
        .unwrap();

        let scope = crate::RegistrationScope::Repository {
            owner: "owner-mig".to_string(),
            repository: "repo-mig".to_string(),
        };
        let binding = crate::InstalledRuntimeBinding::new(
            crate::AdmissionBinding::new(
                scope.clone(),
                888,
                "legacy-runner",
                crate::CredentialReference::new("windows-credential-manager", "fixture-ref")
                    .unwrap(),
                Some(crate::ReservedLabelOwnership::for_runner(scope, 888)),
            )
            .unwrap(),
            crate::ExactLocalRunnerBinding::new(
                root.join("runner_home"),
                root.join("work"),
                crate::OpaqueIdentityReference::new(
                    crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
                    "0000000000000000000000000000000000000000000000000000000000000000",
                )
                .unwrap(),
            )
            .unwrap(),
            Vec::new(),
        )
        .unwrap();

        // First migration succeeds and creates record
        let migrated_key = core
            .migrate_v01_binding_if_needed(&binding, None)
            .unwrap()
            .unwrap();
        assert_eq!(core.runner_registry().records.len(), 1);
        let record = core.runner_registry().get(&migrated_key).unwrap();
        assert_eq!(record.runner_id, 888);

        // Second migration is idempotent (no-op)
        let second_migrated = core
            .migrate_v01_binding_if_needed(&binding, None)
            .unwrap()
            .unwrap();
        assert_eq!(migrated_key, second_migrated);
        assert_eq!(core.runner_registry().records.len(), 1);

        // Reload from disk store to prove durability
        let loaded = crate::FileRegistryStore::new(reg_path)
            .load()
            .unwrap()
            .unwrap();
        assert_eq!(loaded.records.len(), 1);
        assert_eq!(
            loaded.legacy_v01_binding_key.as_deref(),
            Some(migrated_key.as_str())
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn regression_c2_authoritative_backend_with_admission_coordinator_loop() {
        let mock_scm = crate::MockScmBackend::new();
        mock_scm.insert(crate::MockServiceRecord {
            observation: crate::ServiceObservation {
                service_name: "actions.runner.live-c2".to_string(),
                state: DiscoveredLifecycle::Listening,
                start_mode: crate::ServiceStartMode::Manual,
                image_path_matches: true,
                ownership_verified: true,
            },
            worker_busy: false,
            image_token: "tok-c2".to_string(),
            execution_identity_token: "ident-c2".to_string(),
        });

        let scope = crate::RegistrationScope::Repository {
            owner: "c2-owner".to_string(),
            repository: "c2-repo".to_string(),
        };

        let admission_coord =
            Arc::new(InProcessAdmissionCoordinator::new().with_selector(scope.clone(), 555, true));
        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let backend = AuthoritativeMultiRunnerLifecycleBackend::new(helper)
            .with_admission_coordinator(admission_coord.clone());

        backend.register_runner_target("runner-c2", scope.clone(), 555);

        // 1. Live observation with attached coordinator
        let obs = backend.observe_runners(&["runner-c2".to_string()]);
        assert_eq!(obs.len(), 1);
        assert_eq!(obs[0].selector_present, Some(true));
        assert!(!obs[0].selector_observation_unknown);

        // 2. Withdrawal through coordinator
        assert!(backend.withdraw_selector(&scope, 555).unwrap().0);
        let obs_after_withdraw = backend.observe_runners(&["runner-c2".to_string()]);
        assert_eq!(obs_after_withdraw[0].selector_present, Some(false));
        assert!(!obs_after_withdraw[0].selector_observation_unknown);

        // 3. Readvertise through coordinator
        assert!(backend.advertise_selector(&scope, 555).unwrap());
        let obs_after_adv = backend.observe_runners(&["runner-c2".to_string()]);
        assert_eq!(obs_after_adv[0].selector_present, Some(true));
    }

    #[test]
    fn regression_c3_authoritative_backend_session_coordinator_dispatch() {
        let root = std::env::temp_dir().join(format!("test-c3-sess-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let runner_home = root.join("runner_sess");
        fs::create_dir_all(&runner_home).unwrap();
        let run_cmd = runner_home.join("run.cmd");
        fs::write(&run_cmd, b"@echo off\r\n").unwrap();
        let work_root = root.join("work_sess");
        fs::create_dir_all(&work_root).unwrap();

        let identity = OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "2222222222222222222222222222222222222222222222222222222222222222",
        )
        .unwrap();

        let mut record = RunnerRecord {
            local_runner_key: "runner-sess-test".to_string(),
            registration_scope: crate::RegistrationScope::Repository {
                owner: "owner".to_string(),
                repository: "repo".to_string(),
            },
            runner_id: 777,
            expected_runner_name: "sess-runner".to_string(),
            runner_home: runner_home.clone(),
            work_root: work_root.clone(),
            execution_identity_ref: identity,
            backend: RegistryBackendBinding::UserSession,
            desired_enabled: true,
            enrollment_state: crate::EnrollmentState::Enrolled,
            credential_ref: None,
            managed_admission: false,
        };

        let helper =
            PrivilegedScmHelper::new(crate::MockScmBackend::new(), LiveScmExecutionGate::CLOSED);
        let backend_inert = AuthoritativeMultiRunnerLifecycleBackend::new(helper);

        // Default unconfigured session coordinator is sealed closed (inert) in production
        assert_eq!(
            backend_inert.dispatch_session(
                &record,
                crate::runner_session_backend::PreparedSessionAction::LaunchOwnedListener
            ),
            Err("session.transport-closed-production-inert".to_string())
        );

        let transport = Arc::new(SimulatedUserSessionProcessTransport::new());
        let backend = AuthoritativeMultiRunnerLifecycleBackend::new(PrivilegedScmHelper::new(
            crate::MockScmBackend::new(),
            LiveScmExecutionGate::CLOSED,
        ))
        .with_session_coordinator(Arc::new(StandardSessionCoordinator::new(transport.clone())));

        // Valid session dispatch for graceful stop and launch
        assert!(backend
            .dispatch_session(
                &record,
                crate::runner_session_backend::PreparedSessionAction::RequestGracefulStop
            )
            .unwrap());
        assert!(backend
            .dispatch_session(
                &record,
                crate::runner_session_backend::PreparedSessionAction::LaunchOwnedListener
            )
            .unwrap());
        assert_eq!(
            *transport.launched.lock().unwrap(),
            vec!["runner-sess-test".to_string()]
        );

        // Fail-closed when run.cmd is missing
        fs::remove_file(&run_cmd).unwrap();
        let err = backend.dispatch_session(
            &record,
            crate::runner_session_backend::PreparedSessionAction::LaunchOwnedListener,
        );
        assert_eq!(err, Err("session.entrypoint-missing".to_string()));

        // Fail-closed when runner_home is missing
        fs::remove_dir_all(&runner_home).unwrap();
        let err = backend.dispatch_session(
            &record,
            crate::runner_session_backend::PreparedSessionAction::LaunchOwnedListener,
        );
        assert_eq!(err, Err("session.runner-home-missing".to_string()));

        // Fail-closed when not user session backend
        record.backend = RegistryBackendBinding::WindowsService {
            service_name: "svc".to_string(),
        };
        let err = backend.dispatch_session(
            &record,
            crate::runner_session_backend::PreparedSessionAction::LaunchOwnedListener,
        );
        assert_eq!(err, Err("session.not-user-session-backend".to_string()));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn regression_c4_batch_enable_all_and_disable_all_ux() {
        let root = std::env::temp_dir().join(format!("test-c4-ux-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let store = MemoryConfigStore::new(AgentConfig::default());
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 10]),
            RecordingReconciler::default(),
            store,
            BuildProvenance {
                version: "0.1.0".to_string(),
                commit: "test".to_string(),
                channel: "dev".to_string(),
                target: "win".to_string(),
            },
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();

        let identity = OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "3333333333333333333333333333333333333333333333333333333333333333",
        )
        .unwrap();

        let home_1 = root.join("runner_1");
        let home_2 = root.join("runner_2");
        fs::create_dir_all(&home_1).unwrap();
        fs::create_dir_all(&home_2).unwrap();

        let discovery = DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            process_observation: crate::DiscoveryEnumerationStatus::Ok,
            candidates: vec![
                DiscoveredRunner {
                    local_discovery_key: "r1".to_string(),
                    disposition: DiscoveryDisposition::ObservedOnly,
                    refusal: None,
                    backend: RunnerBackendKind::WindowsService,
                    identity: DiscoveredRunnerIdentity {
                        registration_scope: Some(crate::RegistrationScope::Repository {
                            owner: "o".to_string(),
                            repository: "r1".to_string(),
                        }),
                        runner_id: Some(1),
                        expected_runner_name: Some("r1".to_string()),
                        runner_home: home_1.clone(),
                        work_root: Some(home_1.join("_work")),
                        execution_identity_ref: Some(identity.clone()),
                    },
                    service: Some(DiscoveredServiceBinding {
                        service_name: "actions.runner.r1".to_string(),
                        display_name: None,
                        image_path: None,
                        state: DiscoveredLifecycle::Listening,
                    }),
                    session: None,
                    capabilities: crate::DiscoveryCapabilities {
                        service_control_contract: true,
                        user_session_control_contract: false,
                        enrollment_eligible: true,
                    },
                    same_scope_collision: false,
                    observed_lifecycle: DiscoveredLifecycle::Listening,
                    process_evidence_complete: true,
                },
                DiscoveredRunner {
                    local_discovery_key: "r2".to_string(),
                    disposition: DiscoveryDisposition::ObservedOnly,
                    refusal: None,
                    backend: RunnerBackendKind::WindowsService,
                    identity: DiscoveredRunnerIdentity {
                        registration_scope: Some(crate::RegistrationScope::Repository {
                            owner: "o".to_string(),
                            repository: "r2".to_string(),
                        }),
                        runner_id: Some(2),
                        expected_runner_name: Some("r2".to_string()),
                        runner_home: home_2.clone(),
                        work_root: Some(home_2.join("_work")),
                        execution_identity_ref: Some(identity),
                    },
                    service: Some(DiscoveredServiceBinding {
                        service_name: "actions.runner.r2".to_string(),
                        display_name: None,
                        image_path: None,
                        state: DiscoveredLifecycle::Listening,
                    }),
                    session: None,
                    capabilities: crate::DiscoveryCapabilities {
                        service_control_contract: true,
                        user_session_control_contract: false,
                        enrollment_eligible: true,
                    },
                    same_scope_collision: false,
                    observed_lifecycle: DiscoveredLifecycle::Listening,
                    process_evidence_complete: true,
                },
            ],
        };
        core.set_runner_discovery(discovery);

        // Enroll r1 and r2
        core.handle_command(AgentCommand::RunnersEnroll {
            local_runner_key: "r1".to_string(),
            prepare_only: false,
        })
        .unwrap();
        core.handle_command(AgentCommand::RunnersEnroll {
            local_runner_key: "r2".to_string(),
            prepare_only: false,
        })
        .unwrap();

        // 1. Batch disable-all
        let AgentResponse::Runners(disable_report) = core
            .handle_command(AgentCommand::RunnersDisableAll {
                when_idle: true,
                prepare_only: false,
            })
            .unwrap()
        else {
            panic!("expected runners response");
        };
        assert!(disable_report.applied);
        assert_eq!(disable_report.records.len(), 2);
        assert!(!disable_report.records[0].desired_enabled);
        assert!(!disable_report.records[1].desired_enabled);
        assert_eq!(disable_report.records[0].item_applied, Some(true));
        assert_eq!(disable_report.records[1].item_applied, Some(true));

        // 2. Batch enable-all
        let AgentResponse::Runners(enable_report) = core
            .handle_command(AgentCommand::RunnersEnableAll {
                prepare_only: false,
            })
            .unwrap()
        else {
            panic!("expected runners response");
        };
        assert!(enable_report.applied);
        assert!(enable_report.records[0].desired_enabled);
        assert!(enable_report.records[1].desired_enabled);
        assert_eq!(enable_report.records[0].item_applied, Some(true));
        assert_eq!(enable_report.records[1].item_applied, Some(true));

        // 3. Status reflects attached observation
        let helper =
            PrivilegedScmHelper::new(crate::MockScmBackend::new(), LiveScmExecutionGate::CLOSED);
        let sandbox_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper));
        sandbox_backend.set_observations(vec![
            PerRunnerObservation {
                local_runner_key: "r1".to_string(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Busy,
                worker_present: true,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(true),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
            PerRunnerObservation {
                local_runner_key: "r2".to_string(),
                ownership_verified: true,
                lifecycle: DiscoveredLifecycle::Stopped,
                worker_present: false,
                remote_busy: None,
                process_evidence_complete: true,
                selector_present: Some(false),
                selector_observation_unknown: false,
                legacy_generic_label_routing: false,
                same_scope_managed_collision: false,
                scm_state: None,
                listener_state: None,
                reason_code: None,
            },
        ]);
        core.set_multi_runner_backend(sandbox_backend);

        let AgentResponse::Runners(status_report) = core
            .handle_command(AgentCommand::RunnersStatus {
                local_runner_key: None,
            })
            .unwrap()
        else {
            panic!("expected runners response");
        };
        let r1 = status_report
            .records
            .iter()
            .find(|r| r.local_runner_key == "r1")
            .unwrap();
        let r2 = status_report
            .records
            .iter()
            .find(|r| r.local_runner_key == "r2")
            .unwrap();
        assert_eq!(r1.presentation_status, RunnerPresentationStatus::Busy);
        assert_eq!(r2.presentation_status, RunnerPresentationStatus::Stopped);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn test_authorize_owner_mutation_command_with_fake_provider() {
        use crate::windows_scm_executor::test_support::{
            FakeCredentialManagerAuthorityProvider, OwnerAuthorizationIssuer,
        };
        use crate::windows_scm_executor::{
            OwnerAuthorizationScope, DEFAULT_AUTHORIZATION_VALIDITY_SECONDS,
            DEFAULT_OWNER_AUTHORITY_CREDENTIAL_TARGET,
        };

        let observer = QueueObserver::new(vec![healthy_observation()]);
        let reconciler = RecordingReconciler::default();
        let store = MemoryConfigStore::default();
        let mut core = AgentCore::new(observer, reconciler, store, build()).unwrap();

        core.set_multi_runner_backend(Arc::new(crate::SandboxMultiRunnerLifecycleBackend::new(
            crate::PrivilegedScmHelper::new(
                crate::MockScmBackend::new(),
                crate::LiveScmExecutionGate::CLOSED,
            ),
        )));

        let fake_provider = Arc::new(FakeCredentialManagerAuthorityProvider::new());
        let secret = b"offline-owner-qualification-key-32b-secret";
        fake_provider.set_secret(DEFAULT_OWNER_AUTHORITY_CREDENTIAL_TARGET, secret);
        core.set_authority_provider_for_test(fake_provider, None);
        core.set_execution_context(
            crate::windows_scm_executor::HostExecutionContext::new(
                "host-token-abcde",
                &core.build().commit,
            )
            .unwrap(),
        );

        let scope = OwnerAuthorizationScope::new(
            "actions.runner.auth-target",
            "image-token-12345",
            "identity-token-67890",
            "host-token-abcde",
            "0123456789abcdef",
            "tx-p03-qualification-001",
            true,
            true,
            false,
        );

        let root = std::env::temp_dir().join("runnermesh-owner-registry-fixture");
        let target =
            crate::trusted_owner_auth_internal_tests::owner_test_record(&scope, &root, false);
        core.runner_registry = crate::RunnerRegistryEditor::new(crate::RunnerRegistry {
            records: vec![target],
            ..Default::default()
        })
        .unwrap();

        let issuer = OwnerAuthorizationIssuer::new(secret);
        let (request, _) = issuer.issue_for_scope(
            &scope,
            DEFAULT_AUTHORIZATION_VALIDITY_SECONDS,
            "nonce-ipc-auth-001",
        );

        // First attempt: authorized
        let response = core
            .handle_command(AgentCommand::AuthorizeOwnerMutation {
                request: request.clone(),
            })
            .unwrap();

        let AgentResponse::OwnerAuthorization(report) = response else {
            panic!("expected OwnerAuthorization response");
        };
        assert!(report.authorized);
        assert_eq!(report.transaction_id, "tx-p03-qualification-001");
        assert_eq!(report.service_name, "actions.runner.auth-target");
        assert!(report.reason_code.is_none());

        // Second attempt: replay of same nonce is rejected
        let replay_response = core
            .handle_command(AgentCommand::AuthorizeOwnerMutation { request })
            .unwrap();

        let AgentResponse::OwnerAuthorization(replay_report) = replay_response else {
            panic!("expected OwnerAuthorization response");
        };
        assert!(!replay_report.authorized);
        assert_eq!(
            replay_report.reason_code.as_ref().map(|r| r.as_str()),
            Some("owner-auth-access-denied")
        );
    }

    fn inventory_entry(kind: &str, key: &str) -> crate::InventoryEntry {
        crate::InventoryEntry {
            candidate: DiscoveredCandidateView {
                local_discovery_key: key.to_owned(),
                backend_kind: kind.to_owned(),
                disposition: "OBSERVED_ONLY".to_owned(),
                refusal_reason: None,
                enrollment_eligible: true,
                same_scope_collision: false,
            },
            locations: crate::runtime::RunnerLocations {
                runner_name: Some(key.to_owned()),
                runner_home: "test-home".into(),
                work_root: None,
                entrypoint: None,
                service_name: None,
            },
            last_seen_unix_ms: 12,
            stale: false,
        }
    }

    fn seeded_inventory_core() -> AgentCore<QueueObserver, RecordingReconciler, MemoryConfigStore> {
        let mut core = AgentCore::new(
            QueueObserver::new(vec![healthy_observation()]),
            RecordingReconciler::default(),
            MemoryConfigStore::default(),
            build(),
        )
        .unwrap();
        let mut inventory = crate::RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        inventory.entries = vec![
            inventory_entry("windows-service", "service-a"),
            inventory_entry("windows-service", "service-b"),
            inventory_entry("user-session", "session-a"),
        ];
        inventory.scanned_at_unix_ms = Some(100);
        core.seed_inventory_for_test(inventory);
        core
    }

    #[test]
    fn full_scan_collecting_during_retry_is_discarded_without_clobbering_receipt() {
        use crate::runner_inventory::{InventoryScan, InventoryScanOutcome, ProcessRetryEvidence};

        let mut core = seeded_inventory_core();
        let input = core.inventory_discovery_input().expect("scan input");
        assert_eq!(input.generation, 0);

        let evidence = ProcessRetryEvidence {
            candidates: 3,
            verified: 1,
            reason_counts: [("process-state-unverified".to_owned(), 2)]
                .into_iter()
                .collect(),
        };
        core.commit_process_retry_for_test(evidence.clone());
        assert_eq!(core.discovery_generation_for_test(), 1);
        let AgentResponse::RunnerInventory(live) = core
            .handle_command(AgentCommand::GetRunnerInventory { directory: false })
            .unwrap()
        else {
            panic!("inventory response");
        };
        assert!(live
            .retried_sources
            .contains_key(&InventorySource::Processes));
        assert_eq!(
            live.retry_results[&InventorySource::Processes].status,
            evidence.status()
        );
        assert_eq!(
            live.retry_results[&InventorySource::Processes].process_evidence,
            Some(evidence.clone())
        );
        assert_eq!(live.scanned_at_unix_ms, Some(100));

        let mut obsolete = crate::RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        obsolete.scanned_at_unix_ms = Some(50);
        obsolete.entries = vec![inventory_entry("windows-service", "stale-overwrite")];
        obsolete.retry_results.clear();
        obsolete.retried_sources.clear();
        let outcome = core.finish_inventory_scan(InventoryScan {
            generation: input.generation,
            discovery: DiscoveryReport::empty_ok(),
            inventory: obsolete,
        });
        assert_eq!(outcome, InventoryScanOutcome::Superseded);

        let AgentResponse::RunnerInventory(after) = core
            .handle_command(AgentCommand::GetRunnerInventory { directory: false })
            .unwrap()
        else {
            panic!("inventory response");
        };
        assert_eq!(after.scanned_at_unix_ms, Some(100));
        assert_eq!(after.entries.len(), 3);
        assert_eq!(
            after.retry_results[&InventorySource::Processes].process_evidence,
            Some(evidence)
        );
        assert!(!after
            .entries
            .iter()
            .any(|entry| entry.candidate.local_discovery_key == "stale-overwrite"));
    }

    #[test]
    fn fresh_full_scan_after_retry_applies_and_keeps_retry_receipt() {
        use crate::runner_inventory::{InventoryScan, InventoryScanOutcome, ProcessRetryEvidence};

        let mut core = seeded_inventory_core();
        let evidence = ProcessRetryEvidence {
            candidates: 3,
            verified: 1,
            reason_counts: BTreeMap::from([("process-state-unverified".into(), 2)]),
        };
        core.commit_process_retry_for_test(evidence.clone());

        let input = core.inventory_discovery_input().expect("rescheduled scan");
        assert_eq!(input.generation, 1);
        let mut next = input.previous.clone();
        next.merge_previous_scan(&input.previous);
        next.scanned_at_unix_ms = Some(200);
        next.record_full_scan_process_evidence(
            ProcessRetryEvidence {
                candidates: 3,
                verified: 1,
                reason_counts: BTreeMap::from([("process-state-unverified".into(), 2)]),
            },
            false,
        );
        // from_report path already filled full_scan_statuses; keep retry receipts.
        assert!(next.retry_results.contains_key(&InventorySource::Processes));

        let outcome = core.finish_inventory_scan(InventoryScan {
            generation: input.generation,
            discovery: DiscoveryReport::empty_ok(),
            inventory: next,
        });
        assert_eq!(outcome, InventoryScanOutcome::Applied);

        let AgentResponse::RunnerInventory(live) = core
            .handle_command(AgentCommand::GetRunnerInventory { directory: false })
            .unwrap()
        else {
            panic!("inventory response");
        };
        assert_eq!(live.scanned_at_unix_ms, Some(200));
        assert_eq!(
            live.retry_results[&InventorySource::Processes].process_evidence,
            Some(evidence)
        );
        assert_eq!(
            live.full_scan_statuses[&InventorySource::Processes],
            DiscoveryEnumerationStatus::Incomplete
        );
        assert_eq!(
            live.process_observation,
            DiscoveryEnumerationStatus::Incomplete
        );
    }

    #[test]
    fn retry_after_accepted_full_scan_preserves_scan_timestamp() {
        use crate::runner_inventory::ProcessRetryEvidence;

        let mut core = seeded_inventory_core();
        let input = core.inventory_discovery_input().unwrap();
        let mut scan_inventory = input.previous.clone();
        scan_inventory.scanned_at_unix_ms = Some(150);
        assert_eq!(
            core.finish_inventory_scan(crate::runner_inventory::InventoryScan {
                generation: input.generation,
                discovery: DiscoveryReport::empty_ok(),
                inventory: scan_inventory,
            }),
            crate::runner_inventory::InventoryScanOutcome::Applied
        );

        core.commit_process_retry_for_test(ProcessRetryEvidence {
            candidates: 3,
            verified: 2,
            reason_counts: BTreeMap::from([("process-state-unverified".into(), 1)]),
        });
        let AgentResponse::RunnerInventory(live) = core
            .handle_command(AgentCommand::GetRunnerInventory { directory: false })
            .unwrap()
        else {
            panic!("inventory response");
        };
        assert_eq!(live.scanned_at_unix_ms, Some(150));
        assert!(live
            .retried_sources
            .contains_key(&InventorySource::Processes));
        assert_eq!(
            live.process_observation,
            DiscoveryEnumerationStatus::Incomplete
        );
        assert_eq!(
            live.full_scan_statuses[&InventorySource::Services],
            DiscoveryEnumerationStatus::Ok
        );
    }

    #[test]
    fn inventory_cache_save_failure_keeps_live_result() {
        let root = std::env::temp_dir().join(format!(
            "runnermesh-inventory-save-fail-{}-{}",
            process::id(),
            crate::runner_inventory::unix_ms()
        ));
        fs::create_dir_all(&root).unwrap();
        // Point the cache path through a regular file so atomic_write cannot create it.
        let blocker = root.join("not-a-directory");
        fs::write(&blocker, b"block").unwrap();
        let mut core = AgentCore::new(
            QueueObserver::new(vec![healthy_observation()]),
            RecordingReconciler::default(),
            MemoryConfigStore::default(),
            build(),
        )
        .unwrap();
        core.bind_inventory_cache(&blocker);
        let mut inventory = crate::RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        inventory.entries = vec![inventory_entry("windows-service", "seed")];
        core.seed_inventory_for_test(inventory);

        let input = core.inventory_discovery_input().unwrap();
        let mut inventory = input.previous.clone();
        inventory.scanned_at_unix_ms = Some(300);
        inventory.entries = vec![inventory_entry("windows-service", "live")];
        assert_eq!(
            core.finish_inventory_scan(crate::runner_inventory::InventoryScan {
                generation: input.generation,
                discovery: DiscoveryReport::empty_ok(),
                inventory,
            }),
            crate::runner_inventory::InventoryScanOutcome::Applied
        );
        let AgentResponse::RunnerInventory(live) = core
            .handle_command(AgentCommand::GetRunnerInventory { directory: false })
            .unwrap()
        else {
            panic!("inventory response");
        };
        assert!(live.cache_write_failed);
        assert_eq!(live.scanned_at_unix_ms, Some(300));
        assert_eq!(live.entries[0].candidate.local_discovery_key, "live");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn startup_cache_reload_marks_entries_stale_without_enrollment_authority() {
        let root = std::env::temp_dir().join(format!(
            "runnermesh-inventory-startup-{}-{}",
            process::id(),
            crate::runner_inventory::unix_ms()
        ));
        fs::create_dir_all(&root).unwrap();
        let cache = root.join("runner-inventory.json");
        let mut inventory = crate::RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        inventory.entries = vec![inventory_entry("user-session", "cached")];
        inventory.scanned_at_unix_ms = Some(40);
        inventory.save(&cache).unwrap();

        let mut core = AgentCore::new(
            QueueObserver::new(vec![healthy_observation()]),
            RecordingReconciler::default(),
            MemoryConfigStore::default(),
            build(),
        )
        .unwrap();
        core.bind_inventory_cache(&root);
        let AgentResponse::RunnerInventory(live) = core
            .handle_command(AgentCommand::GetRunnerInventory { directory: false })
            .unwrap()
        else {
            panic!("inventory response");
        };
        assert_eq!(live.scanned_at_unix_ms, Some(40));
        assert!(live.entries[0].stale);
        assert!(!live.entries[0].candidate.enrollment_eligible);
        // Stale membership remains, but status reads still attempt verification
        // before any scheduled full scan.
        let AgentResponse::InventoryStatuses(statuses) = core
            .handle_command(AgentCommand::GetInventoryStatuses { directory: false })
            .unwrap()
        else {
            panic!("status response");
        };
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].key, "cached");
        assert_ne!(
            statuses[0].reason.as_deref(),
            Some("inventory-evidence-stale")
        );
        let _ = fs::remove_dir_all(root);
    }

    fn session_candidate(home: &std::path::Path, key: &str, runner_id: u64) -> DiscoveredRunner {
        DiscoveredRunner {
            local_discovery_key: key.to_owned(),
            disposition: DiscoveryDisposition::ObservedOnly,
            refusal: None,
            backend: RunnerBackendKind::UserSession,
            identity: DiscoveredRunnerIdentity {
                registration_scope: Some(RegistrationScope::Repository {
                    owner: "fixture-owner".to_owned(),
                    repository: format!("fixture-repo-{key}"),
                }),
                runner_id: Some(runner_id),
                expected_runner_name: Some(key.to_owned()),
                runner_home: home.to_path_buf(),
                work_root: Some(home.join("_work")),
                execution_identity_ref: Some(
                    OpaqueIdentityReference::new(
                        WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
                        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    )
                    .unwrap(),
                ),
            },
            service: None,
            session: Some(crate::DiscoveredSessionBinding {
                current_user_owned: true,
                listener_present: true,
                worker_present: false,
            }),
            capabilities: DiscoveryCapabilities {
                service_control_contract: false,
                user_session_control_contract: true,
                enrollment_eligible: true,
            },
            same_scope_collision: false,
            observed_lifecycle: DiscoveredLifecycle::Listening,
            process_evidence_complete: true,
        }
    }

    fn core_with_registry_store(
        store: Box<dyn RegistryStore>,
    ) -> AgentCore<QueueObserver, RecordingReconciler, MemoryConfigStore> {
        AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 8]),
            RecordingReconciler::default(),
            MemoryConfigStore::default(),
            build(),
            store,
        )
        .unwrap()
    }

    #[test]
    fn session_enroll_forget_invalidate_inflight_scan_and_keep_retry() {
        use crate::runner_inventory::{InventoryScan, InventoryScanOutcome, ProcessRetryEvidence};

        let root = std::env::temp_dir().join(format!(
            "runnermesh-session-scan-scope-{}-{}",
            process::id(),
            crate::runner_inventory::unix_ms()
        ));
        fs::create_dir_all(&root).unwrap();
        let home = root.join("session-home");
        fs::create_dir_all(home.join("_work")).unwrap();
        let registry_path = root.join("registry.json");

        let mut core = core_with_registry_store(Box::new(FileRegistryStore::new(&registry_path)));
        core.seed_inventory_for_test({
            let mut inventory = crate::RunnerInventory::from_report(&DiscoveryReport::empty_ok());
            inventory.scanned_at_unix_ms = Some(10);
            inventory
        });
        let inflight = core.inventory_discovery_input().unwrap();
        assert!(core.session_homes_for_test().is_empty());
        core.commit_process_retry_for_test(ProcessRetryEvidence {
            candidates: 1,
            verified: 0,
            reason_counts: BTreeMap::from([("process-state-unverified".into(), 1)]),
        });
        let generation_after_retry = core.discovery_generation_for_test();

        core.set_last_discovery_for_test(DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: DiscoveryEnumerationStatus::Ok,
            session_enumeration: DiscoveryEnumerationStatus::Ok,
            process_observation: DiscoveryEnumerationStatus::Ok,
            candidates: vec![session_candidate(&home, "session-a", 42)],
        });
        let enrolled = core
            .handle_command(AgentCommand::RunnersEnroll {
                local_runner_key: "session-a".to_owned(),
                prepare_only: false,
            })
            .unwrap();
        assert!(matches!(enrolled, AgentResponse::Runners(_)));
        assert_eq!(core.session_homes_for_test(), vec![home.clone()]);
        assert!(core.discovery_generation_for_test() > generation_after_retry);
        assert_eq!(
            core.finish_inventory_scan(InventoryScan {
                generation: inflight.generation,
                discovery: DiscoveryReport::empty_ok(),
                inventory: {
                    let mut obsolete =
                        crate::RunnerInventory::from_report(&DiscoveryReport::empty_ok());
                    obsolete.scanned_at_unix_ms = Some(1);
                    obsolete.entries = vec![inventory_entry("user-session", "stale-overwrite")];
                    obsolete
                },
            }),
            InventoryScanOutcome::Superseded
        );

        let rescan = core.inventory_discovery_input().unwrap();
        assert_eq!(rescan.session_homes, vec![home.clone()]);
        assert!(rescan
            .previous
            .retry_results
            .contains_key(&InventorySource::Processes));

        // Disabled enroll of a second home also changes scope.
        let home_b = root.join("session-home-b");
        fs::create_dir_all(home_b.join("_work")).unwrap();
        let before_disabled = core.discovery_generation_for_test();
        core.set_last_discovery_for_test(DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: DiscoveryEnumerationStatus::Ok,
            session_enumeration: DiscoveryEnumerationStatus::Ok,
            process_observation: DiscoveryEnumerationStatus::Ok,
            candidates: vec![
                session_candidate(&home, "session-a", 42),
                session_candidate(&home_b, "session-b", 43),
            ],
        });
        let disabled = core
            .handle_command(AgentCommand::RunnersEnrollDisabled {
                local_runner_key: "session-b".to_owned(),
                prepare_only: false,
            })
            .unwrap();
        let AgentResponse::Runners(disabled_report) = disabled else {
            panic!("disabled enroll must apply: {disabled:?}");
        };
        assert!(disabled_report.applied);
        assert!(core.discovery_generation_for_test() > before_disabled);
        let mut homes = core.session_homes_for_test();
        homes.sort();
        let mut expected = vec![home.clone(), home_b.clone()];
        expected.sort();
        assert_eq!(homes, expected);

        let before_forget = core.discovery_generation_for_test();
        let forget_inflight = core.inventory_discovery_input().unwrap();
        core.handle_command(AgentCommand::RunnersForget {
            local_runner_key: "session-b".to_owned(),
            prepare_only: false,
        })
        .unwrap();
        assert!(core.discovery_generation_for_test() > before_forget);
        assert_eq!(core.session_homes_for_test(), vec![home.clone()]);
        assert_eq!(
            core.finish_inventory_scan(InventoryScan {
                generation: forget_inflight.generation,
                discovery: DiscoveryReport::empty_ok(),
                inventory: crate::RunnerInventory::from_report(&DiscoveryReport::empty_ok()),
            }),
            InventoryScanOutcome::Superseded
        );
        let after_forget = core.inventory_discovery_input().unwrap();
        assert_eq!(after_forget.session_homes, vec![home]);
        assert!(after_forget
            .previous
            .retry_results
            .contains_key(&InventorySource::Processes));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn session_enroll_persist_failure_rolls_back_scan_scope() {
        let root = std::env::temp_dir().join(format!(
            "runnermesh-session-scan-rollback-{}-{}",
            process::id(),
            crate::runner_inventory::unix_ms()
        ));
        fs::create_dir_all(&root).unwrap();
        let home = root.join("session-home");
        fs::create_dir_all(home.join("_work")).unwrap();
        let registry_parent = root.join("registry-parent");
        fs::create_dir(&registry_parent).unwrap();
        let registry_path = registry_parent.join("registry.json");
        let mut core = core_with_registry_store(Box::new(FileRegistryStore::new(&registry_path)));
        // Introduce the write failure after the initial registry load succeeds.
        fs::remove_dir(&registry_parent).unwrap();
        fs::write(&registry_parent, b"block").unwrap();
        core.set_last_discovery_for_test(DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: DiscoveryEnumerationStatus::Ok,
            session_enumeration: DiscoveryEnumerationStatus::Ok,
            process_observation: DiscoveryEnumerationStatus::Ok,
            candidates: vec![session_candidate(&home, "session-a", 42)],
        });
        let generation = core.discovery_generation_for_test();
        let result = core.handle_command(AgentCommand::RunnersEnroll {
            local_runner_key: "session-a".to_owned(),
            prepare_only: false,
        });
        assert!(result.is_err());
        assert!(core.session_homes_for_test().is_empty());
        assert_eq!(core.discovery_generation_for_test(), generation);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn raw_scm_state_and_independent_listener_observation_stay_distinct() {
        let scm = crate::MockScmBackend::new();
        scm.insert(crate::MockServiceRecord {
            observation: crate::ServiceObservation {
                service_name: "fixture.scm.split".to_owned(),
                state: crate::DiscoveredLifecycle::Listening,
                start_mode: crate::ServiceStartMode::Automatic,
                image_path_matches: true,
                ownership_verified: true,
            },
            worker_busy: false,
            image_token: "img-tok".to_owned(),
            execution_identity_token: "id-tok".to_owned(),
        });
        // SCM reports Running (Listening), while independent process observation
        // reports Listener Stopped (e.g., crashed Listener under running wrapper).
        scm.set_listener_observation(
            "fixture.scm.split",
            Some((crate::DiscoveredLifecycle::Stopped, false)),
        );

        let helper =
            crate::PrivilegedScmHelper::new(scm.clone(), crate::LiveScmExecutionGate::CLOSED);
        let backend = crate::AuthoritativeMultiRunnerLifecycleBackend::new(helper);
        let scope = crate::RegistrationScope::Repository {
            owner: "org".to_owned(),
            repository: "repo".to_owned(),
        };
        backend.register_runner_target_with_service(
            "key-split",
            scope.clone(),
            42,
            Some("fixture.scm.split"),
        );

        let observations = backend.observe_runners(&["key-split".to_owned()]);
        assert_eq!(observations.len(), 1);
        let obs = &observations[0];
        assert_eq!(obs.scm_state, Some(crate::DiscoveredLifecycle::Listening));
        assert_eq!(
            obs.listener_state,
            Some(crate::DiscoveredLifecycle::Stopped)
        );
        assert_eq!(obs.lifecycle, crate::DiscoveredLifecycle::Stopped);
        assert!(!obs.worker_present);

        // Now SCM stays Listening while independent process observation detects
        // an active Worker (Busy).
        scm.set_listener_observation(
            "fixture.scm.split",
            Some((crate::DiscoveredLifecycle::Busy, true)),
        );
        let busy_observations = backend.observe_runners(&["key-split".to_owned()]);
        let busy = &busy_observations[0];
        assert_eq!(busy.scm_state, Some(crate::DiscoveredLifecycle::Listening));
        assert_eq!(busy.listener_state, Some(crate::DiscoveredLifecycle::Busy));
        assert_eq!(busy.lifecycle, crate::DiscoveredLifecycle::Busy);
        assert!(busy.worker_present);
    }

    fn mark_all_managed(
        core: &mut AgentCore<QueueObserver, RecordingReconciler, MemoryConfigStore>,
    ) {
        let mut registry = core.runner_registry().clone();
        for record in &mut registry.records {
            record.managed_admission = true;
        }
        core.runner_registry = crate::RunnerRegistryEditor::new(registry).unwrap();
    }

    fn obs(
        key: &str,
        lifecycle: DiscoveredLifecycle,
        worker_present: bool,
        selector_present: Option<bool>,
        selector_unknown: bool,
    ) -> PerRunnerObservation {
        PerRunnerObservation {
            local_runner_key: key.to_owned(),
            ownership_verified: true,
            lifecycle,
            worker_present,
            remote_busy: None,
            process_evidence_complete: true,
            selector_present,
            selector_observation_unknown: selector_unknown,
            legacy_generic_label_routing: false,
            same_scope_managed_collision: false,
            scm_state: Some(lifecycle),
            listener_state: Some(lifecycle),
            reason_code: None,
        }
    }

    #[test]
    fn r01_multi_runner_aggregate_drain_truth_table() {
        let root = temporary_root();
        let mock_scm = crate::MockScmBackend::new();
        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let sandbox_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper));
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 24]),
            RecordingReconciler::default(),
            MemoryConfigStore::new(AgentConfig::default()),
            build(),
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();
        core.set_multi_runner_backend(sandbox_backend.clone());
        let identity = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        )
        .unwrap();
        let home = root.join("runner-drain");
        fs::create_dir_all(&home).unwrap();
        core.set_runner_discovery(DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            process_observation: crate::DiscoveryEnumerationStatus::Ok,
            candidates: vec![crate::DiscoveredRunner {
                local_discovery_key: "runner-drain".to_owned(),
                disposition: crate::DiscoveryDisposition::ObservedOnly,
                refusal: None,
                backend: crate::RunnerBackendKind::WindowsService,
                identity: crate::DiscoveredRunnerIdentity {
                    registration_scope: Some(crate::RegistrationScope::Repository {
                        owner: "org".to_owned(),
                        repository: "runner-drain".to_owned(),
                    }),
                    runner_id: Some(77),
                    expected_runner_name: Some("runner-drain".to_owned()),
                    runner_home: home.clone(),
                    work_root: Some(home.join("_work")),
                    execution_identity_ref: Some(identity),
                },
                service: Some(crate::DiscoveredServiceBinding {
                    service_name: "actions.runner.runner-drain".to_owned(),
                    display_name: None,
                    image_path: None,
                    state: DiscoveredLifecycle::Listening,
                }),
                session: None,
                capabilities: crate::DiscoveryCapabilities {
                    service_control_contract: true,
                    user_session_control_contract: false,
                    enrollment_eligible: true,
                },
                same_scope_collision: false,
                observed_lifecycle: DiscoveredLifecycle::Listening,
                process_evidence_complete: true,
            }],
        });
        core.handle_command(AgentCommand::RunnersEnroll {
            local_runner_key: "runner-drain".to_owned(),
            prepare_only: false,
        })
        .unwrap();
        mark_all_managed(&mut core);
        assert!(core.has_active_managed_runners());
        assert!(core.has_runner_control_authority(false));

        // 1) Busy worker while draining -> never Drained.
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::Work,
        })
        .unwrap();
        sandbox_backend.set_observations(vec![obs(
            "runner-drain",
            DiscoveredLifecycle::Busy,
            true,
            Some(true),
            false,
        )]);
        let busy = core.observe_decide_reconcile().unwrap();
        assert!(busy.admission_control.active_bound_worker);
        assert_ne!(
            busy.admission_control.lifecycle,
            AdmissionLifecycleState::Drained
        );
        assert_eq!(busy.achieved_node_state, None);
        assert!(sandbox_backend
            .withdrawn_selectors()
            .iter()
            .any(|(_, id)| *id == 77));

        // 2) Selector readback still present (unverified withdraw) -> Withdrawing.
        sandbox_backend.set_selector_dispatch_verified(false);
        sandbox_backend.set_observations(vec![obs(
            "runner-drain",
            DiscoveredLifecycle::Listening,
            false,
            Some(true),
            false,
        )]);
        let withdrawing = core.observe_decide_reconcile().unwrap();
        assert_eq!(
            withdrawing.admission_control.lifecycle,
            AdmissionLifecycleState::Withdrawing
        );
        assert_eq!(withdrawing.achieved_node_state, None);
        assert!(!withdrawing.admission_control.active_bound_worker);
        sandbox_backend.set_selector_dispatch_verified(true);

        // Busy worker with selector already absent -> DrainPending, never Drained.
        sandbox_backend.set_observations(vec![obs(
            "runner-drain",
            DiscoveredLifecycle::Busy,
            true,
            Some(false),
            false,
        )]);
        let busy_absent = core.observe_decide_reconcile().unwrap();
        assert_eq!(
            busy_absent.admission_control.lifecycle,
            AdmissionLifecycleState::DrainPending
        );
        assert_eq!(busy_absent.achieved_node_state, None);

        // 3) Unknown / incomplete observation -> fail closed.
        sandbox_backend.set_observations(vec![PerRunnerObservation {
            local_runner_key: "runner-drain".to_owned(),
            ownership_verified: false,
            lifecycle: DiscoveredLifecycle::Unknown,
            worker_present: false,
            remote_busy: None,
            process_evidence_complete: true,
            selector_present: None,
            selector_observation_unknown: true,
            legacy_generic_label_routing: false,
            same_scope_managed_collision: false,
            scm_state: Some(DiscoveredLifecycle::Unknown),
            listener_state: None,
            reason_code: Some("runners-process-evidence-incomplete"),
        }]);
        let unknown = core.observe_decide_reconcile().unwrap();
        assert_eq!(
            unknown.admission_control.lifecycle,
            AdmissionLifecycleState::Unknown
        );
        assert_eq!(unknown.achieved_node_state, None);

        // 4) Selector confirmed absent + idle -> genuine Drained.
        sandbox_backend.set_observations(vec![obs(
            "runner-drain",
            DiscoveredLifecycle::Listening,
            false,
            Some(false),
            false,
        )]);
        let drained = core.observe_decide_reconcile().unwrap();
        assert_eq!(
            drained.admission_control.lifecycle,
            AdmissionLifecycleState::Drained
        );
        assert_eq!(
            drained.admission_control.selector,
            AdmissionSelectorState::Absent
        );
        assert!(!drained.admission_control.active_bound_worker);
        assert_eq!(drained.achieved_node_state, Some(crate::NodeState::Drained));

        // 5) Zero managed runners -> NotConfigured and no runner-control authority.
        let mut empty = AgentCore::new(
            QueueObserver::new(vec![healthy_observation(); 4]),
            RecordingReconciler::default(),
            MemoryConfigStore::default(),
            build(),
        )
        .unwrap();
        empty.set_multi_runner_backend(sandbox_backend.clone());
        assert!(!empty.has_active_managed_runners());
        assert!(!empty.has_runner_control_authority(false));
        let not_configured = empty.observe_decide_reconcile().unwrap();
        assert_eq!(
            not_configured.admission_control.lifecycle,
            AdmissionLifecycleState::NotConfigured
        );
        assert_eq!(not_configured.achieved_node_state, None);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn r01_multi_runner_full_converged_and_unmanaged_ignored() {
        let root = temporary_root();
        let mock_scm = crate::MockScmBackend::new();
        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let sandbox_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper));
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 12]),
            RecordingReconciler::default(),
            MemoryConfigStore::new(AgentConfig::default()),
            build(),
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();
        core.set_multi_runner_backend(sandbox_backend.clone());
        let identity = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        )
        .unwrap();
        let home = root.join("runner-full");
        fs::create_dir_all(&home).unwrap();
        core.set_runner_discovery(DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            process_observation: crate::DiscoveryEnumerationStatus::Ok,
            candidates: vec![crate::DiscoveredRunner {
                local_discovery_key: "runner-full".to_owned(),
                disposition: crate::DiscoveryDisposition::ObservedOnly,
                refusal: None,
                backend: crate::RunnerBackendKind::WindowsService,
                identity: crate::DiscoveredRunnerIdentity {
                    registration_scope: Some(crate::RegistrationScope::Repository {
                        owner: "org".to_owned(),
                        repository: "runner-full".to_owned(),
                    }),
                    runner_id: Some(88),
                    expected_runner_name: Some("runner-full".to_owned()),
                    runner_home: home.clone(),
                    work_root: Some(home.join("_work")),
                    execution_identity_ref: Some(identity),
                },
                service: Some(crate::DiscoveredServiceBinding {
                    service_name: "actions.runner.runner-full".to_owned(),
                    display_name: None,
                    image_path: None,
                    state: DiscoveredLifecycle::Listening,
                }),
                session: None,
                capabilities: crate::DiscoveryCapabilities {
                    service_control_contract: true,
                    user_session_control_contract: false,
                    enrollment_eligible: true,
                },
                same_scope_collision: false,
                observed_lifecycle: DiscoveredLifecycle::Listening,
                process_evidence_complete: true,
            }],
        });
        core.handle_command(AgentCommand::RunnersEnroll {
            local_runner_key: "runner-full".to_owned(),
            prepare_only: false,
        })
        .unwrap();
        // Unmanaged enrollment must not claim aggregate admission authority.
        assert!(!core.has_active_managed_runners());
        sandbox_backend.set_observations(vec![obs(
            "runner-full",
            DiscoveredLifecycle::Listening,
            false,
            Some(true),
            false,
        )]);
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::ForceCi,
        })
        .unwrap();
        let unmanaged = core.observe_decide_reconcile().unwrap();
        assert_eq!(
            unmanaged.admission_control.lifecycle,
            AdmissionLifecycleState::NotConfigured
        );

        mark_all_managed(&mut core);
        sandbox_backend.set_observations(vec![obs(
            "runner-full",
            DiscoveredLifecycle::Listening,
            false,
            Some(true),
            false,
        )]);
        let full = core.observe_decide_reconcile().unwrap();
        assert_eq!(
            full.admission_control.lifecycle,
            AdmissionLifecycleState::Listening
        );
        assert_eq!(
            full.admission_control.selector,
            AdmissionSelectorState::Present
        );
        assert_eq!(full.achieved_node_state, Some(crate::NodeState::Full));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn remote_busy_blocks_aggregate_drained_and_exit_authority_follows_managed() {
        let root = temporary_root();
        let mock_scm = crate::MockScmBackend::new();
        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let sandbox_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper));
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 24]),
            RecordingReconciler::default(),
            MemoryConfigStore::new(AgentConfig::default()),
            build(),
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();
        core.set_multi_runner_backend(sandbox_backend.clone());
        let identity = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
        )
        .unwrap();
        let scope = RegistrationScope::Repository {
            owner: "fixture-owner".to_owned(),
            repository: "remote-busy".to_owned(),
        };
        let record = RunnerRecord {
            local_runner_key: "runner-busy".to_owned(),
            registration_scope: scope,
            runner_id: 42,
            expected_runner_name: "fixture-42".to_owned(),
            runner_home: root.join("home"),
            work_root: root.join("work"),
            execution_identity_ref: identity,
            backend: RegistryBackendBinding::UserSession,
            enrollment_state: EnrollmentState::Enrolled,
            desired_enabled: false,
            managed_admission: true,
            credential_ref: Some(
                crate::CredentialReference::new(
                    crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                    "fixture-ref",
                )
                .unwrap(),
            ),
        };
        core.runner_registry = crate::RunnerRegistryEditor::new(RunnerRegistry {
            schema_version: crate::RUNNER_REGISTRY_SCHEMA_VERSION,
            records: vec![record],
            legacy_v01_binding_key: None,
        })
        .unwrap();

        let mut busy_obs = obs(
            "runner-busy",
            DiscoveredLifecycle::Stopped,
            false,
            Some(false),
            false,
        );
        busy_obs.remote_busy = Some(true);
        sandbox_backend.set_observations(vec![busy_obs]);
        let snapshot = core.observe_decide_reconcile().unwrap();
        assert_ne!(
            snapshot.admission_control.lifecycle,
            AdmissionLifecycleState::Drained
        );
        assert!(snapshot.admission_control.active_bound_worker);

        assert!(core.has_runner_control_authority(true));
        let mut cleared = core.runner_registry.registry().clone();
        for record in &mut cleared.records {
            record.managed_admission = false;
        }
        core.runner_registry = crate::RunnerRegistryEditor::new(cleared).unwrap();
        assert!(
            !core.has_runner_control_authority(true),
            "legacy Configured must not keep authority after last managed runner is detached"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejected_disable_with_credential_leaves_registry_unchanged() {
        struct OkCreds;
        impl crate::CredentialProvider for OkCreds {
            fn resolve(
                &mut self,
                _reference: &crate::CredentialReference,
            ) -> Result<crate::CredentialLease, crate::AdmissionBackendError> {
                crate::CredentialLease::from_secret(b"synthetic-token-shape")
                    .map_err(|_| crate::AdmissionBackendError::CredentialMalformed)
            }
        }
        struct OkId;
        impl crate::AdmissionIdentityProbe for OkId {
            fn prove_exact_runner(
                &mut self,
                _scope: &RegistrationScope,
                _runner_id: u64,
                _expected_runner_name: &str,
                _credential_ref: &crate::CredentialReference,
            ) -> Result<(), crate::RegistryError> {
                Ok(())
            }
        }
        struct OkMeta;
        impl crate::LocalRunnerMetadataProbe for OkMeta {
            fn prove_local_metadata(
                &mut self,
                _record: &RunnerRecord,
                _credential_ref: &crate::CredentialReference,
            ) -> Result<(), crate::RegistryError> {
                Ok(())
            }
        }

        let root = temporary_root();
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 8]),
            RecordingReconciler::default(),
            MemoryConfigStore::new(AgentConfig::default()),
            build(),
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();
        let identity = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        )
        .unwrap();
        let record = RunnerRecord {
            local_runner_key: "runner-cfg".to_owned(),
            registration_scope: RegistrationScope::Repository {
                owner: "fixture-owner".to_owned(),
                repository: "cfg".to_owned(),
            },
            runner_id: 7,
            expected_runner_name: "fixture-7".to_owned(),
            runner_home: root.join("home"),
            work_root: root.join("work"),
            execution_identity_ref: identity,
            backend: RegistryBackendBinding::UserSession,
            enrollment_state: EnrollmentState::Enrolled,
            desired_enabled: true,
            managed_admission: true,
            credential_ref: Some(
                crate::CredentialReference::new(
                    crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                    "original-ref",
                )
                .unwrap(),
            ),
        };
        core.runner_registry = crate::RunnerRegistryEditor::new(RunnerRegistry {
            schema_version: crate::RUNNER_REGISTRY_SCHEMA_VERSION,
            records: vec![record],
            legacy_v01_binding_key: None,
        })
        .unwrap();
        let before = core.runner_registry.clone();
        let response = core
            .configure_admission_with(
                "runner-cfg",
                false,
                Some(
                    crate::CredentialReference::new(
                        crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                        "other-ref",
                    )
                    .unwrap(),
                ),
                false,
                &mut OkCreds,
                &mut OkId,
                &mut OkMeta,
            )
            .unwrap();
        assert!(matches!(
            response,
            AgentResponse::Rejected { reason_code }
            if reason_code.as_str() == "runners-admission-credential-invalid"
        ));
        assert!(core.runner_registry.registry() == before.registry());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn missing_post_withdrawal_refresh_defers_drained() {
        let root = temporary_root();
        let mock_scm = crate::MockScmBackend::new();
        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let sandbox_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper));
        sandbox_backend.set_selector_dispatch_verified(true);
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 24]),
            RecordingReconciler::default(),
            MemoryConfigStore::new(AgentConfig::default()),
            build(),
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();
        core.set_multi_runner_backend(sandbox_backend.clone());
        let identity = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        )
        .unwrap();
        let record = RunnerRecord {
            local_runner_key: "runner-refresh".to_owned(),
            registration_scope: RegistrationScope::Repository {
                owner: "fixture-owner".to_owned(),
                repository: "refresh".to_owned(),
            },
            runner_id: 55,
            expected_runner_name: "fixture-55".to_owned(),
            runner_home: root.join("home"),
            work_root: root.join("work"),
            execution_identity_ref: identity,
            backend: RegistryBackendBinding::UserSession,
            enrollment_state: EnrollmentState::Enrolled,
            desired_enabled: false,
            managed_admission: true,
            credential_ref: Some(
                crate::CredentialReference::new(
                    crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                    "fixture-ref",
                )
                .unwrap(),
            ),
        };
        core.runner_registry = crate::RunnerRegistryEditor::new(RunnerRegistry {
            schema_version: crate::RUNNER_REGISTRY_SCHEMA_VERSION,
            records: vec![record],
            legacy_v01_binding_key: None,
        })
        .unwrap();
        // Pre-withdrawal observation shows selector present; refresh returns empty.
        sandbox_backend.set_observations(vec![obs(
            "runner-refresh",
            DiscoveredLifecycle::Listening,
            false,
            Some(true),
            false,
        )]);
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::Work,
        })
        .unwrap();
        // Clear observations so post-withdrawal refresh is missing.
        sandbox_backend.set_observations(Vec::new());
        let snapshot = core.observe_decide_reconcile().unwrap();
        assert_ne!(
            snapshot.admission_control.lifecycle,
            AdmissionLifecycleState::Drained
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn sibling_idle_post_withdrawal_refresh_does_not_satisfy_target() {
        let root = temporary_root();
        let mock_scm = crate::MockScmBackend::new();
        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let sandbox_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper));
        sandbox_backend.set_selector_dispatch_verified(true);
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 24]),
            RecordingReconciler::default(),
            MemoryConfigStore::new(AgentConfig::default()),
            build(),
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();
        core.set_multi_runner_backend(sandbox_backend.clone());
        let identity = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        )
        .unwrap();
        let record = RunnerRecord {
            local_runner_key: "runner-target".to_owned(),
            registration_scope: RegistrationScope::Repository {
                owner: "fixture-owner".to_owned(),
                repository: "target".to_owned(),
            },
            runner_id: 56,
            expected_runner_name: "fixture-56".to_owned(),
            runner_home: root.join("home"),
            work_root: root.join("work"),
            execution_identity_ref: identity,
            backend: RegistryBackendBinding::UserSession,
            enrollment_state: EnrollmentState::Enrolled,
            desired_enabled: false,
            managed_admission: true,
            credential_ref: Some(
                crate::CredentialReference::new(
                    crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                    "fixture-ref",
                )
                .unwrap(),
            ),
        };
        core.runner_registry = crate::RunnerRegistryEditor::new(RunnerRegistry {
            schema_version: crate::RUNNER_REGISTRY_SCHEMA_VERSION,
            records: vec![record],
            legacy_v01_binding_key: None,
        })
        .unwrap();
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::Work,
        })
        .unwrap();
        // Only a sibling idle observation is available on refresh; unmatched keys
        // must not satisfy the target's post-withdrawal evidence.
        let mut sibling = obs(
            "runner-sibling",
            DiscoveredLifecycle::Stopped,
            false,
            Some(false),
            false,
        );
        sibling.remote_busy = Some(false);
        sandbox_backend.set_observations(vec![sibling]);
        let snapshot = core.observe_decide_reconcile().unwrap();
        assert_ne!(
            snapshot.admission_control.lifecycle,
            AdmissionLifecycleState::Drained
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn configure_disable_ignores_sibling_idle_observation() {
        struct OkCreds;
        impl crate::CredentialProvider for OkCreds {
            fn resolve(
                &mut self,
                _reference: &crate::CredentialReference,
            ) -> Result<crate::CredentialLease, crate::AdmissionBackendError> {
                crate::CredentialLease::from_secret(b"synthetic-token-shape")
                    .map_err(|_| crate::AdmissionBackendError::CredentialMalformed)
            }
        }
        struct OkId;
        impl crate::AdmissionIdentityProbe for OkId {
            fn prove_exact_runner(
                &mut self,
                _scope: &RegistrationScope,
                _runner_id: u64,
                _expected_runner_name: &str,
                _credential_ref: &crate::CredentialReference,
            ) -> Result<(), crate::RegistryError> {
                Ok(())
            }
        }
        struct OkMeta;
        impl crate::LocalRunnerMetadataProbe for OkMeta {
            fn prove_local_metadata(
                &mut self,
                _record: &RunnerRecord,
                _credential_ref: &crate::CredentialReference,
            ) -> Result<(), crate::RegistryError> {
                Ok(())
            }
        }

        let root = temporary_root();
        let mock_scm = crate::MockScmBackend::new();
        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let sandbox_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper));
        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 8]),
            RecordingReconciler::default(),
            MemoryConfigStore::new(AgentConfig::default()),
            build(),
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();
        core.set_multi_runner_backend(sandbox_backend.clone());
        let identity = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        )
        .unwrap();
        let record = RunnerRecord {
            local_runner_key: "runner-cfg".to_owned(),
            registration_scope: RegistrationScope::Repository {
                owner: "fixture-owner".to_owned(),
                repository: "cfg".to_owned(),
            },
            runner_id: 8,
            expected_runner_name: "fixture-8".to_owned(),
            runner_home: root.join("home"),
            work_root: root.join("work"),
            execution_identity_ref: identity,
            backend: RegistryBackendBinding::UserSession,
            enrollment_state: EnrollmentState::Enrolled,
            desired_enabled: true,
            managed_admission: true,
            credential_ref: Some(
                crate::CredentialReference::new(
                    crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                    "original-ref",
                )
                .unwrap(),
            ),
        };
        core.runner_registry = crate::RunnerRegistryEditor::new(RunnerRegistry {
            schema_version: crate::RUNNER_REGISTRY_SCHEMA_VERSION,
            records: vec![record],
            legacy_v01_binding_key: None,
        })
        .unwrap();
        let before = core.runner_registry.clone();
        // Sibling idle+complete is listed first so a naive .first() would pass
        // disable gates for a still-busy target.
        let mut sibling = obs(
            "runner-sibling",
            DiscoveredLifecycle::Stopped,
            false,
            Some(false),
            false,
        );
        sibling.remote_busy = Some(false);
        sibling.listener_state = Some(DiscoveredLifecycle::Stopped);
        let mut target = obs(
            "runner-cfg",
            DiscoveredLifecycle::Busy,
            true,
            Some(true),
            false,
        );
        target.remote_busy = Some(true);
        sandbox_backend.set_observations(vec![sibling, target]);
        let response = core
            .configure_admission_with(
                "runner-cfg",
                false,
                None,
                false,
                &mut OkCreds,
                &mut OkId,
                &mut OkMeta,
            )
            .unwrap();
        assert!(matches!(
            response,
            AgentResponse::Rejected { reason_code }
            if reason_code.as_str() == "runners-admission-withdrawal-pending"
                || reason_code.as_str() == "runners-process-evidence-incomplete"
                || reason_code.as_str() == "runners-ownership-unverified"
        ));
        assert!(core.runner_registry.registry() == before.registry());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rc5_mixed_identity_dual_runner_end_to_end_isolation_and_utf16le_credential() {
        struct Utf16FakeStore {
            blob: Vec<u8>,
        }
        impl crate::CredentialStore for Utf16FakeStore {
            fn read_generic(&mut self, _key: &str) -> Result<Vec<u8>, crate::CredentialStoreError> {
                Ok(self.blob.clone())
            }
        }
        struct OkId;
        impl crate::AdmissionIdentityProbe for OkId {
            fn prove_exact_runner(
                &mut self,
                _scope: &RegistrationScope,
                _runner_id: u64,
                _expected_runner_name: &str,
                _credential_ref: &crate::CredentialReference,
            ) -> Result<(), crate::RegistryError> {
                Ok(())
            }
        }
        struct OkMeta;
        impl crate::LocalRunnerMetadataProbe for OkMeta {
            fn prove_local_metadata(
                &mut self,
                _record: &RunnerRecord,
                _credential_ref: &crate::CredentialReference,
            ) -> Result<(), crate::RegistryError> {
                Ok(())
            }
        }

        let root = temporary_root();
        let home_a = root.join("service-runner-a");
        let home_b = root.join("session-runner-b");
        fs::create_dir_all(home_a.join("bin")).unwrap();
        fs::create_dir_all(home_b.join("bin")).unwrap();

        // 1. Mixed-identity process snapshot: Runner A is NETWORK SERVICE
        //    (RunnerService.exe 1000 -> inaccessible Runner.Listener.exe 1001),
        //    Runner B is current-user UserSession (accessible Listener 2001).
        let images = vec![
            crate::ProcessImage {
                process_id: 1000,
                parent_process_id: Some(4),
                creation_time_us: Some(10_000),
                executable_name: "RunnerService.exe".to_owned(),
                executable_path: None,
                user_matches_current: None,
                user_sid: None,
            },
            crate::ProcessImage {
                process_id: 1001,
                parent_process_id: Some(1000),
                creation_time_us: Some(11_000),
                executable_name: "Runner.Listener.exe".to_owned(),
                executable_path: None,
                user_matches_current: None,
                user_sid: None,
            },
            crate::ProcessImage {
                process_id: 2001,
                parent_process_id: Some(500),
                creation_time_us: Some(20_000),
                executable_name: "Runner.Listener.exe".to_owned(),
                executable_path: Some(home_b.join("bin").join("Runner.Listener.exe")),
                user_matches_current: Some(true),
                user_sid: None,
            },
        ];
        let exclusions = vec![crate::SiblingServiceExclusion {
            runner_home: home_a.clone(),
            service_pid: 1000,
        }];
        let obs_a_procs = crate::observe_runner_processes_with_pids_from_images_with_exclusions(
            &home_a,
            &images,
            None,
            &exclusions,
        );
        let obs_b_procs = crate::observe_runner_processes_with_pids_from_images_with_exclusions(
            &home_b,
            &images,
            None,
            &exclusions,
        );
        assert!(!obs_a_procs.evidence_complete);
        assert!(obs_b_procs.evidence_complete);
        assert!(obs_b_procs.listener_present);
        assert!(!obs_b_procs.worker_present);

        // 2. Build AgentCore with Runner A already enrolled+managed+UNKNOWN
        //    (desired_enabled=false) and Runner B discovered alongside A.
        let mock_scm = crate::MockScmBackend::new();
        let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
        let sandbox_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper));
        sandbox_backend.set_selector_dispatch_verified(true);

        let mut core = AgentCore::with_registry_store(
            QueueObserver::new(vec![healthy_observation(); 32]),
            RecordingReconciler::default(),
            MemoryConfigStore::new(AgentConfig::default()),
            build(),
            Box::new(crate::FileRegistryStore::new(root.join("reg.json"))),
        )
        .unwrap();
        core.set_multi_runner_backend(sandbox_backend.clone());

        let identity_a = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "1111111111111111111111111111111111111111111111111111111111111111",
        )
        .unwrap();
        let identity_b = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "2222222222222222222222222222222222222222222222222222222222222222",
        )
        .unwrap();
        let scope_a = RegistrationScope::Repository {
            owner: "fixture-owner".to_owned(),
            repository: "fixture-repo-a".to_owned(),
        };
        let scope_b = RegistrationScope::Repository {
            owner: "fixture-owner".to_owned(),
            repository: "fixture-repo-b".to_owned(),
        };

        let record_a = RunnerRecord {
            local_runner_key: "runner-a".to_owned(),
            registration_scope: scope_a.clone(),
            runner_id: 21,
            expected_runner_name: "fixture-runner-a".to_owned(),
            runner_home: home_a.clone(),
            work_root: home_a.join("_work"),
            execution_identity_ref: identity_a.clone(),
            backend: RegistryBackendBinding::WindowsService {
                service_name: "actions.runner.fixture-a".to_owned(),
            },
            enrollment_state: EnrollmentState::Enrolled,
            desired_enabled: false,
            managed_admission: true,
            credential_ref: Some(
                crate::CredentialReference::new(
                    crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                    "fixture-cred-a",
                )
                .unwrap(),
            ),
        };
        core.runner_registry = crate::RunnerRegistryEditor::new(RunnerRegistry {
            schema_version: crate::RUNNER_REGISTRY_SCHEMA_VERSION,
            records: vec![record_a],
            legacy_v01_binding_key: None,
        })
        .unwrap();

        let mut discovery = crate::DiscoveryReport {
            schema_version: crate::RUNNER_DISCOVERY_SCHEMA_VERSION,
            read_only: true,
            exhaustive: false,
            service_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            session_enumeration: crate::DiscoveryEnumerationStatus::Ok,
            process_observation: crate::DiscoveryEnumerationStatus::Ok,
            candidates: vec![
                crate::DiscoveredRunner {
                    local_discovery_key: "runner-a-new".to_owned(),
                    backend: crate::RunnerBackendKind::WindowsService,
                    disposition: crate::DiscoveryDisposition::ObservedOnly,
                    refusal: None,
                    identity: crate::DiscoveredRunnerIdentity {
                        registration_scope: Some(scope_a.clone()),
                        runner_id: Some(21),
                        expected_runner_name: Some("fixture-runner-a".to_owned()),
                        runner_home: home_a.clone(),
                        work_root: Some(home_a.join("_work")),
                        execution_identity_ref: Some(identity_a.clone()),
                    },
                    service: Some(crate::DiscoveredServiceBinding {
                        service_name: "actions.runner.fixture-a".to_owned(),
                        display_name: Some("Fixture A".to_owned()),
                        image_path: Some(home_a.join("bin").join("RunnerService.exe")),
                        state: DiscoveredLifecycle::Unknown,
                    }),
                    session: None,
                    observed_lifecycle: DiscoveredLifecycle::Unknown,
                    same_scope_collision: false,
                    capabilities: crate::DiscoveryCapabilities {
                        service_control_contract: true,
                        user_session_control_contract: false,
                        enrollment_eligible: true,
                    },
                    process_evidence_complete: obs_a_procs.evidence_complete,
                },
                crate::DiscoveredRunner {
                    local_discovery_key: "runner-b".to_owned(),
                    backend: crate::RunnerBackendKind::UserSession,
                    disposition: crate::DiscoveryDisposition::ObservedOnly,
                    refusal: None,
                    identity: crate::DiscoveredRunnerIdentity {
                        registration_scope: Some(scope_b.clone()),
                        runner_id: Some(22),
                        expected_runner_name: Some("fixture-runner-b".to_owned()),
                        runner_home: home_b.clone(),
                        work_root: Some(home_b.join("_work")),
                        execution_identity_ref: Some(identity_b.clone()),
                    },
                    service: None,
                    session: Some(crate::DiscoveredSessionBinding {
                        current_user_owned: true,
                        listener_present: obs_b_procs.listener_present,
                        worker_present: obs_b_procs.worker_present,
                    }),
                    observed_lifecycle: DiscoveredLifecycle::Listening,
                    same_scope_collision: false,
                    capabilities: crate::DiscoveryCapabilities {
                        service_control_contract: false,
                        user_session_control_contract: true,
                        enrollment_eligible: true,
                    },
                    process_evidence_complete: obs_b_procs.evidence_complete,
                },
                crate::DiscoveredRunner {
                    local_discovery_key: "runner-b-same-scope".to_owned(),
                    backend: crate::RunnerBackendKind::UserSession,
                    disposition: crate::DiscoveryDisposition::ObservedOnly,
                    refusal: None,
                    identity: crate::DiscoveredRunnerIdentity {
                        registration_scope: Some(scope_a.clone()),
                        runner_id: Some(23),
                        expected_runner_name: Some("fixture-runner-collision".to_owned()),
                        runner_home: root.join("session-collision"),
                        work_root: Some(root.join("session-collision").join("_work")),
                        execution_identity_ref: Some(identity_b),
                    },
                    service: None,
                    session: Some(crate::DiscoveredSessionBinding {
                        current_user_owned: true,
                        listener_present: true,
                        worker_present: false,
                    }),
                    observed_lifecycle: DiscoveredLifecycle::Listening,
                    same_scope_collision: true,
                    capabilities: crate::DiscoveryCapabilities {
                        service_control_contract: false,
                        user_session_control_contract: true,
                        enrollment_eligible: true,
                    },
                    process_evidence_complete: true,
                },
            ],
        };
        discovery.reconcile_process_observation_from_candidates();
        assert_eq!(
            discovery.process_observation,
            crate::DiscoveryEnumerationStatus::Incomplete
        );
        core.set_runner_discovery(discovery);

        // 3. Enroll refuses Runner A (incomplete) and succeeds for Runner B
        //    (leaving managed_admission=false initially).
        let reject_a = core
            .handle_command(AgentCommand::RunnersEnroll {
                local_runner_key: "runner-a-new".to_owned(),
                prepare_only: false,
            })
            .unwrap();
        assert!(matches!(
            reject_a,
            AgentResponse::Rejected { reason_code }
            if reason_code.as_str() == "runners-process-evidence-incomplete"
        ));

        let enroll_b = core
            .handle_command(AgentCommand::RunnersEnroll {
                local_runner_key: "runner-b".to_owned(),
                prepare_only: false,
            })
            .unwrap();
        assert!(matches!(enroll_b, AgentResponse::Runners(ref r) if r.applied));
        assert!(
            !core
                .runner_registry
                .registry()
                .get("runner-b")
                .unwrap()
                .managed_admission
        );

        // Also enroll the same-scope runner to verify configure-admission refuses collision.
        let enroll_coll = core
            .handle_command(AgentCommand::RunnersEnroll {
                local_runner_key: "runner-b-same-scope".to_owned(),
                prepare_only: false,
            })
            .unwrap();
        assert!(matches!(enroll_coll, AgentResponse::Runners(ref r) if r.applied));

        // 4. Live observations: Runner A UNKNOWN, Runner B complete Listening.
        let mut obs_a_unknown = obs(
            "runner-a",
            DiscoveredLifecycle::Unknown,
            false,
            Some(false),
            false,
        );
        obs_a_unknown.scm_state = Some(DiscoveredLifecycle::Listening);
        obs_a_unknown.remote_busy = Some(false);
        obs_a_unknown.reason_code = Some("runners-process-evidence-incomplete");

        let mut obs_b_idle = obs(
            "runner-b",
            DiscoveredLifecycle::Listening,
            false,
            Some(false),
            false,
        );
        obs_b_idle.scm_state = None;
        obs_b_idle.remote_busy = Some(false);

        let mut obs_coll_idle = obs(
            "runner-b-same-scope",
            DiscoveredLifecycle::Listening,
            false,
            Some(false),
            false,
        );
        obs_coll_idle.scm_state = None;
        obs_coll_idle.remote_busy = Some(false);
        sandbox_backend.set_observations(vec![
            obs_a_unknown.clone(),
            obs_b_idle.clone(),
            obs_coll_idle,
        ]);

        // F02 UTF-16LE 186-byte synthetic credential (matching cmdkey/GUI shape).
        let mut ascii_93 = b"synthetic-rc5-pat-".to_vec();
        while ascii_93.len() < 93 {
            ascii_93.push(b'a' + (ascii_93.len() % 26) as u8);
        }
        let mut utf16_186 = Vec::with_capacity(186);
        for &b in &ascii_93 {
            utf16_186.push(b);
            utf16_186.push(0);
        }
        let mut creds = crate::CredentialProviderAdapter::new(
            crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
            Utf16FakeStore { blob: utf16_186 },
        );
        let cred_ref_b = crate::CredentialReference::new(
            crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
            "fixture-cred-b-utf16",
        )
        .unwrap();

        // Same-scope collision is refused even with valid UTF-16LE credential.
        let coll_resp = core
            .configure_admission_with(
                "runner-b-same-scope",
                true,
                Some(cred_ref_b.clone()),
                false,
                &mut creds,
                &mut OkId,
                &mut OkMeta,
            )
            .unwrap();
        assert!(matches!(
            coll_resp,
            AgentResponse::Rejected { reason_code }
            if reason_code.as_str() == "runners-same-scope-collision"
        ));

        // Runner B self-incomplete evidence is refused.
        let mut obs_b_unknown = obs_b_idle.clone();
        obs_b_unknown.listener_state = Some(DiscoveredLifecycle::Unknown);
        obs_b_unknown.reason_code = Some("runners-process-evidence-incomplete");
        sandbox_backend.set_observations(vec![obs_a_unknown.clone(), obs_b_unknown]);
        let self_inc = core
            .configure_admission_with(
                "runner-b",
                true,
                Some(cred_ref_b.clone()),
                false,
                &mut creds,
                &mut OkId,
                &mut OkMeta,
            )
            .unwrap();
        assert!(matches!(
            self_inc,
            AgentResponse::Rejected { reason_code }
            if reason_code.as_str() == "runners-process-evidence-incomplete"
        ));

        // Runner B complete evidence + UTF-16LE credential -> configure-admission SUCCEEDS!
        sandbox_backend.set_observations(vec![obs_a_unknown.clone(), obs_b_idle.clone()]);
        let cfg_b = core
            .configure_admission_with(
                "runner-b",
                true,
                Some(cred_ref_b),
                false,
                &mut creds,
                &mut OkId,
                &mut OkMeta,
            )
            .unwrap();
        assert!(matches!(cfg_b, AgentResponse::Runners(ref r) if r.applied));
        assert!(
            core.runner_registry
                .registry()
                .get("runner-b")
                .unwrap()
                .managed_admission
        );

        // 5. Auto/ForceCi advertise -> places runnermesh-admit on Runner B (id 22) ONLY;
        //    Runner A (id 21) receives ZERO admission writes; global stays Unknown.
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::ForceCi,
        })
        .unwrap();
        let snap_admit = core.observe_decide_reconcile().unwrap();
        let advertised = sandbox_backend.advertised_selectors();
        assert!(!advertised.is_empty());
        assert!(
            advertised.iter().all(|item| item == &(scope_b.clone(), 22)),
            "only Runner B (id 22) may receive admission advertise writes: {advertised:?}"
        );
        assert_eq!(
            snap_admit.admission_control.lifecycle,
            AdmissionLifecycleState::Unknown,
            "Global admission_control must not claim complete while Runner A is UNKNOWN"
        );

        // 6. Runner B becomes Busy (Worker present), then Work mode withdraws
        //    selector on B while preserving Worker, then natural drain.
        let mut obs_b_busy = obs_b_idle.clone();
        obs_b_busy.listener_state = Some(DiscoveredLifecycle::Busy);
        obs_b_busy.worker_present = true;
        obs_b_busy.selector_present = Some(true);
        obs_b_busy.remote_busy = Some(true);
        sandbox_backend.set_observations(vec![obs_a_unknown.clone(), obs_b_busy]);
        core.handle_command(AgentCommand::SetMode {
            mode: UserMode::Work,
        })
        .unwrap();
        let snap_busy_withdraw = core.observe_decide_reconcile().unwrap();
        let withdrawn = sandbox_backend.withdrawn_selectors();
        assert!(!withdrawn.is_empty());
        assert!(
            withdrawn.iter().all(|item| item == &(scope_b.clone(), 22)),
            "only Runner B (id 22) may receive admission withdraw writes: {withdrawn:?}"
        );
        assert!(snap_busy_withdraw.admission_control.active_bound_worker);
        assert_ne!(
            snap_busy_withdraw.admission_control.lifecycle,
            AdmissionLifecycleState::Drained
        );

        // Worker exits naturally on Runner B; Runner B is idle/drained with selector absent,
        // yet global admission_control MUST STILL NOT report Drained because Runner A is UNKNOWN.
        let mut obs_b_drained = obs_b_idle;
        obs_b_drained.selector_present = Some(false);
        obs_b_drained.worker_present = false;
        obs_b_drained.remote_busy = Some(false);
        sandbox_backend.set_observations(vec![obs_a_unknown, obs_b_drained]);
        let snap_after_b_drain = core.observe_decide_reconcile().unwrap();
        assert!(!snap_after_b_drain.admission_control.active_bound_worker);
        assert_eq!(
            snap_after_b_drain.admission_control.lifecycle,
            AdmissionLifecycleState::Unknown,
            "Runner A UNKNOWN must continue blocking false global Drained"
        );
        assert_eq!(snap_after_b_drain.achieved_node_state, None);
        assert!(
            !sandbox_backend
                .withdrawn_selectors()
                .iter()
                .any(|(_, id)| *id == 21),
            "Runner A must receive zero admission mutations"
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn v04b_remote_command_enforces_consent_safety_precedence_expiry_revision_and_dedup() {
        use runnermesh_protocol::{
            MeshCommandStatus, MeshRemoteCommandKind, MeshRemoteCommandRecord,
        };

        let mut obs = healthy_observation();
        obs.hard_safety = HardSafetyState::Clear;
        let observer = QueueObserver::new(vec![obs.clone(), obs.clone(), obs.clone(), obs]);
        let store = MemoryConfigStore::default();
        let mut core =
            AgentCore::new(observer, RecordingReconciler::default(), store, build()).unwrap();

        // Configure Mesh node identity with remote_control_enabled = false (default).
        let mut mesh_cfg = crate::MeshConnectorConfig {
            node_id: Some("node-1234abcd5678ef90".to_owned()),
            node_salt: Some("salt-1234567890abcdef".to_owned()),
            hub_url: Some("https://hub.example.test".to_owned()),
            credential_key: Some("runnermesh-mesh-node".to_owned()),
            remote_control_enabled: false,
            ..Default::default()
        };
        core.handle_command(AgentCommand::SetMeshConfig {
            config: mesh_cfg.clone(),
        })
        .unwrap();

        let make_cmd = |id: &str,
                        node: &str,
                        kind: MeshRemoteCommandKind,
                        expires_at: u64,
                        expected_rev: Option<u64>| MeshRemoteCommandRecord {
            command_id: id.to_owned(),
            target_node_id: node.to_owned(),
            kind,
            status: MeshCommandStatus::Pending,
            issued_by_token_id: "mt-test".to_owned(),
            idempotency_key: None,
            expected_policy_revision: expected_rev,
            issued_at_unix_ms: 1_000,
            expires_at_unix_ms: expires_at,
            acknowledged_at_unix_ms: None,
            completed_at_unix_ms: None,
            result_reason_code: None,
            observed_policy_revision: None,
            observed_user_mode: None,
            observed_allow_new_work: None,
        };

        // 1. Local consent OFF -> Rejected without mutation.
        let r1 = core.execute_remote_command(
            make_cmd(
                "cmd-0000000000000001",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetMode {
                    mode: "work".to_owned(),
                },
                10_000,
                None,
            ),
            2_000,
        );
        assert_eq!(r1.status, MeshCommandStatus::Rejected);
        assert_eq!(r1.reason_code, "remote-control-disabled-locally");
        assert_eq!(core.config().user_mode, UserMode::Auto);

        // Enable local consent explicitly.
        mesh_cfg.remote_control_enabled = true;
        core.handle_command(AgentCommand::SetMeshConfig { config: mesh_cfg })
            .unwrap();
        let current_rev = core.snapshot().policy_revision;

        // 2. Wrong target node -> Rejected.
        let r2 = core.execute_remote_command(
            make_cmd(
                "cmd-0000000000000002",
                "node-deadbeefcafebabe",
                MeshRemoteCommandKind::SetMode {
                    mode: "work".to_owned(),
                },
                10_000,
                None,
            ),
            2_000,
        );
        assert_eq!(r2.status, MeshCommandStatus::Rejected);
        assert_eq!(r2.reason_code, "remote-command-node-mismatch");

        // 3. Expired command -> Expired without mutation.
        let r3 = core.execute_remote_command(
            make_cmd(
                "cmd-0000000000000003",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetMode {
                    mode: "work".to_owned(),
                },
                2_000,
                None,
            ),
            2_500,
        );
        assert_eq!(r3.status, MeshCommandStatus::Expired);
        assert_eq!(r3.reason_code, "remote-command-expired");

        // 4. Stale expected_policy_revision -> Rejected.
        let r4 = core.execute_remote_command(
            make_cmd(
                "cmd-0000000000000004",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetMode {
                    mode: "work".to_owned(),
                },
                10_000,
                Some(current_rev + 99),
            ),
            2_000,
        );
        assert_eq!(r4.status, MeshCommandStatus::Rejected);
        assert_eq!(r4.reason_code, "remote-policy-revision-mismatch");

        // 5. Valid SetMode with matching expected_policy_revision -> Applied & bumps revision.
        let r5 = core.execute_remote_command(
            make_cmd(
                "cmd-0000000000000005",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetMode {
                    mode: "work".to_owned(),
                },
                10_000,
                Some(current_rev),
            ),
            2_000,
        );
        assert_eq!(r5.status, MeshCommandStatus::Applied);
        assert_eq!(core.config().user_mode, UserMode::Work);
        assert_eq!(r5.observed_policy_revision, Some(current_rev + 1));

        // 6. Duplicate command_id -> idempotent cached receipt, no second revision bump.
        let r5_dup = core.execute_remote_command(
            make_cmd(
                "cmd-0000000000000005",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetMode {
                    mode: "gaming".to_owned(),
                },
                10_000,
                None,
            ),
            2_100,
        );
        assert_eq!(r5_dup, r5);
        assert_eq!(core.config().user_mode, UserMode::Work);
        assert_eq!(core.snapshot().policy_revision, current_rev + 1);

        // 7. Local Zen precedence blocks remote SetMode.
        let r6 = core.execute_remote_command(
            make_cmd(
                "cmd-0000000000000006",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetZen { enabled: true },
                10_000,
                None,
            ),
            2_200,
        );
        assert_eq!(r6.status, MeshCommandStatus::Applied);
        assert_eq!(core.config().zen, ZenOverride::Enabled);

        let r7 = core.execute_remote_command(
            make_cmd(
                "cmd-0000000000000007",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetMode {
                    mode: "force-ci".to_owned(),
                },
                10_000,
                None,
            ),
            2_300,
        );
        assert_eq!(r7.status, MeshCommandStatus::Rejected);
        assert_eq!(r7.reason_code, "local-zen-precedence");

        // 7b. Locally-enabled Zen CANNOT be disabled remotely (local-zen-precedence)!
        core.handle_command(AgentCommand::SetZen {
            zen: ZenOverride::Enabled,
        })
        .unwrap();
        let r_local_zen_off = core.execute_remote_command(
            make_cmd(
                "cmd-000000000000000c",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetZen { enabled: false },
                10_000,
                None,
            ),
            2_350,
        );
        assert_eq!(r_local_zen_off.status, MeshCommandStatus::Rejected);
        assert_eq!(r_local_zen_off.reason_code, "local-zen-precedence");
        assert_eq!(core.config().zen, ZenOverride::Enabled);
        // Disable local Zen locally, then verify remote-enabled Zen CAN be turned off remotely.
        core.handle_command(AgentCommand::SetZen {
            zen: ZenOverride::Disabled,
        })
        .unwrap();
        core.execute_remote_command(
            make_cmd(
                "cmd-000000000000000d",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetZen { enabled: true },
                10_000,
                None,
            ),
            2_360,
        );
        assert_eq!(core.config().zen, ZenOverride::Enabled);

        // 8. Disable remote-enabled Zen, then enable HardSafety Unsafe -> blocks remote ForceCi.
        let r8_zen_off = core.execute_remote_command(
            make_cmd(
                "cmd-0000000000000008",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetZen { enabled: false },
                10_000,
                None,
            ),
            2_400,
        );
        assert_eq!(r8_zen_off.status, MeshCommandStatus::Applied);
        assert_eq!(core.config().zen, ZenOverride::Disabled);
        core.observation.hard_safety = HardSafetyState::Unsafe;
        let r8 = core.execute_remote_command(
            make_cmd(
                "cmd-0000000000000009",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetMode {
                    mode: "force-ci".to_owned(),
                },
                10_000,
                None,
            ),
            2_500,
        );
        assert_eq!(r8.status, MeshCommandStatus::Rejected);
        assert_eq!(r8.reason_code, "local-hard-safety-precedence");

        // 9. SetResourceControl & RequestNaturalDrain apply cleanly without killing workers.
        let r9 = core.execute_remote_command(
            make_cmd(
                "cmd-000000000000000a",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::SetResourceControl { enabled: true },
                10_000,
                None,
            ),
            2_600,
        );
        assert_eq!(r9.status, MeshCommandStatus::Applied);
        assert!(core.config().resource_policy.enabled);

        let r10 = core.execute_remote_command(
            make_cmd(
                "cmd-000000000000000b",
                "node-1234abcd5678ef90",
                MeshRemoteCommandKind::RequestNaturalDrain,
                10_000,
                None,
            ),
            2_700,
        );
        assert_eq!(r10.status, MeshCommandStatus::Applied);
        assert_eq!(core.config().user_mode, UserMode::Maintenance);
        assert_eq!(r10.observed_allow_new_work, Some(false));
    }
}
