//! RC5 F01: mixed-identity coexistence isolation.
//! Public-safe fixtures only — no private host, user, or repository identifiers.
//! Every test allocates its own unique temporary directory and cleans up on Drop.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use runnermesh::{
    classify_service_discovery_observation, handle_runners_command, intersect_stable_scm_services,
    observe_runner_processes_with_pids_from_images_with_exclusions,
    sibling_excluded_runner_process_ids, AgentCommand, DiscoveredLifecycle, DiscoveredRunner,
    DiscoveredRunnerIdentity, DiscoveredServiceBinding, DiscoveredSessionBinding,
    DiscoveryCapabilities, DiscoveryDisposition, DiscoveryEnumerationStatus, DiscoveryReport,
    OpaqueIdentityReference, ProcessImage, RegistrationScope, RegistryError, RunnerBackendKind,
    RunnerRegistry, RunnerRegistryEditor, ScmServiceRunState, SiblingServiceExclusion,
    RUNNER_DISCOVERY_SCHEMA_VERSION, WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempFixture {
    root: PathBuf,
    home_a: PathBuf,
    home_b: PathBuf,
}

impl TempFixture {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rm-rc5-coexist-{tag}-{}-{id}-{nanos}",
            std::process::id()
        ));
        let home_a = root.join("home-a");
        let home_b = root.join("home-b");
        for home in [&home_a, &home_b] {
            let bin = home.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("Runner.Listener.exe"), b"fixture").unwrap();
            std::fs::write(bin.join("Runner.Worker.exe"), b"fixture").unwrap();
            std::fs::write(bin.join("RunnerService.exe"), b"fixture").unwrap();
        }
        Self {
            root,
            home_a,
            home_b,
        }
    }

    fn sibling_a(&self) -> SiblingServiceExclusion {
        SiblingServiceExclusion {
            runner_home: self.home_a.clone(),
            service_pid: 1000,
        }
    }

    fn mixed_identity_images(&self) -> Vec<ProcessImage> {
        vec![
            ProcessImage {
                process_id: 1000,
                executable_name: "RunnerService.exe".to_owned(),
                executable_path: Some(self.home_a.join("bin").join("RunnerService.exe")),
                user_matches_current: Some(false),
                user_sid: Some("S-1-5-20".to_owned()),
                parent_process_id: Some(4),
                creation_time_us: Some(10_000),
            },
            ProcessImage {
                process_id: 1001,
                executable_name: "Runner.Listener.exe".to_owned(),
                executable_path: None, // ACCESS_DENIED
                user_matches_current: None,
                user_sid: None,
                parent_process_id: Some(1000),
                creation_time_us: Some(11_000),
            },
            ProcessImage {
                process_id: 2001,
                executable_name: "Runner.Listener.exe".to_owned(),
                executable_path: Some(self.home_b.join("bin").join("Runner.Listener.exe")),
                user_matches_current: Some(true),
                user_sid: Some("S-1-5-21-fixture".to_owned()),
                parent_process_id: Some(3000),
                creation_time_us: Some(20_000),
            },
        ]
    }
}

impl Drop for TempFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn identity(hex64: &str) -> OpaqueIdentityReference {
    OpaqueIdentityReference::new(WINDOWS_SID_SHA256_IDENTITY_PROVIDER, hex64).unwrap()
}

fn service_candidate_a(
    home_a: &Path,
    process_evidence_complete: bool,
    lifecycle: DiscoveredLifecycle,
) -> DiscoveredRunner {
    DiscoveredRunner {
        local_discovery_key: "windows-service|home:aaaa|svc:1111".to_owned(),
        backend: RunnerBackendKind::WindowsService,
        disposition: DiscoveryDisposition::ObservedOnly,
        refusal: None,
        identity: DiscoveredRunnerIdentity {
            registration_scope: Some(RegistrationScope::Repository {
                owner: "fixture-org".to_owned(),
                repository: "fixture-repo-a".to_owned(),
            }),
            runner_id: Some(101),
            expected_runner_name: Some("fixture-runner-a".to_owned()),
            runner_home: home_a.to_path_buf(),
            work_root: Some(home_a.join("_work")),
            execution_identity_ref: Some(identity(
                "1111111111111111111111111111111111111111111111111111111111111111",
            )),
        },
        service: Some(DiscoveredServiceBinding {
            service_name: "actions.runner.fixture-org-fixture-repo-a.fixture-runner-a".to_owned(),
            display_name: Some("Fixture Runner A".to_owned()),
            image_path: Some(home_a.join("bin").join("RunnerService.exe")),
            state: lifecycle,
        }),
        session: None,
        observed_lifecycle: lifecycle,
        same_scope_collision: false,
        capabilities: DiscoveryCapabilities {
            service_control_contract: true,
            user_session_control_contract: false,
            enrollment_eligible: true,
        },
        process_evidence_complete,
    }
}

fn session_candidate_b(
    home_b: &Path,
    process_evidence_complete: bool,
    lifecycle: DiscoveredLifecycle,
) -> DiscoveredRunner {
    DiscoveredRunner {
        local_discovery_key: "user-session|home:bbbb".to_owned(),
        backend: RunnerBackendKind::UserSession,
        disposition: DiscoveryDisposition::ObservedOnly,
        refusal: None,
        identity: DiscoveredRunnerIdentity {
            registration_scope: Some(RegistrationScope::Repository {
                owner: "fixture-org".to_owned(),
                repository: "fixture-repo-b".to_owned(),
            }),
            runner_id: Some(202),
            expected_runner_name: Some("fixture-runner-b".to_owned()),
            runner_home: home_b.to_path_buf(),
            work_root: Some(home_b.join("_work")),
            execution_identity_ref: Some(identity(
                "2222222222222222222222222222222222222222222222222222222222222222",
            )),
        },
        service: None,
        session: Some(DiscoveredSessionBinding {
            current_user_owned: true,
            listener_present: matches!(
                lifecycle,
                DiscoveredLifecycle::Listening | DiscoveredLifecycle::Busy
            ),
            worker_present: matches!(lifecycle, DiscoveredLifecycle::Busy),
        }),
        observed_lifecycle: lifecycle,
        same_scope_collision: false,
        capabilities: DiscoveryCapabilities {
            service_control_contract: false,
            user_session_control_contract: true,
            enrollment_eligible: true,
        },
        process_evidence_complete,
    }
}

fn mixed_report(
    fixture: &TempFixture,
    process_observation: DiscoveryEnumerationStatus,
) -> DiscoveryReport {
    let mut report = DiscoveryReport {
        schema_version: RUNNER_DISCOVERY_SCHEMA_VERSION,
        read_only: true,
        exhaustive: false,
        service_enumeration: DiscoveryEnumerationStatus::Ok,
        session_enumeration: DiscoveryEnumerationStatus::Ok,
        process_observation,
        candidates: vec![
            service_candidate_a(&fixture.home_a, false, DiscoveredLifecycle::Unknown),
            session_candidate_b(&fixture.home_b, true, DiscoveredLifecycle::Listening),
        ],
    };
    report.reconcile_process_observation_from_candidates();
    report
}

#[test]
fn sibling_service_inaccessible_listener_does_not_poison_user_session() {
    let fx = TempFixture::new("sibling-listener");
    let images = fx.mixed_identity_images();
    let exclusions = vec![fx.sibling_a()];

    let excluded = sibling_excluded_runner_process_ids(&fx.home_b, &images, &exclusions);
    assert!(excluded.contains(&1001));
    assert!(!excluded.contains(&2001));

    let obs_b = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_b,
        &images,
        None,
        &exclusions,
    );
    assert!(obs_b.evidence_complete);
    assert!(obs_b.listener_present);
    assert!(!obs_b.worker_present);
    assert_eq!(obs_b.listener_pid, Some(2001));

    // Observing the sibling service home itself must STILL fail closed.
    let obs_a = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_a,
        &images,
        Some("S-1-5-20"),
        &exclusions,
    );
    assert!(!obs_a.evidence_complete);
}

#[test]
fn conflicting_service_image_path_refuses_exclusion() {
    let fx = TempFixture::new("conflicting-path");
    let mut images = fx.mixed_identity_images();
    images[0].executable_path = Some(fx.home_b.join("bin").join("RunnerService.exe"));
    let exclusions = vec![fx.sibling_a()];

    let excluded = sibling_excluded_runner_process_ids(&fx.home_b, &images, &exclusions);
    assert!(excluded.is_empty());
    let obs_b = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_b,
        &images,
        None,
        &exclusions,
    );
    assert!(!obs_b.evidence_complete);
}

#[test]
fn reused_parent_pid_for_listener_or_worker_refuses_exclusion() {
    let fx = TempFixture::new("reused-ppid");
    // Case A: orphaned Listener (created at 5_000) predates RunnerService (created at 10_000).
    let mut images_listener = fx.mixed_identity_images();
    images_listener[1].creation_time_us = Some(5_000);
    let excluded_l =
        sibling_excluded_runner_process_ids(&fx.home_b, &images_listener, &[fx.sibling_a()]);
    assert!(
        !excluded_l.contains(&1001),
        "Listener older than its claimed RunnerService parent indicates PID reuse"
    );
    let obs_l = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_b,
        &images_listener,
        None,
        &[fx.sibling_a()],
    );
    assert!(!obs_l.evidence_complete);

    // Case B: orphaned Worker (created at 9_000) predates sibling Listener (created at 11_000).
    let mut images_worker = fx.mixed_identity_images();
    images_worker.push(ProcessImage {
        process_id: 1002,
        executable_name: "Runner.Worker.exe".to_owned(),
        executable_path: None,
        user_matches_current: None,
        user_sid: None,
        parent_process_id: Some(1001),
        creation_time_us: Some(9_000),
    });
    let excluded_w =
        sibling_excluded_runner_process_ids(&fx.home_b, &images_worker, &[fx.sibling_a()]);
    assert!(excluded_w.contains(&1001));
    assert!(
        !excluded_w.contains(&1002),
        "Worker older than sibling Listener indicates parent PID reuse and must fail closed"
    );
    let obs_w = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_b,
        &images_worker,
        None,
        &[fx.sibling_a()],
    );
    assert!(!obs_w.evidence_complete);
    assert!(obs_w.worker_present);
    assert_eq!(obs_w.worker_pid, Some(1002));
}

#[test]
fn missing_creation_time_refuses_exclusion_fail_closed() {
    let fx = TempFixture::new("missing-ctime");
    let mut images = fx.mixed_identity_images();
    images[1].creation_time_us = None;
    let excluded = sibling_excluded_runner_process_ids(&fx.home_b, &images, &[fx.sibling_a()]);
    assert!(excluded.is_empty());
    let obs_b = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_b,
        &images,
        None,
        &[fx.sibling_a()],
    );
    assert!(!obs_b.evidence_complete);
}

#[test]
fn transitional_scm_state_fails_closed_even_when_observation_clean() {
    let (state, complete) = classify_service_discovery_observation(
        ScmServiceRunState::Transitional,
        false,
        false,
        true,
    );
    assert_eq!(state, DiscoveredLifecycle::Unknown);
    assert!(!complete);

    let (state_zero, complete_zero) =
        classify_service_discovery_observation(ScmServiceRunState::Running(0), false, false, true);
    assert_eq!(state_zero, DiscoveredLifecycle::Unknown);
    assert!(!complete_zero);

    let (state_stopped, complete_stopped) =
        classify_service_discovery_observation(ScmServiceRunState::Stopped, false, false, true);
    assert_eq!(state_stopped, DiscoveredLifecycle::Stopped);
    assert!(complete_stopped);

    let (state_running_no_listener, complete_no_listener) = classify_service_discovery_observation(
        ScmServiceRunState::Running(4242),
        false,
        false,
        true,
    );
    assert_eq!(state_running_no_listener, DiscoveredLifecycle::Unknown);
    assert!(!complete_no_listener);
}

#[test]
fn unstable_before_after_scm_intersection_drops_changed_or_vanished_pids() {
    let fx = TempFixture::new("scm-intersect");
    let before = vec![
        SiblingServiceExclusion {
            runner_home: fx.home_a.clone(),
            service_pid: 1000,
        },
        SiblingServiceExclusion {
            runner_home: fx.home_b.clone(),
            service_pid: 2000,
        },
    ];
    let after = vec![
        SiblingServiceExclusion {
            runner_home: fx.home_a.clone(),
            service_pid: 1000,
        },
        SiblingServiceExclusion {
            runner_home: fx.home_b.clone(),
            service_pid: 2999, // PID changed between snapshots
        },
    ];
    let stable = intersect_stable_scm_services(&before, &after);
    assert_eq!(stable.len(), 1);
    assert_eq!(stable[0].service_pid, 1000);
    assert_eq!(stable[0].runner_home, fx.home_a);
}

#[test]
fn non_direct_grandchild_worker_is_not_excluded() {
    let fx = TempFixture::new("non-direct-grandchild");
    let mut images = fx.mixed_identity_images();
    images.push(ProcessImage {
        process_id: 1050,
        executable_name: "cmd.exe".to_owned(),
        executable_path: None,
        user_matches_current: None,
        user_sid: None,
        parent_process_id: Some(1000),
        creation_time_us: Some(10_500),
    });
    images.push(ProcessImage {
        process_id: 1099,
        executable_name: "Runner.Worker.exe".to_owned(),
        executable_path: None,
        user_matches_current: None,
        user_sid: None,
        parent_process_id: Some(1050),
        creation_time_us: Some(12_000),
    });
    let exclusions = vec![fx.sibling_a()];

    let excluded = sibling_excluded_runner_process_ids(&fx.home_b, &images, &exclusions);
    assert!(excluded.contains(&1001));
    assert!(!excluded.contains(&1099));
    let obs_b = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_b,
        &images,
        None,
        &exclusions,
    );
    assert!(!obs_b.evidence_complete);
    assert!(obs_b.worker_present);
}

#[test]
fn unattributable_inaccessible_listener_still_fails_closed_for_user_session() {
    let fx = TempFixture::new("unattr-listener");
    let mut images = fx.mixed_identity_images();
    images.push(ProcessImage {
        process_id: 9001,
        executable_name: "Runner.Listener.exe".to_owned(),
        executable_path: None,
        user_matches_current: None,
        user_sid: None,
        parent_process_id: Some(9999),
        creation_time_us: Some(15_000),
    });
    let obs_b = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_b,
        &images,
        None,
        &[fx.sibling_a()],
    );
    assert!(!obs_b.evidence_complete);
}

#[test]
fn unattributable_inaccessible_worker_marks_busy_and_incomplete() {
    let fx = TempFixture::new("unattr-worker");
    let mut images = fx.mixed_identity_images();
    images.push(ProcessImage {
        process_id: 9002,
        executable_name: "Runner.Worker.exe".to_owned(),
        executable_path: None,
        user_matches_current: None,
        user_sid: None,
        parent_process_id: Some(8888),
        creation_time_us: Some(15_000),
    });
    let obs_b = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_b,
        &images,
        None,
        &[fx.sibling_a()],
    );
    assert!(!obs_b.evidence_complete);
    assert!(obs_b.worker_present);
    assert_eq!(obs_b.worker_pid, Some(9002));
}

#[test]
fn sibling_service_inaccessible_worker_excluded_from_user_session_only() {
    let fx = TempFixture::new("sibling-worker");
    let mut images = fx.mixed_identity_images();
    images.push(ProcessImage {
        process_id: 1002,
        executable_name: "Runner.Worker.exe".to_owned(),
        executable_path: None,
        user_matches_current: None,
        user_sid: None,
        parent_process_id: Some(1001),
        creation_time_us: Some(12_000),
    });
    let exclusions = vec![fx.sibling_a()];

    let obs_b = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_b,
        &images,
        None,
        &exclusions,
    );
    assert!(obs_b.evidence_complete);
    assert!(!obs_b.worker_present);

    let obs_a = observe_runner_processes_with_pids_from_images_with_exclusions(
        &fx.home_a,
        &images,
        Some("S-1-5-20"),
        &exclusions,
    );
    assert!(!obs_a.evidence_complete);
    assert!(obs_a.worker_present);
    assert_eq!(obs_a.worker_pid, Some(1002));
}

#[test]
fn enroll_allows_complete_candidate_when_global_process_observation_incomplete() {
    let fx = TempFixture::new("enroll-complete");
    let report = mixed_report(&fx, DiscoveryEnumerationStatus::Ok);
    assert_eq!(
        report.process_observation,
        DiscoveryEnumerationStatus::Incomplete
    );

    let mut editor = RunnerRegistryEditor::new(RunnerRegistry::default()).unwrap();
    let a = &report.candidates[0];
    let b = &report.candidates[1];

    let ok = handle_runners_command(
        &mut editor,
        Some(&report),
        &AgentCommand::RunnersEnroll {
            local_runner_key: b.local_discovery_key.clone(),
            prepare_only: false,
        },
    )
    .unwrap();
    assert!(ok.applied);
    let record = editor.registry().get(&b.local_discovery_key).unwrap();
    assert!(!record.managed_admission);

    let err = handle_runners_command(
        &mut editor,
        Some(&report),
        &AgentCommand::RunnersEnroll {
            local_runner_key: a.local_discovery_key.clone(),
            prepare_only: false,
        },
    );
    assert!(matches!(err, Err(RegistryError::ProcessEvidenceIncomplete)));
}

#[test]
fn enroll_still_refuses_unavailable_global_process_observation() {
    let fx = TempFixture::new("enroll-unavail");
    let mut editor = RunnerRegistryEditor::new(RunnerRegistry::default()).unwrap();
    let mut report = mixed_report(&fx, DiscoveryEnumerationStatus::Unavailable);
    report.process_observation = DiscoveryEnumerationStatus::Unavailable;
    let key = report.candidates[1].local_discovery_key.clone();
    let err = handle_runners_command(
        &mut editor,
        Some(&report),
        &AgentCommand::RunnersEnroll {
            local_runner_key: key,
            prepare_only: false,
        },
    );
    assert!(matches!(err, Err(RegistryError::ProcessEvidenceIncomplete)));
}

#[test]
fn enroll_refuses_target_with_incomplete_per_candidate_evidence() {
    let fx = TempFixture::new("enroll-incomplete-target");
    let mut editor = RunnerRegistryEditor::new(RunnerRegistry::default()).unwrap();
    let mut report = mixed_report(&fx, DiscoveryEnumerationStatus::Ok);
    report.candidates[1].process_evidence_complete = false;
    let key = report.candidates[1].local_discovery_key.clone();
    let err = handle_runners_command(
        &mut editor,
        Some(&report),
        &AgentCommand::RunnersEnroll {
            local_runner_key: key,
            prepare_only: false,
        },
    );
    assert!(matches!(err, Err(RegistryError::ProcessEvidenceIncomplete)));
}

#[test]
fn reconcile_keeps_global_incomplete_when_any_candidate_incomplete() {
    let fx = TempFixture::new("reconcile-incomplete");
    let mut report = DiscoveryReport {
        schema_version: RUNNER_DISCOVERY_SCHEMA_VERSION,
        read_only: true,
        exhaustive: false,
        service_enumeration: DiscoveryEnumerationStatus::Ok,
        session_enumeration: DiscoveryEnumerationStatus::Ok,
        process_observation: DiscoveryEnumerationStatus::Ok,
        candidates: vec![
            service_candidate_a(&fx.home_a, false, DiscoveredLifecycle::Unknown),
            session_candidate_b(&fx.home_b, true, DiscoveredLifecycle::Listening),
        ],
    };
    report.reconcile_process_observation_from_candidates();
    assert_eq!(
        report.process_observation,
        DiscoveryEnumerationStatus::Incomplete
    );
}
