//! Ordinary-user runtime for the persistent Windows Agent.
//!
//! Development execution requires an explicit sandbox root and never controls
//! a runner. Installed execution requires an explicit, ledger-verified install
//! root and uses the accepted admission binding when one is configured.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicIsize, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use tray_icon::{
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu},
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

use crate::{
    ActivityWorkloadProbe, AdmissionAgentReconciler, AdmissionControlSnapshot, AdmissionController,
    AdmissionDecision, AgentCommand, AgentCore, AgentHealth, AgentObservation, AgentObserver,
    AgentReconciler, AgentResponse, AgentSnapshot, AuthoritativeMultiRunnerLifecycleBackend,
    BuildProvenance, DesiredAdmissionState, DoctorCheck, DoctorReport, DoctorStatus,
    EffectiveLocale, EffectiveTheme, ExecutionIdentityEvidence, FileConfigStore, HardSafetyState,
    HostSnapshot, HostSource, Installation, IpcEndpoint, IpcServer, LanguagePreference, LinkKind,
    LinkSnapshot, LinkState, LiveScmExecutionGate, LocalAgentTransport,
    MultiRunnerLifecycleBackend, NativeTrayEventLoop, OfficialRunnerObserver, OwnershipEvidence,
    PrivilegedScmHelper, ProcessListProbe, ReasonCode, RunnerPhase, ThemePreference, TrayIconGlyph,
    TrayMenuEntry, TrayMenuId, TrayMenuItem, TrayRender, TrayUiUpdate, UserActivityProbe,
    WindowsGithubAdmissionBackend, WindowsHostSource, WindowsProcessSource, WindowsRunnerSource,
    WindowsScmBackend, WindowsSteamAppIdSource, WindowsUserActivitySource,
    WindowsUserSessionSupervisorAdapter,
};

/// Reconstructable smoke evidence persisted only under the selected runtime
/// state root. The profile booleans prevent a development launch from being
/// mistaken for an installed runtime.
#[derive(Serialize)]
struct RuntimeEvidence {
    development_test_runtime: bool,
    installed_runtime: bool,
    desktop_tray_external: bool,
    native_tray_initialized: bool,
    native_icon_registered: bool,
    native_event_loop_alive: bool,
    pipe_server_reachable: bool,
    tray_refreshes: u64,
    theme: ThemePreference,
    effective_theme: EffectiveTheme,
    language: LanguagePreference,
    effective_locale: EffectiveLocale,
    menu_hints_enabled: bool,
}

/// Reconstructable runtime readiness facts used only to extend the development
/// Agent's doctor output. These facts never grant runner-control authority.
struct RuntimeReadiness {
    native_tray_ready: AtomicBool,
    desktop_tray_external: AtomicBool,
    runner_observer_configured: bool,
    supervisor_adapter_ready: bool,
    runner_control_configured: bool,
}

impl RuntimeReadiness {
    fn from_runner_home(runner_home: Option<&Path>, runner_control_configured: bool) -> Self {
        let runner_observer_configured = runner_home.is_some_and(Path::is_dir);
        let supervisor_adapter_ready = runner_home.is_some_and(|home| {
            WindowsUserSessionSupervisorAdapter::for_runner_home(home).readiness()
                == crate::WindowsSupervisorReadiness::Ready
        });
        Self {
            native_tray_ready: AtomicBool::new(false),
            desktop_tray_external: AtomicBool::new(false),
            runner_observer_configured,
            supervisor_adapter_ready,
            runner_control_configured,
        }
    }
}

pub enum RuntimeReconciler {
    Unconfigured(NoRunnerControl),
    Configured(Box<AdmissionAgentReconciler<WindowsGithubAdmissionBackend>>),
}

impl AgentReconciler for RuntimeReconciler {
    fn reconcile(
        &mut self,
        decision: &AdmissionDecision,
        observation: &AgentObservation,
    ) -> Result<AdmissionControlSnapshot, String> {
        match self {
            Self::Unconfigured(reconciler) => reconciler.reconcile(decision, observation),
            Self::Configured(reconciler) => reconciler.reconcile(decision, observation),
        }
    }
}

pub type RuntimeCore = AgentCore<RuntimeObserver, RuntimeReconciler, FileConfigStore>;

/// Starts the development-only Agent. `development_root` must be a caller-owned
/// sandbox path; no default is intentionally provided.
pub fn run_development_agent(
    development_root: PathBuf,
    runner_home: Option<PathBuf>,
    process_probe_names: Vec<String>,
) -> Result<(), AgentRunError> {
    fs::create_dir_all(&development_root)
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    let observer = RuntimeObserver::new(runner_home, process_probe_names);
    run_agent(
        development_root.join("config.json"),
        development_root,
        observer,
        RuntimeReconciler::Unconfigured(NoRunnerControl),
        None,
        true,
        None,
    )
}

/// Starts only the active executable from an explicit, ledger-verified
/// installation. An absent binding produces a safe unconfigured runtime; a
/// present binding enables the accepted exact-runner admission controller.
pub fn run_installed_agent(install_root: PathBuf) -> Result<(), AgentRunError> {
    let install_root = install_root
        .canonicalize()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    let installation = Installation::new(install_root);
    let _active_agent = installation
        .active_agent_path()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?
        .canonicalize()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    let stable_agent = installation
        .stable_agent_entry()
        .canonicalize()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    let current_agent = std::env::current_exe()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?
        .canonicalize()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    if stable_agent != current_agent {
        return Err(AgentRunError::Startup(
            "installed Agent is not the ledger-owned stable executable".to_owned(),
        ));
    }
    let stable_desktop = installation
        .active_desktop_path()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?
        .map(|_| installation.stable_desktop_entry());
    let binding = installation
        .runtime_binding()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    let (observer, reconciler, _admission_coord) = match binding {
        Some(ref binding) => {
            let backend = crate::windows_github_admission_backend(binding.admission.clone())
                .map_err(|error| AgentRunError::Startup(error.to_string()))?;
            let observer = RuntimeObserver::new_bound(
                &binding.local,
                &binding.admission,
                binding.process_probe_executables.clone(),
            );
            let coord = Arc::new(crate::BoundRunnerAdmissionCoordinator::new(
                binding.admission.scope.clone(),
                binding.admission.runner_id,
                backend,
            ));
            (
                observer,
                RuntimeReconciler::Configured(Box::new(AdmissionAgentReconciler::new(
                    AdmissionController::new(
                        crate::windows_github_admission_backend(binding.admission.clone())
                            .map_err(|error| AgentRunError::Startup(error.to_string()))?,
                    ),
                ))),
                Some(coord as Arc<dyn crate::MultiRunnerAdmissionCoordinator>),
            )
        }
        None => (
            RuntimeObserver::new(None, Vec::new()),
            RuntimeReconciler::Unconfigured(NoRunnerControl),
            None,
        ),
    };
    let state_root = installation.agent_state_dir();
    let state_guards = crate::installation::guard_existing_directories(&state_root)
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    fs::create_dir_all(&state_root).map_err(|error| AgentRunError::Startup(error.to_string()))?;
    state_guards
        .verify()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    if crate::installation::is_reparse_point(&state_root)
        .map_err(|error| AgentRunError::Startup(error.to_string()))?
    {
        return Err(AgentRunError::Startup(
            "installed Agent state root is a reparse point".to_owned(),
        ));
    }
    let build = build_provenance();
    let context =
        crate::windows_scm_executor::HostExecutionContext::resolve_for_installed_runtime(&build)
            .map_err(|error| {
                AgentRunError::Startup(format!("failed to resolve execution context: {error}"))
            })?;
    let authoritative_backend = Arc::new(
        AuthoritativeMultiRunnerLifecycleBackend::new(
            PrivilegedScmHelper::new(
                WindowsScmBackend::mutation_inert(),
                LiveScmExecutionGate::CLOSED,
            )
            .with_context(context),
        )
        .with_session_coordinator(Arc::new(crate::StandardSessionCoordinator::new(
            Arc::new(crate::GatedUserSessionProcessTransport::closed()),
        ))),
    );

    run_agent_internal(
        installation.agent_config_path(),
        state_root,
        observer,
        reconciler,
        Some(authoritative_backend),
        false,
        binding.as_ref(),
        Duration::from_secs(5),
        stable_desktop,
    )
}

/// Common assembly entry point for installed AgentCore.
///
/// Attaches config store, file registry store, build provenance, read-only runner discovery,
/// and the multi-runner lifecycle backend (when configured).
pub fn assemble_installed_core(
    config_path: PathBuf,
    observer: RuntimeObserver,
    reconciler: RuntimeReconciler,
    multi_runner_backend: Option<Arc<dyn MultiRunnerLifecycleBackend>>,
) -> Result<RuntimeCore, String> {
    let store = FileConfigStore::new(config_path.clone());
    let registry_path = config_path
        .parent()
        .map(|parent| parent.join("runners-registry.json"))
        .unwrap_or_else(|| PathBuf::from("runners-registry.json"));
    let build = build_provenance();
    let mut core = AgentCore::with_registry_store(
        observer,
        reconciler,
        store,
        build.clone(),
        Box::new(crate::FileRegistryStore::new(registry_path)),
    )
    .map_err(|error| error.to_string())?;

    // In real installation assembly, obtain and pass the trusted execution context.
    let context = if let Some(ref backend) = multi_runner_backend {
        backend.execution_context().or_else(|| {
            crate::windows_scm_executor::HostExecutionContext::resolve_for_installed_runtime(&build)
                .ok()
        })
    } else {
        crate::windows_scm_executor::HostExecutionContext::resolve_for_installed_runtime(&build)
            .ok()
    };
    if let Some(ctx) = context {
        core.set_execution_context(ctx);
    }

    if let Some(backend) = multi_runner_backend {
        core.set_multi_runner_backend(backend);
    }
    let ledger_path = config_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(|parent| parent.join("budget-ledger.json"))
        .unwrap_or_else(|| PathBuf::from(".").join("budget-ledger.json"));
    core.attach_budget_ledger_path(ledger_path);
    Ok(core)
}

/// Explicit sandbox configuration for running the installed Agent in test/qualification environments.
#[derive(Clone)]
pub struct InstalledAgentSandboxConfig {
    pub install_root: PathBuf,
    pub ipc_endpoint: IpcEndpoint,
    pub multi_runner_backend: Option<Arc<dyn MultiRunnerLifecycleBackend>>,
    pub discovery_report: Option<crate::DiscoveryReport>,
    pub poll_interval: Duration,
    pub enable_periodic_scheduler: bool,
}

#[cfg(windows)]
pub(crate) fn cancel_thread_io(thread_handle: isize) -> bool {
    if thread_handle != 0 {
        let ret = unsafe {
            windows_sys::Win32::System::IO::CancelSynchronousIo(
                thread_handle as windows_sys::Win32::Foundation::HANDLE,
            )
        };
        ret != 0
    } else {
        false
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum ShutdownError {
    Incomplete {
        pipe_timed_out: bool,
        poll_timed_out: bool,
        elapsed_ms: u128,
    },
}

impl std::fmt::Display for ShutdownError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Incomplete {
                pipe_timed_out,
                poll_timed_out,
                elapsed_ms,
            } => write!(
                f,
                "shutdown-incomplete: pipe_timed_out={pipe_timed_out}, poll_timed_out={poll_timed_out}, elapsed_ms={elapsed_ms}"
            ),
        }
    }
}

impl std::error::Error for ShutdownError {}

/// Owned session holding background runtime thread handles for the installed production agent.
///
/// Ensures callers retain recovery ownership of background thread handles even when shutdown
/// exceeds the configured deadline, preventing silent thread leakage, detached workers, or false
/// clean-shutdown reports.
pub struct InstalledAgentRuntimeSession {
    state_root: PathBuf,
    exit: Arc<RuntimeExitState>,
    endpoint: IpcEndpoint,
    pub pipe_thread: Option<thread::JoinHandle<()>>,
    pub periodic_thread: Option<thread::JoinHandle<()>>,
    #[cfg(windows)]
    pub pipe_native_handle: Arc<AtomicIsize>,
}

impl InstalledAgentRuntimeSession {
    pub fn new(
        state_root: PathBuf,
        exit: Arc<RuntimeExitState>,
        endpoint: IpcEndpoint,
        pipe_thread: thread::JoinHandle<()>,
        periodic_thread: thread::JoinHandle<()>,
        #[cfg(windows)] pipe_native_handle: Arc<AtomicIsize>,
    ) -> Self {
        Self {
            state_root,
            exit,
            endpoint,
            pipe_thread: Some(pipe_thread),
            periodic_thread: Some(periodic_thread),
            #[cfg(windows)]
            pipe_native_handle,
        }
    }

    /// Performs graceful shutdown with bounded deadline, preserving thread handles on timeout.
    pub fn shutdown(&mut self, timeout: Duration) -> Result<(), ShutdownError> {
        shutdown_runtime_threads(
            &self.state_root,
            &self.exit,
            &self.endpoint,
            &mut self.pipe_thread,
            &mut self.periodic_thread,
            #[cfg(windows)]
            &self.pipe_native_handle,
            timeout,
        )
    }

    /// Inspects whether all background threads have been safely joined.
    pub fn is_completely_shutdown(&self) -> bool {
        self.pipe_thread.is_none() && self.periodic_thread.is_none()
    }

    /// Inspects whether any background threads remain unjoined.
    pub fn has_unjoined_threads(&self) -> bool {
        !self.is_completely_shutdown()
    }

    /// Whether the background IPC pipe listener thread handle is currently held.
    pub fn has_pipe_thread(&self) -> bool {
        self.pipe_thread.is_some()
    }

    /// Whether the background periodic scheduler thread handle is currently held.
    pub fn has_periodic_thread(&self) -> bool {
        self.periodic_thread.is_some()
    }

    /// Reads the current recorded runtime stage if present.
    pub fn stage(&self) -> Option<String> {
        let stage_file = self.state_root.join("runtime-stage.txt");
        fs::read_to_string(stage_file)
            .ok()
            .map(|s| s.trim().to_string())
    }
}

impl std::fmt::Debug for InstalledAgentRuntimeSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstalledAgentRuntimeSession")
            .field("state_root", &self.state_root)
            .field("endpoint", &self.endpoint)
            .field("has_pipe_thread", &self.pipe_thread.is_some())
            .field("has_periodic_thread", &self.periodic_thread.is_some())
            .finish()
    }
}

/// Typed error for Agent runtime execution that preserves recoverable session ownership.
#[derive(Debug)]
pub enum AgentRunError {
    Startup(String),
    TrayLoop(String),
    ShutdownIncomplete {
        source: ShutdownError,
        session: Box<InstalledAgentRuntimeSession>,
    },
}

impl std::fmt::Display for AgentRunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Startup(e) => write!(f, "startup failed: {e}"),
            Self::TrayLoop(e) => write!(f, "tray loop failed: {e}"),
            Self::ShutdownIncomplete { source, .. } => {
                write!(f, "shutdown incomplete: {source}")
            }
        }
    }
}

impl std::error::Error for AgentRunError {}

impl AgentRunError {
    pub fn into_incomplete_session(self) -> Option<InstalledAgentRuntimeSession> {
        match self {
            Self::ShutdownIncomplete { session, .. } => Some(*session),
            _ => None,
        }
    }
}

/// Typed disposition of the outermost Agent entrypoint.
#[derive(Debug)]
pub enum EntrypointExit {
    /// Agent started, ran, and shut down cleanly.
    Success,
    /// Initial shutdown was incomplete, but outer recovery join succeeded.
    ShutdownRecovered(Box<InstalledAgentRuntimeSession>),
    /// Startup failed before the event loop started.
    StartupError(String),
    /// The tray event loop encountered an unrecoverable failure.
    TrayLoopError(String),
    /// Initial shutdown was incomplete and recovery join also failed to join all threads.
    ShutdownStillIncomplete {
        source: ShutdownError,
        session: Box<InstalledAgentRuntimeSession>,
    },
}

impl EntrypointExit {
    /// Returns the process exit code for this entrypoint disposition.
    /// Clean execution and successful recovery exit with 0; errors and incomplete shutdown exit with 2.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Success | Self::ShutdownRecovered(_) => 0,
            Self::StartupError(_)
            | Self::TrayLoopError(_)
            | Self::ShutdownStillIncomplete { .. } => 2,
        }
    }

    /// Whether the outcome represents successful execution or recovery.
    pub fn is_success(&self) -> bool {
        self.exit_code() == 0
    }
}

/// Outermost entrypoint result handler shared between `runnermesh-agent` main and tests.
///
/// Handles `ShutdownIncomplete` by taking ownership of the uncompleted session, attempting
/// recovery shutdown within `recovery_timeout`, and only declaring success if all background
/// threads join cleanly.
pub fn handle_agent_entrypoint_result(
    result: Result<(), AgentRunError>,
    recovery_timeout: Duration,
) -> EntrypointExit {
    match result {
        Ok(()) => EntrypointExit::Success,
        Err(AgentRunError::Startup(error)) => {
            eprintln!("runnermesh-agent: startup failed: {error}");
            EntrypointExit::StartupError(error)
        }
        Err(AgentRunError::TrayLoop(error)) => {
            eprintln!("runnermesh-agent: tray loop failed: {error}");
            EntrypointExit::TrayLoopError(error)
        }
        Err(AgentRunError::ShutdownIncomplete {
            source,
            mut session,
        }) => {
            eprintln!(
                "runnermesh-agent: initial shutdown incomplete ({source}); attempting recovery join"
            );
            match session.shutdown(recovery_timeout) {
                Ok(()) => {
                    eprintln!("runnermesh-agent: shutdown recovery succeeded; all threads joined");
                    EntrypointExit::ShutdownRecovered(session)
                }
                Err(recovery_error) => {
                    eprintln!(
                        "runnermesh-agent: shutdown recovery failed ({recovery_error}); unjoined threads preserved"
                    );
                    EntrypointExit::ShutdownStillIncomplete {
                        source: recovery_error,
                        session,
                    }
                }
            }
        }
    }
}

/// Finishes an Agent runtime session by executing bounded graceful shutdown and mapping
/// the tray loop result.
///
/// If shutdown exceeds the specified timeout, returns `Err(AgentRunError::ShutdownIncomplete)`
/// retaining the session and all its unjoined thread handles for outer recovery.
pub fn finish_agent_session(
    mut session: InstalledAgentRuntimeSession,
    tray_result: Result<(), String>,
    shutdown_timeout: Duration,
) -> Result<(), AgentRunError> {
    let shutdown_res = session.shutdown(shutdown_timeout);
    if let Err(source) = shutdown_res {
        eprintln!("[installed_agent] ERROR: shutdown incomplete: {source}");
        return Err(AgentRunError::ShutdownIncomplete {
            source,
            session: Box::new(session),
        });
    }
    tray_result.map_err(AgentRunError::TrayLoop)
}

/// Running handle to a sandboxed installed Agent runtime driven via IPC and polling loop.
pub struct RunningInstalledAgentSandbox {
    core: Arc<Mutex<RuntimeCore>>,
    exit: Arc<RuntimeExitState>,
    endpoint: IpcEndpoint,
    state_root: PathBuf,
    pipe_thread: Option<thread::JoinHandle<()>>,
    poll_thread: Option<thread::JoinHandle<()>>,
    #[cfg(windows)]
    pipe_thread_native_handle: Arc<AtomicIsize>,
}

/// Bounded graceful shutdown of background IPC listener and polling loops.
///
/// Shared between installed production runtime (`run_agent`) and qualification sandbox.
/// Cancels synchronous pipe I/O, probes named pipe listener to wake it, and joins threads
/// within `timeout`. If any thread exceeds the deadline, leaves the remaining handle intact
/// and returns `Err(ShutdownError::Incomplete)` so the caller retains recoverable ownership.
pub fn shutdown_runtime_threads(
    state_root: &Path,
    exit: &Arc<RuntimeExitState>,
    endpoint: &IpcEndpoint,
    pipe_thread: &mut Option<thread::JoinHandle<()>>,
    poll_thread: &mut Option<thread::JoinHandle<()>>,
    #[cfg(windows)] pipe_thread_native_handle: &Arc<AtomicIsize>,
    timeout: std::time::Duration,
) -> Result<(), ShutdownError> {
    println!("[runtime:shutdown] stage=shutdown-started");
    let _ = write_runtime_stage(state_root, "shutdown-started");
    exit.requested.store(true, Ordering::Release);

    #[cfg(windows)]
    let native_handle = pipe_thread_native_handle.load(Ordering::Acquire);

    // Phase 1: Cancel any synchronous I/O on pipe thread (ConnectNamedPipe)
    #[cfg(windows)]
    if native_handle != 0 {
        let cancelled = cancel_thread_io(native_handle);
        println!("[runtime:shutdown] stage=pipe-io-cancelled cancelled={cancelled}");
        let _ = write_runtime_stage(state_root, "pipe-io-cancelled");
    }

    // Phase 2: Wake listener via named pipe connection probe
    #[cfg(windows)]
    {
        let woken = crate::ipc::wake_listener(endpoint);
        println!(
            "[runtime:shutdown] stage=pipe-listener-woken ok={}",
            woken.is_ok()
        );
        let _ = write_runtime_stage(state_root, "pipe-listener-woken");
    }

    let start = std::time::Instant::now();

    // Phase 3: Bounded reclamation of pipe thread
    let mut pipe_joined = true;
    if let Some(ref handle) = pipe_thread {
        while !handle.is_finished() && start.elapsed() < timeout {
            #[cfg(windows)]
            {
                let nh = pipe_thread_native_handle.load(Ordering::Acquire);
                if nh != 0 {
                    let _ = cancel_thread_io(nh);
                }
                let _ = crate::ipc::wake_listener(endpoint);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        if handle.is_finished() {
            let handle = pipe_thread.take().unwrap();
            let _ = handle.join();
            println!(
                "[runtime:shutdown] stage=pipe-thread-joined elapsed_ms={}",
                start.elapsed().as_millis()
            );
            let _ = write_runtime_stage(state_root, "pipe-thread-joined");
        } else {
            eprintln!("[runtime:shutdown] ERROR: pipe_thread failed to exit within timeout; preserving handle for recovery");
            let _ = write_runtime_stage(state_root, "pipe-thread-deadline-exceeded");
            pipe_joined = false;
        }
    }

    // Phase 4: Bounded reclamation of poll thread
    let mut poll_joined = true;
    if let Some(ref handle) = poll_thread {
        let poll_start = std::time::Instant::now();
        while !handle.is_finished() && start.elapsed() < timeout {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        if handle.is_finished() {
            let handle = poll_thread.take().unwrap();
            let _ = handle.join();
            println!(
                "[runtime:shutdown] stage=poll-thread-joined elapsed_ms={}",
                poll_start.elapsed().as_millis()
            );
            let _ = write_runtime_stage(state_root, "poll-thread-joined");
        } else {
            eprintln!("[runtime:shutdown] ERROR: poll_thread failed to exit within timeout; preserving handle for recovery");
            let _ = write_runtime_stage(state_root, "poll-thread-deadline-exceeded");
            poll_joined = false;
        }
    }

    if !pipe_joined || !poll_joined {
        eprintln!("[runtime:shutdown] stage=shutdown-incomplete");
        let _ = write_runtime_stage(state_root, "shutdown-incomplete");
        return Err(ShutdownError::Incomplete {
            pipe_timed_out: !pipe_joined,
            poll_timed_out: !poll_joined,
            elapsed_ms: start.elapsed().as_millis(),
        });
    }

    println!(
        "[runtime:shutdown] stage=shutdown-complete total_elapsed_ms={}",
        start.elapsed().as_millis()
    );
    let _ = write_runtime_stage(state_root, "shutdown-complete");
    Ok(())
}

impl RunningInstalledAgentSandbox {
    /// Returns the current snapshot from the running AgentCore.
    pub fn snapshot(&self) -> AgentSnapshot {
        self.core.lock().unwrap().snapshot()
    }

    /// Inspects whether the exit state has been requested.
    pub fn is_exit_requested(&self) -> bool {
        self.exit.requested.load(Ordering::Acquire)
    }

    /// Returns the IPC endpoint bound by this sandbox.
    pub fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    /// Accesses the underlying AgentCore for qualification inspection.
    pub fn core(&self) -> &Arc<Mutex<RuntimeCore>> {
        &self.core
    }

    /// Fault injection helper for qualification: attaches an uncompleted thread to simulate
    /// a worker or background loop that is still finishing work when shutdown is invoked.
    pub fn attach_slow_worker_for_test(
        &mut self,
        duration: std::time::Duration,
    ) -> std::sync::mpsc::Sender<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.poll_thread = Some(thread::spawn(move || {
            let _ = rx.recv_timeout(duration);
        }));
        tx
    }

    /// Returns the state directory of this sandbox.
    pub fn state_root(&self) -> &Path {
        &self.state_root
    }

    /// Reads the current recorded runtime stage if present.
    pub fn stage(&self) -> Option<String> {
        let stage_file = self.state_root.join("runtime-stage.txt");
        fs::read_to_string(stage_file)
            .ok()
            .map(|s| s.trim().to_string())
    }

    /// Inspects whether all background threads have been safely joined.
    pub fn is_completely_shutdown(&self) -> bool {
        self.pipe_thread.is_none() && self.poll_thread.is_none()
    }

    /// Performs graceful shutdown of the background pipe and polling threads.
    ///
    /// Wakes up or cancels any blocking `ConnectNamedPipe` waiting on the pipe thread,
    /// marks exit requested, and reclaims all thread handles within a bounded duration.
    /// Retains recoverable ownership on incomplete shutdown.
    pub fn shutdown(&mut self) -> Result<(), ShutdownError> {
        self.shutdown_with_timeout(std::time::Duration::from_secs(5))
    }

    /// Performs graceful shutdown with a caller-specified upper bound duration.
    ///
    /// If all threads terminate within `timeout`, returns `Ok(())` and writes `shutdown-complete`.
    /// If any thread fails to exit within `timeout`, the handle is preserved, `shutdown-incomplete`
    /// is written, and `Err(ShutdownError::Incomplete)` is returned, allowing the caller to retain
    /// recoverable control authority without dropping or leaking threads.
    pub fn shutdown_with_timeout(
        &mut self,
        timeout: std::time::Duration,
    ) -> Result<(), ShutdownError> {
        shutdown_runtime_threads(
            &self.state_root,
            &self.exit,
            &self.endpoint,
            &mut self.pipe_thread,
            &mut self.poll_thread,
            #[cfg(windows)]
            &self.pipe_thread_native_handle,
            timeout,
        )
    }
}

/// Spawns the authentic periodic observation, decision, reconciliation, and multi-runner
/// dispatch loop shared by installed production and sandboxed test execution.
pub(crate) fn spawn_periodic_loop(
    core: Arc<Mutex<RuntimeCore>>,
    exit: Arc<RuntimeExitState>,
    interval: Duration,
    discovery_interval: Duration,
    snapshot_sender: Option<Sender<AgentSnapshot>>,
    legacy_runner_control_configured: bool,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut next_scan = Instant::now() + discovery_interval;
        let mut scan = None;
        while !exit.requested.load(Ordering::Acquire) {
            thread::sleep(interval);
            if exit.requested.load(Ordering::Acquire) {
                break;
            }
            if let Ok(mut core) = core.lock() {
                if let Some(receiver) = &scan {
                    match mpsc::Receiver::try_recv(receiver) {
                        Ok(result) => {
                            let outcome = core.finish_inventory_scan(result);
                            scan = None;
                            if matches!(
                                outcome,
                                crate::runner_inventory::InventoryScanOutcome::Superseded
                            ) {
                                // A retry or candidate-set change discarded this
                                // generation; collect again on the next tick.
                                next_scan = Instant::now();
                            }
                        }
                        Err(mpsc::TryRecvError::Disconnected) => scan = None,
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                }
                if Instant::now() >= next_scan && scan.is_none() {
                    next_scan = Instant::now() + discovery_interval;
                    if let Some(input) = core.inventory_discovery_input() {
                        let (sender, receiver) = mpsc::channel();
                        if thread::Builder::new()
                            .name("runner-inventory".into())
                            .spawn(move || {
                                let _ = sender.send(input.collect());
                            })
                            .is_ok()
                        {
                            scan = Some(receiver);
                        }
                    }
                }
                if let Ok(snapshot) = core.observe_decide_reconcile() {
                    if exit.after_drain.load(Ordering::Acquire)
                        && should_complete_pending_exit_after_drain(
                            &snapshot,
                            core.has_runner_control_authority(legacy_runner_control_configured),
                        )
                    {
                        exit.requested.store(true, Ordering::Release);
                    }
                    if let Some(ref sender) = snapshot_sender {
                        let _ = sender.send(snapshot);
                    }
                }
            }
        }
        if let Ok(mut core) = core.lock() {
            core.flush_budget_ledger();
        }
    })
}

/// Starts an installed Agent runtime under explicit sandbox configuration.
///
/// Drives the runtime through the actual installed startup path:
/// 1. Prepares config, registry, and state paths within the explicit `install_root`.
/// 2. Assembles the installed AgentCore with attached multi-runner lifecycle backend and discovery report.
/// 3. Binds the real IPC server on the explicit `ipc_endpoint`.
/// 4. Spawns the authentic `spawn_pipe_loop` thread for receiving typed IPC commands.
/// 5. Spawns the authentic periodic polling loop running `observe_decide_reconcile`.
pub fn start_installed_agent_sandbox(
    config: InstalledAgentSandboxConfig,
) -> Result<RunningInstalledAgentSandbox, String> {
    start_agent_sandbox(
        config,
        crate::runner_inventory::DISCOVERY_INTERVAL,
        false,
        RuntimeObserver::new(None, Vec::new()),
    )
}

/// Runs read-only live inventory against a new sandbox root. The ordinary
/// user's runtime keeps its normal discovery interval and IPC endpoint.
pub fn start_inventory_observation_sandbox(
    install_root: PathBuf,
    ipc_endpoint: IpcEndpoint,
    discovery_interval: Duration,
) -> Result<RunningInstalledAgentSandbox, String> {
    let mut entries = fs::read_dir(&install_root)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    entries.sort_by_key(|entry| entry.file_name());
    let seed_only = matches!(
        entries.as_slice(),
        [entry] if entry.file_name() == *"seed-runner-inventory.json" && entry.path().is_file()
    );
    if !entries.is_empty() && !seed_only {
        return Err(
            "inventory observation requires a new empty sandbox root or only seed-runner-inventory.json"
                .into(),
        );
    }
    start_agent_sandbox(
        InstalledAgentSandboxConfig {
            install_root,
            ipc_endpoint,
            multi_runner_backend: None,
            discovery_report: None,
            poll_interval: Duration::from_millis(250),
            enable_periodic_scheduler: true,
        },
        discovery_interval,
        true,
        RuntimeObserver::new(None, Vec::new()),
    )
}

fn start_agent_sandbox(
    config: InstalledAgentSandboxConfig,
    discovery_interval: Duration,
    inventory_cache: bool,
    observer: RuntimeObserver,
) -> Result<RunningInstalledAgentSandbox, String> {
    let state_root = config.install_root.join("agent_state");
    fs::create_dir_all(&state_root).map_err(|error| error.to_string())?;
    let config_path = config.install_root.join("config.json");
    let seed_cache = config.install_root.join("seed-runner-inventory.json");
    if inventory_cache && seed_cache.is_file() {
        fs::copy(&seed_cache, state_root.join("runner-inventory.json"))
            .map_err(|error| error.to_string())?;
        let _ = fs::remove_file(&seed_cache);
    }

    let reconciler = RuntimeReconciler::Unconfigured(NoRunnerControl::new());
    let mut core = assemble_installed_core(
        config_path,
        observer,
        reconciler,
        config.multi_runner_backend,
    )?;
    core.bind_owner_authorization_ledger(&state_root);
    core.bind_host_activity_hint(&state_root);
    if inventory_cache {
        core.bind_inventory_cache(&state_root);
    }
    if let Some(discovery) = config.discovery_report {
        core.set_runner_discovery(discovery);
    }

    let endpoint = config.ipc_endpoint.clone();
    let server = IpcServer::bind(config.ipc_endpoint).map_err(|error| error.to_string())?;
    let _ = core
        .observe_decide_reconcile()
        .map_err(|error| error.to_string())?;

    let core = Arc::new(Mutex::new(core));
    let exit = Arc::new(RuntimeExitState::default());
    let readiness = Arc::new(RuntimeReadiness::from_runner_home(None, false));
    let (snapshot_sender, _snapshot_receiver) = mpsc::channel();

    #[cfg(windows)]
    let pipe_thread_native_handle = Arc::new(AtomicIsize::new(0));

    let pipe_thread = spawn_pipe_loop(
        server,
        Arc::clone(&core),
        Arc::clone(&exit),
        readiness,
        snapshot_sender,
        false,
        #[cfg(windows)]
        Arc::clone(&pipe_thread_native_handle),
    );

    let poll_thread = if config.enable_periodic_scheduler {
        Some(spawn_periodic_loop(
            Arc::clone(&core),
            Arc::clone(&exit),
            config.poll_interval,
            discovery_interval,
            None,
            false,
        ))
    } else {
        None
    };

    Ok(RunningInstalledAgentSandbox {
        core,
        exit,
        endpoint,
        state_root,
        pipe_thread: Some(pipe_thread),
        poll_thread,
        #[cfg(windows)]
        pipe_thread_native_handle,
    })
}

pub fn run_agent(
    config_path: PathBuf,
    runtime_state_root: PathBuf,
    observer: RuntimeObserver,
    reconciler: RuntimeReconciler,
    multi_runner_backend: Option<Arc<dyn MultiRunnerLifecycleBackend>>,
    development_controls: bool,
    runtime_binding: Option<&crate::InstalledRuntimeBinding>,
) -> Result<(), AgentRunError> {
    run_agent_with_shutdown_timeout(
        config_path,
        runtime_state_root,
        observer,
        reconciler,
        multi_runner_backend,
        development_controls,
        runtime_binding,
        Duration::from_secs(5),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_agent_with_shutdown_timeout(
    config_path: PathBuf,
    runtime_state_root: PathBuf,
    observer: RuntimeObserver,
    reconciler: RuntimeReconciler,
    multi_runner_backend: Option<Arc<dyn MultiRunnerLifecycleBackend>>,
    development_controls: bool,
    runtime_binding: Option<&crate::InstalledRuntimeBinding>,
    shutdown_timeout: Duration,
) -> Result<(), AgentRunError> {
    let stable_desktop = if development_controls {
        None
    } else {
        runtime_state_root
            .parent()
            .and_then(Path::parent)
            .map(|root| root.join("bin").join("runnermesh-desktop.exe"))
            .filter(|candidate| {
                candidate.is_file()
                    && !crate::installation::is_reparse_point(candidate).unwrap_or(true)
            })
    };
    run_agent_internal(
        config_path,
        runtime_state_root,
        observer,
        reconciler,
        multi_runner_backend,
        development_controls,
        runtime_binding,
        shutdown_timeout,
        stable_desktop,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_agent_internal(
    config_path: PathBuf,
    runtime_state_root: PathBuf,
    observer: RuntimeObserver,
    reconciler: RuntimeReconciler,
    multi_runner_backend: Option<Arc<dyn MultiRunnerLifecycleBackend>>,
    development_controls: bool,
    runtime_binding: Option<&crate::InstalledRuntimeBinding>,
    shutdown_timeout: Duration,
    stable_desktop: Option<PathBuf>,
) -> Result<(), AgentRunError> {
    // Acquire the user-scoped authority guard before constructing a configured
    // core or performing any observation/reconciliation that could mutate the
    // remote admission selector.
    let endpoint = IpcEndpoint::for_current_user()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    let server = IpcServer::bind(endpoint.clone())
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    let runner_home = observer.runner_home.as_deref().map(Path::to_path_buf);
    let runner_control_configured = matches!(&reconciler, RuntimeReconciler::Configured(_));
    let readiness =
        RuntimeReadiness::from_runner_home(runner_home.as_deref(), runner_control_configured);
    let initial_external = select_external_desktop_tray(
        development_controls,
        stable_desktop.is_some(),
        &runtime_state_root,
    );
    readiness
        .desktop_tray_external
        .store(initial_external, Ordering::Release);
    let readiness = Arc::new(readiness);
    let mut core = assemble_installed_core(config_path, observer, reconciler, multi_runner_backend)
        .map_err(AgentRunError::Startup)?;
    core.bind_inventory_cache(&runtime_state_root);
    core.bind_owner_authorization_ledger(&runtime_state_root);
    core.bind_host_activity_hint(&runtime_state_root);
    if let Some(binding) = runtime_binding {
        core.migrate_v01_binding_if_needed(binding, None)
            .map_err(|error| {
                AgentRunError::Startup(format!("migration of v0.1 binding failed: {error}"))
            })?;
    }
    let initial_snapshot = core
        .observe_decide_reconcile()
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    write_runtime_stage(&runtime_state_root, "observation-complete")
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    let core = Arc::new(Mutex::new(core));
    let exit = Arc::new(RuntimeExitState::default());
    write_runtime_stage(&runtime_state_root, "pipe-bound")
        .map_err(|error| AgentRunError::Startup(error.to_string()))?;
    let (snapshot_sender, snapshot_receiver) = mpsc::channel();
    #[cfg(windows)]
    let pipe_native_handle = Arc::new(AtomicIsize::new(0));

    let pipe_thread = spawn_pipe_loop(
        server,
        Arc::clone(&core),
        Arc::clone(&exit),
        Arc::clone(&readiness),
        snapshot_sender.clone(),
        development_controls,
        #[cfg(windows)]
        Arc::clone(&pipe_native_handle),
    );
    let periodic_thread = spawn_periodic_loop(
        Arc::clone(&core),
        Arc::clone(&exit),
        Duration::from_secs(1),
        crate::runner_inventory::DISCOVERY_INTERVAL,
        Some(snapshot_sender),
        runner_control_configured,
    );

    let session = InstalledAgentRuntimeSession::new(
        runtime_state_root.clone(),
        Arc::clone(&exit),
        endpoint.clone(),
        pipe_thread,
        periodic_thread,
        #[cfg(windows)]
        pipe_native_handle,
    );

    let mut controller = TrayOwnershipController::new(
        initial_external || (!development_controls && crate::is_desktop_tray_owner_held(&endpoint)),
        20,
    );
    let mut current_snapshot = initial_snapshot;
    let mut result = Ok(());
    while !exit.requested.load(Ordering::Acquire) {
        match controller.mode() {
            TrayOwnershipMode::ExternalDesktop => {
                readiness
                    .desktop_tray_external
                    .store(true, Ordering::Release);
                readiness.native_tray_ready.store(false, Ordering::Release);
                match run_external_tray_loop(
                    &runtime_state_root,
                    &mut current_snapshot,
                    &snapshot_receiver,
                    &exit,
                    &endpoint,
                    stable_desktop.as_deref(),
                    &mut controller,
                ) {
                    Ok(()) => {}
                    Err(error) => {
                        result = Err(error);
                        break;
                    }
                }
            }
            TrayOwnershipMode::NativeAgent => {
                readiness
                    .desktop_tray_external
                    .store(false, Ordering::Release);
                match run_native_tray_loop(
                    &runtime_state_root,
                    &mut current_snapshot,
                    &snapshot_receiver,
                    Arc::clone(&exit),
                    Arc::clone(&readiness),
                    development_controls,
                    &endpoint,
                    stable_desktop.as_deref(),
                    &mut controller,
                ) {
                    Ok(()) => {}
                    Err(error) => {
                        result = Err(error);
                        break;
                    }
                }
            }
        }
    }
    finish_agent_session(session, result, shutdown_timeout)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TrayOwnershipMode {
    NativeAgent,
    ExternalDesktop,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TrayTransition {
    None,
    YieldToExternalDesktop,
    FallbackToNativeAgent,
}

/// Deterministic coordinator preventing both duplicate trays (2 trays) and
/// trayless sessions (0 trays) across Desktop startup, exit, and restart.
#[derive(Clone, Debug)]
struct TrayOwnershipController {
    mode: TrayOwnershipMode,
    grace_polls_remaining: u8,
}

impl TrayOwnershipController {
    fn new(initial_external_configured: bool, startup_grace_polls: u8) -> Self {
        if initial_external_configured {
            Self {
                mode: TrayOwnershipMode::ExternalDesktop,
                grace_polls_remaining: startup_grace_polls,
            }
        } else {
            Self {
                mode: TrayOwnershipMode::NativeAgent,
                grace_polls_remaining: 0,
            }
        }
    }

    fn mode(&self) -> TrayOwnershipMode {
        self.mode
    }

    fn step(&mut self, external_configured: bool, desktop_tray_held: bool) -> TrayTransition {
        // Live tray ownership mutex is authoritative over the on-disk marker:
        // - If Desktop holds the mutex (even if the marker was later disabled),
        //   Agent stays yielded -> NEVER 2 trays.
        // - If Desktop does NOT hold the mutex (even if a trayless Desktop is
        //   running and the marker was just enabled), Agent keeps its native
        //   tray once any startup grace window elapses -> NEVER 0 trays.
        if desktop_tray_held {
            self.grace_polls_remaining = 0;
            if self.mode == TrayOwnershipMode::NativeAgent {
                self.mode = TrayOwnershipMode::ExternalDesktop;
                return TrayTransition::YieldToExternalDesktop;
            }
            return TrayTransition::None;
        }
        if self.mode == TrayOwnershipMode::ExternalDesktop {
            if external_configured && self.grace_polls_remaining > 0 {
                self.grace_polls_remaining -= 1;
                return TrayTransition::None;
            }
            self.grace_polls_remaining = 0;
            self.mode = TrayOwnershipMode::NativeAgent;
            return TrayTransition::FallbackToNativeAgent;
        }
        TrayTransition::None
    }
}

fn select_external_desktop_tray(
    development_controls: bool,
    desktop_installed: bool,
    root: &Path,
) -> bool {
    !development_controls && desktop_installed && desktop_tray_selected(root)
}

fn desktop_tray_selected(root: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    let path = root.join(crate::DESKTOP_TRAY_MARKER_FILE);
    let expected = crate::DESKTOP_TRAY_MARKER_BYTES;
    fs::symlink_metadata(&path).is_ok_and(|metadata| {
        metadata.is_file()
            && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && metadata.len() == expected.len() as u64
            && fs::read(path).is_ok_and(|bytes| bytes == expected)
    })
}

fn run_external_tray_loop(
    root: &Path,
    current_snapshot: &mut AgentSnapshot,
    snapshots: &Receiver<AgentSnapshot>,
    exit: &RuntimeExitState,
    endpoint: &IpcEndpoint,
    stable_desktop: Option<&Path>,
    controller: &mut TrayOwnershipController,
) -> Result<(), String> {
    write_runtime_evidence(root, current_snapshot, 0, false)?;
    write_runtime_stage(root, "runtime-ready")?;
    let mut preferences = (
        current_snapshot.ui_preferences.clone(),
        current_snapshot.effective_ui_preferences,
    );
    let mut last_liveness_check = Instant::now();
    while !exit.requested.load(Ordering::Acquire) {
        match snapshots.recv_timeout(Duration::from_millis(200)) {
            Ok(snapshot) => {
                *current_snapshot = snapshot;
                let next = (
                    current_snapshot.ui_preferences.clone(),
                    current_snapshot.effective_ui_preferences,
                );
                if next != preferences {
                    write_runtime_evidence(root, current_snapshot, 0, false)?;
                    preferences = next;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("Agent snapshot producers disconnected".into());
            }
        }
        if last_liveness_check.elapsed() >= Duration::from_millis(250) {
            last_liveness_check = Instant::now();
            let external_configured =
                select_external_desktop_tray(false, stable_desktop.is_some(), root);
            let desktop_tray_held = crate::is_desktop_tray_owner_held(endpoint);
            if controller.step(external_configured, desktop_tray_held)
                == TrayTransition::FallbackToNativeAgent
            {
                return Ok(());
            }
        }
    }
    Ok(())
}

#[derive(Default)]
pub struct RuntimeExitState {
    pub requested: AtomicBool,
    pub after_drain: AtomicBool,
}

fn build_provenance() -> BuildProvenance {
    BuildProvenance {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: env!("RUNNERMESH_BUILD_COMMIT").to_owned(),
        channel: env!("RUNNERMESH_BUILD_CHANNEL").to_owned(),
        target: env!("RUNNERMESH_BUILD_TARGET").to_owned(),
    }
}

fn spawn_pipe_loop(
    server: IpcServer,
    core: Arc<Mutex<RuntimeCore>>,
    exit: Arc<RuntimeExitState>,
    readiness: Arc<RuntimeReadiness>,
    snapshot_sender: Sender<AgentSnapshot>,
    development_controls: bool,
    #[cfg(windows)] native_thread_handle: Arc<AtomicIsize>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        #[cfg(windows)]
        {
            let mut real_handle: windows_sys::Win32::Foundation::HANDLE = std::ptr::null_mut();
            let dup_ok = unsafe {
                windows_sys::Win32::Foundation::DuplicateHandle(
                    windows_sys::Win32::System::Threading::GetCurrentProcess(),
                    windows_sys::Win32::System::Threading::GetCurrentThread(),
                    windows_sys::Win32::System::Threading::GetCurrentProcess(),
                    &mut real_handle,
                    0,
                    0,
                    windows_sys::Win32::Foundation::DUPLICATE_SAME_ACCESS,
                )
            };
            if dup_ok != 0 {
                native_thread_handle.store(real_handle as isize, Ordering::Release);
            }
        }
        #[cfg(windows)]
        struct NativeHandleCleanup(Arc<AtomicIsize>);
        #[cfg(windows)]
        impl Drop for NativeHandleCleanup {
            fn drop(&mut self) {
                let h = self.0.swap(0, Ordering::AcqRel);
                if h != 0 {
                    unsafe {
                        windows_sys::Win32::Foundation::CloseHandle(
                            h as windows_sys::Win32::Foundation::HANDLE,
                        );
                    }
                }
            }
        }
        #[cfg(windows)]
        let _cleanup = NativeHandleCleanup(Arc::clone(&native_thread_handle));

        while !exit.requested.load(Ordering::Acquire) {
            let core = Arc::clone(&core);
            let exit = Arc::clone(&exit);
            let exit_for_after_serve = Arc::clone(&exit);
            let readiness = Arc::clone(&readiness);
            let snapshot_sender = snapshot_sender.clone();
            let served = server.serve_once(move |command| {
                let mut core = core
                    .lock()
                    .map_err(|_| static_reason("agent-runtime-poisoned"))?;
                let response = if matches!(
                    command,
                    AgentCommand::ExitAfterDrain | AgentCommand::ExitForUpgrade { .. }
                ) {
                    let allow_observe_only_external_services = matches!(
                        command,
                        AgentCommand::ExitForUpgrade {
                            allow_observe_only_external_services: true
                        }
                    );
                    let current_snapshot = core.snapshot();
                    let has_runner_control =
                        core.has_runner_control_authority(readiness.runner_control_configured);
                    if development_controls
                        || !has_runner_control
                        || (allow_observe_only_external_services
                            && core.can_exit_with_observe_only_external_services(&current_snapshot))
                    {
                        // Development, unconfigured installed runtimes, and explicitly opted-in
                        // upgrade exits where only disabled external observe-only Windows Services
                        // with zero active Workers remain can exit cleanly without touching Runners.
                        exit.requested.store(true, Ordering::Release);
                        AgentResponse::Accepted {
                            snapshot: current_snapshot,
                        }
                    } else {
                        // A configured runtime (legacy binding and/or active
                        // managed multi-runner records) persists Work, withdraws
                        // through the normal cycle, and remains alive until
                        // aggregate readback proves Drained with no bound Worker.
                        let response = core
                            .handle_command(AgentCommand::SetMode {
                                mode: crate::UserMode::Work,
                            })
                            .map_err(|_| static_reason("agent-runtime-command-failed"))?;
                        if let AgentResponse::Accepted { snapshot } = &response {
                            exit.after_drain.store(true, Ordering::Release);
                            if is_exit_after_drain_ready(snapshot) {
                                exit.requested.store(true, Ordering::Release);
                            }
                        }
                        response
                    }
                } else {
                    let response = core
                        .handle_command(command)
                        .map_err(|_| static_reason("agent-runtime-command-failed"))?;
                    if let AgentResponse::Doctor(mut report) = response {
                        append_runtime_doctor_checks(&mut report, &core.snapshot(), &readiness);
                        AgentResponse::Doctor(report)
                    } else {
                        response
                    }
                };
                if let AgentResponse::Snapshot(snapshot) | AgentResponse::Accepted { snapshot } =
                    &response
                {
                    let _ = snapshot_sender.send(snapshot.clone());
                }
                Ok(response)
            });
            if served.is_err() && !exit_for_after_serve.requested.load(Ordering::Acquire) {
                // A broken client is recoverable; the next loop iteration
                // recreates the one-shot Named Pipe server instance.
                thread::sleep(Duration::from_millis(10));
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn run_native_tray_loop(
    runtime_state_root: &Path,
    current_snapshot: &mut AgentSnapshot,
    snapshots: &Receiver<AgentSnapshot>,
    exit: Arc<RuntimeExitState>,
    readiness: Arc<RuntimeReadiness>,
    development_controls: bool,
    endpoint: &IpcEndpoint,
    stable_desktop: Option<&Path>,
    controller: &mut TrayOwnershipController,
) -> Result<(), String> {
    let transport = LocalAgentTransport::new(Duration::from_secs(2));
    let mut frontend = NativeTrayEventLoop::new(transport);
    let initial_render = frontend
        .apply(TrayUiUpdate::Snapshot(current_snapshot.clone()))
        .map_err(|error| error.to_string())?
        .clone();
    write_runtime_stage(runtime_state_root, "tray-starting")?;
    // Declare `_native_tray_guard` BEFORE `native` so Rust's reverse drop order
    // guarantees `NativeTrayBackend` tears down the taskbar icon BEFORE the
    // event signals a launching Desktop to create its tray icon (zero overlap).
    // Strict Dekker mutual exclusion: after publishing Agent's active event,
    // immediately re-check Desktop's active event BEFORE creating
    // `NativeTrayBackend`. If Desktop already published, drop the guard and
    // yield cleanly without ever creating a second tray icon.
    let _native_tray_guard = if !development_controls {
        let external_configured =
            select_external_desktop_tray(false, stable_desktop.is_some(), runtime_state_root);
        match try_claim_agent_native_tray(endpoint, controller, external_configured) {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => {
                readiness.native_tray_ready.store(false, Ordering::Release);
                return Ok(());
            }
            Err(error) => {
                readiness.native_tray_ready.store(false, Ordering::Release);
                return Err(format!(
                    "could not acquire Agent native tray ownership guard: {error}"
                ));
            }
        }
    } else {
        None
    };
    let mut native = NativeTrayBackend::new(
        runtime_state_root,
        &initial_render,
        current_snapshot.effective_ui_preferences.theme,
        current_snapshot.ui_preferences.theme != ThemePreference::System,
    )?;
    let desktop_shortcut = (!development_controls)
        .then(find_desktop_shortcut)
        .flatten();
    if desktop_shortcut.is_some() {
        native.tray.set_show_menu_on_left_click(false);
    }
    write_runtime_stage(runtime_state_root, "tray-backend-ready")?;
    readiness.native_tray_ready.store(true, Ordering::Release);
    // UISettings.ColorValuesChanged runs outside the tray ownership boundary.
    // The callback only marks a refresh pending; this loop resolves and
    // applies the owner-draw palette on the UI thread.
    let system_theme_monitor = crate::windows_preferences::SystemThemeChangeMonitor::new().ok();
    write_runtime_stage(runtime_state_root, "system-theme-monitor-ready")?;
    let mut refreshes = 1;
    write_runtime_evidence(
        runtime_state_root,
        current_snapshot,
        refreshes,
        development_controls,
    )?;
    write_runtime_stage(runtime_state_root, "runtime-ready")?;
    write_hint_evidence(runtime_state_root, &mut native)?;

    let mut last_desktop_check = Instant::now();
    while !exit.requested.load(Ordering::Acquire) {
        pump_windows_messages();
        if native.take_dpi_refresh_request() {
            let render = frontend
                .current_render()
                .expect("the native tray always has a current presentation render");
            native.apply(
                render,
                current_snapshot.effective_ui_preferences.theme,
                current_snapshot.ui_preferences.theme != ThemePreference::System,
            )?;
            refreshes += 1;
            write_runtime_evidence(
                runtime_state_root,
                current_snapshot,
                refreshes,
                development_controls,
            )?;
        }
        if development_controls {
            maybe_run_hint_exercise(runtime_state_root, &native)?;
        }
        write_hint_evidence(runtime_state_root, &mut native)?;

        if development_controls {
            for (request_name, enabled) in [
                ("development-menu-hints-disable.request", false),
                ("development-menu-hints-enable.request", true),
            ] {
                if let Some(snapshot) = maybe_toggle_menu_hints_for_development(
                    runtime_state_root,
                    &mut frontend,
                    current_snapshot,
                    request_name,
                    enabled,
                )? {
                    *current_snapshot = snapshot;
                    let render = frontend
                        .current_render()
                        .expect("a successful development tray action updates the render");
                    native.apply(
                        render,
                        current_snapshot.effective_ui_preferences.theme,
                        current_snapshot.ui_preferences.theme != ThemePreference::System,
                    )?;
                    refreshes += 1;
                    write_runtime_evidence(
                        runtime_state_root,
                        current_snapshot,
                        refreshes,
                        development_controls,
                    )?;
                }
            }
        }

        if current_snapshot.ui_preferences.theme == ThemePreference::System
            && system_theme_monitor
                .as_ref()
                .is_some_and(crate::windows_preferences::SystemThemeChangeMonitor::take_change)
        {
            let observed = crate::windows_preferences::observe_system_preferences()?;
            current_snapshot.effective_ui_preferences.theme = observed.theme;
            let render = frontend
                .apply(TrayUiUpdate::Snapshot(current_snapshot.clone()))
                .map_err(|error| error.to_string())?;
            native.apply(
                render,
                current_snapshot.effective_ui_preferences.theme,
                current_snapshot.ui_preferences.theme != ThemePreference::System,
            )?;
            refreshes += 1;
            write_runtime_evidence(
                runtime_state_root,
                current_snapshot,
                refreshes,
                development_controls,
            )?;
        }

        while let Ok(snapshot) = snapshots.try_recv() {
            *current_snapshot = snapshot;
            let render = frontend
                .apply(TrayUiUpdate::Snapshot(current_snapshot.clone()))
                .map_err(|error| error.to_string())?;
            native.apply(
                render,
                current_snapshot.effective_ui_preferences.theme,
                current_snapshot.ui_preferences.theme != ThemePreference::System,
            )?;
            refreshes += 1;
            write_runtime_evidence(
                runtime_state_root,
                current_snapshot,
                refreshes,
                development_controls,
            )?;
        }

        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                id,
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                if id == *native.tray.id() {
                    if let Some(shortcut) = &desktop_shortcut {
                        open_desktop(shortcut);
                    }
                }
            }
        }
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            let Some(action) = native.action(event.id.as_ref()).cloned() else {
                continue;
            };
            if action == TrayMenuId::OpenDesktop {
                if let Some(shortcut) = find_desktop_shortcut().filter(|_| !development_controls) {
                    open_desktop(&shortcut);
                }
                continue;
            }
            match frontend
                .activate(&action, current_snapshot)
                .map_err(|error| error.to_string())?
            {
                crate::TrayActionResult::Snapshot(snapshot) => {
                    *current_snapshot = *snapshot;
                    let render = frontend
                        .current_render()
                        .expect("a successful tray action updates the render");
                    native.apply(
                        render,
                        current_snapshot.effective_ui_preferences.theme,
                        current_snapshot.ui_preferences.theme != ThemePreference::System,
                    )?;
                    refreshes += 1;
                    write_runtime_evidence(
                        runtime_state_root,
                        current_snapshot,
                        refreshes,
                        development_controls,
                    )?;
                }
                crate::TrayActionResult::Runners(_) => {
                    if let Some(render) = frontend.current_render() {
                        native.apply(
                            render,
                            current_snapshot.effective_ui_preferences.theme,
                            current_snapshot.ui_preferences.theme != ThemePreference::System,
                        )?;
                        refreshes += 1;
                    }
                }
                crate::TrayActionResult::Doctor(_)
                | crate::TrayActionResult::Rejected(_)
                | crate::TrayActionResult::NoOp => {}
            }
        }

        if !development_controls && last_desktop_check.elapsed() >= Duration::from_millis(100) {
            last_desktop_check = Instant::now();
            let external_configured =
                select_external_desktop_tray(false, stable_desktop.is_some(), runtime_state_root);
            let desktop_tray_held = crate::is_desktop_tray_owner_held(endpoint);
            if controller.step(external_configured, desktop_tray_held)
                == TrayTransition::YieldToExternalDesktop
            {
                readiness.native_tray_ready.store(false, Ordering::Release);
                return Ok(());
            }
        }

        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn try_claim_agent_native_tray(
    endpoint: &IpcEndpoint,
    controller: &mut TrayOwnershipController,
    external_configured: bool,
) -> Result<Option<crate::AgentNativeTrayGuard>, String> {
    try_claim_agent_native_tray_with(
        || crate::AgentNativeTrayGuard::acquire(endpoint).map_err(|error| error.to_string()),
        || crate::is_desktop_tray_owner_held(endpoint),
        controller,
        external_configured,
    )
}

fn try_claim_agent_native_tray_with<G>(
    acquire_guard: impl FnOnce() -> Result<G, String>,
    desktop_held: impl FnOnce() -> bool,
    controller: &mut TrayOwnershipController,
    external_configured: bool,
) -> Result<Option<G>, String> {
    let guard = acquire_guard()?;
    if desktop_held() {
        let _ = controller.step(external_configured, true);
        drop(guard);
        return Ok(None);
    }
    Ok(Some(guard))
}

fn find_desktop_shortcut() -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr};
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Programs, SHGetKnownFolderPath},
    };
    let mut raw = ptr::null_mut();
    // The shell returns a NUL-terminated path allocated with CoTaskMemAlloc.
    let result = unsafe { SHGetKnownFolderPath(&FOLDERID_Programs, 0, ptr::null_mut(), &mut raw) };
    if result < 0 || raw.is_null() {
        return None;
    }
    let directory = unsafe {
        let length = (0..).take_while(|&index| *raw.add(index) != 0).count();
        let path = OsString::from_wide(std::slice::from_raw_parts(raw, length));
        CoTaskMemFree(raw.cast());
        PathBuf::from(path)
    };
    let shortcut = directory.join("RunnerMesh Desktop.lnk");
    (shortcut.is_file() && !crate::installation::is_reparse_point(&shortcut).unwrap_or(true))
        .then_some(shortcut)
}

fn open_desktop(shortcut: &Path) {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let path: Vec<_> = shortcut.as_os_str().encode_wide().chain([0]).collect();
    // The shortcut is the current user's installed Start Menu entry.
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            ptr::null(),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn write_runtime_evidence(
    runtime_state_root: &Path,
    snapshot: &AgentSnapshot,
    tray_refreshes: u64,
    development_controls: bool,
) -> Result<(), String> {
    let native = tray_refreshes > 0;
    let evidence = RuntimeEvidence {
        development_test_runtime: development_controls,
        installed_runtime: !development_controls,
        desktop_tray_external: !native,
        native_tray_initialized: native,
        native_icon_registered: native,
        native_event_loop_alive: native,
        pipe_server_reachable: true,
        tray_refreshes,
        theme: snapshot.ui_preferences.theme,
        effective_theme: snapshot.effective_ui_preferences.theme,
        language: snapshot.ui_preferences.language,
        effective_locale: snapshot.effective_ui_preferences.locale,
        menu_hints_enabled: snapshot.ui_preferences.menu_hints_enabled,
    };
    let bytes = serde_json::to_vec_pretty(&evidence).map_err(|error| error.to_string())?;
    crate::installation::atomic_write(&runtime_state_root.join("runtime-evidence.json"), &bytes)
        .map_err(|error| error.to_string())
}

fn write_runtime_stage(development_root: &Path, stage: &str) -> Result<(), String> {
    crate::installation::atomic_write(
        &development_root.join("runtime-stage.txt"),
        stage.as_bytes(),
    )
    .map_err(|error| error.to_string())
}

fn write_hint_evidence(
    development_root: &Path,
    native: &mut NativeTrayBackend,
) -> Result<(), String> {
    let Some(evidence) = native.take_hint_evidence() else {
        return Ok(());
    };
    let bytes = serde_json::to_vec_pretty(&evidence).map_err(|error| error.to_string())?;
    crate::installation::atomic_write(&development_root.join("hint-evidence.json"), &bytes)
        .map_err(|error| error.to_string())
}

fn maybe_run_hint_exercise(
    development_root: &Path,
    native: &NativeTrayBackend,
) -> Result<(), String> {
    let request = development_root.join("development-hint-exercise.request");
    if !request.exists() {
        return Ok(());
    }
    fs::remove_file(&request).map_err(|error| error.to_string())?;
    unsafe {
        crate::windows_tray_theme::queue_development_hint_exercise(
            native.tray.window_handle(),
            &native.theme,
        )
    }
}

/// Drives the normal stable tray action through the real local Agent IPC only
/// when an isolated development root requests a presentation-evidence toggle.
/// It is intentionally unavailable to installed/runtime profiles.
fn maybe_toggle_menu_hints_for_development(
    development_root: &Path,
    frontend: &mut NativeTrayEventLoop<LocalAgentTransport>,
    current_snapshot: &AgentSnapshot,
    request_name: &str,
    enabled: bool,
) -> Result<Option<AgentSnapshot>, String> {
    let request = development_root.join(request_name);
    if !request.exists() {
        return Ok(None);
    }
    fs::remove_file(&request).map_err(|error| error.to_string())?;
    if current_snapshot.ui_preferences.menu_hints_enabled == enabled {
        return Ok(None);
    }
    match frontend
        .activate(&TrayMenuId::MenuHints, current_snapshot)
        .map_err(|error| error.to_string())?
    {
        crate::TrayActionResult::Snapshot(snapshot) => Ok(Some(*snapshot)),
        crate::TrayActionResult::Doctor(_)
        | crate::TrayActionResult::Runners(_)
        | crate::TrayActionResult::Rejected(_)
        | crate::TrayActionResult::NoOp => {
            Err("development menu-hints action did not produce an Agent snapshot".to_owned())
        }
    }
}

struct NativeTrayBackend {
    theme: crate::windows_tray_theme::ThemedMenu,
    tray: TrayIcon,
    actions: HashMap<String, TrayMenuId>,
    hints: Box<crate::windows_tray_theme::MenuHintTooltip>,
}

impl NativeTrayBackend {
    fn new(
        development_root: &Path,
        render: &TrayRender,
        theme: EffectiveTheme,
        explicit_theme: bool,
    ) -> Result<Self, String> {
        let (menu, actions) = build_native_menu(render)?;
        write_runtime_stage(development_root, "native-menu-built")?;
        let tray = TrayIconBuilder::new()
            .with_id("runnermesh-agent")
            .with_tooltip(&render.tooltip)
            .build()
            .map_err(|error| error.to_string())?;
        write_runtime_stage(development_root, "native-icon-built")?;
        let themed_menu = unsafe {
            crate::windows_tray_theme::theme_popup_menu(&menu, render, theme, tray.window_handle())?
        };
        tray.set_menu(Some(Box::new(menu)));
        tray.set_icon(Some(icon_for(render.icon_glyph, unsafe {
            crate::windows_tray_theme::small_icon_size_for_window(tray.window_handle())
        })?))
        .map_err(|error| error.to_string())?;
        write_runtime_stage(development_root, "native-menu-themed")?;
        tray.set_show_menu_on_left_click(true);
        write_runtime_stage(development_root, "native-menu-click-configured")?;
        // `tray-icon` guarantees this HWND for the icon lifetime; construction
        // and all later tray mutation occur on this UI thread.
        let mut hints = unsafe {
            crate::windows_tray_theme::MenuHintTooltip::new(tray.window_handle(), |stage| {
                write_runtime_stage(development_root, stage)
            })?
        };
        hints.update_menu_presentation(&themed_menu, render, explicit_theme);
        write_runtime_stage(development_root, "native-hints-created")?;
        unsafe {
            crate::windows_tray_theme::install_owner_draw_hook(
                tray.window_handle(),
                hints.as_mut() as *mut _,
            )?;
        }
        write_runtime_stage(development_root, "native-hook-installed")?;
        Ok(Self {
            theme: themed_menu,
            tray,
            actions,
            hints,
        })
    }

    fn apply(
        &mut self,
        render: &TrayRender,
        theme: EffectiveTheme,
        explicit_theme: bool,
    ) -> Result<(), String> {
        unsafe {
            self.hints
                .dismiss_for_menu_rebuild(!render.menu_hints_enabled);
        }
        let (menu, actions) = build_native_menu(render)?;
        let themed_menu = unsafe {
            crate::windows_tray_theme::theme_popup_menu(
                &menu,
                render,
                theme,
                self.tray.window_handle(),
            )?
        };
        self.tray.set_menu(Some(Box::new(menu)));
        // `set_menu` synchronously detaches and drops the previous muda menu;
        // only then may its owner-draw data and background brushes be retired.
        self.theme = themed_menu;
        self.hints
            .update_menu_presentation(&self.theme, render, explicit_theme);
        self.tray
            .set_tooltip(Some(&render.tooltip))
            .map_err(|error| error.to_string())?;
        self.tray
            .set_icon(Some(icon_for(render.icon_glyph, unsafe {
                crate::windows_tray_theme::small_icon_size_for_window(self.tray.window_handle())
            })?))
            .map_err(|error| error.to_string())?;
        self.actions = actions;
        Ok(())
    }

    fn action(&self, id: &str) -> Option<&TrayMenuId> {
        self.actions.get(id)
    }

    fn take_hint_evidence(&mut self) -> Option<crate::windows_tray_theme::NativeHintEvidence> {
        self.hints.take_evidence()
    }

    fn take_dpi_refresh_request(&mut self) -> bool {
        self.hints.take_dpi_refresh_request()
    }
}

impl Drop for NativeTrayBackend {
    fn drop(&mut self) {
        // The UI loop is exiting on its owner thread. Detach the menu before
        // the backing owner-draw records are dropped, then remove our distinct
        // common-controls subclass before tray-icon destroys its hidden window.
        self.tray.set_menu(None);
        unsafe {
            crate::windows_tray_theme::remove_owner_draw_hook(self.tray.window_handle());
            self.hints.dispose();
        }
    }
}

fn build_native_menu(render: &TrayRender) -> Result<(Menu, HashMap<String, TrayMenuId>), String> {
    let menu = Menu::with_id("runnermesh.root");
    let mut actions = HashMap::new();
    for entry in &render.entries {
        append_to_menu(&menu, entry, &mut actions)?;
    }
    Ok((menu, actions))
}

fn append_to_menu(
    menu: &Menu,
    entry: &TrayMenuEntry,
    actions: &mut HashMap<String, TrayMenuId>,
) -> Result<(), String> {
    match entry {
        TrayMenuEntry::Separator => menu
            .append(&PredefinedMenuItem::separator())
            .map_err(|error| error.to_string()),
        TrayMenuEntry::Item(item) => append_item_to_menu(menu, item, actions),
        TrayMenuEntry::Submenu { id, label, entries } => {
            let submenu = Submenu::with_id(id, label, true);
            for child in entries {
                append_to_submenu(&submenu, child, actions)?;
            }
            menu.append(&submenu).map_err(|error| error.to_string())
        }
    }
}

fn append_to_submenu(
    submenu: &Submenu,
    entry: &TrayMenuEntry,
    actions: &mut HashMap<String, TrayMenuId>,
) -> Result<(), String> {
    match entry {
        TrayMenuEntry::Separator => submenu
            .append(&PredefinedMenuItem::separator())
            .map_err(|error| error.to_string()),
        TrayMenuEntry::Item(item) => append_item_to_submenu(submenu, item, actions),
        TrayMenuEntry::Submenu { id, label, entries } => {
            let child = Submenu::with_id(id, label, true);
            for entry in entries {
                append_to_submenu(&child, entry, actions)?;
            }
            submenu.append(&child).map_err(|error| error.to_string())
        }
    }
}

fn append_item_to_menu(
    menu: &Menu,
    item: &TrayMenuItem,
    actions: &mut HashMap<String, TrayMenuId>,
) -> Result<(), String> {
    if let Some(checked) = item.checked {
        let native = CheckMenuItem::with_id(
            item.id.stable_id(),
            &item.label,
            item.enabled,
            checked,
            None,
        );
        menu.append(&native).map_err(|error| error.to_string())?;
    } else {
        let native = MenuItem::with_id(item.id.stable_id(), &item.label, item.enabled, None);
        menu.append(&native).map_err(|error| error.to_string())?;
    }
    register_action(item, actions);
    Ok(())
}

fn append_item_to_submenu(
    submenu: &Submenu,
    item: &TrayMenuItem,
    actions: &mut HashMap<String, TrayMenuId>,
) -> Result<(), String> {
    if let Some(checked) = item.checked {
        let native = CheckMenuItem::with_id(
            item.id.stable_id(),
            &item.label,
            item.enabled,
            checked,
            None,
        );
        submenu.append(&native).map_err(|error| error.to_string())?;
    } else {
        let native = MenuItem::with_id(item.id.stable_id(), &item.label, item.enabled, None);
        submenu.append(&native).map_err(|error| error.to_string())?;
    }
    register_action(item, actions);
    Ok(())
}

fn register_action(item: &TrayMenuItem, actions: &mut HashMap<String, TrayMenuId>) {
    if item.enabled {
        actions.insert(item.id.stable_id(), item.id.clone());
    }
}

fn icon_for(glyph: TrayIconGlyph, size: u32) -> Result<Icon, String> {
    let size = size.clamp(16, 256) as usize;
    let inset = (size / 8).max(1);
    let stroke = (size / 12).max(1);
    let middle = size / 2;
    let mut rgba = vec![0_u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let visible = match glyph {
                TrayIconGlyph::Full => {
                    (x >= inset && x < inset + stroke && y >= inset && y < size - inset)
                        || (x >= size - inset - stroke
                            && x < size - inset
                            && y >= inset
                            && y < size - inset)
                        || (y >= inset && y < inset + stroke && x >= inset && x < size - inset)
                        || (y >= size - inset - stroke
                            && y < size - inset
                            && x >= inset
                            && x < size - inset)
                }
                TrayIconGlyph::Throttled => {
                    x % (stroke * 3).max(2) < stroke && y >= inset && y < size.saturating_sub(inset)
                }
                TrayIconGlyph::Drained => {
                    y.abs_diff(middle) < stroke && x >= inset && x < size.saturating_sub(inset)
                }
                TrayIconGlyph::Offline => {
                    x.abs_diff(y) < stroke || x.saturating_add(y).abs_diff(size - 1) < stroke
                }
            };
            if visible {
                let index = (y * size + x) * 4;
                rgba[index..index + 4].copy_from_slice(&[20, 20, 20, 255]);
            }
        }
    }
    Icon::from_rgba(rgba, size as u32, size as u32).map_err(|error| error.to_string())
}

fn pump_windows_messages() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
    };

    unsafe {
        let mut message = MSG::default();
        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

pub struct RuntimeObserver {
    pub(crate) host: WindowsHostSource,
    pub(crate) workstation: crate::WindowsWorkstationObserver,
    pub(crate) user_activity: UserActivityProbe<WindowsUserActivitySource>,
    pub(crate) steam: crate::SteamGameProbe<WindowsSteamAppIdSource>,
    pub(crate) process_list: ProcessListProbe<WindowsProcessSource>,
    pub(crate) runner_home: Option<PathBuf>,
    pub(crate) exact_runner_source: Option<WindowsRunnerSource>,
    #[cfg(test)]
    fixture_host: Option<crate::HostEvidence>,
}

impl RuntimeObserver {
    pub fn new(runner_home: Option<PathBuf>, process_probe_names: Vec<String>) -> Self {
        Self {
            host: WindowsHostSource::default(),
            workstation: crate::WindowsWorkstationObserver::new(),
            user_activity: UserActivityProbe::new(WindowsUserActivitySource, 300),
            steam: crate::SteamGameProbe::new(WindowsSteamAppIdSource),
            process_list: ProcessListProbe::new(WindowsProcessSource, process_probe_names),
            runner_home,
            exact_runner_source: None,
            #[cfg(test)]
            fixture_host: None,
        }
    }

    fn new_bound(
        local: &crate::ExactLocalRunnerBinding,
        admission: &crate::AdmissionBinding,
        process_probe_names: Vec<String>,
    ) -> Self {
        Self {
            host: WindowsHostSource::default(),
            workstation: crate::WindowsWorkstationObserver::new(),
            user_activity: UserActivityProbe::new(WindowsUserActivitySource, 300),
            steam: crate::SteamGameProbe::new(WindowsSteamAppIdSource),
            process_list: ProcessListProbe::new(WindowsProcessSource, process_probe_names),
            runner_home: Some(local.runner_home.clone()),
            exact_runner_source: Some(WindowsRunnerSource::for_exact_binding(local, admission)),
            #[cfg(test)]
            fixture_host: None,
        }
    }
}

impl AgentObserver for RuntimeObserver {
    fn observe(&mut self) -> Result<AgentObservation, String> {
        #[cfg(not(test))]
        let evidence = self.host.collect();
        #[cfg(test)]
        let evidence = self
            .fixture_host
            .clone()
            .unwrap_or_else(|| self.host.collect());
        let host = HostSnapshot::from_evidence(evidence);
        let (runner_phase, execution_identity, work_root, links) = match &self.runner_home {
            Some(home) => {
                let source = self
                    .exact_runner_source
                    .clone()
                    .unwrap_or_else(|| WindowsRunnerSource::new(home));
                let observed = OfficialRunnerObserver::new(source).observe();
                (
                    observed.phase,
                    observed.execution_identity,
                    observed.work_root,
                    vec![observed.github_link],
                )
            }
            None => (
                RunnerPhase::Unknown,
                ExecutionIdentityEvidence::Unknown,
                OwnershipEvidence::Unknown,
                vec![LinkSnapshot {
                    kind: LinkKind::GithubActions,
                    state: LinkState::NotConfigured,
                    reason_code: Some(static_reason("runner-home-not-configured")),
                }],
            ),
        };
        let hard_safety = hard_safety_from_host(&host);
        Ok(AgentObservation {
            health: host.health.health,
            health_reason_code: Some(host.health.reason_code),
            hard_safety,
            runner_phase,
            execution_identity,
            work_root,
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            links,
            probes: vec![
                self.user_activity.observe(),
                self.steam.observe(),
                self.process_list.observe(),
            ],
            system_preferences: crate::windows_preferences::observe_system_preferences()?,
            workstation_evidence: Some(crate::WorkstationEvidenceSource::collect(
                &mut self.workstation,
            )),
            wsl_host_hint_override: None,
        })
    }
}

fn hard_safety_from_host(host: &HostSnapshot) -> HardSafetyState {
    if host.health.health == AgentHealth::Healthy
        && matches!(
            host.session,
            crate::SessionState::Active | crate::SessionState::Inactive
        )
    {
        HardSafetyState::Clear
    } else {
        HardSafetyState::Unknown
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NoRunnerControl;

impl NoRunnerControl {
    pub fn new() -> Self {
        Self
    }
}

impl AgentReconciler for NoRunnerControl {
    fn reconcile(
        &mut self,
        decision: &AdmissionDecision,
        observation: &AgentObservation,
    ) -> Result<AdmissionControlSnapshot, String> {
        // Development and unconfigured installed runtimes have no remote
        // selector-control backend.
        Ok(observation
            .admission_control
            .clone()
            .with_desired(DesiredAdmissionState::from_decision(decision)))
    }
}

fn append_runtime_doctor_checks(
    report: &mut DoctorReport,
    snapshot: &AgentSnapshot,
    readiness: &RuntimeReadiness,
) {
    let check = |id: &'static str, status, reason: Option<&'static str>| DoctorCheck {
        id: static_reason(id),
        status,
        reason_code: reason.map(static_reason),
        remediation_hint: crate::doctor_remediation_hint(id, status, reason),
    };
    let probes_ready = ["user-activity", "steam-game", "process-list"]
        .into_iter()
        .all(|id| snapshot.probes.iter().any(|probe| probe.id.as_str() == id));
    let host_status = if snapshot.health == AgentHealth::Healthy {
        DoctorStatus::Pass
    } else {
        DoctorStatus::Warn
    };
    let host_reason = (host_status != DoctorStatus::Pass).then_some("host-observation-degraded");
    let runner_status = if readiness.runner_observer_configured {
        DoctorStatus::Pass
    } else {
        DoctorStatus::Warn
    };
    let supervisor_status = if readiness.supervisor_adapter_ready {
        DoctorStatus::Pass
    } else {
        DoctorStatus::Warn
    };
    let native_tray_ready = readiness.native_tray_ready.load(Ordering::Acquire);
    let desktop_tray_external = readiness.desktop_tray_external.load(Ordering::Acquire);
    let runtime_ready = (native_tray_ready || desktop_tray_external) && probes_ready;
    let runner_control_active = readiness.runner_control_configured
        || snapshot.admission_control.lifecycle != crate::AdmissionLifecycleState::NotConfigured;
    let control_status = if runner_control_active {
        admission_control_doctor_status(snapshot.admission_control.lifecycle)
    } else {
        DoctorStatus::Warn
    };
    let local_binding_status = if !runner_control_active {
        DoctorStatus::Warn
    } else if snapshot
        .admission_control
        .reason_code
        .as_ref()
        .is_some_and(|reason| reason.as_str() == "admission-local-evidence-inconsistent")
    {
        DoctorStatus::Fail
    } else if snapshot.admission_control.exact_runner_identity
        == crate::ExactRunnerIdentityState::Verified
    {
        DoctorStatus::Pass
    } else {
        DoctorStatus::Unknown
    };

    report.checks.extend([
        check("agent-runtime", DoctorStatus::Pass, None),
        check(
            if desktop_tray_external {
                "external-desktop-tray"
            } else {
                "native-tray"
            },
            if native_tray_ready || desktop_tray_external {
                DoctorStatus::Pass
            } else {
                DoctorStatus::Warn
            },
            (!native_tray_ready && !desktop_tray_external).then_some("native-tray-starting"),
        ),
        check("local-ipc", DoctorStatus::Pass, None),
        check(
            "probe-system",
            if probes_ready {
                DoctorStatus::Pass
            } else {
                DoctorStatus::Warn
            },
            (!probes_ready).then_some("probe-set-incomplete"),
        ),
        check("host-observation", host_status, host_reason),
        check(
            "runner-observer",
            runner_status,
            (!readiness.runner_observer_configured).then_some("runner-home-not-configured"),
        ),
        check(
            "supervisor-adapter",
            supervisor_status,
            (!readiness.supervisor_adapter_ready).then_some("supervisor-launch-context-not-ready"),
        ),
        check(
            "work-root-safety",
            local_binding_status,
            (local_binding_status != DoctorStatus::Pass)
                .then_some("exact-local-binding-not-verified"),
        ),
        check(
            "agent-runtime-ready",
            if runtime_ready {
                DoctorStatus::Pass
            } else {
                DoctorStatus::Warn
            },
            (!runtime_ready).then_some("agent-runtime-incomplete"),
        ),
        check(
            "runner-admission-control",
            control_status,
            (control_status != DoctorStatus::Pass).then_some(if runner_control_active {
                "runner-control-unhealthy"
            } else {
                "runner-control-not-configured"
            }),
        ),
    ]);
}

fn is_exit_after_drain_ready(snapshot: &crate::AgentSnapshot) -> bool {
    use crate::AdmissionLifecycleState;
    !snapshot.admission_control.active_bound_worker
        && snapshot.admission_control.lifecycle == AdmissionLifecycleState::Drained
        && matches!(
            snapshot.achieved_node_state,
            Some(crate::NodeState::Drained) | Some(crate::NodeState::Offline)
        )
}

fn should_complete_pending_exit_after_drain(
    snapshot: &crate::AgentSnapshot,
    has_runner_control: bool,
) -> bool {
    is_exit_after_drain_ready(snapshot)
        || (!has_runner_control && !snapshot.admission_control.active_bound_worker)
}

fn admission_control_doctor_status(lifecycle: crate::AdmissionLifecycleState) -> DoctorStatus {
    use crate::AdmissionLifecycleState::{
        Advertising, Busy, DrainPending, Drained, Full, Listening, ReAdvertising, Refused, Unknown,
        WithdrawRequested, WithdrawalBlocked, Withdrawing,
    };
    match lifecycle {
        Full | Advertising | ReAdvertising | Listening | Busy | WithdrawRequested | Withdrawing
        | DrainPending | Drained => DoctorStatus::Pass,
        Unknown => DoctorStatus::Unknown,
        WithdrawalBlocked | Refused | crate::AdmissionLifecycleState::NotConfigured => {
            DoctorStatus::Fail
        }
    }
}

fn static_reason(value: &'static str) -> ReasonCode {
    ReasonCode::new(value).expect("static runtime reason codes must be valid")
}

#[cfg(test)]
mod tests {
    use super::{
        admission_control_doctor_status, hard_safety_from_host, icon_for,
        is_exit_after_drain_ready, should_complete_pending_exit_after_drain,
    };
    use crate::{
        AdmissionLifecycleState, DoctorStatus, HardSafetyState, HostEvidence, HostSnapshot,
        SessionState, TrayIconGlyph,
    };

    #[test]
    fn exit_after_drain_ready_accepts_drained_or_offline_node_state() {
        use crate::{
            AdmissionControlSnapshot, AdmissionDecision, AgentHealth, AgentSnapshot,
            BuildProvenance, DesiredAdmissionState, EffectiveLocale, EffectiveTheme,
            EffectiveUiPreferences, NodeState, RunnerPhase, UiPreferences, UserMode, ZenOverride,
        };
        let make = |lifecycle, node, worker| AgentSnapshot {
            schema_version: 1,
            build: BuildProvenance {
                version: "0.2.0-rc.4".to_owned(),
                commit: "a".repeat(40),
                channel: "rc".to_owned(),
                target: "x86_64-pc-windows-msvc".to_owned(),
            },
            health: AgentHealth::Healthy,
            health_reason_code: None,
            zen: ZenOverride::Enabled,
            user_mode: UserMode::Auto,
            desired_node_state: NodeState::Offline,
            achieved_node_state: node,
            admission: AdmissionDecision {
                allow_new_work: false,
                desired_node_state: NodeState::Offline,
                reason_code: crate::ReasonCode::new("zen-override").unwrap(),
                drain_requested: true,
            },
            admission_control: AdmissionControlSnapshot {
                desired: DesiredAdmissionState::Drained,
                lifecycle,
                selector: crate::AdmissionSelectorState::Absent,
                exact_runner_identity: crate::ExactRunnerIdentityState::Verified,
                reserved_label_ownership: crate::ReservedLabelOwnershipState::Verified,
                active_bound_worker: worker,
                reason_code: None,
                retry: None,
            },
            runner_phase: RunnerPhase::Unknown,
            links: Vec::new(),
            probes: Vec::new(),
            ui_preferences: UiPreferences::default(),
            effective_ui_preferences: EffectiveUiPreferences {
                theme: EffectiveTheme::Light,
                locale: EffectiveLocale::EnUs,
            },
            start_on_login_preference: false,
            auto_idle_threshold_seconds: 300,
            update_checks_enabled: false,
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
        };
        assert!(is_exit_after_drain_ready(&make(
            AdmissionLifecycleState::Drained,
            Some(NodeState::Drained),
            false
        )));
        assert!(is_exit_after_drain_ready(&make(
            AdmissionLifecycleState::Drained,
            Some(NodeState::Offline),
            false
        )));
        assert!(!is_exit_after_drain_ready(&make(
            AdmissionLifecycleState::Drained,
            Some(NodeState::Offline),
            true
        )));
        assert!(!is_exit_after_drain_ready(&make(
            AdmissionLifecycleState::NotConfigured,
            Some(NodeState::Offline),
            false
        )));
        // Pending ExitAfterDrain after last managed detach becomes NotConfigured.
        assert!(should_complete_pending_exit_after_drain(
            &make(
                AdmissionLifecycleState::NotConfigured,
                Some(NodeState::Offline),
                false
            ),
            false
        ));
        assert!(!should_complete_pending_exit_after_drain(
            &make(
                AdmissionLifecycleState::NotConfigured,
                Some(NodeState::Offline),
                false
            ),
            true
        ));
    }

    #[test]
    fn superseded_inventory_scan_is_rescheduled_on_the_next_tick() {
        use super::*;
        use crate::runner_inventory::{
            InventoryScan, InventoryScanOutcome, ProcessRetryEvidence, RunnerInventory,
        };
        use crate::DiscoveryReport;
        use std::collections::BTreeMap;

        let root = std::env::temp_dir().join(format!(
            "runnermesh-inventory-reschedule-{}-{}",
            std::process::id(),
            crate::runner_inventory::unix_ms()
        ));
        std::fs::create_dir(&root).unwrap();
        let mut core = assemble_installed_core(
            root.join("config.json"),
            RuntimeObserver::new(None, Vec::new()),
            RuntimeReconciler::Unconfigured(NoRunnerControl),
            None,
        )
        .unwrap();
        core.bind_inventory_cache(&root);
        let input = core.inventory_discovery_input().expect("scan input");
        core.commit_process_retry_for_test(ProcessRetryEvidence {
            candidates: 1,
            verified: 0,
            reason_counts: BTreeMap::from([("process-state-unverified".into(), 1)]),
        });
        let outcome = core.finish_inventory_scan(InventoryScan {
            generation: input.generation,
            discovery: DiscoveryReport::empty_ok(),
            inventory: RunnerInventory::from_report(&DiscoveryReport::empty_ok()),
        });
        assert_eq!(outcome, InventoryScanOutcome::Superseded);
        let retry_generation = core.discovery_generation_for_test();
        let rescheduled = core.inventory_discovery_input().expect("reschedule input");
        assert_eq!(rescheduled.generation, retry_generation);
        assert!(rescheduled
            .previous
            .retry_results
            .contains_key(&crate::InventorySource::Processes));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn periodic_inventory_waits_for_its_first_tick_and_refreshes_without_desktop() {
        use super::*;
        let root = std::env::temp_dir().join(format!(
            "runnermesh-periodic-inventory-{}-{}",
            std::process::id(),
            crate::runner_inventory::unix_ms()
        ));
        fs::create_dir(&root).unwrap();
        let cache = root.join("runner-inventory.json");
        let mut core = assemble_installed_core(
            root.join("config.json"),
            RuntimeObserver::new(None, Vec::new()),
            RuntimeReconciler::Unconfigured(NoRunnerControl),
            None,
        )
        .unwrap();
        core.bind_inventory_cache(&root);
        assert!(!cache.exists());
        let exit = Arc::new(RuntimeExitState::default());
        let polling = spawn_periodic_loop(
            Arc::new(Mutex::new(core)),
            Arc::clone(&exit),
            Duration::from_millis(20),
            Duration::from_millis(500),
            None,
            false,
        );
        thread::sleep(Duration::from_millis(80));
        let early = cache.exists();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut first = None;
        let mut repeated = false;
        while Instant::now() < deadline && !repeated {
            if let Some(time) = crate::RunnerInventory::read(&cache)
                .and_then(|inventory| inventory.scanned_at_unix_ms)
            {
                if let Some(first) = first {
                    repeated = time > first;
                } else {
                    first = Some(time);
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
        exit.requested.store(true, Ordering::Release);
        polling.join().unwrap();
        assert!(!early);
        assert!(repeated);
        fs::remove_file(cache).unwrap();
        let _ = fs::remove_file(root.join("budget-ledger.json"));
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn deterministic_icons_cover_every_capacity_glyph() {
        for glyph in [
            TrayIconGlyph::Full,
            TrayIconGlyph::Throttled,
            TrayIconGlyph::Drained,
            TrayIconGlyph::Offline,
        ] {
            assert!(icon_for(glyph, 16).is_ok());
            assert!(icon_for(glyph, 40).is_ok());
        }
    }

    #[test]
    fn agent_manifest_declares_common_controls_and_per_monitor_v2() {
        let manifest = include_str!("../resources/runnermesh-agent.manifest");
        assert!(manifest.contains("Microsoft.Windows.Common-Controls"));
        assert!(manifest.contains("PerMonitorV2, PerMonitor"));
        assert!(manifest.contains("true/pm"));
        assert!(manifest.contains("version=\"0.1.0.0\""));
    }

    #[test]
    fn degraded_host_evidence_is_hard_safety_unknown() {
        let healthy = HostSnapshot::from_evidence(HostEvidence {
            cpu_percent: Some(1),
            memory_available_bytes: Some(1),
            user_idle_seconds: Some(1),
            session: SessionState::Active,
        });
        assert_eq!(hard_safety_from_host(&healthy), HardSafetyState::Clear);

        let incomplete = HostSnapshot::from_evidence(HostEvidence {
            cpu_percent: None,
            memory_available_bytes: Some(1),
            user_idle_seconds: Some(1),
            session: SessionState::Unknown,
        });
        assert_eq!(hard_safety_from_host(&incomplete), HardSafetyState::Unknown);
    }

    #[test]
    fn doctor_never_reports_failed_or_unknown_admission_as_pass() {
        for lifecycle in [
            AdmissionLifecycleState::WithdrawalBlocked,
            AdmissionLifecycleState::Refused,
            AdmissionLifecycleState::NotConfigured,
        ] {
            assert_eq!(
                admission_control_doctor_status(lifecycle),
                DoctorStatus::Fail
            );
        }
        assert_eq!(
            admission_control_doctor_status(AdmissionLifecycleState::Unknown),
            DoctorStatus::Unknown
        );
        assert_eq!(
            admission_control_doctor_status(AdmissionLifecycleState::Drained),
            DoctorStatus::Pass
        );
    }

    #[test]
    fn external_desktop_tray_requires_installed_desktop_and_exact_marker() {
        let root = std::env::temp_dir().join(format!(
            "runnermesh-agent-tray-fallback-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        assert!(!super::select_external_desktop_tray(false, true, &root));

        let marker = root.join(crate::DESKTOP_TRAY_MARKER_FILE);
        std::fs::write(&marker, crate::DESKTOP_TRAY_MARKER_BYTES).unwrap();
        assert!(super::select_external_desktop_tray(false, true, &root));
        // Absent Desktop executable always falls back to Agent native tray.
        assert!(!super::select_external_desktop_tray(false, false, &root));
        // Development controls never enable external desktop tray.
        assert!(!super::select_external_desktop_tray(true, true, &root));

        // CRLF or foreign bytes fall back safely to Agent native tray.
        std::fs::write(&marker, b"runnermesh-tauri-tray-v1\r\n").unwrap();
        assert!(!super::select_external_desktop_tray(false, true, &root));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tray_ownership_controller_prevents_zero_and_duplicate_trays() {
        use super::{TrayOwnershipController, TrayOwnershipMode, TrayTransition};

        // 1. Normal startup grace -> fallback if Desktop never acquires tray mutex,
        //    then clean handoff once Desktop acquires the mutex.
        let mut ctrl = TrayOwnershipController::new(true, 2);
        assert_eq!(ctrl.mode(), TrayOwnershipMode::ExternalDesktop);
        assert_eq!(ctrl.step(true, false), TrayTransition::None);
        assert_eq!(ctrl.step(true, false), TrayTransition::None);
        assert_eq!(
            ctrl.step(true, false),
            TrayTransition::FallbackToNativeAgent
        );
        assert_eq!(ctrl.mode(), TrayOwnershipMode::NativeAgent);

        // 2. Marker enabled while a trayless Desktop is running (mutex NOT held):
        //    Agent MUST keep its native tray (never 0 trays).
        assert_eq!(ctrl.step(true, false), TrayTransition::None);
        assert_eq!(ctrl.mode(), TrayOwnershipMode::NativeAgent);

        // 3. Normal handoff: tray-owning Desktop acquires the mutex -> Agent yields
        //    cleanly to ExternalDesktop (never 2 trays).
        assert_eq!(
            ctrl.step(true, true),
            TrayTransition::YieldToExternalDesktop
        );
        assert_eq!(ctrl.mode(), TrayOwnershipMode::ExternalDesktop);

        // 4. Marker disabled on disk while tray-owning Desktop is STILL running
        //    (mutex STILL held): Agent MUST stay yielded (never 2 trays).
        assert_eq!(ctrl.step(false, true), TrayTransition::None);
        assert_eq!(ctrl.mode(), TrayOwnershipMode::ExternalDesktop);

        // 5. Desktop exits cleanly or crashes (kernel releases mutex):
        //    Agent immediately restores native tray (never 0 trays).
        assert_eq!(
            ctrl.step(false, false),
            TrayTransition::FallbackToNativeAgent
        );
        assert_eq!(ctrl.mode(), TrayOwnershipMode::NativeAgent);

        // 6. Desktop exits while marker is still enabled (grace already spent):
        //    immediate fallback to native tray.
        assert_eq!(
            ctrl.step(true, true),
            TrayTransition::YieldToExternalDesktop
        );
        assert_eq!(
            ctrl.step(true, false),
            TrayTransition::FallbackToNativeAgent
        );
        assert_eq!(ctrl.mode(), TrayOwnershipMode::NativeAgent);
    }

    #[test]
    fn agent_dekker_recheck_yields_without_creating_native_tray_when_desktop_active() {
        use super::{
            try_claim_agent_native_tray, try_claim_agent_native_tray_with, TrayOwnershipController,
            TrayOwnershipMode,
        };

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let endpoint = crate::IpcEndpoint::for_test_scope(format!("agent-dekker-{nonce}"));

        // 1. Guard acquisition failure MUST fail closed (Err), never allowing an
        //    unguarded NativeTrayBackend to be created.
        let mut fail_ctrl = TrayOwnershipController::new(false, 0);
        let failed: Result<Option<()>, String> = try_claim_agent_native_tray_with(
            || Err("CreateEventW failed".to_owned()),
            || false,
            &mut fail_ctrl,
            true,
        );
        assert!(
            failed.is_err(),
            "unavailable AgentNativeTrayGuard must fail closed instead of creating an unguarded tray"
        );

        // 2. Desktop has already published its active event concurrently -> yield cleanly.
        let desktop_guard = crate::DesktopTrayOwnerGuard::acquire(&endpoint)
            .unwrap()
            .expect("desktop guard acquires");
        let mut ctrl = TrayOwnershipController::new(false, 0);
        assert_eq!(ctrl.mode(), TrayOwnershipMode::NativeAgent);

        assert!(try_claim_agent_native_tray(&endpoint, &mut ctrl, true)
            .unwrap()
            .is_none());
        assert_eq!(ctrl.mode(), TrayOwnershipMode::ExternalDesktop);
        // Agent dropped its guard cleanly so Desktop's wait completes immediately.
        assert!(crate::wait_for_agent_native_tray_release(
            &endpoint,
            std::time::Duration::from_millis(50)
        ));

        // 3. Once Desktop exits, Agent cleanly claims native tray ownership.
        drop(desktop_guard);
        assert!(try_claim_agent_native_tray(&endpoint, &mut ctrl, true)
            .unwrap()
            .is_some());
    }
}

#[cfg(test)]
mod lifecycle_tests;
