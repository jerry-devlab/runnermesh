//! Mixed-backend lifecycle verification through the installed Agent loop.
//! Every SCM, session process and selector mutation is simulated.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::{
    agent_runtime::{
        start_agent_sandbox, InstalledAgentSandboxConfig, RunningInstalledAgentSandbox,
        RuntimeObserver,
    },
    runner_service_image_token, AgentCommand, AgentConfig, AgentResponse,
    AuthoritativeMultiRunnerLifecycleBackend, DiscoveredLifecycle, EnrollmentState,
    FileRegistryStore, InProcessAdmissionCoordinator, IpcClient, IpcEndpoint, IpcRequest,
    IpcResponseBody, LiveScmExecutionGate, MockScmBackend, MockServiceRecord,
    MultiRunnerAdmissionCoordinator, OpaqueIdentityReference, PrivilegedScmHelper,
    RegistrationScope, RegistryBackendBinding, RegistryStore, RunnerPresentationStatus,
    RunnerRecord, RunnerRecordView, RunnerRegistry, ScmControlBackend, ServiceObservation,
    ServiceStartMode, SimulatedUserSessionProcessTransport, StandardSessionCoordinator,
    SyntheticScmTestGrant, UserMode, WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
};

const SERVICE: &str = "fixture-service";
const SESSION: &str = "fixture-session";

struct SelectorFixture {
    store: InProcessAdmissionCoordinator,
    writes: Mutex<Vec<(u64, bool)>>,
    assign_during_withdrawal: Mutex<Option<MockScmBackend>>,
}

impl MultiRunnerAdmissionCoordinator for SelectorFixture {
    fn observe_selector_detail(
        &self,
        scope: &RegistrationScope,
        id: u64,
    ) -> Result<crate::AdmissionSelectorObservation, String> {
        self.store.observe_selector_detail(scope, id)
    }

    fn advertise_selector(&self, scope: &RegistrationScope, id: u64) -> Result<bool, String> {
        let result = self.store.advertise_selector(scope, id)?;
        self.writes.lock().unwrap().push((id, true));
        Ok(result)
    }

    fn withdraw_selector(
        &self,
        scope: &RegistrationScope,
        id: u64,
    ) -> Result<(bool, Option<bool>), String> {
        let result = self.store.withdraw_selector(scope, id)?;
        if id == 1 {
            if let Some(scm) = self.assign_during_withdrawal.lock().unwrap().take() {
                scm.set_worker_busy(SERVICE, true);
            }
        }
        self.writes.lock().unwrap().push((id, false));
        Ok(result)
    }
}

struct Fixture {
    root: PathBuf,
    run: u128,
    service: RunnerRecord,
    session: RunnerRecord,
    scm: MockScmBackend,
    transport: Arc<SimulatedUserSessionProcessTransport>,
    selectors: Arc<SelectorFixture>,
}

impl Fixture {
    fn new() -> Self {
        let run = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("runnermesh-lrm-{}-{run}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let service = fixture_record(
            &root,
            SERVICE,
            1,
            RegistryBackendBinding::WindowsService {
                service_name: SERVICE.into(),
            },
        );
        let session = fixture_record(&root, SESSION, 2, RegistryBackendBinding::UserSession);
        fs::write(session.runner_home.join("run.cmd"), b"@echo off\r\n").unwrap();

        FileRegistryStore::new(root.join("runners-registry.json"))
            .save(&RunnerRegistry {
                records: vec![service.clone(), session.clone()],
                ..Default::default()
            })
            .unwrap();
        fs::write(
            root.join("config.json"),
            serde_json::to_vec(&AgentConfig {
                user_mode: UserMode::Idle,
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();

        let scm = MockScmBackend::new();
        scm.insert(service_observation(&service));
        let selectors = Arc::new(SelectorFixture {
            store: InProcessAdmissionCoordinator::new()
                .with_selector(service.registration_scope.clone(), service.runner_id, true)
                .with_selector(session.registration_scope.clone(), session.runner_id, true),
            writes: Mutex::new(Vec::new()),
            assign_during_withdrawal: Mutex::new(None),
        });
        Self {
            root,
            run,
            service,
            session,
            scm,
            transport: Arc::new(
                SimulatedUserSessionProcessTransport::new()
                    .with_active_session(SESSION, DiscoveredLifecycle::Listening),
            ),
            selectors,
        }
    }

    fn start(&self, instance: u8) -> (RunningInstalledAgentSandbox, IpcClient) {
        let gate = LiveScmExecutionGate::from_synthetic_test_grant(&SyntheticScmTestGrant::new(
            SERVICE,
            runner_service_image_token(&self.service.runner_home),
            true,
            true,
            false,
        ))
        .unwrap();
        let backend = AuthoritativeMultiRunnerLifecycleBackend::new(PrivilegedScmHelper::new(
            self.scm.clone(),
            gate,
        ))
        .with_admission_coordinator(self.selectors.clone())
        .with_session_coordinator(Arc::new(StandardSessionCoordinator::new(
            self.transport.clone(),
        )));
        let endpoint = IpcEndpoint::for_test_scope(format!("lrm-proof-{}-{instance}", self.run));
        let mut observer = RuntimeObserver::new(None, Vec::new());
        observer.fixture_host = Some(crate::HostEvidence {
            cpu_percent: Some(0),
            memory_available_bytes: Some(1024),
            user_idle_seconds: Some(3600),
            session: crate::SessionState::Active,
        });
        let runtime = start_agent_sandbox(
            InstalledAgentSandboxConfig {
                install_root: self.root.clone(),
                ipc_endpoint: endpoint.clone(),
                multi_runner_backend: Some(Arc::new(backend)),
                discovery_report: None,
                poll_interval: Duration::from_millis(40),
                enable_periodic_scheduler: true,
            },
            crate::runner_inventory::DISCOVERY_INTERVAL,
            false,
            observer,
        )
        .unwrap();
        (runtime, IpcClient::new(endpoint, Duration::from_secs(8)))
    }

    fn assert_original_files(&self) {
        for record in [&self.service, &self.session] {
            assert_eq!(
                fs::read(record.work_root.join("sentinel")).unwrap(),
                b"owned"
            );
        }
        assert_eq!(
            fs::read(self.session.runner_home.join("run.cmd")).unwrap(),
            b"@echo off\r\n"
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn fixture_record(
    root: &Path,
    key: &str,
    id: u64,
    backend: RegistryBackendBinding,
) -> RunnerRecord {
    let home = root.join(key);
    let work_root = home.join("_work");
    fs::create_dir_all(&work_root).unwrap();
    fs::write(work_root.join("sentinel"), b"owned").unwrap();
    RunnerRecord {
        local_runner_key: key.into(),
        registration_scope: RegistrationScope::Repository {
            owner: "fixture-owner".into(),
            repository: key.into(),
        },
        runner_id: id,
        expected_runner_name: key.into(),
        runner_home: home,
        work_root,
        execution_identity_ref: OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            format!("{id:064x}"),
        )
        .unwrap(),
        backend,
        desired_enabled: true,
        enrollment_state: EnrollmentState::Enrolled,
        credential_ref: None,
        managed_admission: false,
    }
}

fn service_observation(service: &RunnerRecord) -> MockServiceRecord {
    MockServiceRecord {
        observation: ServiceObservation {
            service_name: SERVICE.into(),
            state: DiscoveredLifecycle::Listening,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: false,
        image_token: runner_service_image_token(&service.runner_home),
        execution_identity_token: service.execution_identity_ref.key.clone(),
    }
}

fn call(client: &IpcClient, command: AgentCommand) -> AgentResponse {
    match client.call(IpcRequest::new(command)).unwrap().body {
        IpcResponseBody::Success(response) => *response,
        IpcResponseBody::Failure(error) => panic!("isolated Agent IPC failed: {error:?}"),
    }
}

fn set_enabled(client: &IpcClient, key: &str, enabled: bool) {
    let command = if enabled {
        AgentCommand::RunnersEnable {
            local_runner_key: key.into(),
            prepare_only: false,
        }
    } else {
        AgentCommand::RunnersDisable {
            local_runner_key: key.into(),
            prepare_only: false,
            when_idle: true,
        }
    };
    let AgentResponse::Runners(report) = call(client, command) else {
        panic!("expected runner intent receipt")
    };
    assert!(report.applied);
    assert_eq!(
        report
            .records
            .iter()
            .find(|row| row.local_runner_key == key)
            .unwrap()
            .desired_enabled,
        enabled
    );
}

fn status(client: &IpcClient, key: &str) -> RunnerRecordView {
    let response = call(
        client,
        AgentCommand::RunnersStatus {
            local_runner_key: Some(key.into()),
        },
    );
    let AgentResponse::Runners(report) = response else {
        panic!("expected runner status")
    };
    report.records.into_iter().next().unwrap()
}

fn wait_for_status(client: &IpcClient, key: &str, expected: RunnerPresentationStatus) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let actual = status(client, key).presentation_status;
        if actual == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{key}: expected {expected:?}, observed {actual:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

fn tick(runtime: &RunningInstalledAgentSandbox) {
    runtime
        .core()
        .lock()
        .unwrap()
        .observe_decide_reconcile()
        .unwrap();
}

#[test]
fn mixed_runner_lifecycle_survives_racing_assignment_and_agent_restart() {
    let fixture = Fixture::new();
    let (mut agent, client) = fixture.start(1);

    *fixture.selectors.assign_during_withdrawal.lock().unwrap() = Some(fixture.scm.clone());
    set_enabled(&client, SERVICE, false);
    wait_for_status(&client, SERVICE, RunnerPresentationStatus::Busy);
    tick(&agent);
    assert_eq!(fixture.scm.service_stop_calls(SERVICE), 0);
    assert_eq!(*fixture.selectors.writes.lock().unwrap(), vec![(1, false)]);

    agent.shutdown().unwrap();
    assert!(agent.is_completely_shutdown());
    let (mut reopened, client) = fixture.start(2);
    assert!(!status(&client, SERVICE).desired_enabled);
    assert!(status(&client, SESSION).desired_enabled);
    assert!(matches!(
        call(
            &client,
            AgentCommand::SetMode {
                mode: UserMode::ForceCi
            }
        ),
        AgentResponse::Accepted { .. }
    ));
    assert_eq!(
        status(&client, SERVICE).presentation_status,
        RunnerPresentationStatus::Busy
    );
    assert!(fixture.scm.service_actions(SERVICE).is_empty());
    assert!(fixture.transport.stopped.lock().unwrap().is_empty());
    assert!(fixture.transport.launched.lock().unwrap().is_empty());

    fixture.scm.set_worker_busy(SERVICE, false);
    wait_for_status(&client, SERVICE, RunnerPresentationStatus::Stopped);
    tick(&reopened);
    assert_eq!(fixture.scm.service_actions(SERVICE), vec!["stop"]);
    assert_eq!(
        fixture.scm.query_exact(SERVICE).unwrap().observation.state,
        DiscoveredLifecycle::Stopped
    );
    set_enabled(&client, SERVICE, true);
    wait_for_status(&client, SERVICE, RunnerPresentationStatus::Enabled);
    tick(&reopened);
    assert_eq!(fixture.scm.service_actions(SERVICE), vec!["stop", "start"]);
    assert!(fixture.transport.stopped.lock().unwrap().is_empty());
    assert!(fixture.transport.launched.lock().unwrap().is_empty());

    fixture
        .transport
        .active
        .lock()
        .unwrap()
        .insert(SESSION.into(), DiscoveredLifecycle::Busy);
    set_enabled(&client, SESSION, false);
    tick(&reopened);
    assert_eq!(
        status(&client, SESSION).presentation_status,
        RunnerPresentationStatus::Busy
    );
    assert!(fixture.transport.stopped.lock().unwrap().is_empty());
    assert_eq!(
        *fixture.selectors.writes.lock().unwrap(),
        vec![(1, false), (1, true), (2, false)]
    );

    fixture
        .transport
        .active
        .lock()
        .unwrap()
        .insert(SESSION.into(), DiscoveredLifecycle::Listening);
    wait_for_status(&client, SESSION, RunnerPresentationStatus::Stopped);
    set_enabled(&client, SESSION, true);
    wait_for_status(&client, SESSION, RunnerPresentationStatus::Enabled);
    tick(&reopened);
    assert_eq!(*fixture.transport.stopped.lock().unwrap(), vec![SESSION]);
    assert_eq!(*fixture.transport.launched.lock().unwrap(), vec![SESSION]);
    assert_eq!(fixture.scm.service_actions(SERVICE), vec!["stop", "start"]);
    assert_eq!(
        *fixture.selectors.writes.lock().unwrap(),
        vec![(1, false), (1, true), (2, false), (2, true)]
    );
    fixture.assert_original_files();
    reopened.shutdown().unwrap();
    println!("each backend: one stop, one start, exact selector transitions; busy restart: zero SCM stops before Worker completion");
}

#[test]
fn registered_service_drift_is_refused_before_writing_the_selector() {
    let fixture = Fixture::new();
    let (mut agent, client) = fixture.start(1);
    let mut account_drift = service_observation(&fixture.service);
    account_drift.execution_identity_token = "other-account".into();
    fixture.scm.insert(account_drift);
    set_enabled(&client, SERVICE, false);
    tick(&agent);
    assert_drift_refused(&agent, &client, SERVICE);
    assert!(status(&client, SESSION).desired_enabled);

    let mut image_drift = service_observation(&fixture.service);
    image_drift.image_token = "other-image".into();
    fixture.scm.insert(image_drift);
    tick(&agent);
    assert_drift_refused(&agent, &client, SERVICE);

    fixture
        .transport
        .active
        .lock()
        .unwrap()
        .insert(SESSION.into(), DiscoveredLifecycle::Unknown);
    set_enabled(&client, SESSION, false);
    tick(&agent);
    assert_drift_refused(&agent, &client, SESSION);
    agent.shutdown().unwrap();

    let writes = fixture.selectors.writes.lock().unwrap();
    assert!(
        writes.is_empty(),
        "drift allowed selector writes: {writes:?}"
    );
    assert!(fixture.scm.service_actions(SERVICE).is_empty());
    assert!(fixture.transport.stopped.lock().unwrap().is_empty());
    assert!(fixture.transport.launched.lock().unwrap().is_empty());
    fixture.assert_original_files();
    println!(
        "account drift, image drift, and unverified session: zero selector, SCM, or session writes"
    );
}

fn assert_drift_refused(runtime: &RunningInstalledAgentSandbox, client: &IpcClient, key: &str) {
    assert_eq!(
        status(client, key).presentation_status,
        RunnerPresentationStatus::Unknown
    );
    let core = runtime.core().lock().unwrap();
    let observations = core
        .multi_runner_backend()
        .unwrap()
        .observe_runners(&[key.into()]);
    let report = core.reconcile_runners(&observations);
    let result = report
        .results
        .iter()
        .find(|row| row.local_runner_key == key)
        .unwrap();
    assert_eq!(result.plan, crate::PerRunnerPlan::Refuse);
    assert_eq!(result.reason_code.as_str(), "runners-ownership-denied");
}
