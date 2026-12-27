//! Headless Linux `runnermesh-agent` runtime (ADR 0010 / v0.6-A G02–G04).
//!
//! Architecture & safety invariants:
//! - Strictly headless: zero GUI, zero tray, zero WebView dependencies.
//! - Single-instance `flock` lock file per state root + Unix Domain Socket IPC (`0700`/`0600`, `SO_PEERCRED`).
//! - Clean `SIGINT`/`SIGTERM` graceful shutdown: restores controller-modified cgroup v2/nice attributes,
//!   detaches outbound Mesh connector without blocking, removes owned UDS socket, exits 0.
//! - Non-blocking background Mesh snapshot publishing & bounded remote-command reconciliation.
//! - `linux-server` co-location host pressure guard withdraws `runnermesh-admit` when co-hosted server
//!   workloads experience sustained CPU or low-memory pressure, while NEVER killing active Workers.

use std::{
    fs,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::{
    linux_resource_control::{LinuxResourceController, LinuxWorkerTarget},
    linux_runner_observer::LinuxRunnerSource,
    node_profile::{detect_host_environment, NodeProfile},
    AdmissionControlSnapshot, AdmissionDecision, AgentCommand, AgentCore, AgentHealth,
    AgentObservation, AgentObserver, AgentReconciler, AgentResponse, BuildProvenance,
    DesiredAdmissionState, ExecutionIdentityEvidence, FileConfigStore, FileRegistryStore,
    HardSafetyState, IpcEndpoint, IpcServer, OfficialRunnerObserver, OwnershipEvidence, ReasonCode,
    RunnerPhase, SystemPreferences,
};

static SHUTDOWN_SIGNALED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_posix_signal(_sig: libc::c_int) {
    SHUTDOWN_SIGNALED.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    SHUTDOWN_SIGNALED.store(false, Ordering::SeqCst);
    unsafe {
        libc::signal(
            libc::SIGINT,
            handle_posix_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_posix_signal as *const () as libc::sighandler_t,
        );
    }
}

/// CLI/service launch options for the Linux headless `runnermesh-agent`.
#[derive(Clone, Debug)]
pub struct LinuxAgentLaunchConfig {
    pub config_path: PathBuf,
    pub state_dir: PathBuf,
    pub socket_path: Option<PathBuf>,
    pub runner_home: Option<PathBuf>,
    pub node_profile_override: Option<NodeProfile>,
    pub poll_interval: Duration,
}

impl LinuxAgentLaunchConfig {
    pub fn default_paths() -> Result<Self, String> {
        let config_base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|h| h.join(".config"))
            })
            .ok_or_else(|| "unable to resolve XDG_CONFIG_HOME or HOME".to_owned())?;
        let state_base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .map(|h| h.join(".local").join("state"))
            })
            .ok_or_else(|| "unable to resolve XDG_STATE_HOME or HOME".to_owned())?;
        Ok(Self {
            config_path: config_base.join("runnermesh").join("agent.json"),
            state_dir: state_base.join("runnermesh"),
            socket_path: None,
            runner_home: None,
            node_profile_override: None,
            poll_interval: Duration::from_secs(5),
        })
    }
}

/// Returns immutable build provenance for Linux `runnermesh-agent`.
pub fn linux_build_provenance() -> BuildProvenance {
    BuildProvenance {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: env!("RUNNERMESH_BUILD_COMMIT").to_owned(),
        channel: env!("RUNNERMESH_BUILD_CHANNEL").to_owned(),
        target: env!("RUNNERMESH_BUILD_TARGET").to_owned(),
    }
}

/// Exclusive non-blocking `flock` guard ensuring one controlling Agent per Linux state root.
struct StateDirFlockGuard {
    _file: fs::File,
}

impl StateDirFlockGuard {
    fn acquire(state_dir: &Path) -> Result<Self, String> {
        if !state_dir.exists() {
            if let Some(parent) = state_dir.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create state parent failed: {e}"))?;
            }
            fs::DirBuilder::new()
                .mode(0o700)
                .create(state_dir)
                .map_err(|e| format!("create state dir failed: {e}"))?;
        }
        let meta =
            fs::symlink_metadata(state_dir).map_err(|e| format!("stat state dir failed: {e}"))?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err("state directory must be a non-symlink directory".to_owned());
        }
        let _ = fs::set_permissions(state_dir, fs::Permissions::from_mode(0o700));

        let lock_path = state_dir.join("agent.lock");
        if let Ok(lm) = fs::symlink_metadata(&lock_path) {
            if lm.file_type().is_symlink() {
                return Err("state lock file must not be a symlink".to_owned());
            }
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&lock_path)
            .map_err(|e| format!("open state lock failed: {e}"))?;
        use std::os::unix::io::AsRawFd;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            return Err(
                "another runnermesh-agent instance already owns this state root".to_owned(),
            );
        }
        Ok(Self { _file: file })
    }
}

/// Read-only Linux observer integrating `/proc` runner inspection and host metrics.
pub struct LinuxRuntimeObserver {
    runner_home: Option<PathBuf>,
    runner_observer: OfficialRunnerObserver<LinuxRunnerSource>,
    start_instant: Instant,
}

impl LinuxRuntimeObserver {
    pub fn new(runner_home: Option<PathBuf>) -> Self {
        let source = LinuxRunnerSource::new(runner_home.clone());
        Self {
            runner_home,
            runner_observer: OfficialRunnerObserver::new(source),
            start_instant: Instant::now(),
        }
    }

    pub fn runner_source(&self) -> LinuxRunnerSource {
        LinuxRunnerSource::new(self.runner_home.clone())
    }
}

impl AgentObserver for LinuxRuntimeObserver {
    fn observe(&mut self) -> Result<AgentObservation, String> {
        let runner_obs = self.runner_observer.observe();
        let (health, health_reason_code) = match runner_obs.execution_identity {
            ExecutionIdentityEvidence::Mismatch => (
                AgentHealth::Degraded,
                Some(static_reason("cross-uid-external-service")),
            ),
            _ => (AgentHealth::Healthy, None),
        };
        let hard_safety = match (runner_obs.execution_identity, runner_obs.work_root) {
            (ExecutionIdentityEvidence::Mismatch, _) | (_, OwnershipEvidence::NotOwned) => {
                HardSafetyState::Unsafe
            }
            _ => HardSafetyState::Clear,
        };

        let now_ms = self.start_instant.elapsed().as_millis() as u64;
        let mut ws_evidence = crate::WorkstationEvidence::unavailable(now_ms);
        let power = crate::probe_linux_workstation_power(now_ms);
        let session = crate::probe_linux_workstation_session(now_ms);
        if power.validity == crate::ObservationValidity::Valid
            || session.validity == crate::ObservationValidity::Valid
        {
            ws_evidence.power = power;
            ws_evidence.session = session;
        }
        let workstation_evidence = if ws_evidence.power.validity
            == crate::ObservationValidity::Valid
            || ws_evidence.session.validity == crate::ObservationValidity::Valid
        {
            Some(ws_evidence)
        } else {
            None
        };

        Ok(AgentObservation {
            health,
            health_reason_code,
            hard_safety,
            runner_phase: runner_obs.phase,
            execution_identity: runner_obs.execution_identity,
            work_root: runner_obs.work_root,
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Drained,
            ),
            links: vec![runner_obs.github_link],
            probes: Vec::new(),
            system_preferences: SystemPreferences::default(),
            workstation_evidence,
            wsl_host_hint_override: None,
        })
    }
}

/// Headless Linux admission reconciler (non-destructive; real GitHub REST admission runs
/// asynchronously when managed admission is explicitly configured on enrolled runners).
pub struct LinuxHeadlessReconciler;

impl AgentReconciler for LinuxHeadlessReconciler {
    fn reconcile(
        &mut self,
        decision: &AdmissionDecision,
        observation: &AgentObservation,
    ) -> Result<AdmissionControlSnapshot, String> {
        Ok(observation
            .admission_control
            .clone()
            .with_desired(DesiredAdmissionState::from_decision(decision)))
    }
}

/// Runs the headless Linux `runnermesh-agent` event loop until `SIGINT`, `SIGTERM`, or `ExitAfterDrain`.
pub fn run_linux_headless_agent(launch: LinuxAgentLaunchConfig) -> Result<(), String> {
    install_signal_handlers();

    let _state_lock = StateDirFlockGuard::acquire(&launch.state_dir)?;
    if let Some(cfg_parent) = launch.config_path.parent() {
        fs::create_dir_all(cfg_parent).map_err(|e| format!("create config dir failed: {e}"))?;
    }
    // Persist mutable runner registry under writable `state_dir` (compatible with systemd ProtectSystem=strict).
    let registry_path = launch.state_dir.join("runners-registry.json");

    let endpoint = match launch.socket_path.clone() {
        Some(path) => IpcEndpoint::for_unix_socket_path(path),
        None => IpcEndpoint::for_current_user().map_err(|e| e.to_string())?,
    };
    let server = IpcServer::bind(endpoint.clone()).map_err(|e| e.to_string())?;

    let build = linux_build_provenance();
    let observer = LinuxRuntimeObserver::new(launch.runner_home.clone());
    let store = FileConfigStore::new(launch.config_path.clone());
    let mut core = AgentCore::with_registry_store(
        observer,
        LinuxHeadlessReconciler,
        store,
        build,
        Box::new(FileRegistryStore::new(registry_path)),
    )
    .map_err(|e| e.to_string())?;

    if let Some(profile_override) = launch.node_profile_override {
        core.set_runtime_node_profile_override(profile_override);
    }
    core.attach_budget_ledger_path(launch.state_dir.join("budget-ledger.json"));

    let _env_detected = detect_host_environment(
        launch
            .node_profile_override
            .unwrap_or(core.config_node_profile()),
    );

    // Initial observation tick before accepting IPC requests.
    let _ = core.observe_decide_reconcile();

    let core = Arc::new(Mutex::new(core));
    let exit_requested = Arc::new(AtomicBool::new(false));
    let linux_rc = Arc::new(Mutex::new(LinuxResourceController::new_live()));

    // Spawn periodic observation, server co-location guard, Linux resource control, and Mesh pump loop.
    let bg_core = Arc::clone(&core);
    let bg_exit = Arc::clone(&exit_requested);
    let bg_rc = Arc::clone(&linux_rc);
    let bg_endpoint = endpoint.clone();
    let bg_runner_home = launch.runner_home.clone();
    let poll_interval = launch.poll_interval.max(Duration::from_millis(250));
    let periodic_thread = thread::Builder::new()
        .name("runnermesh-linux-periodic".to_owned())
        .spawn(move || {
            let mut next_tick = Instant::now();
            while !bg_exit.load(Ordering::Acquire) && !SHUTDOWN_SIGNALED.load(Ordering::Acquire) {
                if Instant::now() >= next_tick {
                    if let Ok(mut guard) = bg_core.lock() {
                        let _ = guard.observe_decide_reconcile();
                        if let Some(ref home) = bg_runner_home {
                            let src = LinuxRunnerSource::new(Some(home.clone()));
                            if let Some(proc_obs) = src.observe_processes() {
                                let snap = guard.snapshot();
                                let profile_key = snap.active_resource_profile;
                                let mode_policy = snap.resource_policy.profile(profile_key).clone();
                                let now_ms = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .map(|d| d.as_millis() as u64)
                                    .unwrap_or(0);
                                let target = LinuxWorkerTarget {
                                    local_runner_key: "primary-linux-runner".to_owned(),
                                    backend_kind: "user-session".to_owned(),
                                    worker_pid: proc_obs.worker_pid,
                                    worker_start_ticks: proc_obs.worker_start_ticks,
                                    worker_vm_rss_bytes: proc_obs.worker_vm_rss_bytes,
                                    descendant_pids: proc_obs.descendant_pids.clone(),
                                    tracked_process_count: proc_obs
                                        .descendant_pids
                                        .len()
                                        .saturating_add(usize::from(proc_obs.worker_pid.is_some()))
                                        as u32,
                                    cross_uid_external: proc_obs.cross_uid_external,
                                };
                                if let Ok(mut rc) = bg_rc.lock() {
                                    let status = rc.reconcile_runner(
                                        snap.resource_policy.enabled,
                                        profile_key,
                                        &mode_policy,
                                        &target,
                                        now_ms,
                                    );
                                    guard.set_external_resource_statuses(vec![status]);
                                }
                            } else {
                                guard.set_external_resource_statuses(Vec::new());
                            }
                        }
                    }
                    next_tick = Instant::now() + poll_interval;
                }
                thread::sleep(Duration::from_millis(100));
            }
            // Wake the blocking UDS accept() loop on SIGINT/SIGTERM.
            let _ = crate::wake_listener(&bg_endpoint);
        })
        .map_err(|e| format!("spawn periodic thread failed: {e}"))?;

    // Main UDS IPC server loop.
    while !exit_requested.load(Ordering::Acquire) && !SHUTDOWN_SIGNALED.load(Ordering::Acquire) {
        let serve_res = server.serve_once(|command| {
            let mut guard = core
                .lock()
                .map_err(|_| static_reason("agent-lock-poisoned"))?;
            match command {
                AgentCommand::ExitAfterDrain => {
                    let snap = guard.snapshot();
                    if snap.runner_phase == RunnerPhase::Busy {
                        return Ok(AgentResponse::Rejected {
                            reason_code: static_reason("runner-busy-drain-pending"),
                        });
                    }
                    exit_requested.store(true, Ordering::Release);
                    Ok(AgentResponse::Accepted { snapshot: snap })
                }
                other => guard
                    .handle_command(other)
                    .map_err(|_| static_reason("agent-command-failed")),
            }
        });
        if exit_requested.load(Ordering::Acquire) || SHUTDOWN_SIGNALED.load(Ordering::Acquire) {
            break;
        }
        if let Err(_err) = serve_res {
            // Brief backoff on transient accept/client framing error.
            thread::sleep(Duration::from_millis(50));
        }
    }

    exit_requested.store(true, Ordering::Release);
    let _ = periodic_thread.join();
    if let Ok(mut guard) = core.lock() {
        guard.flush_budget_ledger();
    }
    if let Ok(mut rc) = linux_rc.lock() {
        rc.restore_all_on_shutdown();
    }
    drop(server);
    Ok(())
}

fn static_reason(code: &'static str) -> ReasonCode {
    ReasonCode::new(code).expect("static linux runtime reason must be valid")
}
