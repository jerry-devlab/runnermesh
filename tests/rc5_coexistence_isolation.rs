//! RC5 F01: mixed-identity coexistence isolation.
//! Public-safe fixtures only — no private host, user, or repository identifiers.

use std::path::{Path, PathBuf};

use runnermesh::{
    handle_runners_command, observe_runner_processes_with_pids_from_images_with_exclusions,
    sibling_excluded_runner_process_ids, AgentCommand, DiscoveredLifecycle, DiscoveredRunner,
    DiscoveredRunnerIdentity, DiscoveredServiceBinding, DiscoveredSessionBinding,
    DiscoveryCapabilities, DiscoveryDisposition, DiscoveryEnumerationStatus, DiscoveryReport,
    OpaqueIdentityReference, ProcessImage, RegistrationScope, RegistryError, RunnerBackendKind,
    RunnerRegistry, RunnerRegistryEditor, SiblingServiceExclusion, RUNNER_DISCOVERY_SCHEMA_VERSION,
    WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
};

fn identity(hex64: &str) -> OpaqueIdentityReference {
    OpaqueIdentityReference::new(WINDOWS_SID_SHA256_IDENTITY_PROVIDER, hex64).unwrap()
}

fn home_a() -> PathBuf {
    PathBuf::from(r"C:\fixture\runners\home-a")
}

fn home_b() -> PathBuf {
    PathBuf::from(r"C:\fixture\runners\home-b")
}

fn ensure_home(home: &Path) {
    let bin = home.join("bin");
    let _ = std::fs::create_dir_all(&bin);
    let _ = std::fs::write(bin.join("Runner.Listener.exe"), b"fixture");
    let _ = std::fs::write(bin.join("Runner.Worker.exe"), b"fixture");
    let _ = std::fs::write(bin.join("RunnerService.exe"), b"fixture");
}

fn mixed_identity_images(home_b: &Path) -> Vec<ProcessImage> {
    vec![
        ProcessImage {
            process_id: 1000,
            executable_name: "RunnerService.exe".to_owned(),
            executable_path: Some(home_a().join("bin").join("RunnerService.exe")),
            user_matches_current: Some(false),
            user_sid: Some("S-1-5-20".to_owned()),
            parent_process_id: Some(4),
        },
        ProcessImage {
            process_id: 1001,
            executable_name: "Runner.Listener.exe".to_owned(),
            executable_path: None, // ACCESS_DENIED
            user_matches_current: None,
            user_sid: None,
            parent_process_id: Some(1000),
        },
        ProcessImage {
            process_id: 2001,
            executable_name: "Runner.Listener.exe".to_owned(),
            executable_path: Some(home_b.join("bin").join("Runner.Listener.exe")),
            user_matches_current: Some(true),
            user_sid: Some("S-1-5-21-fixture".to_owned()),
            parent_process_id: Some(3000),
        },
    ]
}

fn sibling_a() -> SiblingServiceExclusion {
    SiblingServiceExclusion {
        runner_home: home_a(),
        service_pid: 1000,
    }
}

fn session_candidate_b(
    home: PathBuf,
    complete: bool,
    lifecycle: DiscoveredLifecycle,
) -> DiscoveredRunner {
    DiscoveredRunner {
        local_discovery_key: "user-session|home:fixture-b".to_owned(),
        backend: RunnerBackendKind::UserSession,
        disposition: DiscoveryDisposition::ObservedOnly,
        refusal: None,
        identity: DiscoveredRunnerIdentity {
            registration_scope: Some(RegistrationScope::Repository {
                owner: "fixture-owner".to_owned(),
                repository: "fixture-repo-b".to_owned(),
            }),
            runner_id: Some(2),
            expected_runner_name: Some("fixture-runner-b".to_owned()),
            runner_home: home,
            work_root: Some(home_b().join("_work")),
            execution_identity_ref: Some(identity(
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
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
        process_evidence_complete: complete,
    }
}

fn service_candidate_a(complete: bool, lifecycle: DiscoveredLifecycle) -> DiscoveredRunner {
    DiscoveredRunner {
        local_discovery_key: "windows-service|home:fixture-a".to_owned(),
        backend: RunnerBackendKind::WindowsService,
        disposition: DiscoveryDisposition::ObservedOnly,
        refusal: None,
        identity: DiscoveredRunnerIdentity {
            registration_scope: Some(RegistrationScope::Repository {
                owner: "fixture-owner".to_owned(),
                repository: "fixture-repo-a".to_owned(),
            }),
            runner_id: Some(21),
            expected_runner_name: Some("fixture-runner-a".to_owned()),
            runner_home: home_a(),
            work_root: None,
            execution_identity_ref: Some(identity(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            )),
        },
        service: Some(DiscoveredServiceBinding {
            service_name: "actions.runner.fixture-a".to_owned(),
            display_name: None,
            image_path: Some(home_a().join("bin").join("RunnerService.exe")),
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
        process_evidence_complete: complete,
    }
}

fn mixed_report(global: DiscoveryEnumerationStatus) -> DiscoveryReport {
    let mut report = DiscoveryReport {
        schema_version: RUNNER_DISCOVERY_SCHEMA_VERSION,
        read_only: true,
        exhaustive: false,
        service_enumeration: DiscoveryEnumerationStatus::Ok,
        session_enumeration: DiscoveryEnumerationStatus::Ok,
        process_observation: global,
        candidates: vec![
            service_candidate_a(false, DiscoveredLifecycle::Unknown),
            session_candidate_b(home_b(), true, DiscoveredLifecycle::Listening),
        ],
    };
    report.reconcile_process_observation_from_candidates();
    report
}

#[test]
fn sibling_service_inaccessible_listener_does_not_poison_user_session() {
    let root = std::env::temp_dir().join(format!(
        "rm-rc5-f01-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let home_b = root.join("home-b");
    ensure_home(&home_a()); // best-effort; path may be non-writable on some hosts
    ensure_home(&home_b);

    let images = mixed_identity_images(&home_b);
    let siblings = vec![sibling_a()];
    let excluded = sibling_excluded_runner_process_ids(&home_b, &images, &siblings);
    assert!(
        excluded.contains(&1001),
        "inaccessible sibling Listener must be positively excluded"
    );

    let observed = observe_runner_processes_with_pids_from_images_with_exclusions(
        &home_b, &images, None, &siblings,
    );
    assert!(observed.listener_present);
    assert!(!observed.worker_present);
    assert!(
        observed.evidence_complete,
        "user-session observation must stay complete when sibling Listener is ACCESS_DENIED"
    );
    assert_eq!(observed.listener_pid, Some(2001));

    // Observing home-a must NOT exclude its own service tree.
    let observed_a = observe_runner_processes_with_pids_from_images_with_exclusions(
        &home_a(),
        &images,
        None,
        &siblings,
    );
    assert!(
        !observed_a.evidence_complete,
        "target Windows Service still fails closed on inaccessible Listener"
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn unattributable_inaccessible_listener_still_fails_closed_for_user_session() {
    let root = std::env::temp_dir().join(format!(
        "rm-rc5-f01-neg-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let home_b = root.join("home-b");
    ensure_home(&home_b);
    let mut images = mixed_identity_images(&home_b);
    // Replace sibling Listener with an unattributable parent.
    images[1].parent_process_id = Some(9999);
    let siblings = vec![sibling_a()];
    let observed = observe_runner_processes_with_pids_from_images_with_exclusions(
        &home_b, &images, None, &siblings,
    );
    assert!(
        !observed.evidence_complete,
        "unattributable inaccessible Listener must continue to fail closed"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn unattributable_inaccessible_worker_marks_busy_and_incomplete() {
    let root = std::env::temp_dir().join(format!(
        "rm-rc5-f01-worker-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let home_b = root.join("home-b");
    ensure_home(&home_b);
    let images = vec![
        ProcessImage {
            process_id: 2001,
            executable_name: "Runner.Listener.exe".to_owned(),
            executable_path: Some(home_b.join("bin").join("Runner.Listener.exe")),
            user_matches_current: Some(true),
            user_sid: None,
            parent_process_id: Some(3000),
        },
        ProcessImage {
            process_id: 7777,
            executable_name: "Runner.Worker.exe".to_owned(),
            executable_path: None,
            user_matches_current: None,
            user_sid: None,
            parent_process_id: Some(8888),
        },
    ];
    let observed =
        observe_runner_processes_with_pids_from_images_with_exclusions(&home_b, &images, None, &[]);
    assert!(observed.worker_present);
    assert!(!observed.evidence_complete);
    assert_eq!(observed.worker_pid, Some(7777));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn sibling_service_inaccessible_worker_excluded_from_user_session_only() {
    let root = std::env::temp_dir().join(format!(
        "rm-rc5-f01-sib-worker-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let home_b = root.join("home-b");
    ensure_home(&home_b);
    let mut images = mixed_identity_images(&home_b);
    images.push(ProcessImage {
        process_id: 1002,
        executable_name: "Runner.Worker.exe".to_owned(),
        executable_path: None,
        user_matches_current: None,
        user_sid: None,
        parent_process_id: Some(1001),
    });
    let siblings = vec![sibling_a()];
    let observed_b = observe_runner_processes_with_pids_from_images_with_exclusions(
        &home_b, &images, None, &siblings,
    );
    assert!(observed_b.evidence_complete);
    assert!(!observed_b.worker_present);

    let observed_a = observe_runner_processes_with_pids_from_images_with_exclusions(
        &home_a(),
        &images,
        None,
        &siblings,
    );
    assert!(observed_a.worker_present);
    assert!(!observed_a.evidence_complete);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn enroll_allows_complete_candidate_when_global_process_observation_incomplete() {
    let mut editor = RunnerRegistryEditor::new(RunnerRegistry::default()).unwrap();
    let report = mixed_report(DiscoveryEnumerationStatus::Incomplete);
    assert_eq!(
        report.process_observation,
        DiscoveryEnumerationStatus::Incomplete
    );
    let a = report
        .candidates
        .iter()
        .find(|c| c.local_discovery_key.contains("fixture-a"))
        .unwrap();
    let b = report
        .candidates
        .iter()
        .find(|c| c.local_discovery_key.contains("fixture-b"))
        .unwrap();
    assert!(!a.process_evidence_complete);
    assert!(b.process_evidence_complete);

    let enroll_b = AgentCommand::RunnersEnroll {
        local_runner_key: b.local_discovery_key.clone(),
        prepare_only: false,
    };
    let ok = handle_runners_command(&mut editor, Some(&report), &enroll_b).unwrap();
    assert!(ok.applied);
    let record = editor.registry().get(&b.local_discovery_key).unwrap();
    assert!(!record.managed_admission);

    let enroll_a = AgentCommand::RunnersEnroll {
        local_runner_key: a.local_discovery_key.clone(),
        prepare_only: false,
    };
    let err = handle_runners_command(&mut editor, Some(&report), &enroll_a);
    assert!(matches!(err, Err(RegistryError::ProcessEvidenceIncomplete)));
}

#[test]
fn enroll_still_refuses_unavailable_global_process_observation() {
    let mut editor = RunnerRegistryEditor::new(RunnerRegistry::default()).unwrap();
    let mut report = mixed_report(DiscoveryEnumerationStatus::Unavailable);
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
    let mut editor = RunnerRegistryEditor::new(RunnerRegistry::default()).unwrap();
    let mut report = mixed_report(DiscoveryEnumerationStatus::Ok);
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
    let mut report = DiscoveryReport {
        schema_version: RUNNER_DISCOVERY_SCHEMA_VERSION,
        read_only: true,
        exhaustive: false,
        service_enumeration: DiscoveryEnumerationStatus::Ok,
        session_enumeration: DiscoveryEnumerationStatus::Ok,
        process_observation: DiscoveryEnumerationStatus::Ok,
        candidates: vec![
            service_candidate_a(false, DiscoveredLifecycle::Unknown),
            session_candidate_b(home_b(), true, DiscoveredLifecycle::Listening),
        ],
    };
    report.reconcile_process_observation_from_candidates();
    assert_eq!(
        report.process_observation,
        DiscoveryEnumerationStatus::Incomplete
    );
}
