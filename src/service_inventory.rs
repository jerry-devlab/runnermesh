//! Read-only SCM/WMI correlation for services whose process handles are private.
//! These observations are for presentation and never feed lifecycle authority.

use std::{collections::BTreeMap, path::Path, time::Instant};

use serde::Deserialize;
use wmi::WMIConnection;

use crate::{
    runtime::RunnerLocations,
    windows_runner_discovery::{normalize_path_key, service_image_path_token},
    DiscoveredLifecycle, InventoryResource, InventoryServiceState, RunnerResourceRole,
};

const SERVICES: &str = "SELECT Name,ProcessId,State,PathName,StartName FROM Win32_Service WHERE Name LIKE 'actions.runner.%'";
const PROCESSES: &str = "SELECT ProcessId,ParentProcessId,Name,SessionId,CreationDate,ExecutablePath,WorkingSetSize,KernelModeTime,UserModeTime FROM Win32_Process WHERE Name='RunnerService.exe' OR Name='Runner.Listener.exe' OR Name='Runner.Worker.exe'";
const SERVICE_PROCESSES: &str =
    "SELECT ProcessId,CreationDate FROM Win32_Process WHERE Name='RunnerService.exe'";

#[derive(Clone, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "PascalCase")]
struct Service {
    name: String,
    process_id: u32,
    state: String,
    path_name: String,
    start_name: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Process {
    process_id: u32,
    parent_process_id: u32,
    name: String,
    session_id: u32,
    creation_date: Option<String>,
    executable_path: Option<String>,
    working_set_size: Option<u64>,
    kernel_mode_time: Option<u64>,
    user_mode_time: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProcessIdentity {
    process_id: u32,
    creation_date: Option<String>,
}

pub(crate) struct ServiceSnapshot {
    services: Vec<Service>,
    readback: Vec<Service>,
    processes: Vec<Process>,
    service_processes: Vec<ProcessIdentity>,
}

impl ServiceSnapshot {
    pub(crate) fn read() -> Option<Self> {
        let conn = WMIConnection::new().ok()?;
        let services = conn.raw_query(SERVICES).ok()?;
        let processes = conn.raw_query(PROCESSES).ok()?;
        let readback = conn.raw_query(SERVICES).ok()?;
        let service_processes = conn.raw_query(SERVICE_PROCESSES).ok()?;
        Some(Self {
            services,
            readback,
            processes,
            service_processes,
        })
    }

    pub(crate) fn observe(
        &self,
        location: &RunnerLocations,
        counters: &mut ServiceCounters,
    ) -> Result<
        (
            DiscoveredLifecycle,
            InventoryServiceState,
            Vec<InventoryResource>,
        ),
        &'static str,
    > {
        self.observe_service(location, None, counters)
    }

    pub(crate) fn observe_bound(
        &self,
        location: &RunnerLocations,
        identity: &crate::OpaqueIdentityReference,
        counters: &mut ServiceCounters,
    ) -> Result<
        (
            DiscoveredLifecycle,
            InventoryServiceState,
            Vec<InventoryResource>,
        ),
        &'static str,
    > {
        self.observe_service(location, Some(identity), counters)
    }

    fn observe_service(
        &self,
        location: &RunnerLocations,
        identity: Option<&crate::OpaqueIdentityReference>,
        counters: &mut ServiceCounters,
    ) -> Result<
        (
            DiscoveredLifecycle,
            InventoryServiceState,
            Vec<InventoryResource>,
        ),
        &'static str,
    > {
        let name = location
            .service_name
            .as_deref()
            .ok_or("service-binding-missing")?;
        let entrypoint = location
            .entrypoint
            .as_deref()
            .ok_or("service-binding-missing")?;
        let expected_bin = location.runner_home.join("bin");
        let expected_image = expected_bin.join("RunnerService.exe");
        if normalize_path_key(&expected_image) != normalize_path_key(entrypoint) {
            return Err("service-binding-changed");
        }
        let service = unique(
            self.services
                .iter()
                .filter(|service| service.name.eq_ignore_ascii_case(name)),
        )
        .ok_or("service-binding-changed")?;
        let verified = unique(
            self.readback
                .iter()
                .filter(|value| value.name.eq_ignore_ascii_case(name)),
        );
        if verified != Some(service)
            || service.start_name.trim().is_empty()
            || identity.is_some_and(|expected| {
                crate::windows_runner_discovery::opaque_from_account_name(&service.start_name)
                    .as_ref()
                    != Some(expected)
            })
            || service_image_path_token(&service.path_name)
                .map(|image| normalize_path_key(Path::new(image)))
                != Some(normalize_path_key(entrypoint))
        {
            return Err("service-binding-changed");
        }
        let state = match service.state.as_str() {
            "Running" => InventoryServiceState::Running,
            "Stopped" => InventoryServiceState::Stopped,
            _ => InventoryServiceState::Transitioning,
        };
        if state != InventoryServiceState::Running {
            let lifecycle = if state == InventoryServiceState::Stopped {
                DiscoveredLifecycle::Stopped
            } else {
                DiscoveredLifecycle::Unknown
            };
            return Ok((lifecycle, state, Vec::new()));
        }
        let unknown = || (DiscoveredLifecycle::Unknown, state, Vec::new());
        let Some(root) = unique(
            self.processes
                .iter()
                .filter(|p| p.process_id == service.process_id),
        ) else {
            return Ok(unknown());
        };
        if !root.matches_image(&expected_image)
            || !root.name.eq_ignore_ascii_case("RunnerService.exe")
            || root.creation_date.is_none()
            || !self
                .service_processes
                .iter()
                .any(|p| p.process_id == root.process_id && p.creation_date == root.creation_date)
        {
            return Ok(unknown());
        }
        let Some(listener) = unique(self.children(root, "Runner.Listener.exe")) else {
            return Ok(unknown());
        };
        if !listener.is_child_of(root, &expected_bin.join("Runner.Listener.exe")) {
            return Ok(unknown());
        }
        let workers: Vec<_> = self.children(listener, "Runner.Worker.exe").collect();
        if workers
            .iter()
            .any(|worker| !worker.is_child_of(listener, &expected_bin.join("Runner.Worker.exe")))
        {
            return Ok(unknown());
        }
        let mut resources = Vec::with_capacity(1 + workers.len());
        if let Some(resource) = counters.sample(listener, RunnerResourceRole::Listener) {
            resources.push(resource);
        }
        for worker in &workers {
            if let Some(resource) = counters.sample(worker, RunnerResourceRole::Worker) {
                resources.push(resource);
            }
        }
        let lifecycle = if workers.is_empty() {
            DiscoveredLifecycle::Listening
        } else {
            DiscoveredLifecycle::Busy
        };
        Ok((lifecycle, state, resources))
    }

    fn children<'a>(
        &'a self,
        parent: &'a Process,
        name: &'static str,
    ) -> impl Iterator<Item = &'a Process> {
        self.processes.iter().filter(move |p| {
            p.parent_process_id == parent.process_id && p.name.eq_ignore_ascii_case(name)
        })
    }
}

impl Process {
    fn matches_image(&self, expected: &Path) -> bool {
        self.executable_path
            .as_deref()
            .is_none_or(|path| normalize_path_key(Path::new(path)) == normalize_path_key(expected))
    }

    fn is_child_of(&self, parent: &Self, expected_image: &Path) -> bool {
        self.process_id != parent.process_id
            && self.session_id == parent.session_id
            && self.matches_image(expected_image)
            && matches!(
                (parent.creation_date.as_deref(), self.creation_date.as_deref()),
                (Some(before), Some(after)) if before.len() == 25 && after.len() == 25
                    && before.get(21..) == after.get(21..) && before < after
            )
    }
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

#[derive(Default)]
pub(crate) struct ServiceCounters(BTreeMap<(u32, String), (u64, Instant)>);

impl ServiceCounters {
    fn sample(&mut self, process: &Process, role: RunnerResourceRole) -> Option<InventoryResource> {
        let pid = process.process_id;
        let working_set_bytes = process.working_set_size.filter(|bytes| *bytes > 0)?;
        let now = Instant::now();
        self.0.retain(|_, (_, last)| last.elapsed().as_secs() <= 15);
        let cpu_basis_points = (|| {
            let created = process.creation_date.clone()?;
            let total = process
                .kernel_mode_time?
                .checked_add(process.user_mode_time?)?;
            if total == 0 {
                return None;
            }
            let (old_total, old_time) = self.0.insert((pid, created), (total, now))?;
            let elapsed = now.checked_duration_since(old_time)?.as_millis();
            if elapsed < 200 {
                return None;
            }
            let logical = std::thread::available_parallelism().ok()?.get() as u128;
            // CPU counters are in 100 ns units. Express the delta as basis
            // points of the host logical processor capacity.
            let basis_points = u128::from(total.checked_sub(old_total)?) / (elapsed * logical);
            u32::try_from(basis_points.min(10_000)).ok()
        })();
        Some(InventoryResource {
            role,
            pid,
            working_set_bytes,
            cpu_basis_points,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(id: u32, parent: u32, session: u32, name: &str, millis: u32) -> Process {
        Process {
            process_id: id,
            parent_process_id: parent,
            name: name.to_owned(),
            session_id: session,
            creation_date: Some(format!("20261205230000.{millis:06}+480")),
            executable_path: None,
            working_set_size: Some(id as u64 * 1024),
            kernel_mode_time: Some(1),
            user_mode_time: Some(1),
        }
    }

    #[test]
    fn scoping_rejects_foreign_worker_and_reports_real_service_chain() {
        let home = Path::new(r"C:\runners\qualified");
        let image = home.join("bin").join("RunnerService.exe");
        let service = Service {
            name: "fixture.service.qualified".to_owned(),
            process_id: 42,
            state: "Running".to_owned(),
            path_name: image.to_string_lossy().into_owned(),
            start_name: "NT AUTHORITY\\NETWORK SERVICE".to_owned(),
        };
        let root = process(42, 5, 0, "RunnerService.exe", 100);
        let mut snapshot = ServiceSnapshot {
            services: vec![service.clone()],
            readback: vec![service.clone()],
            service_processes: vec![ProcessIdentity {
                process_id: 42,
                creation_date: root.creation_date.clone(),
            }],
            processes: vec![
                root,
                process(43, 42, 0, "Runner.Listener.exe", 200),
                process(5, 77, 1, "Runner.Worker.exe", 300),
            ],
        };
        let location = RunnerLocations {
            runner_name: Some("qualified".to_owned()),
            runner_home: home.to_path_buf(),
            work_root: None,
            entrypoint: Some(image),
            service_name: Some(service.name),
        };
        let mut counters = ServiceCounters::default();
        let observe = |snapshot: &ServiceSnapshot, counters: &mut _| {
            snapshot.observe(&location, counters).unwrap()
        };
        let (status, service, resources) = observe(&snapshot, &mut counters);
        assert_eq!(service, InventoryServiceState::Running);
        assert_eq!(status, DiscoveredLifecycle::Listening);
        assert_eq!(
            resources.iter().map(|item| item.pid).collect::<Vec<_>>(),
            [43]
        );
        snapshot
            .processes
            .push(process(44, 43, 0, "Runner.Worker.exe", 300));
        let (status, _, resources) = observe(&snapshot, &mut counters);
        assert_eq!(status, DiscoveredLifecycle::Busy);
        assert_eq!(
            resources.iter().map(|item| item.pid).collect::<Vec<_>>(),
            [43, 44]
        );
        snapshot.processes.last_mut().unwrap().creation_date = None;
        let (status, _, resources) = observe(&snapshot, &mut counters);
        assert_eq!(status, DiscoveredLifecycle::Unknown);
        assert!(resources.is_empty());
        snapshot.readback[0].process_id = 55;
        assert_eq!(
            snapshot.observe(&location, &mut counters),
            Err("service-binding-changed")
        );
    }
}
