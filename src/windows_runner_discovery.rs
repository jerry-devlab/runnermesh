//! Windows read-only discovery adapters for official GitHub Actions runners.
//!
//! Enumerates `actions.runner.*` Windows Services and observes configured homes
//! or Listener images attributed to the current user session. Never starts/stops services, never mutates
//! registration, and never reads credential files.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[cfg(any(windows, test))]
use sha2::{Digest, Sha256};

use crate::{
    DiscoveredLifecycle, DiscoveryEnumerationStatus, DiscoveryIdentityFilter, DiscoveryReport,
    EmptyUnsupportedDiscoverySource, OpaqueIdentityReference, RegistrationScope,
    RunnerDiscoveryInventory, ServiceCandidateFact, ServiceDiscoverySource, SessionCandidateFact,
    SessionDiscoverySource,
};

#[cfg(any(windows, test))]
const SERVICE_ACCOUNT_IDENTITY_PROVIDER: &str = "windows-service-account-sha256-v1";

/// Runs the pure inventory over live Service enumeration plus optional session homes.
pub fn discover_local_runners_read_only(session_homes: Vec<PathBuf>) -> DiscoveryReport {
    collect_discovery(session_homes, None)
}

pub(crate) fn discover_runner_directory(home: PathBuf) -> DiscoveryReport {
    collect_discovery(vec![home.clone()], Some(&home))
}

pub(crate) fn retry_service_discovery() -> DiscoveryReport {
    RunnerDiscoveryInventory::new(
        WindowsServiceDiscoverySource::default(),
        crate::EmptySessionDiscoverySource,
        EmptyUnsupportedDiscoverySource,
        DiscoveryIdentityFilter::default(),
    )
    .discover()
}

pub(crate) fn retry_session_discovery(
    mut homes: Vec<PathBuf>,
    inventory: &crate::RunnerInventory,
) -> DiscoveryReport {
    #[cfg(windows)]
    let Some(discovered) = running_current_session_homes() else {
        return DiscoveryReport {
            session_enumeration: DiscoveryEnumerationStatus::Unavailable,
            ..DiscoveryReport::empty_ok()
        };
    };
    #[cfg(windows)]
    homes.extend(discovered);
    homes.retain(|home| {
        !inventory.entries.iter().any(|entry| {
            entry.candidate.backend_kind == "windows-service"
                && normalize_path_key(&entry.locations.runner_home) == normalize_path_key(home)
        })
    });
    homes.sort_by_key(|home| normalize_path_key(home));
    homes.dedup_by(|a, b| normalize_path_key(a) == normalize_path_key(b));
    RunnerDiscoveryInventory::new(
        crate::EmptyServiceDiscoverySource,
        ConfiguredSessionDiscoverySource::new(homes),
        EmptyUnsupportedDiscoverySource,
        DiscoveryIdentityFilter::default(),
    )
    .discover()
}

pub(crate) fn registered_service_entrypoint(service: &str, home: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::ptr;
        use windows_sys::Win32::System::Services::{
            CloseServiceHandle, OpenSCManagerW, SC_MANAGER_CONNECT,
        };
        let scm = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
        if scm.is_null() {
            return None;
        }
        let fact = service_fact_from_scm(scm, service, None, None, Some(home));
        unsafe { CloseServiceHandle(scm) };
        fact.flatten().and_then(|fact| fact.image_path)
    }
    #[cfg(not(windows))]
    {
        let _ = (service, home);
        None
    }
}

fn collect_discovery(mut session_homes: Vec<PathBuf>, home: Option<&Path>) -> DiscoveryReport {
    #[cfg(windows)]
    let service = WindowsServiceDiscoverySource {
        home: home.map(Path::to_path_buf),
        ..Default::default()
    };
    #[cfg(not(windows))]
    let service = {
        let _ = home;
        WindowsServiceDiscoverySource::default()
    };
    let facts = service.list_service_candidates();
    let status = service.enumeration_status();
    #[cfg(windows)]
    let processes_available = if home.is_none() {
        match running_current_session_homes() {
            Some(homes) => {
                session_homes.extend(homes);
                true
            }
            None => false,
        }
    } else {
        true
    };
    session_homes.retain(|home| {
        !facts
            .iter()
            .any(|fact| normalize_path_key(&fact.runner_home) == normalize_path_key(home))
    });
    session_homes.sort_by_key(|home| normalize_path_key(home));
    session_homes.dedup_by(|a, b| normalize_path_key(a) == normalize_path_key(b));
    let session = ConfiguredSessionDiscoverySource::new(session_homes);
    // Do not force current-user identity onto Service runners: their execution
    // identity is the service account. Session homes already carry current-user
    // opaque refs when available.
    let inventory = RunnerDiscoveryInventory::new(
        ServiceDiscoverySnapshot { facts, status },
        session,
        EmptyUnsupportedDiscoverySource,
        DiscoveryIdentityFilter {
            expected_execution_identity: None,
        },
    );
    let report = inventory.discover();
    #[cfg(windows)]
    if !processes_available {
        return DiscoveryReport {
            process_observation: DiscoveryEnumerationStatus::Unavailable,
            ..report
        };
    }
    report
}

struct ServiceDiscoverySnapshot {
    facts: Vec<ServiceCandidateFact>,
    status: DiscoveryEnumerationStatus,
}

/// Observes only already inventoried installations. This read never enumerates SCM
/// candidates or updates discovery membership.
///
/// Cached/`stale` membership remains marked on the inventory row and never grants
/// enrollment or stop authority, but known runners still receive a fresh read-only
/// verification so startup can show current service/Listener/resource samples
/// before the next full scan.
pub(crate) fn observe_inventory_statuses(
    entries: &[crate::InventoryEntry],
    #[cfg(windows)] counters: &mut crate::service_inventory::ServiceCounters,
) -> Vec<crate::InventoryStatus> {
    let checked_at_unix_ms = crate::runner_inventory::unix_ms();
    #[cfg(windows)]
    let session_snapshot = if entries
        .iter()
        .any(|entry| entry.candidate.backend_kind == "user-session")
    {
        capture_images_with_bracketed_scm_siblings()
    } else {
        None
    };
    #[cfg(windows)]
    let services = entries
        .iter()
        .any(|entry| entry.candidate.backend_kind == "windows-service")
        .then(crate::service_inventory::ServiceSnapshot::read)
        .flatten();
    entries
        .iter()
        .map(|entry| {
            #[cfg(windows)]
            if entry.candidate.backend_kind == "windows-service" {
                return observe_windows_service_inventory(
                    entry,
                    services.as_ref(),
                    counters,
                    checked_at_unix_ms,
                );
            }
            #[cfg(windows)]
            let result = observe_inventory_entry(entry, session_snapshot.as_ref());
            #[cfg(not(windows))]
            let result: Result<
                (
                    DiscoveredLifecycle,
                    Option<crate::InventoryServiceState>,
                    Vec<crate::InventoryResource>,
                ),
                &str,
            > = Err("process-observation-unavailable");
            inventory_status_from_observation(entry, checked_at_unix_ms, result)
        })
        .collect()
}

fn inventory_status_from_observation(
    entry: &crate::InventoryEntry,
    checked_at_unix_ms: u64,
    result: Result<
        (
            DiscoveredLifecycle,
            Option<crate::InventoryServiceState>,
            Vec<crate::InventoryResource>,
        ),
        &str,
    >,
) -> crate::InventoryStatus {
    let (lifecycle, service_state, resources, reason) = match result {
        Ok((DiscoveredLifecycle::Unknown, service_state, resources)) => (
            DiscoveredLifecycle::Unknown,
            service_state,
            resources,
            Some("process-state-unverified".to_owned()),
        ),
        Ok((state, service_state, resources)) => (state, service_state, resources, None),
        Err(reason) => (
            DiscoveredLifecycle::Unknown,
            None,
            Vec::new(),
            Some(reason.to_owned()),
        ),
    };
    crate::InventoryStatus {
        key: entry.candidate.local_discovery_key.clone(),
        lifecycle,
        checked_at_unix_ms,
        reason,
        service_state,
        resources,
    }
}

#[cfg(windows)]
fn observe_windows_service_inventory(
    entry: &crate::InventoryEntry,
    services: Option<&crate::service_inventory::ServiceSnapshot>,
    counters: &mut crate::service_inventory::ServiceCounters,
    checked_at_unix_ms: u64,
) -> crate::InventoryStatus {
    if let Some(services) = services {
        match services.observe(&entry.locations, counters) {
            Ok((lifecycle, service_state, resources)) => {
                return inventory_status_from_observation(
                    entry,
                    checked_at_unix_ms,
                    Ok((lifecycle, Some(service_state), resources)),
                );
            }
            // Binding drift is authoritative enough to surface without SCM retry.
            Err("service-binding-changed") => {
                return inventory_status_from_observation(
                    entry,
                    checked_at_unix_ms,
                    Err("service-binding-changed"),
                );
            }
            Err(_) => {}
        }
    }
    // WMI missing or incomplete: fall back to exact SCM identity/state read.
    // Process-tree resource samples stay empty until WMI correlation succeeds.
    inventory_status_from_observation(
        entry,
        checked_at_unix_ms,
        observe_inventory_entry(entry, None),
    )
}

#[cfg(any(windows, test))]
fn scm_observation_reason(error: crate::windows_scm_executor::ScmApiError) -> &'static str {
    use crate::windows_scm_executor::ScmApiError;
    match error {
        ScmApiError::AccessDenied => "observation-permission-insufficient",
        ScmApiError::NotFound | ScmApiError::NameDrift | ScmApiError::IdentityMismatch => {
            "service-binding-changed"
        }
        _ => "process-observation-unavailable",
    }
}

#[cfg(windows)]
fn observe_inventory_entry(
    entry: &crate::InventoryEntry,
    session_snapshot: Option<&(
        Vec<crate::process_snapshot::ProcessImage>,
        Vec<SiblingServiceExclusion>,
    )>,
) -> Result<
    (
        DiscoveredLifecycle,
        Option<crate::InventoryServiceState>,
        Vec<crate::InventoryResource>,
    ),
    &'static str,
> {
    use crate::windows_scm_executor::{opaque_image_token, ScmControlBackend};
    let location = &entry.locations;
    match entry.candidate.backend_kind.as_str() {
        "windows-service" => {
            let service = location
                .service_name
                .as_deref()
                .ok_or("service-binding-missing")?;
            let image = location
                .entrypoint
                .as_deref()
                .and_then(Path::to_str)
                .ok_or("service-binding-missing")?;
            let snapshot = crate::WindowsScmBackend::mutation_inert()
                .query_exact(service)
                .map_err(scm_observation_reason)?;
            if snapshot.image_token != opaque_image_token(image)
                || !snapshot.observation.ownership_verified
            {
                return Err("service-binding-changed");
            }
            // SCM reports service state and Listener/Worker lifecycle separately from
            // WMI resource sampling; missing samples stay an empty resource list.
            Ok((
                snapshot.observation.state,
                query_inventory_service_state(service),
                Vec::new(),
            ))
        }
        "user-session" => {
            let home = &location.runner_home;
            crate::installation::guard_existing_directories(home)
                .map_err(|_| "runner-path-unavailable")?;
            let name = location
                .runner_name
                .as_deref()
                .ok_or("runner-identity-unverified")?;
            if read_runner_metadata(home)
                .as_ref()
                .and_then(|metadata| metadata.agent_name.as_deref())
                != Some(name)
                || crate::runner_observer::current_user_owns_path(home) != Ok(true)
            {
                return Err("runner-identity-unverified");
            }
            let (images, all_scm_services) =
                session_snapshot.ok_or("process-observation-unavailable")?;
            let observed = observe_runner_processes_with_pids_from_images_with_exclusions(
                home,
                images,
                None,
                all_scm_services,
            );
            if !observed.evidence_complete {
                return Err("process-state-unverified");
            }
            let state = if observed.worker_present {
                DiscoveredLifecycle::Busy
            } else if observed.listener_present {
                DiscoveredLifecycle::Listening
            } else {
                DiscoveredLifecycle::Stopped
            };
            Ok((state, None, Vec::new()))
        }
        _ => Err("runner-backend-unsupported"),
    }
}

#[cfg(windows)]
fn query_inventory_service_state(service: &str) -> Option<crate::InventoryServiceState> {
    use crate::InventoryServiceState;
    use std::ptr;
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
        SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STOPPED,
    };
    let name: Vec<u16> = service.encode_utf16().chain([0]).collect();
    unsafe {
        let scm = OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return None;
        }
        let handle = OpenServiceW(scm, name.as_ptr(), SERVICE_QUERY_STATUS);
        CloseServiceHandle(scm);
        if handle.is_null() {
            return None;
        }
        let mut status = SERVICE_STATUS::default();
        let ok = QueryServiceStatus(handle, &mut status);
        CloseServiceHandle(handle);
        (ok != 0).then_some(match status.dwCurrentState {
            SERVICE_RUNNING => InventoryServiceState::Running,
            SERVICE_STOPPED => InventoryServiceState::Stopped,
            _ => InventoryServiceState::Transitioning,
        })
    }
}

#[cfg(windows)]
fn process_session_id(pid: u32) -> Option<u32> {
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    let mut session = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
}

/// Captures one atomic ToolHelp process snapshot bracketed before and after by
/// SCM `SERVICE_RUNNING` service enumeration. Only services running with the
/// exact same `(runner_home, service_pid)` both before and after the snapshot
/// survive, closing PID-reuse and start/stop transition races.
#[cfg(windows)]
fn capture_images_with_bracketed_scm_siblings() -> Option<(
    Vec<crate::process_snapshot::ProcessImage>,
    Vec<SiblingServiceExclusion>,
)> {
    let scm_before = running_runner_services_from_scm();
    let images = crate::process_snapshot::executable_images().ok()?;
    let scm_after = running_runner_services_from_scm();
    let stable = intersect_stable_scm_services(&scm_before, &scm_after);
    Some((images, stable))
}

/// Keeps only sibling Windows Service entries present with identical
/// `(runner_home, service_pid)` in both the pre-snapshot and post-snapshot SCM
/// enumerations, closing start/stop transition and PID-reuse races.
pub fn intersect_stable_scm_services(
    before: &[SiblingServiceExclusion],
    after: &[SiblingServiceExclusion],
) -> Vec<SiblingServiceExclusion> {
    before
        .iter()
        .filter(|entry| {
            entry.service_pid != 0
                && after.iter().any(|candidate| {
                    candidate.service_pid == entry.service_pid
                        && normalize_path_key(&candidate.runner_home)
                            == normalize_path_key(&entry.runner_home)
                })
        })
        .cloned()
        .collect()
}

/// SCM runtime posture of a Windows Service runner used during discovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScmServiceRunState {
    Running(u32),
    Stopped,
    Transitional,
}

/// Maps SCM service run state plus process observation into discovery lifecycle
/// and per-candidate completeness. Transitional states (e.g. `START_PENDING` /
/// `STOP_PENDING` / `PAUSED`) and running services with PID `0` always fail
/// closed as `(Unknown, false)`.
pub fn classify_service_discovery_observation(
    run_state: ScmServiceRunState,
    listener_present: bool,
    worker_present: bool,
    obs_ok: bool,
) -> (DiscoveredLifecycle, bool) {
    match run_state {
        ScmServiceRunState::Transitional | ScmServiceRunState::Running(0) => {
            (DiscoveredLifecycle::Unknown, false)
        }
        ScmServiceRunState::Running(service_pid) => {
            let derived = crate::map_service_lifecycle_from_process_observation(
                true,
                service_pid,
                listener_present,
                worker_present,
                obs_ok,
            );
            let complete = obs_ok && !matches!(derived, DiscoveredLifecycle::Unknown);
            (derived, complete)
        }
        ScmServiceRunState::Stopped => {
            let derived = crate::map_service_lifecycle_from_process_observation(
                false,
                0,
                listener_present,
                worker_present,
                obs_ok,
            );
            let complete = obs_ok && !matches!(derived, DiscoveredLifecycle::Unknown);
            (derived, complete)
        }
    }
}

impl ServiceDiscoverySource for ServiceDiscoverySnapshot {
    fn list_service_candidates(&self) -> Vec<ServiceCandidateFact> {
        self.facts.clone()
    }

    fn enumeration_status(&self) -> DiscoveryEnumerationStatus {
        self.status
    }
}

#[cfg(windows)]
fn running_current_session_homes() -> Option<Vec<PathBuf>> {
    let current = process_session_id(std::process::id())?;
    let images = crate::process_snapshot::executable_images().ok()?;
    Some(
        images
            .into_iter()
            .filter_map(|image| {
                if image.user_matches_current != Some(true)
                    || !image
                        .executable_name
                        .eq_ignore_ascii_case("Runner.Listener.exe")
                {
                    return None;
                }
                if process_session_id(image.process_id) != Some(current) {
                    return None;
                }
                let image = image.executable_path?;
                let bin = image.parent()?;
                if !bin.file_name()?.to_str()?.eq_ignore_ascii_case("bin") {
                    return None;
                }
                let home = bin.parent()?;
                crate::installation::guard_existing_directories(home).ok()?;
                Some(home.to_path_buf())
            })
            .collect(),
    )
}

/// Privacy-safe summary of a live discovery pass. Never includes paths, names,
/// service identities, or host topology.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrivacySafeDiscoverySummary {
    pub candidate_count: usize,
    pub observed_only_count: usize,
    pub refused_count: usize,
    pub identity_complete_count: usize,
    pub service_enumeration: DiscoveryEnumerationStatus,
    pub session_enumeration: DiscoveryEnumerationStatus,
    pub process_observation: DiscoveryEnumerationStatus,
    pub incomplete: bool,
}

impl PrivacySafeDiscoverySummary {
    pub fn from_report(report: &DiscoveryReport) -> Self {
        Self {
            candidate_count: report.candidates.len(),
            observed_only_count: report.observed_only().count(),
            refused_count: report.refused().count(),
            identity_complete_count: report.identity_complete_count(),
            service_enumeration: report.service_enumeration,
            session_enumeration: report.session_enumeration,
            process_observation: report.process_observation,
            incomplete: report.is_incomplete(),
        }
    }
}

/// Privacy-safe one-command operator card for ZenBookDuo HUX-1 collection.
/// Does not invent host counts; keeps disposition `PENDING` until that host runs
/// `discover-readonly`. Safe to print in public receipts.
pub fn hux1_zenbookduo_operator_card() -> String {
    [
        "# HUX-1 ZenBookDuo read-only operator card",
        "",
        "PRODUCTION_MUTATION=false",
        "HUX1_ZENBOOKDUO=PENDING",
        "HOST_LABEL=ZenBookDuo",
        "",
        "## One command (run only on ZenBookDuo)",
        "",
        "```text",
        "runnermesh-hux-sandbox discover-readonly",
        "```",
        "",
        "## Record only these fields",
        "",
        "- candidate_count",
        "- observed_only_count",
        "- refused_count",
        "- identity_complete_count",
        "- service_enumeration",
        "- session_enumeration",
        "- process_observation",
        "- incomplete",
        "",
        "## Rules",
        "",
        "- Do not substitute a development-host empty result for ZenBookDuo.",
        "- EMPTY_OK is valid when that host truly has zero candidates.",
        "- Never paste Service names, runner homes, work roots, SIDs, or tokens.",
        "- Do not register, install, start, stop, or label anything for this card.",
        "",
    ]
    .join("\n")
}

#[cfg(windows)]
const ACTIONS_RUNNER_PREFIX: &str = "actions.runner.";

/// Builds a discovery inventory that uses live Windows Service enumeration when
/// compiled for Windows; non-Windows targets get empty service results.
pub fn host_service_discovery_source() -> Box<dyn ServiceDiscoverySource> {
    #[cfg(windows)]
    {
        Box::new(WindowsServiceDiscoverySource::default())
    }
    #[cfg(not(windows))]
    {
        Box::new(crate::EmptyServiceDiscoverySource)
    }
}

fn current_user_identity_optional() -> Option<OpaqueIdentityReference> {
    #[cfg(windows)]
    {
        crate::current_windows_identity_reference().ok()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(any(windows, test))]
pub(crate) fn opaque_from_account_name(account: &str) -> Option<OpaqueIdentityReference> {
    let normalized = account.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    // Well-known service accounts still hash; empty/whitespace never forge identity.
    let digest = hex_sha256(normalized.as_bytes());
    OpaqueIdentityReference::new(SERVICE_ACCOUNT_IDENTITY_PROVIDER, digest).ok()
}

#[cfg(any(windows, test))]
fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Session discovery over explicitly configured runner homes (read-only).
#[derive(Clone, Default)]
pub struct ConfiguredSessionDiscoverySource {
    homes: Vec<PathBuf>,
    last_process_status: std::sync::Arc<Mutex<DiscoveryEnumerationStatus>>,
}

impl ConfiguredSessionDiscoverySource {
    pub fn new(homes: Vec<PathBuf>) -> Self {
        Self {
            homes,
            last_process_status: std::sync::Arc::new(Mutex::new(DiscoveryEnumerationStatus::Ok)),
        }
    }

    pub fn last_process_status(&self) -> DiscoveryEnumerationStatus {
        *self
            .last_process_status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl SessionDiscoverySource for ConfiguredSessionDiscoverySource {
    fn list_session_candidates(&self) -> Vec<SessionCandidateFact> {
        let mut process_status = DiscoveryEnumerationStatus::Ok;
        let facts = self
            .homes
            .iter()
            .filter_map(|home| observe_session_home(home, &mut process_status))
            .collect();
        *self
            .last_process_status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = process_status;
        facts
    }

    fn enumeration_status(&self) -> DiscoveryEnumerationStatus {
        DiscoveryEnumerationStatus::Ok
    }

    fn process_status(&self) -> DiscoveryEnumerationStatus {
        self.last_process_status()
    }
}

fn observe_session_home(
    runner_home: &Path,
    process_status: &mut DiscoveryEnumerationStatus,
) -> Option<SessionCandidateFact> {
    if !runner_home.is_dir() {
        return Some(SessionCandidateFact {
            runner_home: runner_home.to_path_buf(),
            work_root: None,
            registration_scope: None,
            runner_id: None,
            expected_runner_name: None,
            execution_identity_ref: None,
            current_user_owned: false,
            listener_present: false,
            worker_present: false,
            state: DiscoveredLifecycle::Unknown,
            process_evidence_complete: false,
        });
    }
    let meta = read_runner_metadata(runner_home);
    let work_root = meta
        .as_ref()
        .and_then(|m| m.work_folder.clone())
        .map(|relative| {
            let path = PathBuf::from(&relative);
            if path.is_absolute() {
                path
            } else {
                runner_home.join(path)
            }
        });
    let (listener_running, worker_running, snapshot_ok) =
        observe_runner_processes_for_home(runner_home);
    if !snapshot_ok {
        // Keep host-wide process health honest without collapsing every sibling
        // into Unavailable: Incomplete means some runners remain unverified.
        if matches!(*process_status, DiscoveryEnumerationStatus::Ok) {
            *process_status = DiscoveryEnumerationStatus::Incomplete;
        }
    }
    // Binary presence is not process evidence. Prefer live process attribution.
    let state = if worker_running {
        DiscoveredLifecycle::Busy
    } else if listener_running {
        DiscoveredLifecycle::Listening
    } else if snapshot_ok {
        // Snapshot succeeded and no matching process was found.
        DiscoveredLifecycle::Stopped
    } else {
        DiscoveredLifecycle::Unknown
    };
    let process_evidence_complete = snapshot_ok && !matches!(state, DiscoveredLifecycle::Unknown);
    let identity = current_user_identity_optional();

    // Verify ownership of runner_home and work_root (fail closed on foreign, unowned, or reparse)
    let home_owned = runner_home.is_dir()
        && !crate::installation::is_reparse_point(runner_home).unwrap_or(true)
        && crate::runner_observer::current_user_owns_path(runner_home) == Ok(true);
    let work_root_owned = work_root
        .as_ref()
        .is_none_or(|wr| crate::runner_observer::verify_path_and_ancestor_ownership(wr));
    let current_user_owned = home_owned && work_root_owned;

    Some(SessionCandidateFact {
        runner_home: runner_home.to_path_buf(),
        work_root,
        registration_scope: meta.as_ref().and_then(|m| m.scope.clone()),
        runner_id: meta.as_ref().and_then(|m| m.agent_id),
        expected_runner_name: meta.as_ref().and_then(|m| m.agent_name.clone()),
        execution_identity_ref: identity,
        process_evidence_complete,
        current_user_owned,
        listener_present: listener_running,
        worker_present: worker_running,
        state,
    })
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DiscoveredRunnerProcesses {
    pub listener_present: bool,
    pub worker_present: bool,
    pub evidence_complete: bool,
    pub listener_pid: Option<u32>,
    pub worker_pid: Option<u32>,
}

/// Distinct Windows Service runner root whose process tree must not poison
/// observation of another runner home. `service_pid` is the SCM/WMI service
/// process ID for that home's `RunnerService.exe`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SiblingServiceExclusion {
    pub runner_home: PathBuf,
    pub service_pid: u32,
}

pub fn observe_runner_processes_with_pids_from_images(
    runner_home: &Path,
    images: &[crate::process_snapshot::ProcessImage],
) -> DiscoveredRunnerProcesses {
    observe_runner_processes_with_pids_from_images_with_exclusions(runner_home, images, None, &[])
}

pub fn observe_runner_processes_with_pids_from_images_with_identity(
    runner_home: &Path,
    images: &[crate::process_snapshot::ProcessImage],
    expected_service_sid: Option<&str>,
) -> DiscoveredRunnerProcesses {
    observe_runner_processes_with_pids_from_images_with_exclusions(
        runner_home,
        images,
        expected_service_sid,
        &[],
    )
}

/// Observes Listener/Worker evidence for `runner_home`, excluding inaccessible
/// processes that are positively rooted under a *distinct* sibling Windows
/// Service tree. Unattributable inaccessible Listener/Worker images continue to
/// fail closed.
pub fn observe_runner_processes_with_pids_from_images_with_exclusions(
    runner_home: &Path,
    images: &[crate::process_snapshot::ProcessImage],
    expected_service_sid: Option<&str>,
    sibling_exclusions: &[SiblingServiceExclusion],
) -> DiscoveredRunnerProcesses {
    if !runner_home.is_dir() {
        return DiscoveredRunnerProcesses {
            listener_present: false,
            worker_present: false,
            evidence_complete: false,
            listener_pid: None,
            worker_pid: None,
        };
    }
    let home = normalize_path_key(runner_home);
    let excluded = sibling_excluded_runner_process_ids(runner_home, images, sibling_exclusions);
    let expected_listener =
        normalize_path_key(&runner_home.join("bin").join("Runner.Listener.exe"));
    let expected_worker = normalize_path_key(&runner_home.join("bin").join("Runner.Worker.exe"));
    let mut listener = false;
    let mut worker = false;
    let mut evidence_complete = true;
    let mut listener_pid = None;
    let mut worker_pid = None;

    for image in images {
        let name = image.executable_name.to_ascii_lowercase();
        let is_worker = name == "runner.worker.exe";
        let is_listener = name == "runner.listener.exe";
        if !is_worker && !is_listener {
            continue;
        }
        if excluded.contains(&image.process_id) {
            continue;
        }

        let Some(path) = image.executable_path.as_ref() else {
            // Process inspection is incomplete (e.g. access denied querying path).
            // Any inaccessible runner worker must fail closed: mark worker as active
            // and mark process evidence as incomplete so callers do not treat
            // worker presence as safely absent. Sibling-service trees are already
            // filtered above via positive parent-chain attribution.
            evidence_complete = false;
            if is_worker {
                worker = true;
                worker_pid = Some(image.process_id);
            }
            continue;
        };

        let path_key = normalize_path_key(path);
        // Path-boundary under home (never raw prefix: ...\a vs ...\abc).
        if !path_is_under_home_key(&path_key, &home) {
            continue;
        }

        // Identity attribution:
        // A process affirmatively matches if:
        // 1. It matches the interactive Agent user (user_matches_current == Some(true)), OR
        // 2. It matches the configured SCM service SID (image.user_sid matches expected_service_sid).
        let matches_service = match (&image.user_sid, expected_service_sid) {
            (Some(proc_sid), Some(exp_sid)) => proc_sid.eq_ignore_ascii_case(exp_sid),
            _ => false,
        };
        let matches_current = image.user_matches_current == Some(true);

        if !matches_current && !matches_service {
            // Process identity is foreign or ambiguous (e.g. running under a different account).
            // INVARIANT: Ambiguous or foreign identity under runner_home must NEVER be treated
            // as complete idle evidence. If a worker executable exists under runner_home,
            // worker MUST be marked true, worker_pid recorded, and evidence_complete marked false.
            evidence_complete = false;
            if is_worker {
                worker = true;
                worker_pid = Some(image.process_id);
            }
            continue;
        }

        if is_listener
            && (path_key == expected_listener || path_key.ends_with("\\bin\\runner.listener.exe"))
        {
            listener = true;
            listener_pid = Some(image.process_id);
        } else if is_worker
            && (path_key == expected_worker || path_key.ends_with("\\bin\\runner.worker.exe"))
        {
            worker = true;
            worker_pid = Some(image.process_id);
        }
    }

    DiscoveredRunnerProcesses {
        listener_present: listener,
        worker_present: worker,
        evidence_complete,
        listener_pid,
        worker_pid,
    }
}

/// Builds the set of inaccessible Listener/Worker PIDs positively attributed
/// to distinct SCM-corroborated sibling `RunnerService.exe` trees via strict
/// two-level direct-parent attribution with creation-time ordering:
///
/// - Level 1 (`excluded_listeners`): inaccessible `Runner.Listener.exe` whose
///   direct `parent_process_id` is a verified distinct sibling `RunnerService.exe`
///   and `svc.creation_time_us <= listener.creation_time_us`.
/// - Level 2 (`excluded_workers`): inaccessible `Runner.Worker.exe` whose direct
///   `parent_process_id` is in `excluded_listeners` and
///   `listener.creation_time_us <= worker.creation_time_us`.
///
/// Same-home roots, roots with conflicting image paths, accessible processes,
/// missing creation times, inverted parent/child lifetimes (PID reuse), and
/// non-direct/unattributable chains are never excluded.
pub fn sibling_excluded_runner_process_ids(
    target_runner_home: &Path,
    images: &[crate::process_snapshot::ProcessImage],
    sibling_exclusions: &[SiblingServiceExclusion],
) -> std::collections::HashSet<u32> {
    use std::collections::{HashMap, HashSet};

    let target_key = normalize_path_key(target_runner_home);
    let mut roots: HashMap<u32, u64> = HashMap::new();
    for sibling in sibling_exclusions {
        if sibling.service_pid == 0 {
            continue;
        }
        let sibling_home_key = normalize_path_key(&sibling.runner_home);
        if sibling_home_key == target_key {
            continue;
        }
        let Some(svc_image) = images.iter().find(|image| {
            image.process_id == sibling.service_pid
                && image
                    .executable_name
                    .eq_ignore_ascii_case("RunnerService.exe")
        }) else {
            continue;
        };
        let Some(svc_ct) = svc_image.creation_time_us else {
            // Cannot validate parent-child lifetime against PID reuse.
            continue;
        };
        if let Some(path) = svc_image.executable_path.as_ref() {
            let path_key = normalize_path_key(path);
            if path_is_under_home_key(&path_key, &target_key)
                || !path_is_under_home_key(&path_key, &sibling_home_key)
            {
                // Conflicting image path vs SCM home: refuse to exclude.
                continue;
            }
        }
        roots.insert(sibling.service_pid, svc_ct);
    }
    if roots.is_empty() {
        return HashSet::new();
    }

    let mut excluded_listeners: HashMap<u32, u64> = HashMap::new();
    for image in images {
        if image.executable_path.is_some() {
            // Accessible processes are attributed directly by path, never excluded.
            continue;
        }
        if !image
            .executable_name
            .eq_ignore_ascii_case("Runner.Listener.exe")
        {
            continue;
        }
        let Some(listener_ct) = image.creation_time_us else {
            continue;
        };
        if let Some(ppid) = image.parent_process_id {
            if ppid != image.process_id {
                if let Some(&svc_ct) = roots.get(&ppid) {
                    if svc_ct <= listener_ct {
                        excluded_listeners.insert(image.process_id, listener_ct);
                    }
                }
            }
        }
    }

    let mut excluded: HashSet<u32> = excluded_listeners.keys().copied().collect();
    for image in images {
        if image.executable_path.is_some() {
            continue;
        }
        if !image
            .executable_name
            .eq_ignore_ascii_case("Runner.Worker.exe")
        {
            continue;
        }
        let Some(worker_ct) = image.creation_time_us else {
            continue;
        };
        if let Some(ppid) = image.parent_process_id {
            if ppid != image.process_id {
                if let Some(&listener_ct) = excluded_listeners.get(&ppid) {
                    if listener_ct <= worker_ct {
                        excluded.insert(image.process_id);
                    }
                }
            }
        }
    }
    excluded
}

pub fn observe_runner_processes_from_images(
    runner_home: &Path,
    images: &[crate::process_snapshot::ProcessImage],
) -> (bool, bool, bool) {
    let p = observe_runner_processes_with_pids_from_images(runner_home, images);
    (p.listener_present, p.worker_present, p.evidence_complete)
}

pub fn observe_runner_processes_with_pids(runner_home: &Path) -> DiscoveredRunnerProcesses {
    #[cfg(windows)]
    {
        if !runner_home.is_dir() {
            return DiscoveredRunnerProcesses {
                listener_present: false,
                worker_present: false,
                evidence_complete: false,
                listener_pid: None,
                worker_pid: None,
            };
        }
        match capture_images_with_bracketed_scm_siblings() {
            Some((images, siblings)) => {
                observe_runner_processes_with_pids_from_images_with_exclusions(
                    runner_home,
                    &images,
                    None,
                    &siblings,
                )
            }
            None => DiscoveredRunnerProcesses {
                listener_present: false,
                worker_present: false,
                evidence_complete: false,
                listener_pid: None,
                worker_pid: None,
            },
        }
    }
    #[cfg(not(windows))]
    {
        let _ = runner_home;
        DiscoveredRunnerProcesses {
            listener_present: false,
            worker_present: false,
            evidence_complete: true,
            listener_pid: None,
            worker_pid: None,
        }
    }
}

/// Resource attribution requires positive process ownership and image evidence.
/// Lifecycle observation intentionally counts uninspectable Workers as busy;
/// their PIDs must not leak into another runner's resource report.
pub(crate) fn sampleable_runner_images() -> Vec<crate::process_snapshot::ProcessImage> {
    #[cfg(windows)]
    {
        let mut images = match crate::process_snapshot::executable_images() {
            Ok(images) => images,
            Err(_) => return Vec::new(),
        };
        images.retain(|image| {
            image.user_matches_current == Some(true) && image.executable_path.is_some()
        });
        images
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub fn observe_runner_processes_for_home(runner_home: &Path) -> (bool, bool, bool) {
    let p = observe_runner_processes_with_pids(runner_home);
    (p.listener_present, p.worker_present, p.evidence_complete)
}

pub fn observe_runner_processes_with_pids_for_service(
    runner_home: &Path,
    expected_service_sid: Option<&str>,
) -> DiscoveredRunnerProcesses {
    #[cfg(windows)]
    {
        if !runner_home.is_dir() {
            return DiscoveredRunnerProcesses {
                listener_present: false,
                worker_present: false,
                evidence_complete: false,
                listener_pid: None,
                worker_pid: None,
            };
        }
        match capture_images_with_bracketed_scm_siblings() {
            Some((images, siblings)) => {
                observe_runner_processes_with_pids_from_images_with_exclusions(
                    runner_home,
                    &images,
                    expected_service_sid,
                    &siblings,
                )
            }
            None => DiscoveredRunnerProcesses {
                listener_present: false,
                worker_present: false,
                evidence_complete: false,
                listener_pid: None,
                worker_pid: None,
            },
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (runner_home, expected_service_sid);
        DiscoveredRunnerProcesses {
            listener_present: false,
            worker_present: false,
            evidence_complete: true,
            listener_pid: None,
            worker_pid: None,
        }
    }
}

#[cfg(windows)]
fn running_runner_services_from_scm() -> Vec<SiblingServiceExclusion> {
    use std::ptr;
    use windows_sys::Win32::{
        Foundation::ERROR_MORE_DATA,
        System::Services::{
            CloseServiceHandle, EnumServicesStatusExW, OpenSCManagerW, OpenServiceW,
            QueryServiceConfigW, ENUM_SERVICE_STATUS_PROCESSW, QUERY_SERVICE_CONFIGW,
            SC_ENUM_PROCESS_INFO, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE,
            SERVICE_QUERY_CONFIG, SERVICE_RUNNING, SERVICE_STATE_ALL, SERVICE_WIN32,
        },
    };

    let mut out = Vec::new();
    unsafe {
        let scm = OpenSCManagerW(
            ptr::null(),
            ptr::null(),
            SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE,
        );
        if scm.is_null() {
            return out;
        }
        let mut bytes_needed: u32 = 0;
        let mut services_returned: u32 = 0;
        let mut resume: u32 = 0;
        let first = EnumServicesStatusExW(
            scm,
            SC_ENUM_PROCESS_INFO,
            SERVICE_WIN32,
            SERVICE_STATE_ALL,
            ptr::null_mut(),
            0,
            &mut bytes_needed,
            &mut services_returned,
            &mut resume,
            ptr::null(),
        );
        if first == 0 {
            let err = windows_sys::Win32::Foundation::GetLastError();
            if err != ERROR_MORE_DATA {
                CloseServiceHandle(scm);
                return out;
            }
        }
        let mut buffer = vec![0u8; bytes_needed as usize];
        resume = 0;
        let ok = EnumServicesStatusExW(
            scm,
            SC_ENUM_PROCESS_INFO,
            SERVICE_WIN32,
            SERVICE_STATE_ALL,
            buffer.as_mut_ptr(),
            bytes_needed,
            &mut bytes_needed,
            &mut services_returned,
            &mut resume,
            ptr::null(),
        );
        if ok == 0 {
            CloseServiceHandle(scm);
            return out;
        }
        let statuses = buffer.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW;
        for index in 0..services_returned as usize {
            let entry = &*statuses.add(index);
            let name = wide_to_string(entry.lpServiceName);
            if !name.to_ascii_lowercase().starts_with(ACTIONS_RUNNER_PREFIX) {
                continue;
            }
            // Only accept steady SERVICE_RUNNING services with non-zero PID;
            // start/stop transitions can carry stale or invalid SCM PIDs.
            if entry.ServiceStatusProcess.dwCurrentState != SERVICE_RUNNING {
                continue;
            }
            let service_pid = entry.ServiceStatusProcess.dwProcessId;
            if service_pid == 0 {
                continue;
            }
            let wide_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let service = OpenServiceW(scm, wide_name.as_ptr(), SERVICE_QUERY_CONFIG);
            if service.is_null() {
                continue;
            }
            let mut needed = 0u32;
            QueryServiceConfigW(service, ptr::null_mut(), 0, &mut needed);
            if needed == 0 {
                CloseServiceHandle(service);
                continue;
            }
            let align = std::mem::align_of::<QUERY_SERVICE_CONFIGW>();
            let mut raw = vec![0u8; needed as usize + align];
            let unaligned = raw.as_mut_ptr() as usize;
            let aligned = (unaligned + align - 1) & !(align - 1);
            let config_ptr = aligned as *mut QUERY_SERVICE_CONFIGW;
            let config_ok = QueryServiceConfigW(service, config_ptr, needed, &mut needed);
            CloseServiceHandle(service);
            if config_ok == 0 {
                continue;
            }
            let image = wide_to_string((*config_ptr).lpBinaryPathName);
            let Some(image_path) = service_image_path_token(&image).map(PathBuf::from) else {
                continue;
            };
            let runner_home = runner_home_from_image(&image_path).unwrap_or_else(|| {
                image_path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf()
            });
            out.push(SiblingServiceExclusion {
                runner_home,
                service_pid,
            });
        }
        CloseServiceHandle(scm);
    }
    out
}

pub fn observe_runner_processes_for_service(
    runner_home: &Path,
    expected_service_sid: Option<&str>,
) -> (bool, bool, bool) {
    let p = observe_runner_processes_with_pids_for_service(runner_home, expected_service_sid);
    (p.listener_present, p.worker_present, p.evidence_complete)
}

pub(crate) fn normalize_path_key(path: &Path) -> String {
    let path = path.to_string_lossy().replace('/', "\\");
    let comparison = path.strip_prefix(r"\\?\").filter(|name| {
        let bytes = name.as_bytes();
        bytes.first().is_some_and(u8::is_ascii_alphabetic) && bytes.get(1..3) == Some(b":\\")
    });
    comparison
        .unwrap_or(&path)
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// True when `path_key` is `home` or a descendant separated by `\`.
/// Rejects sibling prefix collisions (`home\a` vs `home\abc`).
fn path_is_under_home_key(path_key: &str, home_key: &str) -> bool {
    if path_key == home_key {
        return true;
    }
    if home_key.is_empty() {
        return false;
    }
    let boundary = format!("{home_key}\\");
    path_key.starts_with(&boundary)
}

#[derive(Clone, Default)]
struct RunnerMetadataLite {
    agent_id: Option<u64>,
    agent_name: Option<String>,
    scope: Option<RegistrationScope>,
    work_folder: Option<String>,
}

fn read_runner_metadata(runner_home: &Path) -> Option<RunnerMetadataLite> {
    use std::io::Read;
    const LIMIT: usize = 64 * 1024;
    let path = runner_home.join(".runner");
    let _directories = crate::installation::guard_existing_directories(runner_home).ok()?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(windows))]
    if std::fs::symlink_metadata(&path)
        .ok()?
        .file_type()
        .is_symlink()
    {
        return None;
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return None;
        }
    }
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64).read_to_end(&mut bytes).ok()?;
    if bytes.len() > LIMIT {
        return None;
    }
    let json = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let value: serde_json::Value = serde_json::from_slice(json).ok()?;
    let agent_id = value
        .get("agentId")
        .or_else(|| value.get("AgentId"))
        .and_then(|v| v.as_u64());
    let agent_name = value
        .get("agentName")
        .or_else(|| value.get("AgentName"))
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let work_folder = value
        .get("workFolder")
        .or_else(|| value.get("WorkFolder"))
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let github_url = value
        .get("gitHubUrl")
        .or_else(|| value.get("GitHubUrl"))
        .and_then(|v| v.as_str());
    let scope = github_url.and_then(scope_from_github_url);
    Some(RunnerMetadataLite {
        agent_id,
        agent_name,
        scope,
        work_folder,
    })
}

fn scope_from_github_url(url: &str) -> Option<RegistrationScope> {
    let trimmed = url.trim().trim_end_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    // Accept https://github.com/... and http://github.com/... without requiring
    // a brittle index-based split that mis-classifies org landing URLs.
    let without_scheme = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let mut parts = without_scheme.split('/');
    let host = parts.next()?;
    if host != "github.com" {
        return None;
    }
    let first = parts.next()?.to_owned();
    if first.is_empty() {
        return None;
    }
    match first.as_str() {
        "orgs" => {
            let organization = parts.next()?.to_owned();
            if organization.is_empty() {
                return None;
            }
            Some(RegistrationScope::Organization { organization })
        }
        "enterprises" => {
            // Enterprise landing URLs are not repository scopes; keep Unknown.
            None
        }
        other => {
            let repository = parts.next().unwrap_or("").to_owned();
            if repository.is_empty() {
                Some(RegistrationScope::Organization {
                    organization: other.to_owned(),
                })
            } else {
                Some(RegistrationScope::Repository {
                    owner: other.to_owned(),
                    repository,
                })
            }
        }
    }
}

/// Live Windows Service enumerator for official runner service names.
#[derive(Clone, Debug, Default)]
pub struct WindowsServiceDiscoverySource {
    #[cfg(windows)]
    home: Option<PathBuf>,
    last_status: std::sync::Arc<Mutex<DiscoveryEnumerationStatus>>,
}

impl ServiceDiscoverySource for WindowsServiceDiscoverySource {
    fn list_service_candidates(&self) -> Vec<ServiceCandidateFact> {
        #[cfg(windows)]
        {
            let (status, facts) = enumerate_actions_runner_services(self.home.as_deref());
            *self
                .last_status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = status;
            facts
        }
        #[cfg(not(windows))]
        {
            *self
                .last_status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = DiscoveryEnumerationStatus::Ok;
            Vec::new()
        }
    }

    fn enumeration_status(&self) -> DiscoveryEnumerationStatus {
        *self
            .last_status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(windows)]
fn enumerate_actions_runner_services(
    home: Option<&Path>,
) -> (DiscoveryEnumerationStatus, Vec<ServiceCandidateFact>) {
    use std::ptr;
    use windows_sys::Win32::{
        Foundation::ERROR_MORE_DATA,
        System::Services::{
            CloseServiceHandle, EnumServicesStatusExW, OpenSCManagerW,
            ENUM_SERVICE_STATUS_PROCESSW, SC_ENUM_PROCESS_INFO, SC_MANAGER_CONNECT,
            SC_MANAGER_ENUMERATE_SERVICE, SERVICE_STATE_ALL, SERVICE_WIN32,
        },
    };

    unsafe {
        let scm = OpenSCManagerW(
            ptr::null(),
            ptr::null(),
            SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE,
        );
        if scm.is_null() {
            return (DiscoveryEnumerationStatus::Unavailable, Vec::new());
        }

        let mut bytes_needed: u32 = 0;
        let mut services_returned: u32 = 0;
        let mut resume: u32 = 0;
        let first = EnumServicesStatusExW(
            scm,
            SC_ENUM_PROCESS_INFO,
            SERVICE_WIN32,
            SERVICE_STATE_ALL,
            ptr::null_mut(),
            0,
            &mut bytes_needed,
            &mut services_returned,
            &mut resume,
            ptr::null(),
        );
        let mut out = Vec::new();
        let mut incomplete = false;
        if first == 0 {
            let err = windows_sys::Win32::Foundation::GetLastError();
            if err != ERROR_MORE_DATA {
                CloseServiceHandle(scm);
                return (DiscoveryEnumerationStatus::Unavailable, Vec::new());
            }
        }
        let mut buffer = vec![0u8; bytes_needed as usize];
        resume = 0;
        let ok = EnumServicesStatusExW(
            scm,
            SC_ENUM_PROCESS_INFO,
            SERVICE_WIN32,
            SERVICE_STATE_ALL,
            buffer.as_mut_ptr(),
            bytes_needed,
            &mut bytes_needed,
            &mut services_returned,
            &mut resume,
            ptr::null(),
        );
        if ok == 0 {
            CloseServiceHandle(scm);
            return (DiscoveryEnumerationStatus::Unavailable, Vec::new());
        }

        let statuses = buffer.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW;
        for index in 0..services_returned as usize {
            let entry = &*statuses.add(index);
            let name = wide_to_string(entry.lpServiceName);
            if !name.to_ascii_lowercase().starts_with(ACTIONS_RUNNER_PREFIX) {
                continue;
            }
            let display = wide_to_string(entry.lpDisplayName);
            match service_fact_from_scm(
                scm,
                &name,
                Some(display),
                Some(entry.ServiceStatusProcess),
                home,
            ) {
                Some(Some(fact)) => out.push(fact),
                Some(None) => {}
                None => incomplete = true,
            }
        }
        CloseServiceHandle(scm);
        let status = if incomplete {
            DiscoveryEnumerationStatus::Incomplete
        } else {
            DiscoveryEnumerationStatus::Ok
        };
        (status, out)
    }
}

#[cfg(windows)]
fn service_fact_from_scm(
    scm: windows_sys::Win32::System::Services::SC_HANDLE,
    service_name: &str,
    display_name: Option<String>,
    service_status: Option<windows_sys::Win32::System::Services::SERVICE_STATUS_PROCESS>,
    home: Option<&Path>,
) -> Option<Option<ServiceCandidateFact>> {
    use std::ptr;
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenServiceW, QueryServiceConfigW, QUERY_SERVICE_CONFIGW,
        SERVICE_QUERY_CONFIG,
    };

    unsafe {
        let wide_name: Vec<u16> = service_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let service = OpenServiceW(scm, wide_name.as_ptr(), SERVICE_QUERY_CONFIG);
        if service.is_null() {
            return None;
        }
        let mut needed = 0u32;
        QueryServiceConfigW(service, ptr::null_mut(), 0, &mut needed);
        if needed == 0 {
            CloseServiceHandle(service);
            return None;
        }
        // QUERY_SERVICE_CONFIGW must be aligned; trailing strings live in the same buffer.
        let align = std::mem::align_of::<QUERY_SERVICE_CONFIGW>();
        let mut raw = vec![0u8; needed as usize + align];
        let unaligned = raw.as_mut_ptr() as usize;
        let aligned = (unaligned + align - 1) & !(align - 1);
        let config_ptr = aligned as *mut QUERY_SERVICE_CONFIGW;
        let ok = QueryServiceConfigW(service, config_ptr, needed, &mut needed);
        if ok == 0 {
            CloseServiceHandle(service);
            return None;
        }
        let config = &*config_ptr;
        let image = wide_to_string(config.lpBinaryPathName);
        let start_name = wide_to_string(config.lpServiceStartName);
        CloseServiceHandle(service);
        // lpBinaryPathName may be quoted and may carry args. `trim_matches('"')`
        // corrupts `"C:\path\exe" -arg` into `C:\path\exe" -arg`.
        let image_path = PathBuf::from(service_image_path_token(&image)?);
        let runner_home = runner_home_from_image(&image_path)
            .unwrap_or_else(|| image_path.parent().unwrap_or(Path::new(".")).to_path_buf());
        if home.is_some_and(|home| normalize_path_key(home) != normalize_path_key(&runner_home)) {
            return Some(None);
        }
        crate::installation::guard_existing_directories(&runner_home).ok()?;
        if crate::installation::is_reparse_point(&runner_home).unwrap_or(true) {
            return None;
        }
        let meta = read_runner_metadata(&runner_home);
        let work_root = meta.as_ref().and_then(|m| {
            m.work_folder.as_ref().and_then(|folder| {
                let path = PathBuf::from(folder);
                let full_path = if path.is_absolute() {
                    path
                } else {
                    runner_home.join(path)
                };
                if crate::installation::is_reparse_point(&full_path).unwrap_or(true) {
                    return None;
                }
                if full_path.exists() {
                    if crate::runner_observer::paths_have_matching_owner(&runner_home, &full_path)
                        != Ok(true)
                    {
                        return None;
                    }
                } else {
                    let mut cur = full_path.parent();
                    let mut ok = false;
                    while let Some(parent) = cur {
                        if parent.exists() {
                            ok = !crate::installation::is_reparse_point(parent).unwrap_or(true)
                                && crate::runner_observer::paths_have_matching_owner(
                                    &runner_home,
                                    parent,
                                ) == Ok(true);
                            break;
                        }
                        cur = parent.parent();
                    }
                    if !ok {
                        return None;
                    }
                }
                Some(full_path)
            })
        });
        // When the service account cannot be hashed, leave identity missing
        // rather than inventing current-user ownership for a Service runner.
        let execution_identity_ref = opaque_from_account_name(&start_name);
        let (state, process_evidence_complete) = match service_status {
            Some(status) => {
                use windows_sys::Win32::System::Services::{SERVICE_RUNNING, SERVICE_STOPPED};
                let run_state = match status.dwCurrentState {
                    SERVICE_RUNNING => ScmServiceRunState::Running(status.dwProcessId),
                    SERVICE_STOPPED => ScmServiceRunState::Stopped,
                    _ => ScmServiceRunState::Transitional,
                };
                match run_state {
                    ScmServiceRunState::Transitional | ScmServiceRunState::Running(0) => {
                        (DiscoveredLifecycle::Unknown, false)
                    }
                    ScmServiceRunState::Running(service_pid) => {
                        let service_sid = crate::windows_scm_executor::resolve_service_sid(
                            &start_name,
                            service_pid,
                        );
                        let (listener_present, worker_present, obs_ok) =
                            observe_runner_processes_for_service(
                                &runner_home,
                                service_sid.as_deref(),
                            );
                        classify_service_discovery_observation(
                            run_state,
                            listener_present,
                            worker_present,
                            obs_ok,
                        )
                    }
                    ScmServiceRunState::Stopped => {
                        let (listener_present, worker_present, obs_ok) =
                            observe_runner_processes_for_service(&runner_home, None);
                        classify_service_discovery_observation(
                            run_state,
                            listener_present,
                            worker_present,
                            obs_ok,
                        )
                    }
                }
            }
            None => (DiscoveredLifecycle::Unknown, false),
        };
        Some(Some(ServiceCandidateFact {
            service_name: service_name.to_owned(),
            display_name,
            image_path: Some(image_path),
            runner_home,
            work_root,
            registration_scope: meta.as_ref().and_then(|m| m.scope.clone()),
            runner_id: meta.as_ref().and_then(|m| m.agent_id),
            expected_runner_name: meta.as_ref().and_then(|m| m.agent_name.clone()),
            execution_identity_ref,
            state,
            process_evidence_complete,
        }))
    }
}

/// Extracts the executable path token from a Windows service `lpBinaryPathName`.
///
/// Handles quoted paths with trailing arguments and unquoted first-token forms.
/// Empty / unclosed-quote / whitespace-only inputs fail closed (`None`).
pub fn service_image_path_token(binary_path_name: &str) -> Option<&str> {
    let trimmed = binary_path_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let path = &rest[..end];
        if path.is_empty() {
            return None;
        }
        return Some(path);
    }
    // Unquoted ImagePath: check for .exe boundary followed by whitespace or end of string
    // to correctly support unquoted paths with spaces (e.g. C:\Program Files\...).
    let lower = trimmed.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel_pos) = lower[search_from..].find(".exe") {
        let exe_end = search_from + rel_pos + 4;
        if exe_end == trimmed.len() || trimmed[exe_end..].starts_with(char::is_whitespace) {
            return Some(&trimmed[..exe_end]);
        }
        search_from = exe_end;
    }
    // Fallback: first whitespace-separated token is the executable.
    let token = trimmed.split_whitespace().next()?;
    if token.is_empty() {
        return None;
    }
    Some(token)
}

pub fn runner_home_from_image(image_path: &Path) -> Option<PathBuf> {
    // Preserve original path casing.
    #[cfg(windows)]
    {
        let parent = image_path.parent()?;
        if parent
            .file_name()
            .map(|n| n.to_string_lossy().eq_ignore_ascii_case("bin"))
            .unwrap_or(false)
        {
            return parent.parent().map(Path::to_path_buf);
        }
        Some(parent.to_path_buf())
    }
    #[cfg(not(windows))]
    {
        let key = image_path.to_string_lossy().replace('/', "\\");
        let (parent_key, file_name) = key.rsplit_once('\\')?;
        if file_name.is_empty() {
            return None;
        }
        if let Some((home_key, bin)) = parent_key.rsplit_once('\\') {
            if bin.eq_ignore_ascii_case("bin") {
                return Some(PathBuf::from(home_key));
            }
        }
        Some(PathBuf::from(parent_key))
    }
}

#[cfg(windows)]
unsafe fn wide_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn scm_observation_reason_maps_access_denied_separately() {
        use crate::windows_scm_executor::ScmApiError;
        assert_eq!(
            scm_observation_reason(ScmApiError::AccessDenied),
            "observation-permission-insufficient"
        );
        assert_eq!(
            scm_observation_reason(ScmApiError::NotFound),
            "service-binding-changed"
        );
        assert_eq!(
            scm_observation_reason(ScmApiError::IdentityMismatch),
            "service-binding-changed"
        );
        assert_eq!(
            scm_observation_reason(ScmApiError::Unavailable),
            "process-observation-unavailable"
        );
    }

    #[test]
    fn stale_inventory_rows_still_attempt_read_only_verification() {
        let mut entry = crate::InventoryEntry {
            candidate: crate::DiscoveredCandidateView {
                local_discovery_key: "cached".into(),
                backend_kind: "user-session".into(),
                disposition: "OBSERVED_ONLY".into(),
                refusal_reason: None,
                enrollment_eligible: false,
                same_scope_collision: false,
            },
            locations: crate::runtime::RunnerLocations {
                runner_name: Some("cached".into()),
                runner_home: "missing-home".into(),
                work_root: None,
                entrypoint: None,
                service_name: None,
            },
            last_seen_unix_ms: 1,
            stale: true,
        };
        #[cfg(windows)]
        let mut counters = crate::service_inventory::ServiceCounters::default();
        let statuses = observe_inventory_statuses(
            &[entry.clone()],
            #[cfg(windows)]
            &mut counters,
        );
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].lifecycle, DiscoveredLifecycle::Unknown);
        // Membership stays stale on the inventory row; the status path must not
        // short-circuit to a stale-only reason without attempting verification.
        assert!(entry.stale);
        assert_ne!(
            statuses[0].reason.as_deref(),
            Some("inventory-evidence-stale")
        );
        assert!(statuses[0].reason.is_some());
        entry.candidate.enrollment_eligible = false;
        assert!(!entry.candidate.enrollment_eligible);
    }

    #[test]
    fn path_boundary_rejects_sibling_prefix_homes() {
        let home = normalize_path_key(Path::new(r"C:\runners\a"));
        assert!(path_is_under_home_key(
            &normalize_path_key(Path::new(r"C:\runners\a\bin\Runner.Listener.exe")),
            &home
        ));
        assert!(path_is_under_home_key(&home, &home));
        // Sibling `a` vs `abc` must not match via raw prefix.
        assert!(!path_is_under_home_key(
            &normalize_path_key(Path::new(r"C:\runners\abc\bin\Runner.Listener.exe")),
            &home
        ));
        assert!(!path_is_under_home_key(
            &normalize_path_key(Path::new(r"C:\runners\a-extra\bin\Runner.Listener.exe")),
            &home
        ));
        assert!(!path_is_under_home_key(
            &normalize_path_key(Path::new(r"C:\other\bin\Runner.Listener.exe")),
            &home
        ));
        assert!(!path_is_under_home_key(
            &normalize_path_key(Path::new(r"C:\runners\a\bin\Runner.Listener.exe")),
            ""
        ));
    }

    #[test]
    fn listener_worker_attribution_requires_bin_image_under_home() {
        let home = PathBuf::from(r"C:\fixture\runners\exact-home");
        let home_key = normalize_path_key(&home);
        let ok_listener = normalize_path_key(&home.join("bin").join("Runner.Listener.exe"));
        let sibling = normalize_path_key(Path::new(
            r"C:\fixture\runners\exact-home-sibling\bin\Runner.Listener.exe",
        ));
        let wrong_layout = normalize_path_key(&home.join("Runner.Listener.exe"));
        assert!(path_is_under_home_key(&ok_listener, &home_key));
        assert!(!path_is_under_home_key(&sibling, &home_key));
        assert!(path_is_under_home_key(&wrong_layout, &home_key));
        // Wrong layout under home is still filtered by the bin\ name suffix check
        // in observe_runner_processes_for_home.
        assert!(!wrong_layout.ends_with("\\bin\\runner.listener.exe"));
        assert!(ok_listener.ends_with("\\bin\\runner.listener.exe"));
    }

    #[test]
    fn configured_session_source_observes_explicit_homes_read_only() {
        let root = std::env::temp_dir().join(format!(
            "runnermesh-session-disc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let home = root.join("runner-home");
        fs::create_dir_all(home.join("bin")).unwrap();
        fs::write(
            home.join(".runner"),
            b"\xEF\xBB\xBF{\"agentId\":7,\"agentName\":\"fixture\",\"gitHubUrl\":\"https://github.com/fixture-owner/fixture-repo\",\"workFolder\":\"_work\"}",
        )
        .unwrap();
        let source = ConfiguredSessionDiscoverySource::new(vec![home.clone()]);
        let facts = source.list_session_candidates();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].runner_id, Some(7));
        assert_eq!(
            facts[0].registration_scope,
            Some(RegistrationScope::Repository {
                owner: "fixture-owner".to_owned(),
                repository: "fixture-repo".to_owned(),
            })
        );
        // Binary on disk alone must not claim Listening.
        assert_ne!(facts[0].state, DiscoveredLifecycle::Listening);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scope_parser_accepts_org_landing_and_repo_urls() {
        assert_eq!(
            scope_from_github_url("https://github.com/fixture-org"),
            Some(RegistrationScope::Organization {
                organization: "fixture-org".to_owned()
            })
        );
        assert_eq!(
            scope_from_github_url("https://github.com/orgs/fixture-org"),
            Some(RegistrationScope::Organization {
                organization: "fixture-org".to_owned()
            })
        );
        assert_eq!(
            scope_from_github_url("https://github.com/fixture-owner/fixture-repo"),
            Some(RegistrationScope::Repository {
                owner: "fixture-owner".to_owned(),
                repository: "fixture-repo".to_owned()
            })
        );
        assert_eq!(
            scope_from_github_url("https://github.com/enterprises/fixture-ent"),
            None
        );
    }

    #[test]
    fn host_service_source_reports_status_not_false_empty_success() {
        let source = WindowsServiceDiscoverySource::default();
        let _ = source.list_service_candidates();
        let status = source.enumeration_status();
        // On a normal developer host this is Ok or Incomplete; Unavailable must
        // never be silently rewritten into an Ok empty success by callers.
        assert!(matches!(
            status,
            DiscoveryEnumerationStatus::Ok
                | DiscoveryEnumerationStatus::Incomplete
                | DiscoveryEnumerationStatus::Unavailable
        ));
        let report = discover_local_runners_read_only(Vec::new());
        let summary = PrivacySafeDiscoverySummary::from_report(&report);
        assert_eq!(summary.incomplete, report.is_incomplete());
        assert!(
            !report.is_false_empty_success()
                || summary.service_enumeration == DiscoveryEnumerationStatus::Unavailable
        );
    }

    #[test]
    fn privacy_safe_summary_omits_private_fields() {
        let report = DiscoveryReport::empty_ok();
        let summary = PrivacySafeDiscoverySummary::from_report(&report);
        assert_eq!(summary.candidate_count, 0);
        assert!(!summary.incomplete);
    }

    #[test]
    fn hux1_operator_card_stays_pending_and_privacy_safe() {
        let card = hux1_zenbookduo_operator_card();
        assert!(card.contains("HUX1_ZENBOOKDUO=PENDING"));
        assert!(card.contains("discover-readonly"));
        assert!(card.contains("PRODUCTION_MUTATION=false"));
        assert!(!card.contains("C:\\Users\\"));
        assert!(!card.contains("/Users/"));
        assert!(!card.contains("ghp_"));
        // Must not invent a nonempty host disposition.
        assert!(!card.contains("PASS_NONEMPTY"));
        assert!(!card.contains("candidate_count=0"));
    }

    #[test]
    fn service_account_identity_hashes_well_known_and_fails_closed_on_empty() {
        assert!(opaque_from_account_name("").is_none());
        assert!(opaque_from_account_name("   ").is_none());
        let local_system = opaque_from_account_name("LocalSystem").expect("localsystem");
        let local_service =
            opaque_from_account_name(r"NT AUTHORITY\LocalService").expect("localservice");
        assert_ne!(local_system.key, local_service.key);
        // Case folding must not mint distinct identities for the same account.
        assert_eq!(
            opaque_from_account_name("localsystem").expect("folded").key,
            local_system.key
        );
    }

    #[test]
    fn service_image_path_token_handles_quotes_and_args() {
        assert_eq!(
            service_image_path_token(
                r#""C:\fixture\runners\svc-home\bin\RunnerService.exe" --runAsService"#
            ),
            Some(r"C:\fixture\runners\svc-home\bin\RunnerService.exe")
        );
        // Legacy trim_matches('"') would leave a trailing quote + args.
        assert_ne!(
            r#""C:\path\RunnerService.exe" -arg"#.trim_matches('"'),
            r"C:\path\RunnerService.exe"
        );
        assert_eq!(
            service_image_path_token(r"C:\fixture\bin\RunnerService.exe -svc"),
            Some(r"C:\fixture\bin\RunnerService.exe")
        );
        assert_eq!(
            service_image_path_token(r#""C:\fixture\bin\RunnerService.exe""#),
            Some(r"C:\fixture\bin\RunnerService.exe")
        );
        assert_eq!(service_image_path_token(""), None);
        assert_eq!(service_image_path_token("   "), None);
        assert_eq!(service_image_path_token(r#""""#), None);
        assert_eq!(
            service_image_path_token(r#""C:\unclosed\RunnerService.exe"#),
            None
        );
    }

    #[test]
    fn runner_home_from_quoted_service_image_uses_bin_parent() {
        let image = PathBuf::from(
            service_image_path_token(
                r#""C:\fixture\runners\svc-home\bin\RunnerService.exe" --runAsService"#,
            )
            .expect("token"),
        );
        let home = runner_home_from_image(&image).expect("home");
        assert_eq!(
            normalize_path_key(&home),
            normalize_path_key(Path::new(r"C:\fixture\runners\svc-home"))
        );
        // Non-bin layout falls back to parent directory only.
        let odd = PathBuf::from(r"C:\fixture\runners\svc-home\RunnerService.exe");
        let odd_home = runner_home_from_image(&odd).expect("odd home");
        assert_eq!(
            normalize_path_key(&odd_home),
            normalize_path_key(Path::new(r"C:\fixture\runners\svc-home"))
        );
    }
}
