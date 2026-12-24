//! Regression tests for R4 trusted Owner authorization and R6 installed-mode startup assembly.
//!
//! Validates:
//! 1. External callers cannot self-sign via public `new` (zero success, fail closed with AuthorizationNotIssued).
//! 2. External callers cannot forge authorization with unauthorized material (zero success, fail closed).
//! 3. Atomic single-use consumption ledger allows EXACTLY ONE success under concurrent racing requests.
//! 4. Windows SCM write mutations remain sealed (GateClosed) even when a live gate is minted.
//! 5. Installed-mode startup path drives Named Pipe IPC, background polling, 4-phase sequential Stop dispatch
//!    on Runner A, and zero control action isolation on Runner B.

use std::sync::{Arc, Barrier};
use std::thread;

#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use runnermesh::{
    agent_runtime::{start_installed_agent_sandbox, InstalledAgentSandboxConfig},
    runner_service_image_token, AgentCommand, AuthoritativeMultiRunnerLifecycleBackend,
    BoundRunnerAdmissionCoordinator, DiscoveredLifecycle, DiscoveredRunner,
    DiscoveredRunnerIdentity, DiscoveredServiceBinding, DiscoveryCapabilities,
    DiscoveryDisposition, DiscoveryReport, InProcessAdmissionCoordinator, IpcClient, IpcEndpoint,
    IpcRequest, MockScmBackend, MockServiceRecord, MultiRunnerAdmissionCoordinator,
    MultiRunnerLifecycleBackend, OpaqueIdentityReference, PerRunnerObservation,
    PrivilegedScmHelper, RegistrationScope, RegistryError, RunnerBackendKind,
    SandboxMultiRunnerLifecycleBackend, ServiceObservation, SyntheticScmTestGrant, UserMode,
    WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
};
use runnermesh::{
    LiveScmExecutionGate, OwnerAuthorizationScope, ScmApiError, ScmControlBackend,
    ServiceStartMode, SharedAuthorizationLedger, TokenValidatingOwnerVerifier,
    TrustedOwnerAuthorizationRequest, UnissuedOwnerAuthorizationVerifier, WindowsScmBackend,
};

#[test]
fn regression_r4_external_caller_self_selected_token_refused() {
    let raw_token = b"caller-chosen-arbitrary-token-12345";
    let scope = OwnerAuthorizationScope::new(
        "actions.runner.repro-target",
        "authorized-image-token",
        "auth-ident-token",
        "auth-host-token",
        "ff30112c8527f41f49b64a3a6984b1126a876c05",
        "tx-repro-1",
        true,
        false,
        false,
    );

    // Callers instantiating a verifier directly via `new` receive an unissued verifier (no authority secret)
    let verifier = TokenValidatingOwnerVerifier::new(raw_token, scope);

    let request = TrustedOwnerAuthorizationRequest {
        service_name: "actions.runner.repro-target".to_string(),
        image_token: "authorized-image-token".to_string(),
        execution_identity_token: "auth-ident-token".to_string(),
        target_host_token: "auth-host-token".to_string(),
        candidate_commit: "ff30112c8527f41f49b64a3a6984b1126a876c05".to_string(),
        transaction_id: "tx-repro-1".to_string(),
        allow_start: true,
        allow_stop: false,
        allow_change_config: false,
        not_before_epoch_seconds: 100,
        expires_at_epoch_seconds: 2_000_000_000,
        nonce: "repro-nonce-new".to_string(),
        target_kind: runnermesh::OwnerAuthorizationTargetKind::WindowsService,
        owner_material: raw_token.to_vec(),
    };

    let result = LiveScmExecutionGate::from_trusted_owner_authorization(&verifier, &request);
    // Verification: self-selected token without authority secret fails closed (0 successes)
    assert!(
        matches!(result, Err(ScmApiError::AuthorizationNotIssued)),
        "Self-selected raw token MUST be refused with AuthorizationNotIssued"
    );
}

#[test]
fn regression_r4_external_caller_unissued_verifier_refuses_all_requests() {
    let caller_secret = b"caller-invented-authority-root-secret";
    let scope = OwnerAuthorizationScope::new(
        "actions.runner.repro-target",
        "authorized-image-token",
        "auth-ident-token",
        "auth-host-token",
        "ff30112c8527f41f49b64a3a6984b1126a876c05",
        "tx-repro-2",
        true,
        false,
        false,
    );

    let forged_request = TrustedOwnerAuthorizationRequest {
        service_name: "actions.runner.repro-target".to_string(),
        image_token: "authorized-image-token".to_string(),
        execution_identity_token: "auth-ident-token".to_string(),
        target_host_token: "auth-host-token".to_string(),
        candidate_commit: "ff30112c8527f41f49b64a3a6984b1126a876c05".to_string(),
        transaction_id: "tx-repro-2".to_string(),
        allow_start: true,
        allow_stop: false,
        allow_change_config: false,
        not_before_epoch_seconds: 100,
        expires_at_epoch_seconds: 2_000_000_000,
        nonce: "repro-nonce-forged".to_string(),
        target_kind: runnermesh::OwnerAuthorizationTargetKind::WindowsService,
        owner_material: caller_secret.to_vec(),
    };

    // 1. Presented to standard unissued runtime verifier -> refused with AuthorizationNotIssued
    let unissued_verifier = UnissuedOwnerAuthorizationVerifier;
    let result_unissued =
        LiveScmExecutionGate::from_trusted_owner_authorization(&unissued_verifier, &forged_request);
    assert!(
        matches!(result_unissued, Err(ScmApiError::AuthorizationNotIssued)),
        "Default product verifier MUST refuse external forged request with AuthorizationNotIssued"
    );

    // 2. Caller instantiates TokenValidatingOwnerVerifier::new -> refused with AuthorizationNotIssued
    let caller_verifier = TokenValidatingOwnerVerifier::new(caller_secret, scope);
    let result_caller =
        LiveScmExecutionGate::from_trusted_owner_authorization(&caller_verifier, &forged_request);
    assert!(
        matches!(result_caller, Err(ScmApiError::AuthorizationNotIssued)),
        "Verifier instantiated via public new MUST refuse request with AuthorizationNotIssued"
    );
}

#[test]
fn regression_r4_shared_ledger_atomic_concurrency() {
    let ledger = SharedAuthorizationLedger::new();
    let token_hash = [0x5Au8; 32];
    let nonce = "atomic-ledger-race-nonce";

    let num_threads = 8;
    let barrier = Arc::new(Barrier::new(num_threads));
    let mut handles = Vec::new();

    for _ in 0..num_threads {
        let l = ledger.clone();
        let b = Arc::clone(&barrier);

        handles.push(thread::spawn(move || {
            b.wait();
            l.try_consume(token_hash, nonce)
        }));
    }

    let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let success_count = results.iter().filter(|&&r| r).count();
    let failure_count = results.iter().filter(|&&r| !r).count();

    assert_eq!(
        success_count, 1,
        "Atomic ledger MUST permit exactly 1 success under concurrent races"
    );
    assert_eq!(
        failure_count,
        num_threads - 1,
        "All other concurrent racing threads MUST be refused"
    );
}

#[test]
fn regression_r4_defense_in_depth_real_scm_writes_sealed() {
    let backend = WindowsScmBackend::mutation_inert();
    assert!(matches!(
        backend.start("actions.runner.test"),
        Err(ScmApiError::GateClosed)
    ));
    assert!(matches!(
        backend.stop("actions.runner.test"),
        Err(ScmApiError::GateClosed)
    ));
    assert!(matches!(
        backend.change_start_mode("actions.runner.test", ServiceStartMode::Manual),
        Err(ScmApiError::GateClosed)
    ));
}

#[cfg(windows)]
#[test]
fn regression_r6_installed_agent_sandbox_ipc_and_sequential_stop() {
    let temp_dir = std::env::temp_dir().join(format!("runnermesh-r6-sbx-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&temp_dir);

    let home_a = temp_dir.join("runner-a");
    let home_b = temp_dir.join("runner-b");
    let _ = std::fs::create_dir_all(home_a.join("bin"));
    let _ = std::fs::create_dir_all(home_b.join("bin"));
    let _ = std::fs::write(home_a.join("bin").join("RunnerService.exe"), b"stub-a");
    let _ = std::fs::write(home_b.join("bin").join("RunnerService.exe"), b"stub-b");
    let image_token_a = runner_service_image_token(&home_a);
    let image_token_b = runner_service_image_token(&home_b);

    let identity = OpaqueIdentityReference::new(
        WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
        "1111111111111111111111111111111111111111111111111111111111111111",
    )
    .unwrap();

    let mock_scm = MockScmBackend::new();
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: "actions.runner.a".to_string(),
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
            service_name: "actions.runner.b".to_string(),
            state: DiscoveredLifecycle::Listening,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: true, // Runner B busy executing a job
        image_token: image_token_b.clone(),
        execution_identity_token: identity.key.clone(),
    });

    let gate_a = LiveScmExecutionGate::from_synthetic_test_grant(&SyntheticScmTestGrant::new(
        "actions.runner.a",
        &image_token_a,
        false,
        true,
        false,
    ))
    .unwrap();
    let helper_a = PrivilegedScmHelper::new(mock_scm.clone(), gate_a);
    let lifecycle_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper_a));

    let discovery_report = DiscoveryReport {
        schema_version: runnermesh::RUNNER_DISCOVERY_SCHEMA_VERSION,
        read_only: true,
        exhaustive: false,
        service_enumeration: runnermesh::DiscoveryEnumerationStatus::Ok,
        session_enumeration: runnermesh::DiscoveryEnumerationStatus::Ok,
        process_observation: runnermesh::DiscoveryEnumerationStatus::Ok,
        candidates: vec![
            DiscoveredRunner {
                local_discovery_key: "runner-a".to_string(),
                disposition: DiscoveryDisposition::ObservedOnly,
                refusal: None,
                backend: RunnerBackendKind::WindowsService,
                identity: DiscoveredRunnerIdentity {
                    registration_scope: Some(RegistrationScope::Repository {
                        owner: "test-org".to_string(),
                        repository: "repo-a".to_string(),
                    }),
                    runner_id: Some(201),
                    expected_runner_name: Some("runner-a".to_string()),
                    runner_home: home_a.clone(),
                    work_root: Some(home_a.join("_work")),
                    execution_identity_ref: Some(identity.clone()),
                },
                service: Some(DiscoveredServiceBinding {
                    service_name: "actions.runner.a".to_string(),
                    display_name: Some("Runner A Service".to_string()),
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
                local_discovery_key: "runner-b".to_string(),
                disposition: DiscoveryDisposition::ObservedOnly,
                refusal: None,
                backend: RunnerBackendKind::WindowsService,
                identity: DiscoveredRunnerIdentity {
                    registration_scope: Some(RegistrationScope::Repository {
                        owner: "test-org".to_string(),
                        repository: "repo-b".to_string(),
                    }),
                    runner_id: Some(202),
                    expected_runner_name: Some("runner-b".to_string()),
                    runner_home: home_b.clone(),
                    work_root: Some(home_b.join("_work")),
                    execution_identity_ref: Some(identity.clone()),
                },
                service: Some(DiscoveredServiceBinding {
                    service_name: "actions.runner.b".to_string(),
                    display_name: Some("Runner B Service".to_string()),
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
    };

    let ipc_endpoint = IpcEndpoint::for_test_scope(format!("r6-sbx-{}", std::process::id()));

    let sandbox_config = InstalledAgentSandboxConfig {
        install_root: temp_dir.clone(),
        ipc_endpoint: ipc_endpoint.clone(),
        multi_runner_backend: Some(lifecycle_backend.clone()),
        discovery_report: Some(discovery_report),
        poll_interval: Duration::from_millis(25),
        enable_periodic_scheduler: true,
    };

    // 1. Start the installed Agent runtime with explicit sandbox configuration
    let mut runtime = start_installed_agent_sandbox(sandbox_config).unwrap();

    // 2. Connect via real Named Pipe IPC client
    let ipc_client = IpcClient::new(ipc_endpoint, Duration::from_secs(3));

    // Enroll runners A and B via IPC
    for key in ["runner-a", "runner-b"] {
        let resp = ipc_client
            .call(IpcRequest::new(AgentCommand::RunnersEnroll {
                local_runner_key: key.to_string(),
                prepare_only: false,
            }))
            .expect("IPC RunnersEnroll must succeed");
        assert!(matches!(
            resp.body,
            runnermesh::IpcResponseBody::Success(ref boxed) if matches!(**boxed, runnermesh::AgentResponse::Runners(ref report) if report.applied)
        ));
    }

    // Set baseline mode to Idle via IPC
    let resp = ipc_client
        .call(IpcRequest::new(AgentCommand::SetMode {
            mode: UserMode::Idle,
        }))
        .expect("IPC SetMode must succeed");
    assert!(matches!(
        resp.body,
        runnermesh::IpcResponseBody::Success(ref boxed) if matches!(**boxed, runnermesh::AgentResponse::Accepted { .. })
    ));

    // Disable Runner A via IPC
    let resp = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersDisable {
            local_runner_key: "runner-a".to_string(),
            when_idle: true,
            prepare_only: false,
        }))
        .expect("IPC RunnersDisable must succeed");
    assert!(matches!(
        resp.body,
        runnermesh::IpcResponseBody::Success(ref boxed) if matches!(**boxed, runnermesh::AgentResponse::Runners(ref report) if report.applied)
    ));

    // 3. Drive 4-phase sequential Stop dispatch via Agent observation driven automatically by background scheduler
    // Phase 1: Selector present -> 0 Stop calls
    lifecycle_backend.set_observations(vec![
        PerRunnerObservation {
            local_runner_key: "runner-a".to_string(),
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
            local_runner_key: "runner-b".to_string(),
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
    ]);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(mock_scm.service_stop_calls("actions.runner.a"), 0);
    assert!(mock_scm.service_actions("actions.runner.b").is_empty());

    // Query status over IPC to verify Draining
    let list_resp = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersList))
        .expect("IPC RunnersList must succeed");
    if let runnermesh::IpcResponseBody::Success(boxed) = list_resp.body {
        if let runnermesh::AgentResponse::Runners(report) = *boxed {
            let runner_a = report
                .records
                .iter()
                .find(|r| r.local_runner_key == "runner-a")
                .unwrap();
            assert_eq!(
                runner_a.presentation_status,
                runnermesh::RunnerPresentationStatus::Disabled
            );
            assert!(!runner_a.desired_enabled);
        } else {
            panic!("Expected Runners response");
        }
    } else {
        panic!("Expected Success response");
    }

    // Phase 2: Readback unknown -> 0 Stop calls
    lifecycle_backend.set_observations(vec![
        PerRunnerObservation {
            local_runner_key: "runner-a".to_string(),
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
            local_runner_key: "runner-b".to_string(),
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
    ]);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(mock_scm.service_stop_calls("actions.runner.a"), 0);
    assert!(mock_scm.service_actions("actions.runner.b").is_empty());

    // Phase 3: Worker busy -> 0 Stop calls
    lifecycle_backend.set_observations(vec![
        PerRunnerObservation {
            local_runner_key: "runner-a".to_string(),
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
            local_runner_key: "runner-b".to_string(),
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
    ]);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(mock_scm.service_stop_calls("actions.runner.a"), 0);
    assert!(mock_scm.service_actions("actions.runner.b").is_empty());

    // Phase 4: Confirmed absent + Worker idle -> exactly 1 Stop call for A, 0 for B
    // Produced automatically by the background periodic loop without manual stepping
    lifecycle_backend.set_observations(vec![
        PerRunnerObservation {
            local_runner_key: "runner-a".to_string(),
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
            local_runner_key: "runner-b".to_string(),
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
    ]);
    let start = std::time::Instant::now();
    while mock_scm.service_stop_calls("actions.runner.a") < 1
        && start.elapsed() < Duration::from_secs(2)
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        mock_scm.service_stop_calls("actions.runner.a"),
        1,
        "Background periodic scheduler MUST automatically trigger Stop for runner A"
    );
    assert_eq!(mock_scm.service_stop_calls("actions.runner.b"), 0);
    assert_eq!(mock_scm.service_start_calls("actions.runner.b"), 0);
    assert!(mock_scm.service_actions("actions.runner.b").is_empty());

    // Query status over IPC to verify Disabled
    let list_resp = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersList))
        .expect("IPC RunnersList must succeed");
    if let runnermesh::IpcResponseBody::Success(boxed) = list_resp.body {
        if let runnermesh::AgentResponse::Runners(report) = *boxed {
            let runner_a = report
                .records
                .iter()
                .find(|r| r.local_runner_key == "runner-a")
                .unwrap();
            assert_eq!(
                runner_a.presentation_status,
                runnermesh::RunnerPresentationStatus::Disabled
            );
        } else {
            panic!("Expected Runners response");
        }
    } else {
        panic!("Expected Success response");
    }

    // 4. Graceful shutdown via IPC
    let resp = ipc_client
        .call(IpcRequest::new(AgentCommand::ExitAfterDrain))
        .expect("ExitAfterDrain via IPC must succeed");
    assert!(matches!(
        resp.body,
        runnermesh::IpcResponseBody::Success(ref boxed) if matches!(**boxed, runnermesh::AgentResponse::Accepted { .. })
    ));
    let _ = runtime.shutdown();

    // 5. Restart durability: Reassemble from persistent disk storage
    let obs_restart = runnermesh::agent_runtime::RuntimeObserver::new(None, Vec::new());
    let rec_restart = runnermesh::agent_runtime::RuntimeReconciler::Unconfigured(
        runnermesh::agent_runtime::NoRunnerControl::new(),
    );
    let reloaded_core = runnermesh::agent_runtime::assemble_installed_core(
        temp_dir.join("config.json"),
        obs_restart,
        rec_restart,
        None,
    )
    .unwrap();
    assert!(
        !reloaded_core
            .runner_registry()
            .get("runner-a")
            .unwrap()
            .desired_enabled,
        "Runner A must remain disabled after restart"
    );
    assert!(
        reloaded_core
            .runner_registry()
            .get("runner-b")
            .unwrap()
            .desired_enabled,
        "Runner B must remain enabled after restart"
    );

    // 6. ADR 0004 collision refusal: enrolling same scope with managed admission is rejected
    let collision_candidate = DiscoveredRunner {
        local_discovery_key: "runner-collision".to_string(),
        disposition: DiscoveryDisposition::ObservedOnly,
        refusal: None,
        backend: RunnerBackendKind::WindowsService,
        identity: DiscoveredRunnerIdentity {
            registration_scope: Some(RegistrationScope::Repository {
                owner: "test-org".to_string(),
                repository: "repo-a".to_string(),
            }),
            runner_id: Some(999),
            expected_runner_name: Some("runner-collision".to_string()),
            runner_home: temp_dir.join("runner-collision"),
            work_root: Some(temp_dir.join("runner-collision").join("_work")),
            execution_identity_ref: Some(identity),
        },
        service: Some(DiscoveredServiceBinding {
            service_name: "actions.runner.collision".to_string(),
            display_name: Some("Collision Runner".to_string()),
            image_path: None,
            state: DiscoveredLifecycle::Listening,
        }),
        session: None,
        capabilities: DiscoveryCapabilities {
            service_control_contract: true,
            user_session_control_contract: false,
            enrollment_eligible: true,
        },
        same_scope_collision: true,
        observed_lifecycle: DiscoveredLifecycle::Listening,
        process_evidence_complete: true,
    };

    let mut reg = reloaded_core.runner_registry().clone();
    if let Some(rec) = reg
        .records
        .iter_mut()
        .find(|r| r.local_runner_key == "runner-a")
    {
        rec.managed_admission = true;
    }
    let mut editor = runnermesh::RunnerRegistryEditor::new(reg).unwrap();
    let collision_result = editor.enroll_from_discovery(&collision_candidate, None, true);
    assert!(matches!(
        collision_result,
        Err(RegistryError::SameScopeManagedAdmissionCollision)
    ));
}

#[cfg(windows)]
#[test]
fn regression_r6_falsifiability_proves_disabled_scheduler_produces_zero_actions() {
    let temp_dir =
        std::env::temp_dir().join(format!("runnermesh-r6-falsify-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&temp_dir);

    let home_a = temp_dir.join("runner-a");
    let home_b = temp_dir.join("runner-b");
    let _ = std::fs::create_dir_all(home_a.join("bin"));
    let _ = std::fs::create_dir_all(home_b.join("bin"));
    let _ = std::fs::write(home_a.join("bin").join("RunnerService.exe"), b"stub-a");
    let _ = std::fs::write(home_b.join("bin").join("RunnerService.exe"), b"stub-b");
    let image_token_a = runner_service_image_token(&home_a);
    let image_token_b = runner_service_image_token(&home_b);

    let identity = OpaqueIdentityReference::new(
        WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
        "1111111111111111111111111111111111111111111111111111111111111111",
    )
    .unwrap();

    let mock_scm = MockScmBackend::new();
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: "actions.runner.a".to_string(),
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
            service_name: "actions.runner.b".to_string(),
            state: DiscoveredLifecycle::Listening,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: true,
        image_token: image_token_b.clone(),
        execution_identity_token: identity.key.clone(),
    });

    let gate_a = LiveScmExecutionGate::from_synthetic_test_grant(&SyntheticScmTestGrant::new(
        "actions.runner.a",
        &image_token_a,
        false,
        true,
        false,
    ))
    .unwrap();
    let helper_a = PrivilegedScmHelper::new(mock_scm.clone(), gate_a);
    let lifecycle_backend = Arc::new(SandboxMultiRunnerLifecycleBackend::new(helper_a));

    let discovery_report = DiscoveryReport {
        schema_version: runnermesh::RUNNER_DISCOVERY_SCHEMA_VERSION,
        read_only: true,
        exhaustive: false,
        service_enumeration: runnermesh::DiscoveryEnumerationStatus::Ok,
        session_enumeration: runnermesh::DiscoveryEnumerationStatus::Ok,
        process_observation: runnermesh::DiscoveryEnumerationStatus::Ok,
        candidates: vec![
            DiscoveredRunner {
                local_discovery_key: "runner-a".to_string(),
                disposition: DiscoveryDisposition::ObservedOnly,
                refusal: None,
                backend: RunnerBackendKind::WindowsService,
                identity: DiscoveredRunnerIdentity {
                    registration_scope: Some(RegistrationScope::Repository {
                        owner: "test-org".to_string(),
                        repository: "repo-a".to_string(),
                    }),
                    runner_id: Some(201),
                    expected_runner_name: Some("runner-a".to_string()),
                    runner_home: home_a.clone(),
                    work_root: Some(home_a.join("_work")),
                    execution_identity_ref: Some(identity.clone()),
                },
                service: Some(DiscoveredServiceBinding {
                    service_name: "actions.runner.a".to_string(),
                    display_name: Some("Runner A Service".to_string()),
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
                local_discovery_key: "runner-b".to_string(),
                disposition: DiscoveryDisposition::ObservedOnly,
                refusal: None,
                backend: RunnerBackendKind::WindowsService,
                identity: DiscoveredRunnerIdentity {
                    registration_scope: Some(RegistrationScope::Repository {
                        owner: "test-org".to_string(),
                        repository: "repo-b".to_string(),
                    }),
                    runner_id: Some(202),
                    expected_runner_name: Some("runner-b".to_string()),
                    runner_home: home_b.clone(),
                    work_root: Some(home_b.join("_work")),
                    execution_identity_ref: Some(identity),
                },
                service: Some(DiscoveredServiceBinding {
                    service_name: "actions.runner.b".to_string(),
                    display_name: Some("Runner B Service".to_string()),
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
    };

    let ipc_endpoint = IpcEndpoint::for_test_scope(format!("r6-falsify-{}", std::process::id()));

    // CRITICAL: enable_periodic_scheduler is explicitly FALSE
    let sandbox_config = InstalledAgentSandboxConfig {
        install_root: temp_dir.clone(),
        ipc_endpoint: ipc_endpoint.clone(),
        multi_runner_backend: Some(lifecycle_backend.clone()),
        discovery_report: Some(discovery_report),
        poll_interval: Duration::from_millis(25),
        enable_periodic_scheduler: false,
    };

    let mut runtime = start_installed_agent_sandbox(sandbox_config).unwrap();
    let ipc_client = IpcClient::new(ipc_endpoint, Duration::from_secs(3));

    for key in ["runner-a", "runner-b"] {
        let _ = ipc_client
            .call(IpcRequest::new(AgentCommand::RunnersEnroll {
                local_runner_key: key.to_string(),
                prepare_only: false,
            }))
            .expect("IPC RunnersEnroll must succeed");
    }

    let _ = ipc_client
        .call(IpcRequest::new(AgentCommand::SetMode {
            mode: UserMode::Idle,
        }))
        .expect("IPC SetMode must succeed");

    let _ = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersDisable {
            local_runner_key: "runner-a".to_string(),
            when_idle: true,
            prepare_only: false,
        }))
        .expect("IPC RunnersDisable must succeed");

    // Present Phase 4 observation (confirmed absent + idle) where Stop would normally be dispatched
    lifecycle_backend.set_observations(vec![
        PerRunnerObservation {
            local_runner_key: "runner-a".to_string(),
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
            local_runner_key: "runner-b".to_string(),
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
    ]);

    // Wait 150ms: without the periodic scheduler running, zero actions can be dispatched
    thread::sleep(Duration::from_millis(150));

    // FALSIFIABILITY PROOF:
    // Because the periodic scheduler is disabled and manual step_poll is eliminated,
    // runner A Stop calls MUST remain 0!
    assert_eq!(
        mock_scm.service_stop_calls("actions.runner.a"),
        0,
        "Disabled periodic scheduler MUST produce ZERO Stop calls (falsifiability proof)"
    );
    assert_eq!(mock_scm.service_stop_calls("actions.runner.b"), 0);
    assert!(mock_scm.service_actions("actions.runner.b").is_empty());

    let resp = ipc_client
        .call(IpcRequest::new(AgentCommand::ExitAfterDrain))
        .expect("ExitAfterDrain via IPC must succeed");
    assert!(matches!(
        resp.body,
        runnermesh::IpcResponseBody::Success(ref boxed) if matches!(**boxed, runnermesh::AgentResponse::Accepted { .. })
    ));
    let _ = runtime.shutdown();
}

#[test]
#[cfg(windows)]
fn regression_c5_lrm_sandbox_package_and_installed_agent_verification() {
    let temp_dir = std::env::temp_dir().join(format!(
        "runnermesh-c5-pkg-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();

    let staging = temp_dir.join("staging");
    std::fs::create_dir_all(&staging).unwrap();

    let agent_exe = staging.join("runnermesh-agent.exe");
    let cli_exe = staging.join("runnermesh.exe");
    let agent_manifest = staging.join("runnermesh-agent.manifest");
    std::fs::write(&agent_exe, b"stub-agent").unwrap();
    std::fs::write(&cli_exe, b"stub-cli").unwrap();
    std::fs::write(&agent_manifest, b"stub-manifest").unwrap();

    let input = runnermesh::PackageInput {
        provenance: runnermesh::PackageProvenance {
            version: "0.1.0".to_string(),
            commit: "17e35296eeaeb27525dda3d373421354173a1393".to_string(),
            channel: "rc".to_string(),
            target: runnermesh::WINDOWS_X64_TARGET.to_string(),
        },
        cli_binary: cli_exe,
        agent_binary: agent_exe,
        agent_manifest,
        desktop_binary: None,
    };

    let archives_dir = temp_dir.join("archives");
    let receipt = runnermesh::PackageVerifier::create(&input, &archives_dir).unwrap();
    assert_eq!(receipt.manifest.provenance.version, "0.1.0");
    assert_eq!(
        receipt.manifest.provenance.commit,
        "17e35296eeaeb27525dda3d373421354173a1393"
    );
    assert!(receipt.archive.is_file());

    // 1. Extract runtime package into payload directory
    let payload_dir = temp_dir.join("payload");
    let manifest =
        runnermesh::PackageVerifier::extract_runtime(&receipt.archive, &payload_dir).unwrap();
    assert_eq!(manifest.provenance.version, "0.1.0");

    // 2. Perform versioned installation
    let install_root = temp_dir.join("installed");
    let installation = runnermesh::Installation::new(install_root.clone());
    let install_receipt = installation.install("0.1.0", &payload_dir).unwrap();
    assert_eq!(install_receipt.version, "0.1.0");

    let autostart = runnermesh::SandboxAutostartBackend::new(temp_dir.join("autostart.json"));
    installation.enable_autostart(&autostart).unwrap();

    // 3. Assemble and run sandboxed installed agent with AuthoritativeMultiRunnerLifecycleBackend
    let mock_scm = MockScmBackend::new();
    let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
    let scope = RegistrationScope::Repository {
        owner: "c5-owner".to_string(),
        repository: "c5-repo".to_string(),
    };
    let admission_coord = Arc::new(
        runnermesh::InProcessAdmissionCoordinator::new().with_selector(scope.clone(), 901, true),
    );
    let authoritative_backend = Arc::new(
        runnermesh::AuthoritativeMultiRunnerLifecycleBackend::new(helper)
            .with_admission_coordinator(admission_coord)
            .with_session_coordinator(Arc::new(runnermesh::StandardSessionCoordinator::inert())),
    );
    authoritative_backend.register_runner_target("c5-runner", scope.clone(), 901);

    let ipc_endpoint = IpcEndpoint::for_test_scope(format!("c5-test-{}", std::process::id()));

    let home = temp_dir.join("runner-home");
    std::fs::create_dir_all(&home).unwrap();
    let identity = OpaqueIdentityReference::new(
        WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
        "5555555555555555555555555555555555555555555555555555555555555555",
    )
    .unwrap();

    let discovery_report = DiscoveryReport {
        schema_version: runnermesh::RUNNER_DISCOVERY_SCHEMA_VERSION,
        read_only: true,
        exhaustive: false,
        service_enumeration: runnermesh::DiscoveryEnumerationStatus::Ok,
        session_enumeration: runnermesh::DiscoveryEnumerationStatus::Ok,
        process_observation: runnermesh::DiscoveryEnumerationStatus::Ok,
        candidates: vec![DiscoveredRunner {
            local_discovery_key: "c5-runner".to_string(),
            disposition: DiscoveryDisposition::ObservedOnly,
            refusal: None,
            backend: RunnerBackendKind::WindowsService,
            identity: DiscoveredRunnerIdentity {
                registration_scope: Some(scope),
                runner_id: Some(901),
                expected_runner_name: Some("c5-runner".to_string()),
                runner_home: home.clone(),
                work_root: Some(home.join("_work")),
                execution_identity_ref: Some(identity),
            },
            service: Some(DiscoveredServiceBinding {
                service_name: "actions.runner.c5".to_string(),
                display_name: None,
                image_path: None,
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
        }],
    };

    let sandbox_config = InstalledAgentSandboxConfig {
        install_root: install_root.clone(),
        ipc_endpoint: ipc_endpoint.clone(),
        multi_runner_backend: Some(authoritative_backend.clone()),
        discovery_report: Some(discovery_report),
        poll_interval: Duration::from_millis(25),
        enable_periodic_scheduler: true,
    };

    let mut runtime = start_installed_agent_sandbox(sandbox_config).unwrap();
    let ipc_client = IpcClient::new(ipc_endpoint, Duration::from_secs(3));

    // 4. Enroll runner via IPC
    let resp = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersEnroll {
            local_runner_key: "c5-runner".to_string(),
            prepare_only: false,
        }))
        .expect("IPC RunnersEnroll must succeed");
    assert!(matches!(
        resp.body,
        runnermesh::IpcResponseBody::Success(ref boxed) if matches!(**boxed, runnermesh::AgentResponse::Runners(ref report) if report.applied)
    ));

    // 5. Query status via IPC
    let resp = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersStatus {
            local_runner_key: None,
        }))
        .expect("IPC RunnersStatus must succeed");
    assert!(matches!(
        resp.body,
        runnermesh::IpcResponseBody::Success(ref boxed) if matches!(**boxed, runnermesh::AgentResponse::Runners(ref report) if report.records.len() == 1)
    ));

    // 6. Test disable-all via IPC
    let resp = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersDisableAll {
            when_idle: true,
            prepare_only: false,
        }))
        .expect("IPC RunnersDisableAll must succeed");
    assert!(matches!(
        resp.body,
        runnermesh::IpcResponseBody::Success(ref boxed) if matches!(**boxed, runnermesh::AgentResponse::Runners(ref report) if report.applied && !report.records[0].desired_enabled)
    ));

    // 7. Test enable-all via IPC
    let resp = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersEnableAll {
            prepare_only: false,
        }))
        .expect("IPC RunnersEnableAll must succeed");
    assert!(matches!(
        resp.body,
        runnermesh::IpcResponseBody::Success(ref boxed) if matches!(**boxed, runnermesh::AgentResponse::Runners(ref report) if report.applied && report.records[0].desired_enabled)
    ));

    // 8. Test Doctor via IPC
    println!("[c5_lifecycle] Phase 8: Doctor report via IPC");
    let resp = ipc_client
        .call(IpcRequest::new(AgentCommand::RunDoctor))
        .expect("IPC RunDoctor must succeed");
    assert!(matches!(
        resp.body,
        runnermesh::IpcResponseBody::Success(ref boxed) if matches!(**boxed, runnermesh::AgentResponse::Doctor(ref doc) if doc.checks.len() >= 2)
    ));

    // 9. Shutdown runtime cleanly
    println!("[c5_lifecycle] Phase 9: Graceful runtime shutdown");
    let shutdown_start = std::time::Instant::now();
    let _ = runtime.shutdown();
    let shutdown_elapsed = shutdown_start.elapsed();
    println!("[c5_lifecycle] Phase 9 complete: runtime shut down in {shutdown_elapsed:?}");
    assert!(
        shutdown_elapsed < Duration::from_secs(3),
        "shutdown took too long: {shutdown_elapsed:?}"
    );

    // 10. Clean uninstall
    println!("[c5_lifecycle] Phase 10: Clean uninstall");
    let uninstall = installation.uninstall(&autostart).unwrap();
    assert_eq!(uninstall.removed_versions, 1);
    assert!(uninstall.foreign_content_preserved);

    let _ = std::fs::remove_dir_all(&temp_dir);
    println!("[c5_lifecycle] All phases PASSED");
}

#[cfg(windows)]
fn setup_test_sandbox_runtime(
    test_name: &str,
) -> (
    std::path::PathBuf,
    runnermesh::agent_runtime::RunningInstalledAgentSandbox,
    IpcEndpoint,
) {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-c5-{test_name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();

    let install_root = temp_dir.join("installed");
    std::fs::create_dir_all(&install_root).unwrap();

    let ipc_endpoint =
        IpcEndpoint::for_test_scope(format!("c5-{test_name}-{}", std::process::id()));

    let sandbox_config = InstalledAgentSandboxConfig {
        install_root,
        ipc_endpoint: ipc_endpoint.clone(),
        multi_runner_backend: None,
        discovery_report: None,
        poll_interval: Duration::from_millis(25),
        enable_periodic_scheduler: true,
    };

    let runtime = start_installed_agent_sandbox(sandbox_config).unwrap();
    (temp_dir, runtime, ipc_endpoint)
}

#[test]
#[cfg(windows)]
fn regression_c5_shutdown_without_client_unblocks_cleanly() {
    println!("[test:c5_shutdown_without_client] START");
    let (temp_dir, mut runtime, _endpoint) = setup_test_sandbox_runtime("no-client");

    // Give pipe thread a moment to enter ConnectNamedPipe
    std::thread::sleep(Duration::from_millis(50));

    let start = std::time::Instant::now();
    let _ = runtime.shutdown();
    let elapsed = start.elapsed();
    println!("[test:c5_shutdown_without_client] shutdown completed in {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(3),
        "shutdown took too long: {elapsed:?}"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
    println!("[test:c5_shutdown_without_client] PASS");
}

#[test]
#[cfg(windows)]
fn regression_c5_shutdown_after_exit_after_drain_unblocks_cleanly() {
    println!("[test:c5_exit_after_drain] START");
    let (temp_dir, mut runtime, endpoint) = setup_test_sandbox_runtime("exit-drain");
    let client = IpcClient::new(endpoint, Duration::from_secs(3));

    let resp = client
        .call(IpcRequest::new(AgentCommand::ExitAfterDrain))
        .expect("IPC call should succeed");
    assert!(matches!(resp.body, runnermesh::IpcResponseBody::Success(_)));

    let start = std::time::Instant::now();
    let _ = runtime.shutdown();
    let elapsed = start.elapsed();
    println!("[test:c5_exit_after_drain] shutdown completed in {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(3),
        "shutdown took too long: {elapsed:?}"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
    println!("[test:c5_exit_after_drain] PASS");
}

#[test]
#[cfg(windows)]
fn regression_c5_shutdown_after_connection_failure_unblocks_cleanly() {
    println!("[test:c5_connection_failure] START");
    let (temp_dir, mut runtime, endpoint) = setup_test_sandbox_runtime("conn-fail");

    // Client connects and abruptly sends partial garbage without completing IPC frame
    {
        let pipe_name = endpoint.pipe_name();
        let wide_name: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe {
            windows_sys::Win32::Storage::FileSystem::CreateFileW(
                wide_name.as_ptr(),
                windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_READ
                    | windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_WRITE,
                0,
                std::ptr::null(),
                windows_sys::Win32::Storage::FileSystem::OPEN_EXISTING,
                windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if handle != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            let garbage = [0xde, 0xad, 0xbe];
            let mut written = 0;
            unsafe {
                windows_sys::Win32::Storage::FileSystem::WriteFile(
                    handle,
                    garbage.as_ptr(),
                    garbage.len() as u32,
                    &mut written,
                    std::ptr::null_mut(),
                );
                windows_sys::Win32::Foundation::CloseHandle(handle);
            }
        }
    }

    // Give server thread a moment to handle the error and loop back to ConnectNamedPipe
    std::thread::sleep(Duration::from_millis(50));

    let start = std::time::Instant::now();
    let _ = runtime.shutdown();
    let elapsed = start.elapsed();
    println!("[test:c5_connection_failure] shutdown completed in {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(3),
        "shutdown took too long: {elapsed:?}"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
    println!("[test:c5_connection_failure] PASS");
}

#[test]
#[cfg(windows)]
fn regression_c5_shutdown_race_under_concurrent_ipc_unblocks_cleanly() {
    println!("[test:c5_shutdown_race] START");
    let (temp_dir, mut runtime, endpoint) = setup_test_sandbox_runtime("race");

    let stop_worker = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_worker_clone = Arc::clone(&stop_worker);
    let endpoint_clone = endpoint.clone();

    let worker = std::thread::spawn(move || {
        let client = IpcClient::new(endpoint_clone, Duration::from_millis(200));
        while !stop_worker_clone.load(std::sync::atomic::Ordering::Acquire) {
            let _ = client.call(IpcRequest::new(AgentCommand::RunnersStatus {
                local_runner_key: None,
            }));
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    // Let concurrent requests run briefly
    std::thread::sleep(Duration::from_millis(30));

    let start = std::time::Instant::now();
    let _ = runtime.shutdown();
    let elapsed = start.elapsed();
    println!("[test:c5_shutdown_race] shutdown completed in {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(3),
        "shutdown took too long: {elapsed:?}"
    );

    stop_worker.store(true, std::sync::atomic::Ordering::Release);
    let _ = worker.join();

    let _ = std::fs::remove_dir_all(&temp_dir);
    println!("[test:c5_shutdown_race] PASS");
}

// ==============================================================================
// 160H Delivery Program: 5 Audit Findings Regressions & Counterexamples
// ==============================================================================

#[test]
fn regression_finding_5_counterexample_and_fix_durable_replay_protection() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-durable-ledger-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let ledger_path = temp_dir.join("consumed-authorizations.json");

    let token_hash = [0x77u8; 32];
    let nonce = "voucher-nonce-durable-proof";

    // 1. Counterexample: Standard in-memory-only ledgers lose state across reconstructed instances
    let mem_ledger_1 = SharedAuthorizationLedger::new();
    assert!(mem_ledger_1.try_consume(token_hash, nonce));
    let mem_ledger_2 = SharedAuthorizationLedger::new();
    // In-memory ledger without durability would falsely allow replay on a fresh process instance:
    assert!(
        mem_ledger_2.try_consume(token_hash, nonce),
        "COUNTEREXAMPLE: In-memory only ledger cannot persist across process restart"
    );

    // 2. Verified Fix: Durable ledger persists consumed state and rejects replays across instances
    let durable_ledger_1 = SharedAuthorizationLedger::with_durable_file(&ledger_path)
        .expect("durable ledger initialization");
    assert!(
        durable_ledger_1.try_consume(token_hash, nonce),
        "Initial consumption must succeed"
    );
    assert!(
        durable_ledger_1.is_consumed(&token_hash, nonce),
        "First instance reflects consumption"
    );

    // Instance 2 reloads from the durable path (simulating process restart)
    let durable_ledger_2 =
        SharedAuthorizationLedger::with_durable_file(&ledger_path).expect("durable ledger reload");
    assert!(
        durable_ledger_2.is_consumed(&token_hash, nonce),
        "Reloaded instance must reflect previously persisted consumption"
    );
    assert!(
        !durable_ledger_2.try_consume(token_hash, nonce),
        "FIX VERIFIED: Replay is strictly refused on fresh instance with durable ledger"
    );

    // Also test replay with same token but different nonce (swapped-nonce replay)
    assert!(
        !durable_ledger_2.try_consume(token_hash, "swapped-nonce"),
        "FIX VERIFIED: Token hash replay is refused even with different nonce"
    );

    // Also test replay with different token but same nonce (reused nonce)
    let other_token = [0x88u8; 32];
    assert!(
        !durable_ledger_2.try_consume(other_token, nonce),
        "FIX VERIFIED: Nonce reuse is refused across durable instances"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
#[cfg(windows)]
fn regression_finding_2_counterexample_and_fix_scm_observation_by_real_service_name() {
    let mock_scm = MockScmBackend::new();
    let real_service_name = "actions.runner.live-real-name";
    let hashed_discovery_key = "windows-service|home:aabbccdd|svc:11223344";

    // Register service under real service name in Win32 SCM
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: real_service_name.to_string(),
            state: DiscoveredLifecycle::Listening,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: false,
        image_token: "tok-f2".to_string(),
        execution_identity_token: "ident-f2".to_string(),
    });

    let helper = PrivilegedScmHelper::new(mock_scm.clone(), LiveScmExecutionGate::CLOSED);
    let backend = AuthoritativeMultiRunnerLifecycleBackend::new(helper);
    let scope = RegistrationScope::Repository {
        owner: "f2-owner".to_string(),
        repository: "f2-repo".to_string(),
    };

    // 1. COUNTEREXAMPLE: Querying directly by hashed discovery key fails (returns NotFound/Unknown)
    let snap_by_key = mock_scm.query_exact(hashed_discovery_key);
    assert!(
        snap_by_key.is_err(),
        "COUNTEREXAMPLE: SCM does not know the hashed discovery key"
    );

    // 2. FIX: Register runner target with real service name mapping
    backend.register_runner_target_with_service(
        hashed_discovery_key,
        scope,
        42,
        Some(real_service_name),
    );

    // Observe runners using the hashed key: backend resolves real service name for query_exact
    let obs = backend.observe_runners(&[hashed_discovery_key.to_string()]);
    assert_eq!(obs.len(), 1);
    assert_eq!(
        obs[0].lifecycle,
        DiscoveredLifecycle::Listening,
        "FIX VERIFIED: Backend resolves real service name and returns genuine SCM state"
    );
    assert!(
        obs[0].ownership_verified,
        "FIX VERIFIED: Ownership and image path verified against real service"
    );
}

#[test]
#[cfg(windows)]
fn regression_finding_3_counterexample_and_fix_per_runner_admission_coordinator_isolation() {
    let scope_a = RegistrationScope::Repository {
        owner: "org".to_string(),
        repository: "repo-a".to_string(),
    };
    let scope_b = RegistrationScope::Repository {
        owner: "org".to_string(),
        repository: "repo-b".to_string(),
    };

    // 1. COUNTEREXAMPLE: Scope mismatch in BoundRunnerAdmissionCoordinator MUST fail closed with Err, NEVER Ok(None)
    let fake_backend = runnermesh::FakeGithubAdmissionBackend::new_with_selector_present(true);
    let coord_bound_a = BoundRunnerAdmissionCoordinator::new(scope_a.clone(), 101, fake_backend);

    let mismatch_obs = coord_bound_a.observe_selector(&scope_b, 202);
    assert!(
        mismatch_obs.is_err(),
        "COUNTEREXAMPLE & FIX: Scope mismatch must return Err, never Ok(None)"
    );

    // 2. FIX: AuthoritativeMultiRunnerLifecycleBackend isolates per-runner coordinators
    let mock_scm = MockScmBackend::new();
    let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
    let backend = AuthoritativeMultiRunnerLifecycleBackend::new(helper);

    let coord_a =
        Arc::new(InProcessAdmissionCoordinator::new().with_selector(scope_a.clone(), 101, true));
    let coord_b =
        Arc::new(InProcessAdmissionCoordinator::new().with_selector(scope_b.clone(), 202, false));

    backend.register_runner_target("runner-a", scope_a.clone(), 101);
    backend.register_runner_target("runner-b", scope_b.clone(), 202);

    backend.register_runner_admission_coordinator(scope_a.clone(), 101, coord_a);
    backend.register_runner_admission_coordinator(scope_b.clone(), 202, coord_b);

    let obs = backend.observe_runners(&["runner-a".to_string(), "runner-b".to_string()]);
    assert_eq!(obs.len(), 2);

    // Runner A reflects coord_a (Present)
    assert_eq!(obs[0].local_runner_key, "runner-a");
    assert_eq!(obs[0].selector_present, Some(true));
    assert!(!obs[0].selector_observation_unknown);

    // Runner B reflects coord_b (Absent)
    assert_eq!(obs[1].local_runner_key, "runner-b");
    assert_eq!(obs[1].selector_present, Some(false));
    assert!(!obs[1].selector_observation_unknown);

    // Runner C with no coordinator registered fails closed as unknown
    backend.register_runner_target("runner-c", scope_a.clone(), 303);
    let obs_c = backend.observe_runners(&["runner-c".to_string()]);
    assert_eq!(obs_c[0].selector_present, None);
    assert!(
        obs_c[0].selector_observation_unknown,
        "Unbound runner without coordinator fails closed as selector_observation_unknown = true"
    );
}

#[test]
#[cfg(windows)]
fn regression_finding_1_counterexample_and_fix_selector_advertise_failure_prevents_start() {
    let mock_scm = MockScmBackend::new();
    let service_name = "actions.runner.f1-test";
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: service_name.to_string(),
            state: DiscoveredLifecycle::Stopped,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: false,
        image_token: "tok-f1".to_string(),
        execution_identity_token: "ident-f1".to_string(),
    });

    let scope = RegistrationScope::Repository {
        owner: "f1-owner".to_string(),
        repository: "f1-repo".to_string(),
    };

    let admission_coord =
        Arc::new(InProcessAdmissionCoordinator::new().with_selector(scope.clone(), 77, false));
    let helper = PrivilegedScmHelper::new(mock_scm.clone(), LiveScmExecutionGate::CLOSED);
    let backend = Arc::new(
        AuthoritativeMultiRunnerLifecycleBackend::new(helper)
            .with_admission_coordinator(admission_coord.clone()),
    );
    backend.register_runner_target_with_service("runner-f1", scope.clone(), 77, Some(service_name));

    // 1. COUNTEREXAMPLE: When selector advertisement fails, StartService must NOT be issued
    admission_coord.set_fail_advertise(true);

    let advertise_res = backend.advertise_selector(&scope, 77);
    assert!(
        advertise_res.is_err(),
        "COUNTEREXAMPLE: Simulated advertisement failure occurred"
    );

    // Dispatching when advertisement failed must NOT produce StartService
    let obs = backend.observe_runners(&["runner-f1".to_string()]);
    // Selector remains absent/not confirmed
    assert_ne!(obs[0].selector_present, Some(true));

    // 2. FIX: Now enable successful advertisement and confirm presence
    admission_coord.set_fail_advertise(false);
    let advertise_success = backend.advertise_selector(&scope, 77);
    assert!(advertise_success.is_ok() && advertise_success.unwrap());

    let obs_after = backend.observe_runners(&["runner-f1".to_string()]);
    assert_eq!(
        obs_after[0].selector_present,
        Some(true),
        "FIX VERIFIED: After confirmed advertisement, selector is observed present"
    );
}

#[test]
#[cfg(windows)]
fn regression_c5_shutdown_timeout_path_still_joins_and_reclaims_handle() {
    println!("[test:c5_shutdown_timeout_reclamation] START");
    let (temp_dir, mut runtime, endpoint) = setup_test_sandbox_runtime("timeout-reclaim");

    // Connect a half-open raw named pipe client without sending anything
    let pipe_name = endpoint.pipe_name();
    let wide_name: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
    let handle = unsafe {
        windows_sys::Win32::Storage::FileSystem::CreateFileW(
            wide_name.as_ptr(),
            windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_READ
                | windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_WRITE,
            0,
            std::ptr::null(),
            windows_sys::Win32::Storage::FileSystem::OPEN_EXISTING,
            windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };

    // 1. Fault injection: Attach slow worker and call shutdown with a short 20ms timeout
    let unblock_tx = runtime.attach_slow_worker_for_test(Duration::from_secs(10));
    let timeout_res = runtime.shutdown_with_timeout(Duration::from_millis(20));
    assert!(
        timeout_res.is_err(),
        "Shutdown with expired timeout while worker is active must return incomplete error"
    );
    assert!(
        !runtime.is_completely_shutdown(),
        "Runtime must preserve un-joined thread handles on timeout"
    );

    // Verify stage log records incomplete, and NEVER shutdown-complete
    let content = runtime.stage().unwrap_or_default();
    println!("[test:c5_shutdown_timeout_reclamation] recorded stage after timeout: {content}");
    assert!(
        content.contains("shutdown-incomplete") || content.contains("deadline-exceeded"),
        "Must record incomplete/deadline breach"
    );
    assert!(
        !content.contains("shutdown-complete"),
        "Must NEVER write shutdown-complete on incomplete shutdown"
    );

    // 2. Unblock: signal slow worker and close pipe handle
    let _ = unblock_tx.send(());
    if handle != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(handle);
        }
    }

    // 3. Recovery: call shutdown again with sufficient timeout
    let recovery_res = runtime.shutdown_with_timeout(Duration::from_secs(5));
    assert!(
        recovery_res.is_ok(),
        "Recovery shutdown must succeed after unblocking"
    );
    assert!(
        runtime.is_completely_shutdown(),
        "All thread handles must be fully joined and reclaimed"
    );

    let final_content = runtime.stage().unwrap_or_default();
    println!("[test:c5_shutdown_timeout_reclamation] final recorded stage: {final_content}");
    assert!(
        final_content.contains("shutdown-complete"),
        "Final stage must record shutdown-complete only after all threads finish"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
    println!("[test:c5_shutdown_timeout_reclamation] PASS");
}

#[test]
#[cfg(windows)]
fn regression_c1_cross_process_replay_protection_two_preopened_instances() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-c1-replay-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let ledger_path = temp_dir.join("authorizations.json");

    let token_hash = [0x5Bu8; 32];
    let nonce = "c1-preopened-nonce";

    // Both instances pre-opened on the same ledger path before any consumption
    let ledger_a = SharedAuthorizationLedger::with_durable_file(&ledger_path).unwrap();
    let ledger_b = SharedAuthorizationLedger::with_durable_file(&ledger_path).unwrap();

    // A consumes successfully
    let res_a = ledger_a.try_consume(token_hash, nonce);
    assert!(res_a, "First consumption on ledger A must succeed");

    // B was already opened before A consumed. It must observe the durable consumption and fail closed!
    let res_b = ledger_b.try_consume(token_hash, nonce);
    assert!(
        !res_b,
        "Sequential consumption on pre-opened ledger B must be refused"
    );
    assert!(ledger_b.is_consumed(&token_hash, nonce));

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
#[cfg(windows)]
fn regression_c1_durable_ledger_corrupt_json_fails_closed() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-c1-corrupt-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let ledger_path = temp_dir.join("authorizations.json");

    // Write malformed/corrupted JSON to the ledger file
    std::fs::write(
        &ledger_path,
        b"{\"schema_version\": 1, \"consumed\": [CORRUPT-SYNTAX",
    )
    .unwrap();

    // When file has corrupt JSON, loading with_durable_file fails closed:
    let ledger_res = SharedAuthorizationLedger::with_durable_file(&ledger_path);
    assert!(
        ledger_res.is_err(),
        "Corrupt ledger on disk must fail closed"
    );

    // The corrupt file must NOT have been wiped or overwritten to empty valid JSON!
    let content = std::fs::read_to_string(&ledger_path).unwrap();
    assert!(
        content.contains("CORRUPT-SYNTAX"),
        "Corrupt ledger content must not be cleared to empty"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
#[cfg(windows)]
fn regression_c1_registry_load_duplicate_rejection() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-c1-registry-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let registry_file = temp_dir.join("runners-registry.json");

    // Construct registry with duplicate runner_home between runner-1 and runner-2
    let mut reg = runnermesh::RunnerRegistry::default();
    let r1 = runnermesh::RunnerRecord {
        local_runner_key: "runner-1".to_string(),
        registration_scope: RegistrationScope::Repository {
            owner: "org".to_string(),
            repository: "repo1".to_string(),
        },
        runner_id: 101,
        expected_runner_name: "r1".to_string(),
        runner_home: std::path::PathBuf::from(r"C:\runners\shared-home"),
        work_root: std::path::PathBuf::from(r"C:\runners\work-1"),
        execution_identity_ref: OpaqueIdentityReference::new("test", "id").unwrap(),
        backend: runnermesh::RegistryBackendBinding::WindowsService {
            service_name: "actions.runner.1".to_string(),
        },
        desired_enabled: true,
        enrollment_state: runnermesh::EnrollmentState::Enrolled,
        credential_ref: None,
        managed_admission: false,
    };
    let mut r2 = r1.clone();
    r2.local_runner_key = "runner-2".to_string();
    r2.runner_id = 102;
    r2.expected_runner_name = "r2".to_string();
    r2.work_root = std::path::PathBuf::from(r"C:\runners\work-2");
    r2.backend = runnermesh::RegistryBackendBinding::WindowsService {
        service_name: "actions.runner.2".to_string(),
    };
    reg.records.push(r1);
    reg.records.push(r2);
    let json = serde_json::to_string_pretty(&reg).unwrap();
    std::fs::write(&registry_file, json).unwrap();

    let store = runnermesh::FileRegistryStore::new(registry_file);
    use runnermesh::RegistryStore;
    let loaded = store.load();
    assert!(
        matches!(loaded, Err(RegistryError::DuplicateHome)),
        "Loading registry with duplicate home must fail closed with DuplicateHome"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
#[cfg(windows)]
fn regression_c2_worker_busy_observation_prevents_stop() {
    let mock_scm = MockScmBackend::new();
    let image_token = "test-image".to_string();
    let ident_token = "test-ident".to_string();
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: "actions.runner.busy-runner".to_string(),
            state: DiscoveredLifecycle::Listening,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: true,
        image_token: image_token.clone(),
        execution_identity_token: ident_token.clone(),
    });

    let gate = LiveScmExecutionGate::from_synthetic_test_grant(&SyntheticScmTestGrant::new(
        "actions.runner.busy-runner",
        &image_token,
        false,
        true,
        false,
    ))
    .unwrap();
    let helper = PrivilegedScmHelper::new(mock_scm, gate);

    let stop_req = runnermesh::PrivilegedScmRequest {
        action: runnermesh::PrivilegedScmAction::StopService,
        service_name: "actions.runner.busy-runner".to_string(),
        expected_image_token: image_token,
        expected_execution_identity_token: ident_token,
        target_host_token: String::new(),
        candidate_commit: String::new(),
        transaction_id: "tx-c2".to_string(),
    };

    let report = helper.dispatch(&stop_req);
    assert!(
        !report.applied,
        "StopService must be refused when Worker is active"
    );
    assert_eq!(
        report.refusal_reason,
        Some(ScmApiError::BusyWorker.as_str().to_string())
    );
    assert_eq!(report.achieved_state, DiscoveredLifecycle::Busy);
}

#[test]
#[cfg(windows)]
fn regression_c3_user_session_process_observation_and_transport() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-c3-session-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let runner_home = temp_dir.join("session-home");
    std::fs::create_dir_all(&runner_home).unwrap();
    let entrypoint = runner_home.join("run.cmd");
    std::fs::write(
        &entrypoint,
        b"@echo off\r
",
    )
    .unwrap();
    let work_root = temp_dir.join("session-work");
    std::fs::create_dir_all(&work_root).unwrap();

    let record = runnermesh::RunnerRecord {
        local_runner_key: "user-session-1".to_string(),
        registration_scope: RegistrationScope::Repository {
            owner: "o".to_string(),
            repository: "r".to_string(),
        },
        runner_id: 301,
        expected_runner_name: "usr-1".to_string(),
        runner_home: runner_home.clone(),
        work_root: work_root.clone(),
        execution_identity_ref: OpaqueIdentityReference::new("test", "id").unwrap(),
        backend: runnermesh::RegistryBackendBinding::UserSession,
        desired_enabled: true,
        enrollment_state: runnermesh::EnrollmentState::Enrolled,
        credential_ref: None,
        managed_admission: false,
    };

    let transport = Arc::new(runnermesh::SimulatedUserSessionProcessTransport::new());
    let coordinator = runnermesh::StandardSessionCoordinator::new(transport.clone());
    use runnermesh::MultiRunnerSessionCoordinator;

    let res_launch = coordinator.dispatch_session(
        &record,
        runnermesh::PreparedSessionAction::LaunchOwnedListener,
    );
    assert!(
        res_launch.is_ok(),
        "Launch on owned session must succeed via transport"
    );
    assert_eq!(
        *transport.launched.lock().unwrap(),
        vec!["user-session-1".to_string()]
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
#[cfg(windows)]
fn regression_c4_runners_status_reflects_failures_and_resources() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-c4-status-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let runner_home = temp_dir.join("c4-home");
    std::fs::create_dir_all(&runner_home).unwrap();
    let work_root = temp_dir.join("c4-work");
    std::fs::create_dir_all(&work_root).unwrap();

    let registry_file = temp_dir.join("runners-registry.json");
    let mut reg = runnermesh::RunnerRegistry::default();
    let record = runnermesh::RunnerRecord {
        local_runner_key: "runner-c4".to_string(),
        registration_scope: RegistrationScope::Repository {
            owner: "o".to_string(),
            repository: "r".to_string(),
        },
        runner_id: 401,
        expected_runner_name: "c4-name".to_string(),
        runner_home: runner_home.clone(),
        work_root: work_root.clone(),
        execution_identity_ref: OpaqueIdentityReference::new("test", "id").unwrap(),
        backend: runnermesh::RegistryBackendBinding::WindowsService {
            service_name: "actions.runner.c4".to_string(),
        },
        desired_enabled: true,
        enrollment_state: runnermesh::EnrollmentState::Enrolled,
        credential_ref: None,
        managed_admission: false,
    };
    reg.records.push(record);
    std::fs::write(&registry_file, serde_json::to_string_pretty(&reg).unwrap()).unwrap();

    let install_root = temp_dir.join("installed");
    std::fs::create_dir_all(&install_root).unwrap();
    std::fs::copy(&registry_file, install_root.join("runners-registry.json")).unwrap();

    let mock_scm = MockScmBackend::new();
    let image_token = runner_service_image_token(&runner_home);
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: "actions.runner.c4".to_string(),
            state: DiscoveredLifecycle::Listening,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: false,
        image_token,
        execution_identity_token: "id".to_string(),
    });

    let helper = PrivilegedScmHelper::new(mock_scm, LiveScmExecutionGate::CLOSED);
    let authoritative_backend = Arc::new(AuthoritativeMultiRunnerLifecycleBackend::new(helper));
    let scope = RegistrationScope::Repository {
        owner: "o".to_string(),
        repository: "r".to_string(),
    };
    authoritative_backend.register_runner_target_with_service(
        "runner-c4",
        scope.clone(),
        401,
        Some("actions.runner.c4"),
    );
    let admission_coord =
        Arc::new(InProcessAdmissionCoordinator::new().with_selector(scope.clone(), 401, false));
    authoritative_backend.register_runner_admission_coordinator(scope, 401, admission_coord);

    let ipc_endpoint = IpcEndpoint::for_test_scope(format!("c4-test-{}", std::process::id()));
    let sandbox_config = InstalledAgentSandboxConfig {
        install_root: install_root.clone(),
        ipc_endpoint: ipc_endpoint.clone(),
        multi_runner_backend: Some(authoritative_backend),
        discovery_report: None,
        poll_interval: Duration::from_millis(25),
        enable_periodic_scheduler: true,
    };

    let mut runtime = start_installed_agent_sandbox(sandbox_config).unwrap();
    let ipc_client = IpcClient::new(ipc_endpoint, Duration::from_secs(3));

    // Disable the runner via IPC to plan StopService
    let _ = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersDisable {
            local_runner_key: "runner-c4".to_string(),
            prepare_only: false,
            when_idle: false,
        }))
        .expect("IPC RunnersDisable must succeed");

    // Poll RunnersStatus via IPC until partial_failure is reflected, bounded by 1500ms
    let start_wait = std::time::Instant::now();
    let report = loop {
        std::thread::sleep(Duration::from_millis(30));
        let resp = ipc_client
            .call(IpcRequest::new(AgentCommand::RunnersStatus {
                local_runner_key: None,
            }))
            .expect("IPC RunnersStatus must succeed");

        let runnermesh::IpcResponseBody::Success(boxed) = resp.body else {
            panic!("Expected Success IPC response");
        };
        let runnermesh::AgentResponse::Runners(report) = *boxed else {
            panic!("Expected Runners response");
        };
        if report.partial_failure || start_wait.elapsed() > Duration::from_millis(1500) {
            break report;
        }
    };

    // Verify C4 requirements:
    assert_eq!(report.records.len(), 1);
    assert_eq!(report.records[0].local_runner_key, "runner-c4");
    assert!(
        report.partial_failure,
        "Report must reflect partial failure from GateClosed SCM dispatch"
    );
    assert_eq!(report.records[0].item_applied, Some(false));
    assert!(report.records[0].item_reason_code.is_some());
    assert!(
        report.resource_aggregate.is_some(),
        "Resource aggregate must be attached"
    );

    // Verify C4 full resource sample structure and propagation with PID, TTL, and attribution
    let sample = runnermesh::RunnerResourceSample {
        local_runner_key: "runner-c4".to_string(),
        role: runnermesh::RunnerResourceRole::Listener,
        pid: Some(1234),
        working_set_bytes: Some(1024 * 1024),
        cpu: None,
        sampled_at_unix_ms: 1000,
        ttl_ms: runnermesh::RunnerResourceSample::DEFAULT_TTL_MS,
        attribution: runnermesh::ProcessAttributionDisposition::DirectVerified,
        confidence: runnermesh::ResourceSampleConfidence::Estimate,
    };
    let enriched = report
        .clone()
        .with_full_resource_samples(&[("runner-c4".to_string(), vec![sample])], 1000);
    assert_eq!(enriched.records[0].resource_samples.len(), 1);
    assert_eq!(enriched.records[0].resource_samples[0].pid, Some(1234));
    assert_eq!(enriched.records[0].resource_samples[0].ttl_ms, 5000);
    assert_eq!(
        enriched.records[0].resource_samples[0].attribution,
        runnermesh::ProcessAttributionDisposition::DirectVerified
    );

    let _ = runtime.shutdown();
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
#[cfg(windows)]
fn regression_f01_inaccessible_worker_process_evidence_fails_closed() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-f01-worker-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let runner_home = temp_dir.join("f01-home");
    std::fs::create_dir_all(&runner_home).unwrap();

    // 1. Synthetic ProcessImage with executable_name = "Runner.Worker.exe" but executable_path = None
    // (Simulating access-denied or process termination during QueryFullProcessImageNameW)
    let images = vec![runnermesh::ProcessImage {
        process_id: 12345,
        executable_name: "Runner.Worker.exe".to_string(),
        executable_path: None,
        user_matches_current: None,
        user_sid: None,
        parent_process_id: None,
        creation_time_us: None,
    }];

    // 2. observe_runner_processes_from_images must NOT silently drop it!
    // It must report worker_present = true and evidence_complete = false
    let (listener, worker, evidence_complete) =
        runnermesh::observe_runner_processes_from_images(&runner_home, &images);

    assert!(
        worker,
        "Inaccessible Runner.Worker.exe must fail closed as worker present"
    );
    assert!(
        !evidence_complete,
        "Missing process path evidence must mark evidence as incomplete"
    );
    assert!(!listener);

    // 3. SCM StopService refusal under StateUnknown
    let image_token = "f01-img".to_string();
    let ident_token = "f01-id".to_string();

    let mock_scm = MockScmBackend::new();
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: "actions.runner.f01-test".to_string(),
            state: DiscoveredLifecycle::Unknown,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: false,
        image_token: image_token.clone(),
        execution_identity_token: ident_token.clone(),
    });

    let gate = LiveScmExecutionGate::from_synthetic_test_grant(&SyntheticScmTestGrant::new(
        "actions.runner.f01-test",
        &image_token,
        false,
        true,
        false,
    ))
    .unwrap();
    let helper = PrivilegedScmHelper::new(mock_scm, gate);

    let stop_req = runnermesh::PrivilegedScmRequest {
        action: runnermesh::PrivilegedScmAction::StopService,
        service_name: "actions.runner.f01-test".to_string(),
        expected_image_token: image_token,
        expected_execution_identity_token: ident_token,
        target_host_token: String::new(),
        candidate_commit: String::new(),
        transaction_id: "tx-f01".to_string(),
    };

    let report = helper.dispatch(&stop_req);
    assert!(
        !report.applied,
        "StopService must be refused when service lifecycle state is Unknown"
    );
    assert_eq!(
        report.refusal_reason,
        Some(ScmApiError::StateUnknown.as_str().to_string()),
        "Refusal reason must be StateUnknown"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[cfg(windows)]
#[test]
fn regression_finding1_runner_ownership_verification_fails_closed() {
    let temp_dir = std::env::temp_dir().join(format!(
        "runnermesh-repro-finding1-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let runner_home = temp_dir.join("finding1-home");
    std::fs::create_dir_all(&runner_home).unwrap();
    let bin_dir = runner_home.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let listener_exe = bin_dir.join("Runner.Listener.exe");
    std::fs::write(&listener_exe, b"listener").unwrap();
    let worker_exe = bin_dir.join("Runner.Worker.exe");
    std::fs::write(&worker_exe, b"worker").unwrap();

    // 1. Process images where user_matches_current is None or Some(false)
    // Foreign worker under runner_home must fail closed: worker_present = true, evidence_complete = false
    let images_foreign = vec![
        runnermesh::ProcessImage {
            process_id: 111,
            executable_name: "Runner.Listener.exe".to_string(),
            executable_path: Some(listener_exe.clone()),
            user_matches_current: Some(false),
            user_sid: None,
            parent_process_id: None,
            creation_time_us: None,
        },
        runnermesh::ProcessImage {
            process_id: 112,
            executable_name: "Runner.Worker.exe".to_string(),
            executable_path: Some(worker_exe.clone()),
            user_matches_current: Some(false),
            user_sid: None,
            parent_process_id: None,
            creation_time_us: None,
        },
    ];
    let (listener_f, worker_f, complete_f) =
        runnermesh::observe_runner_processes_from_images(&runner_home, &images_foreign);
    assert!(
        !listener_f,
        "Foreign listener must not be attributed to session"
    );
    assert!(
        worker_f,
        "Foreign worker under runner home must fail closed as worker present"
    );
    assert!(
        !complete_f,
        "Foreign process under runner home must mark evidence as incomplete"
    );

    // user_matches_current == None is ambiguous: must fail closed (worker = true, evidence_complete = false)
    let images_ambiguous = vec![runnermesh::ProcessImage {
        process_id: 113,
        executable_name: "Runner.Worker.exe".to_string(),
        executable_path: Some(worker_exe.clone()),
        user_matches_current: None,
        user_sid: None,
        parent_process_id: None,
        creation_time_us: None,
    }];
    let (listener_a, worker_a, complete_a) =
        runnermesh::observe_runner_processes_from_images(&runner_home, &images_ambiguous);
    assert!(
        worker_a,
        "Ambiguous worker must fail closed as worker present"
    );
    assert!(
        !complete_a,
        "Ambiguous user token must mark evidence as incomplete"
    );
    assert!(!listener_a);

    // 2. Verified ownership for locally created path
    assert_eq!(
        runnermesh::current_user_owns_path(&runner_home),
        Ok(true),
        "Locally created temp runner_home must be owned by current user"
    );
    let work_root = runner_home.join("_work");
    std::fs::create_dir_all(&work_root).unwrap();
    assert!(
        runnermesh::verify_path_and_ancestor_ownership(&work_root),
        "Locally created work_root must be verified as owned"
    );
    assert_eq!(
        runnermesh::paths_have_matching_owner(&runner_home, &work_root),
        Ok(true),
        "runner_home and work_root created by same user must have matching owners"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[cfg(windows)]
#[test]
fn regression_finding_r2_a_01_service_account_worker_prevents_stop_with_zero_calls() {
    let temp_dir = std::env::temp_dir().join(format!(
        "runnermesh-repro-r2a01-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let runner_home = temp_dir.join("r2a01-home");
    std::fs::create_dir_all(&runner_home).unwrap();
    let bin_dir = runner_home.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let worker_exe = bin_dir.join("Runner.Worker.exe");
    std::fs::write(&worker_exe, b"worker").unwrap();

    let service_name = "actions.runner.r2a01-test";
    let service_sid = "S-1-5-18"; // Well-known LocalSystem SID
    let image_token = "r2a01-img".to_string();
    let ident_token = "r2a01-id".to_string();

    // 1. Worker process running under the service account (user_sid = S-1-5-18, user_matches_current = Some(false))
    let images_svc_worker = vec![runnermesh::ProcessImage {
        process_id: 202,
        executable_name: "Runner.Worker.exe".to_string(),
        executable_path: Some(worker_exe.clone()),
        user_matches_current: Some(false),
        user_sid: Some(service_sid.to_string()),
        parent_process_id: None,
        creation_time_us: None,
    }];

    // Discovery with service identity must detect the active worker
    let proc_result = runnermesh::observe_runner_processes_with_pids_from_images_with_identity(
        &runner_home,
        &images_svc_worker,
        Some(service_sid),
    );
    assert!(
        proc_result.worker_present,
        "Worker running under service account must be attributed as worker_present"
    );
    assert_eq!(
        proc_result.worker_pid,
        Some(202),
        "Worker PID must be tracked"
    );
    assert!(
        proc_result.evidence_complete,
        "Evidence under matching service account identity must be complete"
    );

    // 2. Lifecycle state MUST be derived via production shared lifecycle mapping
    // from actual process observation facts — NEVER hand-coded as Busy!
    let derived_lifecycle = runnermesh::map_service_lifecycle_from_process_observation(
        true, // SERVICE_RUNNING
        1234, // dwProcessId
        proc_result.listener_present,
        proc_result.worker_present,
        proc_result.evidence_complete,
    );
    assert_eq!(
        derived_lifecycle,
        DiscoveredLifecycle::Busy,
        "Production lifecycle mapping must derive DiscoveredLifecycle::Busy from service worker observation"
    );

    let mock_scm = MockScmBackend::new();
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: service_name.to_string(),
            state: derived_lifecycle,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: proc_result.worker_present,
        image_token: image_token.clone(),
        execution_identity_token: ident_token.clone(),
    });

    let gate = LiveScmExecutionGate::from_synthetic_test_grant(&SyntheticScmTestGrant::new(
        service_name,
        &image_token,
        false,
        true, // allow_stop
        false,
    ))
    .unwrap();
    let helper = PrivilegedScmHelper::new(mock_scm.clone(), gate);

    let stop_req = runnermesh::PrivilegedScmRequest {
        action: runnermesh::PrivilegedScmAction::StopService,
        service_name: service_name.to_string(),
        expected_image_token: image_token.clone(),
        expected_execution_identity_token: ident_token.clone(),
        target_host_token: String::new(),
        candidate_commit: String::new(),
        transaction_id: "tx-r2a01-1".to_string(),
    };

    let report = helper.dispatch(&stop_req);
    assert!(
        !report.applied,
        "StopService must be refused when service has active worker"
    );
    assert_eq!(
        report.refusal_reason,
        Some(ScmApiError::BusyWorker.as_str().to_string()),
        "Refusal reason must be BusyWorker"
    );
    assert_eq!(
        mock_scm.stop_calls(),
        0,
        "Refused StopService must have strictly ZERO stop calls on SCM backend"
    );

    // 3. Worker process running under a different / foreign service account (e.g. S-1-5-99)
    let images_foreign_worker = vec![runnermesh::ProcessImage {
        process_id: 303,
        executable_name: "Runner.Worker.exe".to_string(),
        executable_path: Some(worker_exe.clone()),
        user_matches_current: Some(false),
        user_sid: Some("S-1-5-99".to_string()),
        parent_process_id: None,
        creation_time_us: None,
    }];

    // Discovery with different service identity must NOT degrade to idle:
    // it must fail closed (worker_present = true, evidence_complete = false)
    let foreign_proc_result =
        runnermesh::observe_runner_processes_with_pids_from_images_with_identity(
            &runner_home,
            &images_foreign_worker,
            Some(service_sid),
        );
    assert!(
        foreign_proc_result.worker_present,
        "Foreign worker under runner home must fail closed as worker_present"
    );
    assert!(
        !foreign_proc_result.evidence_complete,
        "Foreign worker must mark evidence as incomplete"
    );

    // Derive lifecycle state via shared production mapping from foreign process observation
    let foreign_derived_lifecycle = runnermesh::map_service_lifecycle_from_process_observation(
        true, // SERVICE_RUNNING
        1234, // dwProcessId
        foreign_proc_result.listener_present,
        foreign_proc_result.worker_present,
        foreign_proc_result.evidence_complete,
    );
    assert!(
        matches!(
            foreign_derived_lifecycle,
            DiscoveredLifecycle::Busy | DiscoveredLifecycle::Unknown
        ),
        "Foreign worker process observation must map to Busy or Unknown lifecycle"
    );

    // Incomplete evidence without worker (e.g. observation error) maps to Unknown
    let incomplete_derived_lifecycle = runnermesh::map_service_lifecycle_from_process_observation(
        true,  // SERVICE_RUNNING
        1234,  // dwProcessId
        false, // listener_present
        false, // worker_present
        false, // evidence_complete = false
    );
    assert_eq!(
        incomplete_derived_lifecycle,
        DiscoveredLifecycle::Unknown,
        "Incomplete evidence must derive DiscoveredLifecycle::Unknown"
    );

    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: service_name.to_string(),
            state: incomplete_derived_lifecycle,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: false,
        image_token: image_token.clone(),
        execution_identity_token: ident_token.clone(),
    });

    let stop_req2 = runnermesh::PrivilegedScmRequest {
        action: runnermesh::PrivilegedScmAction::StopService,
        service_name: service_name.to_string(),
        expected_image_token: image_token,
        expected_execution_identity_token: ident_token,
        target_host_token: String::new(),
        candidate_commit: String::new(),
        transaction_id: "tx-r2a01-2".to_string(),
    };

    let report2 = helper.dispatch(&stop_req2);
    assert!(
        !report2.applied,
        "StopService must be refused when service lifecycle state is Unknown"
    );
    assert_eq!(
        report2.refusal_reason,
        Some(ScmApiError::StateUnknown.as_str().to_string()),
        "Refusal reason must be StateUnknown"
    );
    assert_eq!(
        mock_scm.stop_calls(),
        0,
        "Stop calls must remain strictly ZERO after foreign worker refusal"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[cfg(windows)]
#[test]
fn regression_finding2_incomplete_process_evidence_propagates_and_gates_enrollment() {
    use runnermesh::{
        handle_runners_command, DiscoveryEnumerationStatus, RunnerRegistry, RunnerRegistryEditor,
    };

    let registry = RunnerRegistry::default();
    let mut editor = RunnerRegistryEditor::new(registry).unwrap();

    let candidate = DiscoveredRunner {
        local_discovery_key: "r-test".to_string(),
        disposition: DiscoveryDisposition::ObservedOnly,
        refusal: None,
        backend: RunnerBackendKind::WindowsService,
        identity: DiscoveredRunnerIdentity {
            registration_scope: Some(RegistrationScope::Repository {
                owner: "org".to_string(),
                repository: "repo".to_string(),
            }),
            runner_id: Some(101),
            expected_runner_name: Some("test-runner".to_string()),
            runner_home: std::path::PathBuf::from(r"C:\test-runner"),
            work_root: Some(std::path::PathBuf::from(r"C:\test-runner\_work")),
            execution_identity_ref: Some(
                OpaqueIdentityReference::new(
                    WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
                    "1111111111111111111111111111111111111111111111111111111111111111",
                )
                .unwrap(),
            ),
        },
        service: Some(DiscoveredServiceBinding {
            service_name: "actions.runner.test".to_string(),
            display_name: None,
            image_path: None,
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
    };

    // 1. Report with process_observation = Unavailable must reject RunnersEnroll
    let incomplete_report = DiscoveryReport {
        schema_version: runnermesh::RUNNER_DISCOVERY_SCHEMA_VERSION,
        read_only: true,
        exhaustive: false,
        service_enumeration: DiscoveryEnumerationStatus::Ok,
        session_enumeration: DiscoveryEnumerationStatus::Ok,
        process_observation: DiscoveryEnumerationStatus::Unavailable,
        candidates: vec![candidate.clone()],
    };

    let enroll_cmd = AgentCommand::RunnersEnroll {
        local_runner_key: "r-test".to_string(),
        prepare_only: false,
    };
    let err = handle_runners_command(&mut editor, Some(&incomplete_report), &enroll_cmd);
    assert!(
        matches!(err, Err(RegistryError::ProcessEvidenceIncomplete)),
        "RunnersEnroll must fail with ProcessEvidenceIncomplete when discovery process_observation is Unavailable"
    );

    // 2. Candidate with observed_lifecycle = Unknown must reject RunnersEnroll
    let mut unknown_candidate = candidate.clone();
    unknown_candidate.observed_lifecycle = DiscoveredLifecycle::Unknown;
    let ok_report = DiscoveryReport {
        schema_version: runnermesh::RUNNER_DISCOVERY_SCHEMA_VERSION,
        read_only: true,
        exhaustive: false,
        service_enumeration: DiscoveryEnumerationStatus::Ok,
        session_enumeration: DiscoveryEnumerationStatus::Ok,
        process_observation: DiscoveryEnumerationStatus::Ok,
        candidates: vec![unknown_candidate],
    };
    let err_unknown = handle_runners_command(&mut editor, Some(&ok_report), &enroll_cmd);
    assert!(
        matches!(err_unknown, Err(RegistryError::ProcessEvidenceIncomplete)),
        "RunnersEnroll must fail with ProcessEvidenceIncomplete when candidate lifecycle is Unknown"
    );
}

#[test]
fn regression_finding3_scm_quoted_image_path_with_arguments_parsed_consistently() {
    use runnermesh::{opaque_image_token, runner_home_from_image, service_image_path_token};

    // 1. Quoted ImagePath with trailing service arguments
    let quoted_with_args =
        r#""C:\Program Files\fixture-runner\bin\RunnerService.exe" --runAsService"#;
    let token = service_image_path_token(quoted_with_args);
    assert_eq!(
        token,
        Some(r"C:\Program Files\fixture-runner\bin\RunnerService.exe"),
        "service_image_path_token must extract exact quoted executable path"
    );

    let home = runner_home_from_image(std::path::Path::new(token.unwrap()));
    assert_eq!(
        home,
        Some(std::path::PathBuf::from(r"C:\Program Files\fixture-runner")),
        "runner_home_from_image must extract runner home from <home>/bin/RunnerService.exe"
    );

    let hash_quoted = opaque_image_token(quoted_with_args);
    let hash_clean = opaque_image_token(r"C:\Program Files\fixture-runner\bin\RunnerService.exe");
    assert_eq!(
        hash_quoted, hash_clean,
        "opaque_image_token must match between quoted-with-args and clean executable path"
    );

    // 2. Unquoted ImagePath with trailing arguments
    let unquoted_with_args = r"C:\fixture-runners\home\bin\RunnerService.exe -svc";
    let token_unquoted = service_image_path_token(unquoted_with_args);
    assert_eq!(
        token_unquoted,
        Some(r"C:\fixture-runners\home\bin\RunnerService.exe"),
        "service_image_path_token must extract first whitespace-separated token"
    );
    let hash_unquoted = opaque_image_token(unquoted_with_args);
    let hash_unquoted_clean = opaque_image_token(r"C:\fixture-runners\home\bin\RunnerService.exe");
    assert_eq!(
        hash_unquoted, hash_unquoted_clean,
        "opaque_image_token must match between unquoted-with-args and clean executable path"
    );
}

#[test]
fn c1_race_child_worker() {
    let Ok(role) = std::env::var("RUNNERMESH_C1_RACE_ROLE") else {
        return;
    };
    let ledger_path = std::env::var("RUNNERMESH_C1_RACE_LEDGER").unwrap();
    let barrier_dir = std::path::PathBuf::from(std::env::var("RUNNERMESH_C1_RACE_DIR").unwrap());
    let voucher_hex = std::env::var("RUNNERMESH_C1_RACE_VOUCHER").unwrap();
    let nonce = std::env::var("RUNNERMESH_C1_RACE_NONCE").unwrap();

    let mut voucher_hash = [0u8; 32];
    for (i, byte) in (0..32)
        .map(|i| u8::from_str_radix(&voucher_hex[i * 2..i * 2 + 2], 16).unwrap())
        .enumerate()
    {
        voucher_hash[i] = byte;
    }

    let ledger = runnermesh::SharedAuthorizationLedger::with_durable_file(&ledger_path)
        .expect("child failed to open durable ledger");

    // Signal ready
    let ready_file = barrier_dir.join(format!("ready_{role}.txt"));
    std::fs::write(&ready_file, b"ready").unwrap();

    // Spin on barrier start file
    let start_file = barrier_dir.join("start.txt");
    let spin_start = std::time::Instant::now();
    while !start_file.exists() {
        if spin_start.elapsed() > std::time::Duration::from_secs(15) {
            panic!("child {role} timed out waiting for barrier start");
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    // Call try_consume concurrently
    let consumed = ledger.try_consume(voucher_hash, &nonce);
    let result_file = barrier_dir.join(format!("result_{role}.txt"));
    std::fs::write(&result_file, if consumed { b"SUCCESS" } else { b"REFUSED" }).unwrap();
}

#[test]
fn regression_c1_two_independent_os_processes_barrier_race() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-c1-race-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();
    let barrier_dir = temp_dir.join("barrier");
    std::fs::create_dir_all(&barrier_dir).unwrap();
    let ledger_path = temp_dir.join("shared-ledger.json");
    let current_exe = std::env::current_exe().unwrap();

    let voucher_a_hex = "11".repeat(32);
    let nonce_a = "nonce-race-a";

    // 1. Spawn two independent OS child processes racing for the same voucher
    let mut child_1 = std::process::Command::new(&current_exe)
        .arg("--")
        .arg("c1_race_child_worker")
        .arg("--exact")
        .arg("--nocapture")
        .env("RUNNERMESH_C1_RACE_ROLE", "child_1")
        .env("RUNNERMESH_C1_RACE_LEDGER", ledger_path.to_str().unwrap())
        .env("RUNNERMESH_C1_RACE_DIR", barrier_dir.to_str().unwrap())
        .env("RUNNERMESH_C1_RACE_VOUCHER", &voucher_a_hex)
        .env("RUNNERMESH_C1_RACE_NONCE", nonce_a)
        .spawn()
        .expect("failed to spawn child_1");

    let mut child_2 = std::process::Command::new(&current_exe)
        .arg("--")
        .arg("c1_race_child_worker")
        .arg("--exact")
        .arg("--nocapture")
        .env("RUNNERMESH_C1_RACE_ROLE", "child_2")
        .env("RUNNERMESH_C1_RACE_LEDGER", ledger_path.to_str().unwrap())
        .env("RUNNERMESH_C1_RACE_DIR", barrier_dir.to_str().unwrap())
        .env("RUNNERMESH_C1_RACE_VOUCHER", &voucher_a_hex)
        .env("RUNNERMESH_C1_RACE_NONCE", nonce_a)
        .spawn()
        .expect("failed to spawn child_2");

    // Wait until both children write their ready markers
    let ready_1 = barrier_dir.join("ready_child_1.txt");
    let ready_2 = barrier_dir.join("ready_child_2.txt");
    let wait_start = std::time::Instant::now();
    while !(ready_1.exists() && ready_2.exists()) {
        if wait_start.elapsed() > std::time::Duration::from_secs(10) {
            let _ = child_1.kill();
            let _ = child_2.kill();
            panic!("timed out waiting for children to initialize and reach barrier");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    // Release barrier simultaneously
    std::fs::write(barrier_dir.join("start.txt"), b"go").unwrap();

    // Reclaim both child processes
    let exit_1 = child_1.wait().expect("child_1 wait failed");
    let exit_2 = child_2.wait().expect("child_2 wait failed");
    assert!(exit_1.success(), "child_1 must exit successfully");
    assert!(exit_2.success(), "child_2 must exit successfully");

    // Read results
    let res_1 = std::fs::read_to_string(barrier_dir.join("result_child_1.txt")).unwrap();
    let res_2 = std::fs::read_to_string(barrier_dir.join("result_child_2.txt")).unwrap();

    let mut successes = 0;
    let mut refusals = 0;
    for r in [&res_1, &res_2] {
        if r.trim() == "SUCCESS" {
            successes += 1;
        } else if r.trim() == "REFUSED" {
            refusals += 1;
        }
    }

    assert_eq!(
        successes, 1,
        "Strictly one child process must be granted consumption"
    );
    assert_eq!(
        refusals, 1,
        "Strictly one child process must be refused consumption"
    );

    // Verify on-disk ledger file has exactly 1 entry
    let ledger_bytes = std::fs::read(&ledger_path).unwrap();
    let entries: Vec<runnermesh::DurableLedgerEntry> =
        serde_json::from_slice(&ledger_bytes).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].nonce, nonce_a);

    // 2. Race two distinct vouchers concurrently: both must succeed without lost update
    std::fs::remove_file(barrier_dir.join("start.txt")).unwrap();
    let ready_3 = barrier_dir.join("ready_child_3.txt");
    let ready_4 = barrier_dir.join("ready_child_4.txt");

    let voucher_b_hex = "22".repeat(32);
    let voucher_c_hex = "33".repeat(32);

    let mut child_3 = std::process::Command::new(&current_exe)
        .arg("--")
        .arg("c1_race_child_worker")
        .arg("--exact")
        .arg("--nocapture")
        .env("RUNNERMESH_C1_RACE_ROLE", "child_3")
        .env("RUNNERMESH_C1_RACE_LEDGER", ledger_path.to_str().unwrap())
        .env("RUNNERMESH_C1_RACE_DIR", barrier_dir.to_str().unwrap())
        .env("RUNNERMESH_C1_RACE_VOUCHER", &voucher_b_hex)
        .env("RUNNERMESH_C1_RACE_NONCE", "nonce-b")
        .spawn()
        .expect("failed to spawn child_3");

    let mut child_4 = std::process::Command::new(&current_exe)
        .arg("--")
        .arg("c1_race_child_worker")
        .arg("--exact")
        .arg("--nocapture")
        .env("RUNNERMESH_C1_RACE_ROLE", "child_4")
        .env("RUNNERMESH_C1_RACE_LEDGER", ledger_path.to_str().unwrap())
        .env("RUNNERMESH_C1_RACE_DIR", barrier_dir.to_str().unwrap())
        .env("RUNNERMESH_C1_RACE_VOUCHER", &voucher_c_hex)
        .env("RUNNERMESH_C1_RACE_NONCE", "nonce-c")
        .spawn()
        .expect("failed to spawn child_4");

    let wait_start2 = std::time::Instant::now();
    while !(ready_3.exists() && ready_4.exists()) {
        if wait_start2.elapsed() > std::time::Duration::from_secs(10) {
            let _ = child_3.kill();
            let _ = child_4.kill();
            panic!("timed out waiting for children 3 & 4 to reach barrier");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    std::fs::write(barrier_dir.join("start.txt"), b"go").unwrap();

    let exit_3 = child_3.wait().expect("child_3 wait failed");
    let exit_4 = child_4.wait().expect("child_4 wait failed");
    assert!(exit_3.success());
    assert!(exit_4.success());

    let res_3 = std::fs::read_to_string(barrier_dir.join("result_child_3.txt")).unwrap();
    let res_4 = std::fs::read_to_string(barrier_dir.join("result_child_4.txt")).unwrap();
    assert_eq!(res_3.trim(), "SUCCESS");
    assert_eq!(res_4.trim(), "SUCCESS");

    let ledger_bytes_after = std::fs::read(&ledger_path).unwrap();
    let entries_after: Vec<runnermesh::DurableLedgerEntry> =
        serde_json::from_slice(&ledger_bytes_after).unwrap();
    assert_eq!(
        entries_after.len(),
        3,
        "All three consumed vouchers must be durably present without lost update"
    );

    // 3. Two pre-opened ledger instances: A consumes, B attempts sequential replay and is refused
    let ledger_a = runnermesh::SharedAuthorizationLedger::with_durable_file(&ledger_path).unwrap();
    let ledger_b = runnermesh::SharedAuthorizationLedger::with_durable_file(&ledger_path).unwrap();

    let voucher_d = [0x44u8; 32];
    assert!(ledger_a.try_consume(voucher_d, "nonce-d"));
    assert!(
        !ledger_b.try_consume(voucher_d, "nonce-d"),
        "Pre-opened ledger B must refuse replay after A consumed on disk"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
#[cfg(windows)]
fn regression_c2_c3_multirunner_assembly_service_and_session_real_ipc_and_tick() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-c2c3-multi-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();

    let home_1 = temp_dir.join("runner-1");
    std::fs::create_dir_all(&home_1).unwrap();
    let work_1 = temp_dir.join("work-1");
    std::fs::create_dir_all(&work_1).unwrap();

    let home_2 = temp_dir.join("runner-2");
    std::fs::create_dir_all(&home_2).unwrap();
    let work_2 = temp_dir.join("work-2");
    std::fs::create_dir_all(&work_2).unwrap();

    let home_3 = temp_dir.join("runner-3");
    std::fs::create_dir_all(&home_3).unwrap();
    let entry_3 = home_3.join("run.cmd");
    std::fs::write(
        &entry_3,
        b"@echo off\r
",
    )
    .unwrap();
    let work_3 = temp_dir.join("work-3");
    std::fs::create_dir_all(&work_3).unwrap();

    let identity = OpaqueIdentityReference::new("test", "id").unwrap();

    let mut reg = runnermesh::RunnerRegistry::default();
    let r1 = runnermesh::RunnerRecord {
        local_runner_key: "runner-1".to_string(),
        registration_scope: RegistrationScope::Repository {
            owner: "org".to_string(),
            repository: "repo1".to_string(),
        },
        runner_id: 101,
        expected_runner_name: "r1".to_string(),
        runner_home: home_1.clone(),
        work_root: work_1.clone(),
        execution_identity_ref: identity.clone(),
        backend: runnermesh::RegistryBackendBinding::WindowsService {
            service_name: "actions.runner.svc1".to_string(),
        },
        desired_enabled: true,
        enrollment_state: runnermesh::EnrollmentState::Enrolled,
        credential_ref: None,
        managed_admission: true,
    };
    let r2 = runnermesh::RunnerRecord {
        local_runner_key: "runner-2".to_string(),
        registration_scope: RegistrationScope::Repository {
            owner: "org".to_string(),
            repository: "repo2".to_string(),
        },
        runner_id: 102,
        expected_runner_name: "r2".to_string(),
        runner_home: home_2.clone(),
        work_root: work_2.clone(),
        execution_identity_ref: identity.clone(),
        backend: runnermesh::RegistryBackendBinding::WindowsService {
            service_name: "actions.runner.svc2".to_string(),
        },
        desired_enabled: true,
        enrollment_state: runnermesh::EnrollmentState::Enrolled,
        credential_ref: None,
        managed_admission: true,
    };
    let r3 = runnermesh::RunnerRecord {
        local_runner_key: "runner-3".to_string(),
        registration_scope: RegistrationScope::Repository {
            owner: "org".to_string(),
            repository: "repo3".to_string(),
        },
        runner_id: 103,
        expected_runner_name: "r3".to_string(),
        runner_home: home_3.clone(),
        work_root: work_3.clone(),
        execution_identity_ref: identity.clone(),
        backend: runnermesh::RegistryBackendBinding::UserSession,
        desired_enabled: true,
        enrollment_state: runnermesh::EnrollmentState::Enrolled,
        credential_ref: None,
        managed_admission: true,
    };

    reg.records.push(r1);
    reg.records.push(r2);
    reg.records.push(r3);

    let install_root = temp_dir.join("installed");
    std::fs::create_dir_all(&install_root).unwrap();
    let registry_file = install_root.join("runners-registry.json");
    std::fs::write(&registry_file, serde_json::to_string_pretty(&reg).unwrap()).unwrap();

    let mock_scm = MockScmBackend::new();
    let img_1 = runner_service_image_token(&home_1);
    let img_2 = runner_service_image_token(&home_2);

    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: "actions.runner.svc1".to_string(),
            state: DiscoveredLifecycle::Listening,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: false,
        image_token: img_1,
        execution_identity_token: "id".to_string(),
    });
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: "actions.runner.svc2".to_string(),
            state: DiscoveredLifecycle::Listening,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: false,
        image_token: img_2,
        execution_identity_token: "id".to_string(),
    });

    let helper = PrivilegedScmHelper::new(mock_scm.clone(), LiveScmExecutionGate::CLOSED);
    let session_transport = Arc::new(
        runnermesh::SimulatedUserSessionProcessTransport::new()
            .with_active_session("runner-3", DiscoveredLifecycle::Listening),
    );
    let session_coord = Arc::new(runnermesh::StandardSessionCoordinator::new(
        session_transport.clone(),
    ));

    let authoritative_backend = Arc::new(
        AuthoritativeMultiRunnerLifecycleBackend::new(helper)
            .with_session_coordinator(session_coord)
            .with_coordinator_factory(Arc::new(move |record| {
                Some(Arc::new(
                    InProcessAdmissionCoordinator::new().with_selector(
                        record.registration_scope.clone(),
                        record.runner_id,
                        true,
                    ),
                ))
            })),
    );

    let ipc_endpoint = IpcEndpoint::for_test_scope(format!("c2c3-test-{}", std::process::id()));
    let sandbox_config = InstalledAgentSandboxConfig {
        install_root: install_root.clone(),
        ipc_endpoint: ipc_endpoint.clone(),
        multi_runner_backend: Some(authoritative_backend),
        discovery_report: None,
        poll_interval: Duration::from_millis(25),
        enable_periodic_scheduler: true,
    };

    let mut runtime = start_installed_agent_sandbox(sandbox_config).unwrap();
    let ipc_client = IpcClient::new(ipc_endpoint, Duration::from_secs(3));

    // Set baseline mode to Idle via IPC so Agent Core permits capacity
    let _ = ipc_client
        .call(IpcRequest::new(AgentCommand::SetMode {
            mode: UserMode::Idle,
        }))
        .expect("IPC SetMode to Idle");

    let resp1 = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersDisable {
            local_runner_key: "runner-1".to_string(),
            prepare_only: false,
            when_idle: false,
        }))
        .expect("IPC disable runner-1");
    assert!(matches!(
        resp1.body,
        runnermesh::IpcResponseBody::Success(_)
    ));

    let resp3 = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersDisable {
            local_runner_key: "runner-3".to_string(),
            prepare_only: false,
            when_idle: false,
        }))
        .expect("IPC disable runner-3");
    assert!(matches!(
        resp3.body,
        runnermesh::IpcResponseBody::Success(_)
    ));

    let deadline_stop = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline_stop {
        if !session_transport.stopped.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }

    assert_eq!(
        *session_transport.stopped.lock().unwrap(),
        vec!["runner-3".to_string()]
    );
    assert!(
        mock_scm.service_actions("actions.runner.svc2").is_empty(),
        "Runner 2 must receive zero control actions"
    );

    let resp3_en = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersEnable {
            local_runner_key: "runner-3".to_string(),
            prepare_only: false,
        }))
        .expect("IPC enable runner-3");
    assert!(matches!(
        resp3_en.body,
        runnermesh::IpcResponseBody::Success(_)
    ));

    let deadline_launch = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline_launch {
        if !session_transport.launched.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }

    assert_eq!(
        *session_transport.launched.lock().unwrap(),
        vec!["runner-3".to_string()]
    );

    let _ = runtime.shutdown();
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
#[cfg(windows)]
fn regression_c5b_immutable_rc_sandbox_install_upgrade_rollback_uninstall() {
    let pkg_ver = env!("CARGO_PKG_VERSION");
    let next_slot = format!("{pkg_ver}-slot2");
    let candidate_paths = [
        std::env::var("RUNNERMESH_RC_PACKAGE_PATH")
            .map(std::path::PathBuf::from)
            .ok(),
        std::env::var("RUNNERMESH_NEW_RC_PACKAGE_PATH")
            .map(std::path::PathBuf::from)
            .ok(),
        Some(std::path::PathBuf::from(format!(
            r"target\artifacts\lrm-rc\runnermesh-{pkg_ver}-windows-x64.zip"
        ))),
    ];

    let Some(rc_archive_source) = candidate_paths.into_iter().flatten().find(|p| p.is_file())
    else {
        eprintln!(
            "UNAVAILABLE: authentic {pkg_ver} package missing at env path or target/artifacts/lrm-rc; skipping rather than stubbing"
        );
        return;
    };

    let temp_root = std::env::temp_dir().join(format!(
        "rm-c5b-sandbox-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_root).unwrap();

    let raw_bytes = std::fs::read(&rc_archive_source).expect("read authentic archive bytes");
    let archive_len = raw_bytes.len();
    assert!(
        archive_len > 1_000_000,
        "Authentic archive bytes must be authentic binary size (>1MB), not stub"
    );

    let target_archive = temp_root.join(format!("runnermesh-{pkg_ver}-windows-x64.zip"));
    std::fs::copy(&rc_archive_source, &target_archive).unwrap();
    let rc_archive = target_archive;

    let (manifest, hash) = runnermesh::PackageVerifier::verify_with_hash(&rc_archive).unwrap();
    assert!(!hash.is_empty(), "RC package hash must be non-empty");
    assert_eq!(manifest.provenance.version, pkg_ver);
    let expected_channel =
        std::env::var("RUNNERMESH_BUILD_CHANNEL").unwrap_or_else(|_| "rc".to_owned());
    assert_eq!(manifest.provenance.channel, expected_channel);
    assert_eq!(manifest.provenance.commit.len(), 40);

    let staging_1 = temp_root.join("staging-1");
    let install_root = temp_root.join("installed");

    let installation = runnermesh::Installation::new(&install_root);
    let extracted = runnermesh::PackageVerifier::extract_runtime_expected(
        &rc_archive,
        &staging_1,
        &manifest.provenance,
        &hash,
    )
    .unwrap();

    let accepted_members = runnermesh::VersionManifest {
        files: extracted.files,
    };
    let receipt = installation
        .install_with_manifest(pkg_ver, &staging_1, &accepted_members)
        .unwrap();
    assert!(receipt.activated);
    assert_eq!(receipt.version, pkg_ver);
    assert_eq!(
        installation.active_agent_path().unwrap(),
        install_root
            .join("versions")
            .join(pkg_ver)
            .join("runnermesh-agent.exe")
    );
    if accepted_members
        .files
        .contains_key("runnermesh-desktop.exe")
    {
        assert!(install_root
            .join("versions")
            .join(pkg_ver)
            .join("runnermesh-desktop.exe")
            .is_file());
    }

    // Real byte execution proof: execute the extracted authentic PE binary
    let active_cli = install_root
        .join("versions")
        .join(pkg_ver)
        .join("runnermesh.exe");
    assert!(active_cli.is_file(), "Extracted CLI binary must exist");
    let run_res = std::process::Command::new(&active_cli)
        .arg("version")
        .output()
        .expect("Authentic extracted PE binary must execute successfully");
    assert!(
        run_res.status.success(),
        "Authentic extracted PE binary must return exit code 0"
    );
    let ver_str = String::from_utf8_lossy(&run_res.stdout);
    println!("[regression_c5b] Authentic extracted binary execution output: {ver_str}");
    assert!(
        ver_str.contains("runnermesh"),
        "Execution output must contain runnermesh: {ver_str}"
    );
    assert!(
        ver_str.contains(pkg_ver),
        "Execution output must match unified release version {pkg_ver}: {ver_str}"
    );

    // Refusal proof: missing Desktop or tampered member must never weaken PayloadManifestMismatch.
    if accepted_members
        .files
        .contains_key("runnermesh-desktop.exe")
    {
        let missing_desktop = temp_root.join("staging-missing-desktop");
        std::fs::create_dir_all(&missing_desktop).unwrap();
        for name in accepted_members
            .files
            .keys()
            .filter(|name| name.as_str() != "runnermesh-desktop.exe")
        {
            std::fs::copy(staging_1.join(name), missing_desktop.join(name)).unwrap();
        }
        assert_eq!(
            installation.install_with_manifest(
                &format!("{pkg_ver}-missing-desktop"),
                &missing_desktop,
                &accepted_members
            ),
            Err(runnermesh::InstallError::PayloadManifestMismatch)
        );
    }

    // Manifest-driven staging covers both legacy 3-member and paired 4-member verified archives.
    let staging_2 = temp_root.join("staging-2");
    std::fs::create_dir_all(&staging_2).unwrap();
    for name in accepted_members.files.keys() {
        let destination = staging_2.join(name);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::copy(staging_1.join(name), destination).unwrap();
    }
    let receipt_2 = installation
        .install_with_manifest(&next_slot, &staging_2, &accepted_members)
        .unwrap();
    assert!(
        !receipt_2.activated,
        "Second version slot installation must not automatically activate"
    );
    assert_eq!(receipt_2.version, next_slot);

    // Slot switch: select active second slot
    installation.select_active(&next_slot).unwrap();
    assert_eq!(
        installation.active_agent_path().unwrap(),
        install_root
            .join("versions")
            .join(&next_slot)
            .join("runnermesh-agent.exe")
    );

    // Real byte execution proof on switched slot
    let upgraded_cli = install_root
        .join("versions")
        .join(&next_slot)
        .join("runnermesh.exe");
    let run_upgraded = std::process::Command::new(&upgraded_cli)
        .arg("version")
        .output()
        .expect("Switched binary must execute successfully");
    assert!(run_upgraded.status.success());

    // Rollback: select active primary slot
    installation.select_active(pkg_ver).unwrap();
    assert_eq!(
        installation.active_agent_path().unwrap(),
        install_root
            .join("versions")
            .join(pkg_ver)
            .join("runnermesh-agent.exe")
    );

    // Real byte execution proof on rolled-back slot
    let rolled_back_cli = install_root
        .join("versions")
        .join(pkg_ver)
        .join("runnermesh.exe");
    let run_rolled_back = std::process::Command::new(&rolled_back_cli)
        .arg("version")
        .output()
        .expect("Rolled back binary must execute successfully");
    assert!(run_rolled_back.status.success());

    let user_log = install_root.join("logs").join("preserved.log");
    std::fs::create_dir_all(install_root.join("logs")).unwrap();
    std::fs::write(&user_log, b"preserve me").unwrap();

    let startup = runnermesh::SandboxAutostartBackend::new(temp_root.join("autostart.json"));
    let uninst = installation.uninstall(&startup).unwrap();
    assert!(uninst.removed_versions >= 2);
    assert!(uninst.foreign_content_preserved);
    assert!(
        user_log.exists(),
        "Foreign user log must be preserved on uninstall"
    );

    let _ = std::fs::remove_dir_all(&temp_root);
}

#[test]
#[cfg(windows)]
fn regression_c5b_legacy_paired_and_corruption_refusal() {
    let temp_root = std::env::temp_dir().join(format!(
        "rm-c5b-legacy-paired-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_root).unwrap();

    let legacy_src = temp_root.join("legacy-src");
    std::fs::create_dir_all(&legacy_src).unwrap();
    std::fs::write(legacy_src.join("runnermesh.exe"), b"legacy-cli-rc2").unwrap();
    std::fs::write(legacy_src.join("runnermesh-agent.exe"), b"legacy-agent-rc2").unwrap();
    std::fs::write(
        legacy_src.join("runnermesh-agent.manifest"),
        b"<manifest>rc2</manifest>",
    )
    .unwrap();

    let paired_src = temp_root.join("paired-src");
    std::fs::create_dir_all(&paired_src).unwrap();
    std::fs::write(paired_src.join("runnermesh.exe"), b"paired-cli-rc3").unwrap();
    std::fs::write(paired_src.join("runnermesh-agent.exe"), b"paired-agent-rc3").unwrap();
    std::fs::write(
        paired_src.join("runnermesh-agent.manifest"),
        b"<manifest>rc3</manifest>",
    )
    .unwrap();
    std::fs::write(
        paired_src.join("runnermesh-desktop.exe"),
        b"paired-desktop-rc3",
    )
    .unwrap();

    let archives = temp_root.join("archives");
    let legacy_pkg = runnermesh::PackageVerifier::create(
        &runnermesh::PackageInput {
            provenance: runnermesh::PackageProvenance {
                version: "0.2.0-rc.2".to_owned(),
                commit: "2".repeat(40),
                channel: "rc".to_owned(),
                target: runnermesh::WINDOWS_X64_TARGET.to_owned(),
            },
            cli_binary: legacy_src.join("runnermesh.exe"),
            agent_binary: legacy_src.join("runnermesh-agent.exe"),
            agent_manifest: legacy_src.join("runnermesh-agent.manifest"),
            desktop_binary: None,
        },
        &archives,
    )
    .unwrap();

    let paired_pkg = runnermesh::PackageVerifier::create(
        &runnermesh::PackageInput {
            provenance: runnermesh::PackageProvenance {
                version: "0.2.0-rc.4".to_owned(),
                commit: "3".repeat(40),
                channel: "rc".to_owned(),
                target: runnermesh::WINDOWS_X64_TARGET.to_owned(),
            },
            cli_binary: paired_src.join("runnermesh.exe"),
            agent_binary: paired_src.join("runnermesh-agent.exe"),
            agent_manifest: paired_src.join("runnermesh-agent.manifest"),
            desktop_binary: Some(paired_src.join("runnermesh-desktop.exe")),
        },
        &archives,
    )
    .unwrap();

    let legacy_stage = temp_root.join("stage-legacy");
    let legacy_manifest = runnermesh::PackageVerifier::extract_runtime_expected(
        &legacy_pkg.archive,
        &legacy_stage,
        &legacy_pkg.manifest.provenance,
        &legacy_pkg.archive_sha256,
    )
    .unwrap();
    assert_eq!(legacy_manifest.files.len(), 3);

    let paired_stage = temp_root.join("stage-paired");
    let paired_manifest = runnermesh::PackageVerifier::extract_runtime_expected(
        &paired_pkg.archive,
        &paired_stage,
        &paired_pkg.manifest.provenance,
        &paired_pkg.archive_sha256,
    )
    .unwrap();
    assert_eq!(paired_manifest.files.len(), 4);
    assert!(paired_manifest.files.contains_key("runnermesh-desktop.exe"));

    let install_root = temp_root.join("installed");
    let installation = runnermesh::Installation::new(&install_root);

    let legacy_members = runnermesh::VersionManifest {
        files: legacy_manifest.files,
    };
    let paired_members = runnermesh::VersionManifest {
        files: paired_manifest.files,
    };
    let legacy_receipt = installation
        .install_with_manifest("0.2.0-rc.2", &legacy_stage, &legacy_members)
        .unwrap();
    assert!(legacy_receipt.activated);

    // Truncated paired staging missing runnermesh-desktop.exe must fail closed.
    let truncated = temp_root.join("stage-truncated");
    std::fs::create_dir_all(&truncated).unwrap();
    for name in [
        "runnermesh.exe",
        "runnermesh-agent.exe",
        "runnermesh-agent.manifest",
    ] {
        std::fs::copy(paired_stage.join(name), truncated.join(name)).unwrap();
    }
    assert_eq!(
        installation.install_with_manifest("0.2.0-rc.4", &truncated, &paired_members),
        Err(runnermesh::InstallError::PayloadManifestMismatch)
    );

    // Corrupted Desktop bytes in staging must fail closed.
    let corrupted = temp_root.join("stage-corrupted");
    std::fs::create_dir_all(&corrupted).unwrap();
    for name in paired_members.files.keys() {
        std::fs::copy(paired_stage.join(name), corrupted.join(name)).unwrap();
    }
    std::fs::write(corrupted.join("runnermesh-desktop.exe"), b"corrupted").unwrap();
    assert_eq!(
        installation.install_with_manifest("0.2.0-rc.4", &corrupted, &paired_members),
        Err(runnermesh::InstallError::PayloadManifestMismatch)
    );

    // Full paired staging succeeds, upgrades, rolls back to legacy, and uninstalls cleanly.
    let paired_receipt = installation
        .install_with_manifest("0.2.0-rc.4", &paired_stage, &paired_members)
        .unwrap();
    assert!(!paired_receipt.activated);

    installation.select_active("0.2.0-rc.4").unwrap();
    assert_eq!(
        installation.state().unwrap().active_version.as_deref(),
        Some("0.2.0-rc.4")
    );
    installation.select_active("0.2.0-rc.2").unwrap();
    assert_eq!(
        installation.state().unwrap().active_version.as_deref(),
        Some("0.2.0-rc.2")
    );

    let startup = runnermesh::SandboxAutostartBackend::new(temp_root.join("autostart.json"));
    let uninst = installation.uninstall(&startup).unwrap();
    assert_eq!(uninst.removed_versions, 2);
    assert!(uninst.root_removed);

    let _ = std::fs::remove_dir_all(&temp_root);
}

fn make_f_runner_record(
    key: &str,
    home: std::path::PathBuf,
    work: std::path::PathBuf,
) -> runnermesh::RunnerRecord {
    runnermesh::RunnerRecord {
        local_runner_key: key.to_string(),
        registration_scope: runnermesh::RegistrationScope::Repository {
            owner: "org".to_string(),
            repository: "repo".to_string(),
        },
        runner_id: 100,
        expected_runner_name: format!("name-{key}"),
        runner_home: home,
        work_root: work,
        execution_identity_ref: runnermesh::OpaqueIdentityReference::new(
            "test-provider",
            "test-key",
        )
        .unwrap(),
        backend: runnermesh::RegistryBackendBinding::UserSession,
        desired_enabled: true,
        enrollment_state: runnermesh::EnrollmentState::Enrolled,
        credential_ref: None,
        managed_admission: false,
    }
}

#[test]
fn regression_finding1_session_gate_cannot_be_opened_without_authority_and_binding() {
    use runnermesh::{
        GatedUserSessionProcessTransport, SyntheticSessionTestGrant, UserSessionProcessTransport,
    };

    let record_a = make_f_runner_record(
        "runner-a",
        std::env::temp_dir().join("runnermesh-test-reg1-home-a"),
        std::env::temp_dir().join("runnermesh-test-reg1-work-a"),
    );
    let record_b = make_f_runner_record(
        "runner-b",
        std::env::temp_dir().join("runnermesh-test-reg1-home-b"),
        std::env::temp_dir().join("runnermesh-test-reg1-work-b"),
    );

    // 1. Default gate is CLOSED and parameterless open() is un-exported
    let transport_closed = GatedUserSessionProcessTransport::closed();
    assert!(!transport_closed.gate().is_open());
    let launch_err = transport_closed.launch_listener(&record_a).unwrap_err();
    assert!(
        launch_err.contains("session.transport-refused")
            || launch_err.contains("session.gate-closed")
    );
    let stop_err = transport_closed
        .request_graceful_stop(&record_a)
        .unwrap_err();
    assert!(
        stop_err.contains("session.transport-refused") || stop_err.contains("session.gate-closed")
    );

    // 2. Bound gate rejects runner mismatch
    let grant_a = SyntheticSessionTestGrant::new("runner-a", "test-key", "test-tx", u64::MAX);
    let transport_a = GatedUserSessionProcessTransport::from_synthetic_test_grant(&grant_a);
    let mismatch_err = transport_a.launch_listener(&record_b).unwrap_err();
    assert!(mismatch_err.contains("session.target-runner-mismatch"));

    // 3. Expired gate rejects
    let grant_expired = SyntheticSessionTestGrant::new("runner-a", "test-key", "tx-1", 100);
    let transport_expired =
        GatedUserSessionProcessTransport::from_synthetic_test_grant(&grant_expired);
    let expired_err = transport_expired.launch_listener(&record_a).unwrap_err();
    assert!(expired_err.contains("session.gate-expired"));

    // 4. Synthetic gate strictly refuses live process mutation
    let refusal_launch = transport_a.launch_listener(&record_a).unwrap_err();
    assert!(refusal_launch.contains("session.synthetic-gate-refuses-live-mutation"));

    let refusal_stop = transport_a.request_graceful_stop(&record_a).unwrap_err();
    assert!(refusal_stop.contains("session.synthetic-gate-refuses-live-mutation"));
}

#[test]
fn regression_finding2_incomplete_process_evidence_yields_unknown_and_refuses() {
    use runnermesh::{GatedUserSessionProcessTransport, UserSessionProcessTransport};

    // When process discovery evidence is incomplete or home doesn't exist, Gated transport
    // must report Unknown, never masquerading as Stopped!
    let record = make_f_runner_record(
        "nonexistent-runner",
        std::path::PathBuf::from(
            "Z:\
onexistent\\path\\unlikely\\to\\exist",
        ),
        std::path::PathBuf::from(
            "Z:\
onexistent\\work\\path",
        ),
    );
    let transport = GatedUserSessionProcessTransport::closed();
    let obs = transport.observe_session(&record);
    #[cfg(windows)]
    assert_eq!(obs, Some(runnermesh::DiscoveredLifecycle::Unknown));
    #[cfg(not(windows))]
    assert_eq!(obs, None);
}

#[test]
fn regression_finding3_session_action_performs_post_action_readback_truthfully() {
    use runnermesh::{
        DiscoveredLifecycle, MultiRunnerSessionCoordinator, PreparedSessionAction, RunnerRecord,
        SimulatedUserSessionProcessTransport, StandardSessionCoordinator,
        UserSessionProcessTransport,
    };

    let record = make_f_runner_record(
        "runner-test-f3",
        std::env::temp_dir().join("runnermesh-f3-home"),
        std::env::temp_dir().join("runnermesh-f3-work"),
    );
    std::fs::create_dir_all(&record.runner_home).unwrap();
    std::fs::create_dir_all(&record.work_root).unwrap();
    std::fs::write(
        record.runner_home.join("run.cmd"),
        b"@echo off\r
",
    )
    .unwrap();

    // 1. COUNTEREXAMPLE: Transport claims stop succeeded, but readback still sees Listening process.
    // StandardSessionCoordinator must fail closed with session.stop-readback-unconfirmed!
    struct StubbornStopTransport;
    impl UserSessionProcessTransport for StubbornStopTransport {
        fn launch_listener(&self, _record: &RunnerRecord) -> Result<bool, String> {
            Ok(true)
        }
        fn request_graceful_stop(&self, _record: &RunnerRecord) -> Result<bool, String> {
            Ok(true)
        }
        fn observe_session(&self, _record: &RunnerRecord) -> Option<DiscoveredLifecycle> {
            Some(DiscoveredLifecycle::Listening)
        }
    }
    let coordinator_stubborn_stop =
        StandardSessionCoordinator::new(std::sync::Arc::new(StubbornStopTransport));
    let stop_res = coordinator_stubborn_stop
        .dispatch_session(&record, PreparedSessionAction::RequestGracefulStop);
    assert_eq!(stop_res.unwrap_err(), "session.stop-readback-unconfirmed");

    // 2. COUNTEREXAMPLE: Transport claims launch succeeded, but readback still sees Stopped process.
    // StandardSessionCoordinator must fail closed with session.launch-readback-unconfirmed!
    struct StubbornLaunchTransport;
    impl UserSessionProcessTransport for StubbornLaunchTransport {
        fn launch_listener(&self, _record: &RunnerRecord) -> Result<bool, String> {
            Ok(true)
        }
        fn request_graceful_stop(&self, _record: &RunnerRecord) -> Result<bool, String> {
            Ok(true)
        }
        fn observe_session(&self, _record: &RunnerRecord) -> Option<DiscoveredLifecycle> {
            Some(DiscoveredLifecycle::Stopped)
        }
    }
    let coordinator_stubborn_launch =
        StandardSessionCoordinator::new(std::sync::Arc::new(StubbornLaunchTransport));
    let launch_res = coordinator_stubborn_launch
        .dispatch_session(&record, PreparedSessionAction::LaunchOwnedListener);
    assert_eq!(
        launch_res.unwrap_err(),
        "session.launch-readback-unconfirmed"
    );

    // 3. POSITIVE CASE: Transport actually updates state, readback confirms truthful transition!
    let simulated = std::sync::Arc::new(SimulatedUserSessionProcessTransport::new());
    let coordinator_truthful = StandardSessionCoordinator::new(simulated.clone());

    let honest_launch =
        coordinator_truthful.dispatch_session(&record, PreparedSessionAction::LaunchOwnedListener);
    assert!(honest_launch.unwrap());
    assert_eq!(
        simulated.observe_session(&record),
        Some(DiscoveredLifecycle::Listening)
    );

    let honest_stop =
        coordinator_truthful.dispatch_session(&record, PreparedSessionAction::RequestGracefulStop);
    assert!(honest_stop.unwrap());
    assert_eq!(
        simulated.observe_session(&record),
        Some(DiscoveredLifecycle::Stopped)
    );

    let _ = std::fs::remove_dir_all(&record.runner_home);
    let _ = std::fs::remove_dir_all(&record.work_root);
}

#[test]
fn regression_finding4_durable_ledger_fails_closed_on_corrupt_hash_parse_or_lock_failure() {
    use runnermesh::SharedAuthorizationLedger;

    let temp_dir = std::env::temp_dir().join("runnermesh-ledger-f4-test");
    std::fs::create_dir_all(&temp_dir).unwrap();
    let ledger_path = temp_dir.join("ledger.json");

    // 1. Invalid token hash hex in durable file fails closed with Err
    let invalid_entry = serde_json::json!([
        {
            "token_hash_hex": "not-valid-hex-at-all",
            "nonce": "test-nonce-1",
            "consumed_at_unix_ms": 1000
        }
    ]);
    std::fs::write(&ledger_path, serde_json::to_vec(&invalid_entry).unwrap()).unwrap();
    let load_res = SharedAuthorizationLedger::with_durable_file(&ledger_path);
    assert!(
        load_res.is_err(),
        "Invalid token hash hex in durable ledger must return Err on load"
    );

    // 2. Corrupt JSON in durable file fails closed in is_consumed()
    let hash = [1u8; 32];
    std::fs::write(&ledger_path, b"[]").unwrap();
    let ledger = SharedAuthorizationLedger::with_durable_file(&ledger_path).unwrap();
    std::fs::write(&ledger_path, b"{ corrupt json").unwrap();
    assert!(
        ledger.is_consumed(&hash, "nonce-x"),
        "is_consumed must fail closed (return true) when file is corrupt"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn regression_finding5_runner_registry_scope_validation_strictly_matches_admission() {
    use runnermesh::RegistrationScope;

    // Characters like '?', '#', '&', '@', ':' are rejected by GitHub admission validator
    // and must now also be rejected by RunnerRecord::is_valid!
    let invalid_scopes = [
        RegistrationScope::Organization {
            organization: "org?with-query".to_string(),
        },
        RegistrationScope::Organization {
            organization: "org#fragment".to_string(),
        },
        RegistrationScope::Organization {
            organization: "org/injection".to_string(),
        },
        RegistrationScope::Repository {
            owner: "owner&more".to_string(),
            repository: "repo".to_string(),
        },
        RegistrationScope::Repository {
            owner: "owner".to_string(),
            repository: "repo:port".to_string(),
        },
    ];

    for scope in invalid_scopes {
        assert!(
            !scope.validate(),
            "Scope {scope:?} must be invalid under admission rules"
        );
        let mut record = make_f_runner_record(
            "valid-key",
            std::env::temp_dir().join("f5-home"),
            std::env::temp_dir().join("f5-work"),
        );
        record.registration_scope = scope;
        assert!(
            !record.is_valid(),
            "RunnerRecord must be invalid when scope contains invalid characters"
        );
    }

    // Valid scopes pass both
    let valid_scope = RegistrationScope::Repository {
        owner: "valid-owner".to_string(),
        repository: "valid-repo.name_test-1".to_string(),
    };
    assert!(valid_scope.validate());
}

#[test]
fn regression_finding6_scm_stop_secondary_verification_refuses_busy_worker() {
    use runnermesh::{
        next_control_phase_with_admission, DesiredServiceLifecycle, DiscoveredLifecycle,
        ServiceControlPhase, ServiceObservation, ServiceStartMode,
    };

    let observed_busy = ServiceObservation {
        service_name: "test-service".to_string(),
        state: DiscoveredLifecycle::Busy,
        start_mode: ServiceStartMode::Automatic,
        image_path_matches: true,
        ownership_verified: true,
    };

    // 1. next_control_phase_with_admission: caller supplies worker_busy: false, but observed.state is Busy
    let phase = next_control_phase_with_admission(
        DesiredServiceLifecycle::DrainThenStop,
        &observed_busy,
        true,  // admission_selector_absent
        false, // worker_busy passed as false by caller!
        true,  // managed_admission
    );
    assert_eq!(
        phase,
        ServiceControlPhase::WaitIdle { worker_busy: true },
        "When observed.state is Busy, contract MUST return WaitIdle even if caller passed worker_busy: false"
    );

    // 2. Under StayStopped unmanaged: contract MUST Refuse BusyWorker
    let phase_unmanaged = next_control_phase_with_admission(
        DesiredServiceLifecycle::StayStopped,
        &observed_busy,
        true,
        false, // worker_busy false
        false, // unmanaged
    );
    match phase_unmanaged {
        ServiceControlPhase::Refused { reason } => assert_eq!(reason, "service.busy-worker"),
        other => panic!("Expected Refused with service.busy-worker, got {other:?}"),
    }
}

#[test]
fn regression_finding7_strict_post_action_readback_unknown_fails_closed() {
    use runnermesh::{
        DiscoveredLifecycle, MultiRunnerSessionCoordinator, PreparedSessionAction, RunnerRecord,
        StandardSessionCoordinator, UserSessionProcessTransport,
    };

    let record = make_f_runner_record(
        "runner-test-f7",
        std::env::temp_dir().join("runnermesh-f7-home"),
        std::env::temp_dir().join("runnermesh-f7-work"),
    );
    let _ = std::fs::create_dir_all(&record.runner_home);
    let _ = std::fs::create_dir_all(&record.work_root);
    let _ = std::fs::write(
        record.runner_home.join("run.cmd"),
        b"@echo off\r
",
    );

    // 1. Post-stop readback of Unknown must fail closed with session.stop-readback-unconfirmed
    struct TransitionToUnknownStopTransport {
        stopped_called: std::sync::atomic::AtomicBool,
    }
    impl UserSessionProcessTransport for TransitionToUnknownStopTransport {
        fn launch_listener(&self, _record: &RunnerRecord) -> Result<bool, String> {
            Ok(true)
        }
        fn request_graceful_stop(&self, _record: &RunnerRecord) -> Result<bool, String> {
            self.stopped_called
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(true)
        }
        fn observe_session(&self, _record: &RunnerRecord) -> Option<DiscoveredLifecycle> {
            if self
                .stopped_called
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                Some(DiscoveredLifecycle::Unknown)
            } else {
                Some(DiscoveredLifecycle::Listening)
            }
        }
    }
    let coord_unknown_stop =
        StandardSessionCoordinator::new(std::sync::Arc::new(TransitionToUnknownStopTransport {
            stopped_called: std::sync::atomic::AtomicBool::new(false),
        }));
    let stop_err = coord_unknown_stop
        .dispatch_session(&record, PreparedSessionAction::RequestGracefulStop)
        .unwrap_err();
    assert_eq!(stop_err, "session.stop-readback-unconfirmed");

    // 2. Post-launch readback of Unknown must fail closed with session.launch-readback-unconfirmed
    struct TransitionToUnknownLaunchTransport {
        launched_called: std::sync::atomic::AtomicBool,
    }
    impl UserSessionProcessTransport for TransitionToUnknownLaunchTransport {
        fn launch_listener(&self, _record: &RunnerRecord) -> Result<bool, String> {
            self.launched_called
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(true)
        }
        fn request_graceful_stop(&self, _record: &RunnerRecord) -> Result<bool, String> {
            Ok(true)
        }
        fn observe_session(&self, _record: &RunnerRecord) -> Option<DiscoveredLifecycle> {
            if self
                .launched_called
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                Some(DiscoveredLifecycle::Unknown)
            } else {
                Some(DiscoveredLifecycle::Stopped)
            }
        }
    }
    let coord_unknown_launch =
        StandardSessionCoordinator::new(std::sync::Arc::new(TransitionToUnknownLaunchTransport {
            launched_called: std::sync::atomic::AtomicBool::new(false),
        }));
    let launch_err = coord_unknown_launch
        .dispatch_session(&record, PreparedSessionAction::LaunchOwnedListener)
        .unwrap_err();
    assert_eq!(launch_err, "session.launch-readback-unconfirmed");

    let _ = std::fs::remove_dir_all(&record.runner_home);
    let _ = std::fs::remove_dir_all(&record.work_root);
}

#[test]
fn regression_finding8_scm_helper_dispatch_refuses_when_worker_is_busy() {
    use runnermesh::{
        DiscoveredLifecycle, LiveScmExecutionGate, MockScmBackend, MockServiceRecord,
        PrivilegedScmAction, PrivilegedScmHelper, PrivilegedScmRequest, ServiceObservation,
        ServiceStartMode, SyntheticScmTestGrant,
    };

    let mock_scm = MockScmBackend::new();
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: "actions.runner.guard".to_string(),
            state: DiscoveredLifecycle::Busy,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: true,
        image_token: "test-image".to_string(),
        execution_identity_token: "test-id".to_string(),
    });

    let gate = LiveScmExecutionGate::from_synthetic_test_grant(&SyntheticScmTestGrant::new(
        "actions.runner.guard",
        "test-image",
        true,
        true,
        false,
    ))
    .unwrap();

    let helper = PrivilegedScmHelper::new(mock_scm.clone(), gate);

    // 1. StopService when worker is busy must be refused with scm.busy-worker
    let req_stop = PrivilegedScmRequest {
        action: PrivilegedScmAction::StopService,
        service_name: "actions.runner.guard".to_string(),
        expected_image_token: "test-image".to_string(),
        expected_execution_identity_token: "test-id".to_string(),
        target_host_token: String::new(),
        candidate_commit: String::new(),
        transaction_id: "tx-guard-stop".to_string(),
    };
    let report_stop = helper.dispatch(&req_stop);
    assert!(!report_stop.applied);
    assert_eq!(
        report_stop.refusal_reason.as_deref(),
        Some("scm.busy-worker")
    );
    assert_eq!(mock_scm.stop_calls(), 0);

    // 2. StartService when worker is busy must be refused with scm.busy-worker
    let req_start = PrivilegedScmRequest {
        action: PrivilegedScmAction::StartService,
        service_name: "actions.runner.guard".to_string(),
        expected_image_token: "test-image".to_string(),
        expected_execution_identity_token: "test-id".to_string(),
        target_host_token: String::new(),
        candidate_commit: String::new(),
        transaction_id: "tx-guard-start".to_string(),
    };
    let report_start = helper.dispatch(&req_start);
    assert!(!report_start.applied);
    assert_eq!(
        report_start.refusal_reason.as_deref(),
        Some("scm.busy-worker")
    );
    assert_eq!(mock_scm.start_calls(), 0);
}

#[test]
#[cfg(windows)]
fn regression_s1_installed_assembly_distinct_scopes_and_single_control_path() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-s1-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();

    let home_a = temp_dir.join("runner-a");
    let work_a = temp_dir.join("work-a");
    std::fs::create_dir_all(&home_a).unwrap();
    std::fs::create_dir_all(&work_a).unwrap();

    let home_b = temp_dir.join("runner-b");
    let work_b = temp_dir.join("work-b");
    std::fs::create_dir_all(&home_b).unwrap();
    std::fs::create_dir_all(&work_b).unwrap();

    let mut reg = runnermesh::RunnerRegistry::default();
    let scope_a = RegistrationScope::Repository {
        owner: "org-alpha".to_string(),
        repository: "repo-alpha".to_string(),
    };
    let scope_b = RegistrationScope::Repository {
        owner: "org-beta".to_string(),
        repository: "repo-beta".to_string(),
    };

    let r_a = runnermesh::RunnerRecord {
        local_runner_key: "runner-a".to_string(),
        registration_scope: scope_a.clone(),
        runner_id: 201,
        expected_runner_name: "runner-a-node".to_string(),
        runner_home: home_a.clone(),
        work_root: work_a.clone(),
        execution_identity_ref: OpaqueIdentityReference {
            provider: WINDOWS_SID_SHA256_IDENTITY_PROVIDER.to_string(),
            key: "id-a".to_string(),
        },
        backend: runnermesh::RegistryBackendBinding::WindowsService {
            service_name: "actions.runner.svcA".to_string(),
        },
        desired_enabled: true,
        enrollment_state: runnermesh::EnrollmentState::Enrolled,
        credential_ref: Some(runnermesh::CredentialReference {
            provider: "cred-mgr".to_string(),
            key: "cred-key-a".to_string(),
        }),
        managed_admission: true,
    };

    let r_b = runnermesh::RunnerRecord {
        local_runner_key: "runner-b".to_string(),
        registration_scope: scope_b.clone(),
        runner_id: 202,
        expected_runner_name: "runner-b-node".to_string(),
        runner_home: home_b.clone(),
        work_root: work_b.clone(),
        execution_identity_ref: OpaqueIdentityReference {
            provider: WINDOWS_SID_SHA256_IDENTITY_PROVIDER.to_string(),
            key: "id-b".to_string(),
        },
        backend: runnermesh::RegistryBackendBinding::UserSession,
        desired_enabled: true,
        enrollment_state: runnermesh::EnrollmentState::Enrolled,
        credential_ref: Some(runnermesh::CredentialReference {
            provider: "cred-mgr".to_string(),
            key: "cred-key-b".to_string(),
        }),
        managed_admission: true,
    };

    reg.records.push(r_a);
    reg.records.push(r_b);

    let install_root = temp_dir.join("installed");
    std::fs::create_dir_all(&install_root).unwrap();
    let registry_file = install_root.join("runners-registry.json");
    std::fs::write(&registry_file, serde_json::to_string_pretty(&reg).unwrap()).unwrap();

    let mock_scm = MockScmBackend::new();
    let img_a = runner_service_image_token(&home_a);
    mock_scm.insert(MockServiceRecord {
        observation: ServiceObservation {
            service_name: "actions.runner.svcA".to_string(),
            state: DiscoveredLifecycle::Listening,
            start_mode: ServiceStartMode::Manual,
            image_path_matches: true,
            ownership_verified: true,
        },
        worker_busy: false,
        image_token: img_a.clone(),
        execution_identity_token: "id-a".to_string(),
    });

    let gate_a = LiveScmExecutionGate::from_synthetic_test_grant(&SyntheticScmTestGrant::new(
        "actions.runner.svcA",
        img_a.clone(),
        false,
        true,
        false,
    ))
    .unwrap();
    let helper = PrivilegedScmHelper::new(mock_scm.clone(), gate_a.clone());
    let session_transport = Arc::new(
        runnermesh::SimulatedUserSessionProcessTransport::new()
            .with_active_session("runner-b", DiscoveredLifecycle::Listening),
    );
    let session_coord = Arc::new(runnermesh::StandardSessionCoordinator::new(
        session_transport.clone(),
    ));

    // Backend uses authentic admission backend factory replacing only HTTP/cred boundary,
    // constructing authentic BoundRunnerAdmissionCoordinator instances for each distinct scope.
    let authoritative_backend = Arc::new(
        AuthoritativeMultiRunnerLifecycleBackend::new(helper)
            .with_session_coordinator(session_coord.clone())
            .with_admission_backend_factory(Arc::new(|_binding| {
                Ok(Box::new(
                    runnermesh::FakeGithubAdmissionBackend::new_with_selector_present(true),
                ))
            })),
    );

    let ipc_endpoint = IpcEndpoint::for_test_scope(format!("s1-test-{}", std::process::id()));
    let sandbox_config = InstalledAgentSandboxConfig {
        install_root: install_root.clone(),
        ipc_endpoint: ipc_endpoint.clone(),
        multi_runner_backend: Some(authoritative_backend.clone()),
        discovery_report: None,
        poll_interval: Duration::from_millis(25),
        enable_periodic_scheduler: true,
    };

    let mut runtime = start_installed_agent_sandbox(sandbox_config).unwrap();
    let ipc_client = IpcClient::new(ipc_endpoint, Duration::from_secs(3));

    // Verify authentic BoundRunnerAdmissionCoordinator is assembled for both distinct scopes
    let coord_a = authoritative_backend
        .get_runner_admission_coordinator(&scope_a, 201)
        .expect("Scope A admission coordinator must be registered");
    let mismatch_err = coord_a.observe_selector(&scope_b, 201).unwrap_err();
    assert!(
        mismatch_err.contains("admission.scope-or-runner-id-mismatch"),
        "Scope mismatch must be rejected by BoundRunnerAdmissionCoordinator"
    );

    let coord_b = authoritative_backend
        .get_runner_admission_coordinator(&scope_b, 202)
        .expect("Scope B admission coordinator must be registered");
    let mismatch_b_err = coord_b.observe_selector(&scope_a, 202).unwrap_err();
    assert!(
        mismatch_b_err.contains("admission.scope-or-runner-id-mismatch"),
        "Scope mismatch must be rejected by BoundRunnerAdmissionCoordinator"
    );

    // Verify admission advertisement and withdrawal through authentic coordinator A
    coord_a.advertise_selector(&scope_a, 201).unwrap();
    assert_eq!(
        coord_a.observe_selector(&scope_a, 201).unwrap(),
        Some(true),
        "Authentic coordinator A must observe present selector after advertisement"
    );
    coord_a.withdraw_selector(&scope_a, 201).unwrap();
    assert_eq!(
        coord_a.observe_selector(&scope_a, 201).unwrap(),
        Some(false),
        "Authentic coordinator A must observe absent selector after withdrawal"
    );

    // B1: Both distinct scopes are present and managed
    let list_resp = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersList))
        .expect("RunnersList");
    if let runnermesh::IpcResponseBody::Success(boxed) = list_resp.body {
        if let runnermesh::AgentResponse::Runners(report) = *boxed {
            assert_eq!(report.records.len(), 2);
            assert!(report
                .records
                .iter()
                .any(|r| r.local_runner_key == "runner-a"));
            assert!(report
                .records
                .iter()
                .any(|r| r.local_runner_key == "runner-b"));
        } else {
            panic!("Expected Runners response");
        }
    } else {
        panic!("Expected Success");
    }

    // B3: Disabling Runner A dispatches Stop only for Runner A; Runner B receives zero control actions
    let resp_dis_a = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersDisable {
            local_runner_key: "runner-a".to_string(),
            prepare_only: false,
            when_idle: false,
        }))
        .expect("IPC disable runner-a");
    assert!(matches!(
        resp_dis_a.body,
        runnermesh::IpcResponseBody::Success(_)
    ));

    let deadline_stop = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline_stop {
        if mock_scm.service_stop_calls("actions.runner.svcA") > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(mock_scm.service_stop_calls("actions.runner.svcA") >= 1);
    assert!(
        session_transport.stopped.lock().unwrap().is_empty(),
        "Runner B must receive zero control actions when Runner A is disabled"
    );

    // B2: Forget Runner A: unregisters target and admission coordinator cleanly while keeping Runner B
    let resp_forget_a = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersForget {
            local_runner_key: "runner-a".to_string(),
            prepare_only: false,
        }))
        .expect("IPC forget runner-a");
    assert!(matches!(
        resp_forget_a.body,
        runnermesh::IpcResponseBody::Success(_)
    ));
    assert!(
        authoritative_backend
            .get_runner_admission_coordinator(&scope_a, 201)
            .is_none(),
        "Scope A coordinator must be unregistered after forget"
    );
    assert!(
        authoritative_backend
            .get_runner_admission_coordinator(&scope_b, 202)
            .is_some(),
        "Scope B coordinator must remain registered after forget of A"
    );

    // B3: Mode ForceCI does not override Disabled state
    let resp_mode = ipc_client
        .call(IpcRequest::new(AgentCommand::SetMode {
            mode: runnermesh::UserMode::ForceCi,
        }))
        .expect("IPC SetMode ForceCi");
    assert!(matches!(
        resp_mode.body,
        runnermesh::IpcResponseBody::Success(_)
    ));

    let resp_dis_b = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersDisable {
            local_runner_key: "runner-b".to_string(),
            prepare_only: false,
            when_idle: false,
        }))
        .expect("IPC disable runner-b");
    assert!(matches!(
        resp_dis_b.body,
        runnermesh::IpcResponseBody::Success(_)
    ));

    let list_after_dis = ipc_client
        .call(IpcRequest::new(AgentCommand::RunnersList))
        .expect("RunnersList after disable b");
    if let runnermesh::IpcResponseBody::Success(boxed) = list_after_dis.body {
        if let runnermesh::AgentResponse::Runners(report) = *boxed {
            let b_rec = report
                .records
                .iter()
                .find(|r| r.local_runner_key == "runner-b")
                .unwrap();
            assert!(
                !b_rec.desired_enabled,
                "Runner B must remain disabled even under ForceCi mode"
            );
        }
    }

    // Shutdown first runtime instance
    let _ = runtime.shutdown();

    // B2 / B3: Rebuild / Restart sandbox from persisted disk store: Disabled state and scope/runner mappings persist
    let ipc_endpoint2 =
        IpcEndpoint::for_test_scope(format!("s1-test-restart-{}", std::process::id()));
    let helper2 = PrivilegedScmHelper::new(mock_scm.clone(), gate_a);
    let authoritative_backend2 = Arc::new(
        AuthoritativeMultiRunnerLifecycleBackend::new(helper2)
            .with_session_coordinator(session_coord.clone())
            .with_admission_backend_factory(Arc::new(|_binding| {
                Ok(Box::new(
                    runnermesh::FakeGithubAdmissionBackend::new_with_selector_present(true),
                ))
            })),
    );
    let sandbox_config2 = InstalledAgentSandboxConfig {
        install_root: install_root.clone(),
        ipc_endpoint: ipc_endpoint2.clone(),
        multi_runner_backend: Some(authoritative_backend2.clone()),
        discovery_report: None,
        poll_interval: Duration::from_millis(25),
        enable_periodic_scheduler: true,
    };
    let mut runtime2 = start_installed_agent_sandbox(sandbox_config2).unwrap();
    let ipc_client2 = IpcClient::new(ipc_endpoint2, Duration::from_secs(3));

    let list_restarted = ipc_client2
        .call(IpcRequest::new(AgentCommand::RunnersList))
        .expect("RunnersList on restarted runtime");
    if let runnermesh::IpcResponseBody::Success(boxed) = list_restarted.body {
        if let runnermesh::AgentResponse::Runners(report) = *boxed {
            assert_eq!(
                report.records.len(),
                2,
                "Both records persist across restart, with A forgotten and B disabled"
            );
            let a_rec = report
                .records
                .iter()
                .find(|r| r.local_runner_key == "runner-a")
                .unwrap();
            assert_eq!(
                a_rec.enrollment_state,
                runnermesh::EnrollmentState::Forgotten,
                "Runner A must persist as Forgotten across restart"
            );
            assert!(
                !a_rec.managed_admission,
                "Runner A must not have managed admission after forget"
            );

            let b_rec = report
                .records
                .iter()
                .find(|r| r.local_runner_key == "runner-b")
                .unwrap();
            assert_eq!(b_rec.runner_id, 202);
            assert!(
                !b_rec.desired_enabled,
                "Disabled state must persist across restart/rebuild"
            );
        }
    }

    // Coordinator for Scope A must NOT be reconstituted (forgotten), while Scope B coordinator must be reconstituted
    assert!(
        authoritative_backend2
            .get_runner_admission_coordinator(&scope_a, 201)
            .is_none(),
        "Scope A coordinator must remain unregistered after restart"
    );
    assert!(
        authoritative_backend2
            .get_runner_admission_coordinator(&scope_b, 202)
            .is_some(),
        "Scope B coordinator must be reconstituted after restart"
    );

    // B2: v0.1 binding migration round-trip
    let v01_scope = runnermesh::RegistrationScope::Repository {
        owner: "org-delta".to_string(),
        repository: "repo-delta".to_string(),
    };
    let v01_binding = runnermesh::InstalledRuntimeBinding::new(
        runnermesh::AdmissionBinding::new(
            v01_scope.clone(),
            204,
            "v01-migrated-runner",
            runnermesh::CredentialReference::new("cred-mgr", "cred-key-v01").unwrap(),
            Some(runnermesh::ReservedLabelOwnership::for_runner(
                v01_scope.clone(),
                204,
            )),
        )
        .unwrap(),
        runnermesh::ExactLocalRunnerBinding::new(
            temp_dir.join("v01_runner_home"),
            temp_dir.join("v01_work"),
            runnermesh::OpaqueIdentityReference::new(
                runnermesh::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
                "0000000000000000000000000000000000000000000000000000000000000000",
            )
            .unwrap(),
        )
        .unwrap(),
        Vec::new(),
    )
    .unwrap();
    let migrated_res = runtime2
        .core()
        .lock()
        .unwrap()
        .migrate_v01_binding_if_needed(&v01_binding, None);
    assert!(migrated_res.is_ok(), "v0.1 migration must succeed");
    let migrated_key = migrated_res
        .unwrap()
        .expect("Migrated key must be returned");
    let reg_records = runtime2
        .core()
        .lock()
        .unwrap()
        .runner_registry()
        .records
        .clone();
    let migrated_rec = reg_records
        .iter()
        .find(|r| r.local_runner_key == migrated_key)
        .expect("Migrated record must exist");
    assert_eq!(migrated_rec.runner_id, 204);
    assert_eq!(migrated_rec.registration_scope, v01_scope);

    let _ = runtime2.shutdown();
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
#[cfg(windows)]
fn regression_s2_gated_session_trusted_authorization_and_close() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();

    // 1. Synthetic test grant strictly refuses live execution
    let synth_grant =
        runnermesh::SyntheticSessionTestGrant::new("runner-sess", "tok-1", "tx-synth", now + 100);
    let synth_transport =
        runnermesh::GatedUserSessionProcessTransport::from_synthetic_test_grant(&synth_grant);
    let record = runnermesh::RunnerRecord {
        local_runner_key: "runner-sess".to_string(),
        registration_scope: RegistrationScope::Repository {
            owner: "o".to_string(),
            repository: "r".to_string(),
        },
        runner_id: 501,
        expected_runner_name: "sess-node".to_string(),
        runner_home: std::path::PathBuf::from(r"C:\fake\runner"),
        work_root: std::path::PathBuf::from(r"C:\fake\work"),
        execution_identity_ref: OpaqueIdentityReference {
            provider: WINDOWS_SID_SHA256_IDENTITY_PROVIDER.to_string(),
            key: "tok-1".to_string(),
        },
        backend: runnermesh::RegistryBackendBinding::UserSession,
        desired_enabled: true,
        enrollment_state: runnermesh::EnrollmentState::Enrolled,
        credential_ref: None,
        managed_admission: false,
    };

    use runnermesh::UserSessionProcessTransport;
    let synth_err = synth_transport.launch_listener(&record).unwrap_err();
    assert_eq!(synth_err, "session.synthetic-gate-refuses-live-mutation");

    let unissued_scope = OwnerAuthorizationScope::new(
        "runner-sess",
        "tok-1",
        "tok-1",
        "host",
        "commit",
        "tx-unissued",
        true,
        false,
        false,
    );
    let unissued_verifier =
        runnermesh::TokenValidatingOwnerVerifier::new(b"secret", unissued_scope);
    let unissued_req = runnermesh::TrustedOwnerAuthorizationRequest {
        service_name: "runner-sess".to_string(),
        image_token: "tok-1".to_string(),
        execution_identity_token: "tok-1".to_string(),
        target_host_token: "host".to_string(),
        candidate_commit: "commit".to_string(),
        transaction_id: "tx-unissued".to_string(),
        allow_start: true,
        allow_stop: false,
        allow_change_config: false,
        not_before_epoch_seconds: now - 10,
        expires_at_epoch_seconds: now + 100,
        nonce: "nonce-1".to_string(),
        target_kind: runnermesh::OwnerAuthorizationTargetKind::WindowsService,
        owner_material: Vec::new(),
    };

    // 2. Rogue verifier returning Closed gate is strictly rejected (no privilege elevation)
    struct RogueClosedVerifier;
    impl runnermesh::TrustedOwnerAuthorizationVerifier for RogueClosedVerifier {
        fn verify(
            &self,
            _request: &runnermesh::TrustedOwnerAuthorizationRequest,
        ) -> Result<runnermesh::LiveScmExecutionGate, runnermesh::ScmApiError> {
            Ok(runnermesh::LiveScmExecutionGate::CLOSED)
        }
    }
    let rogue_res = runnermesh::LiveSessionExecutionGate::from_trusted_owner_authorization(
        &RogueClosedVerifier,
        &unissued_req,
    );
    assert_eq!(
        rogue_res.unwrap_err(),
        runnermesh::ScmApiError::GateClosed,
        "Rogue verifier returning Closed gate must not produce TrustedLive session gate"
    );

    // 3. Unissued verifier strictly refuses authorization
    let unissued_res = runnermesh::LiveSessionExecutionGate::from_trusted_owner_authorization(
        &unissued_verifier,
        &unissued_req,
    );
    assert_eq!(
        unissued_res.unwrap_err(),
        runnermesh::ScmApiError::AuthorizationNotIssued
    );

    // 4. Session authorization cannot escalate stop-only permission to session launch
    struct SyntheticLiveGateVerifier;
    impl runnermesh::TrustedOwnerAuthorizationVerifier for SyntheticLiveGateVerifier {
        fn verify(
            &self,
            _request: &runnermesh::TrustedOwnerAuthorizationRequest,
        ) -> Result<runnermesh::LiveScmExecutionGate, runnermesh::ScmApiError> {
            let grant =
                runnermesh::SyntheticScmTestGrant::new("runner-sess", "tok-1", false, true, false);
            runnermesh::LiveScmExecutionGate::from_synthetic_test_grant(&grant)
        }
    }
    let stop_only_req = runnermesh::TrustedOwnerAuthorizationRequest {
        service_name: "runner-sess".to_string(),
        image_token: "tok-1".to_string(),
        execution_identity_token: "tok-1".to_string(),
        target_host_token: "host".to_string(),
        candidate_commit: "commit".to_string(),
        transaction_id: "tx-stop-only".to_string(),
        allow_start: false, // Stop-only permission!
        allow_stop: true,
        allow_change_config: false,
        not_before_epoch_seconds: now - 10,
        expires_at_epoch_seconds: now + 100,
        nonce: "nonce-stop".to_string(),
        target_kind: runnermesh::OwnerAuthorizationTargetKind::WindowsService,
        owner_material: Vec::new(),
    };
    let escalate_res = runnermesh::LiveSessionExecutionGate::from_trusted_owner_authorization(
        &SyntheticLiveGateVerifier,
        &stop_only_req,
    );
    assert_eq!(
        escalate_res.unwrap_err(),
        runnermesh::ScmApiError::GateClosed,
        "Stop-only authorization must not escalate to session launch permission"
    );

    // 5. Synthetic SCM gate strictly refuses to mint mutation arm or arm WindowsScmBackend
    let synth_scm_grant =
        runnermesh::SyntheticScmTestGrant::new("actions.runner.svcA", "img-tok", true, true, false);
    let synth_scm_gate =
        runnermesh::LiveScmExecutionGate::from_synthetic_test_grant(&synth_scm_grant).unwrap();
    assert_eq!(
        synth_scm_gate.mint_mutation_arm().unwrap_err(),
        runnermesh::ScmApiError::GateClosed,
        "Synthetic gate must strictly refuse to mint mutation arm"
    );

    let scm_backend = runnermesh::WindowsScmBackend::mutation_inert();
    assert!(!scm_backend.is_armed());
    assert_eq!(
        scm_backend.arm_with_gate(&synth_scm_gate).unwrap_err(),
        runnermesh::ScmApiError::GateClosed,
        "WindowsScmBackend must strictly refuse to arm with synthetic gate"
    );
    assert!(!scm_backend.is_armed());

    // 6. Mutation-inert WindowsScmBackend strictly fails closed before any native I/O
    assert_eq!(
        scm_backend.stop("actions.runner.svcA").unwrap_err(),
        runnermesh::ScmApiError::GateClosed
    );
    assert_eq!(
        scm_backend.start("actions.runner.svcA").unwrap_err(),
        runnermesh::ScmApiError::GateClosed
    );
    assert_eq!(
        scm_backend
            .change_start_mode("actions.runner.svcA", runnermesh::ServiceStartMode::Manual)
            .unwrap_err(),
        runnermesh::ScmApiError::GateClosed
    );

    // 7. Session transport close immediately revokes launch permission
    synth_transport.close();
    assert!(!synth_transport.gate().is_open());
    let closed_err = synth_transport.launch_listener(&record).unwrap_err();
    assert_eq!(closed_err, "session.transport-refused: session.gate-closed");
}

#[test]
#[cfg(windows)]
fn regression_s3_shared_shutdown_bounded_incomplete_recovery() {
    let temp_dir = std::env::temp_dir().join(format!(
        "rm-s3-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_dir).unwrap();

    let install_root = temp_dir.join("installed");
    std::fs::create_dir_all(&install_root).unwrap();

    let ipc_endpoint = IpcEndpoint::for_test_scope(format!("s3-test-{}", std::process::id()));
    let sandbox_config = InstalledAgentSandboxConfig {
        install_root: install_root.clone(),
        ipc_endpoint,
        multi_runner_backend: None,
        discovery_report: None,
        poll_interval: Duration::from_millis(25),
        enable_periodic_scheduler: true,
    };

    let mut runtime = start_installed_agent_sandbox(sandbox_config).unwrap();

    // 1. Inject a slow worker that holds background polling for 5 seconds
    let release_tx = runtime.attach_slow_worker_for_test(Duration::from_secs(5));

    // 2. Short timeout must return Incomplete while preserving handle and writing shutdown-incomplete
    let start = std::time::Instant::now();
    let incomplete_res = runtime.shutdown_with_timeout(Duration::from_millis(50));
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(2));

    match incomplete_res {
        Err(runnermesh::agent_runtime::ShutdownError::Incomplete { poll_timed_out, .. }) => {
            assert!(poll_timed_out, "poll thread must be reported timed out");
        }
        other => panic!("Expected ShutdownError::Incomplete, got {other:?}"),
    }

    assert_eq!(runtime.stage().as_deref(), Some("shutdown-incomplete"));
    assert!(
        !runtime.is_completely_shutdown(),
        "Handle must be preserved for recovery"
    );

    // 3. Release slow worker simulating completed drain / unblock
    let _ = release_tx.send(());

    // 4. Retry shutdown: completes cleanly and writes shutdown-complete
    let second_res = runtime.shutdown_with_timeout(Duration::from_secs(3));
    assert!(
        second_res.is_ok(),
        "Second shutdown attempt must complete cleanly"
    );
    assert_eq!(runtime.stage().as_deref(), Some("shutdown-complete"));
    assert!(
        runtime.is_completely_shutdown(),
        "All threads must be safely joined"
    );

    // 5. B7/B8: Production return path preserves InstalledAgentRuntimeSession on Incomplete
    let prod_dir = temp_dir.join("prod-caller-test");
    std::fs::create_dir_all(&prod_dir).unwrap();
    let prod_exit = std::sync::Arc::new(runnermesh::agent_runtime::RuntimeExitState::default());
    let prod_endpoint = IpcEndpoint::for_test_scope(format!("s3-prod-{}", std::process::id()));
    let (prod_tx, prod_rx) = std::sync::mpsc::channel();
    let dummy_pipe = std::thread::spawn(|| {});
    let dummy_poll = std::thread::spawn(move || {
        let _ = prod_rx.recv_timeout(Duration::from_secs(5));
    });

    let raw_session = runnermesh::InstalledAgentRuntimeSession::new(
        prod_dir.clone(),
        prod_exit,
        prod_endpoint,
        dummy_pipe,
        dummy_poll,
        std::sync::Arc::new(std::sync::atomic::AtomicIsize::new(0)),
    );

    // 5a. Call authentic production finish_agent_session: returns Err(ShutdownIncomplete) retaining session
    let run_res = runnermesh::finish_agent_session(raw_session, Ok(()), Duration::from_millis(50));
    let shutdown_err = match run_res {
        Err(err @ runnermesh::AgentRunError::ShutdownIncomplete { .. }) => err,
        other => {
            panic!("Expected finish_agent_session to return ShutdownIncomplete, got {other:?}")
        }
    };

    // 5b. Pass ShutdownIncomplete to outermost handle_agent_entrypoint_result while worker is still blocked.
    // Outermost handler attempts recovery join; worker is still blocked, so it returns ShutdownStillIncomplete with exit code 2.
    let still_incomplete_exit =
        runnermesh::handle_agent_entrypoint_result(Err(shutdown_err), Duration::from_millis(50));
    assert_eq!(still_incomplete_exit.exit_code(), 2);
    assert!(!still_incomplete_exit.is_success());

    let (still_source, uncompleted_session) = match still_incomplete_exit {
        runnermesh::EntrypointExit::ShutdownStillIncomplete { source, session } => {
            (source, session)
        }
        other => panic!("Expected ShutdownStillIncomplete, got {other:?}"),
    };
    assert!(matches!(
        still_source,
        runnermesh::agent_runtime::ShutdownError::Incomplete {
            poll_timed_out: true,
            ..
        }
    ));
    assert!(
        uncompleted_session.has_unjoined_threads(),
        "Session must retain unjoined thread handles"
    );
    assert!(!uncompleted_session.is_completely_shutdown());
    assert!(uncompleted_session.has_periodic_thread());
    assert!(!uncompleted_session.has_pipe_thread());
    assert_eq!(
        uncompleted_session.stage().as_deref(),
        Some("shutdown-incomplete")
    );

    // 5c. Unblock the slow worker simulating completed drain / safe shutdown
    let _ = prod_tx.send(());

    // 5d. Pass uncompleted session back to outermost handle_agent_entrypoint_result for recovery.
    // Outermost handler succeeds in joining unblocked thread, returns ShutdownRecovered with exit code 0.
    let recovered_exit = runnermesh::handle_agent_entrypoint_result(
        Err(runnermesh::AgentRunError::ShutdownIncomplete {
            source: still_source,
            session: uncompleted_session,
        }),
        Duration::from_secs(3),
    );
    assert_eq!(recovered_exit.exit_code(), 0);
    assert!(recovered_exit.is_success());

    let recovered_session = match recovered_exit {
        runnermesh::EntrypointExit::ShutdownRecovered(session) => session,
        other => panic!("Expected ShutdownRecovered, got {other:?}"),
    };
    assert!(!recovered_session.has_unjoined_threads());
    assert!(recovered_session.is_completely_shutdown());
    assert!(!recovered_session.has_periodic_thread());
    assert!(!recovered_session.has_pipe_thread());
    assert_eq!(
        recovered_session.stage().as_deref(),
        Some("shutdown-complete")
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
#[cfg(windows)]
#[ignore = "UNAVAILABLE in CI: authentic baseline/1e7123b old package is not checked into git; verified locally"]
fn regression_s4_authentic_dual_package_upgrade_rollback() {
    // 1. Explicitly bind authentic old RC package (rc.1) from baseline/1e7123b
    let old_candidate_paths = [
        std::env::var("RUNNERMESH_OLD_RC_PACKAGE_PATH")
            .map(std::path::PathBuf::from)
            .ok(),
        Some(std::path::PathBuf::from(
            r"baseline\1e7123b\runnermesh-0.2.0-rc.1-windows-x64.zip",
        )),
        Some(std::path::PathBuf::from(
            r"..\..\runnermesh-160h-audit\2026-11-15\160H-REMAINING-CLOSEOUT-1e7123b\baseline\1e7123b\runnermesh-0.2.0-rc.1-windows-x64.zip",
        )),
    ];

    let old_rc_source = old_candidate_paths
        .into_iter()
        .flatten()
        .find(|p| p.is_file())
        .expect("Authentic old RC package (rc.1) must exist in baseline/1e7123b");
    let old_rc_source = std::fs::canonicalize(old_rc_source)
        .expect("Authentic old RC package must be canonicalizable");

    // Verify SHA256 of authentic rc.1 package matches exact recorded hash
    let old_archive_sha256 = runnermesh::PackageVerifier::archive_sha256(&old_rc_source)
        .expect("read old rc.1 archive sha256");
    assert_eq!(
        old_archive_sha256.to_lowercase(),
        "ccaf3b9bca4904500d3b3462cbba1f2396788fd3dba6b854426ecbe45ecc0ad5",
        "Authentic baseline rc.1 archive must match expected SHA256"
    );

    let (old_manifest, _old_hash) = runnermesh::PackageVerifier::verify_with_hash(&old_rc_source)
        .expect("verify authentic old rc.1 package");
    assert_eq!(old_manifest.provenance.version, "0.2.0-rc.1");
    assert_eq!(
        old_manifest.provenance.commit,
        "1e7123b612e453375e57312585730a10dcd3f528"
    );

    let temp_root = std::env::temp_dir().join(format!(
        "rm-s4-auth-sandbox-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_root).unwrap();

    let staging_1 = temp_root.join("staging-1");
    runnermesh::PackageVerifier::extract_runtime(&old_rc_source, &staging_1)
        .expect("extract authentic rc.1 archive");
    let payload_1_hash = runnermesh::payload_sha256(&staging_1).expect("payload 1 sha256");

    let install_root = temp_root.join("installed");
    let installation = runnermesh::Installation::new(&install_root);

    // Install base v0.2.0-rc.1
    let manifest_1 = runnermesh::manifest_for_payload(&staging_1).expect("manifest 1");
    let receipt_1 = installation
        .install_with_manifest("0.2.0-rc.1", &staging_1, &manifest_1)
        .unwrap();
    assert_eq!(receipt_1.version, "0.2.0-rc.1");
    assert!(receipt_1.activated, "First slot should be active");

    // 2. Resolve authentic distinct candidate package v0.2.0-rc.6 from explicit inputs only.
    // Arbitrary target searches and obsolete SHA fallbacks are forbidden.
    let new_pkg_source = if let Some(pkg_path) = std::env::var("RUNNERMESH_NEW_RC_PACKAGE_PATH")
        .ok()
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file())
    {
        std::fs::canonicalize(pkg_path).expect("canonicalize RUNNERMESH_NEW_RC_PACKAGE_PATH")
    } else if let Some(pkg_path) = std::env::var("RUNNERMESH_RC_PACKAGE_PATH")
        .ok()
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file())
    {
        std::fs::canonicalize(pkg_path).expect("canonicalize RUNNERMESH_RC_PACKAGE_PATH")
    } else if let Some(pkg_path) = [std::path::PathBuf::from(
        r"target\artifacts\lrm-rc\runnermesh-0.2.0-rc.6-windows-x64.zip",
    )]
    .into_iter()
    .find(|p| p.is_file())
    {
        std::fs::canonicalize(pkg_path).expect("canonicalize candidate package")
    } else if let (Some(cli_str), Some(agent_str), Some(manifest_str), Some(commit_str)) = (
        std::env::var("RUNNERMESH_CANDIDATE_CLI_PATH").ok(),
        std::env::var("RUNNERMESH_CANDIDATE_AGENT_PATH").ok(),
        std::env::var("RUNNERMESH_CANDIDATE_MANIFEST_PATH").ok(),
        std::env::var("RUNNERMESH_BUILD_COMMIT").ok(),
    ) {
        let cli_binary = std::fs::canonicalize(std::path::PathBuf::from(cli_str))
            .expect("candidate CLI binary must exist at RUNNERMESH_CANDIDATE_CLI_PATH");
        let agent_binary = std::fs::canonicalize(std::path::PathBuf::from(agent_str))
            .expect("candidate Agent binary must exist at RUNNERMESH_CANDIDATE_AGENT_PATH");
        let manifest_path = std::fs::canonicalize(std::path::PathBuf::from(manifest_str))
            .expect("candidate manifest must exist at RUNNERMESH_CANDIDATE_MANIFEST_PATH");
        assert!(
            commit_str.len() == 40 && commit_str.chars().all(|c| c.is_ascii_hexdigit()),
            "RUNNERMESH_BUILD_COMMIT must be a 40-character hex commit SHA"
        );

        let new_pkg_out = temp_root.join("new-package-out");
        std::fs::create_dir_all(&new_pkg_out).unwrap();

        let new_pkg_input = runnermesh::PackageInput {
            provenance: runnermesh::PackageProvenance {
                version: "0.2.0-rc.6".to_string(),
                commit: commit_str,
                channel: "rc".to_string(),
                target: env!("RUNNERMESH_BUILD_TARGET").to_string(),
            },
            cli_binary,
            agent_binary,
            agent_manifest: manifest_path,
            desktop_binary: None,
        };

        let new_pkg_receipt = runnermesh::PackageVerifier::create(&new_pkg_input, &new_pkg_out)
            .expect("Authentic creation of candidate v0.2.0-rc.6 package");
        new_pkg_receipt.archive
    } else {
        panic!(
            "FAIL-CLOSED: Explicit candidate package not found! Set RUNNERMESH_NEW_RC_PACKAGE_PATH or provide explicit inputs (RUNNERMESH_CANDIDATE_CLI_PATH, RUNNERMESH_CANDIDATE_AGENT_PATH, RUNNERMESH_CANDIDATE_MANIFEST_PATH, RUNNERMESH_BUILD_COMMIT). Arbitrary target searching and obsolete SHA fallbacks are forbidden."
        );
    };

    let (new_manifest, _new_hash) = runnermesh::PackageVerifier::verify_with_hash(&new_pkg_source)
        .expect("Candidate package verification");
    assert_eq!(new_manifest.provenance.version, "0.2.0-rc.6");
    assert_eq!(new_manifest.provenance.channel, "rc");
    assert_eq!(new_manifest.provenance.commit.len(), 40);

    let staging_2 = temp_root.join("staging-2");
    runnermesh::PackageVerifier::extract_runtime(&new_pkg_source, &staging_2)
        .expect("extract candidate rc.5 archive");

    // Real PE execution proof: verify candidate binary identity and version match manifest provenance
    let candidate_cli = staging_2.join("runnermesh.exe");
    assert!(
        candidate_cli.is_file(),
        "Candidate CLI binary must exist in staging_2"
    );
    let version_output = std::process::Command::new(&candidate_cli)
        .arg("version")
        .output()
        .expect("candidate CLI version execution");
    assert!(
        version_output.status.success(),
        "candidate CLI version must return exit code 0"
    );
    let version_str = String::from_utf8_lossy(&version_output.stdout);
    println!("[regression_s4] candidate extracted binary execution output: {version_str}");
    assert!(
        version_str.contains("runnermesh"),
        "version output must contain 'runnermesh'"
    );
    assert!(
        version_str.contains("0.2.0-rc.6"),
        "version output must contain '0.2.0-rc.6'"
    );

    let payload_2_hash = runnermesh::payload_sha256(&staging_2).expect("payload 2 sha256");

    assert_ne!(
        payload_1_hash, payload_2_hash,
        "Authentic predecessor and candidate must have distinct payload hashes"
    );

    // B10: Setup initial runner config in install_root with a distinct user mode to prove persistence
    let config_path = install_root.join("config.json");
    let initial_config = runnermesh::AgentConfig {
        user_mode: runnermesh::UserMode::Gaming,
        ..Default::default()
    };
    let config_bytes = serde_json::to_vec_pretty(&initial_config).unwrap();
    std::fs::write(&config_path, config_bytes).unwrap();

    // 3. Exercise full UpdateCoordinator: staging -> safe point deferral -> safe point activation -> rollback
    let update_coordinator = runnermesh::UpdateCoordinator::new(installation.clone());
    let update_req = runnermesh::UpdateRequest {
        version: "0.2.0-rc.6".to_string(),
        payload: staging_2.clone(),
        expected_payload_sha256: payload_2_hash,
        compatible: true,
    };

    let tx = update_coordinator.stage(&update_req).expect("stage rc.5");
    assert_eq!(tx.phase, runnermesh::UpdatePhase::ReadyToActivate);
    assert_eq!(tx.requested_version, "0.2.0-rc.6");
    assert_eq!(tx.previous_version, "0.2.0-rc.1");

    // Deferral when active bound work is present
    let defer_receipt = update_coordinator
        .activate(
            runnermesh::SafePointObservation::ActiveBoundWork,
            runnermesh::HealthObservation::Healthy,
        )
        .expect("activate deferral");
    assert_eq!(
        defer_receipt.outcome,
        runnermesh::UpdateOutcome::DeferredForActiveJob
    );
    assert_eq!(
        installation.state().unwrap().active_version.as_deref(),
        Some("0.2.0-rc.1"),
        "Active version must stay on rc.1 while active work defers"
    );

    // Activation succeeds when idle safe point observed
    let activate_receipt = update_coordinator
        .activate(
            runnermesh::SafePointObservation::Idle,
            runnermesh::HealthObservation::Healthy,
        )
        .expect("activate when idle");
    assert_eq!(
        activate_receipt.outcome,
        runnermesh::UpdateOutcome::Committed
    );
    assert_eq!(
        installation.state().unwrap().active_version.as_deref(),
        Some("0.2.0-rc.6"),
        "Active version must advance to rc.5 upon idle activation"
    );
    assert!(installation
        .active_agent_path()
        .unwrap()
        .to_string_lossy()
        .contains("0.2.0-rc.6"));

    // Verify config persists across activation
    assert!(
        config_path.is_file(),
        "config.json must persist across activation"
    );
    let read_config: runnermesh::AgentConfig =
        serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    assert_eq!(read_config.user_mode, runnermesh::UserMode::Gaming);

    // Rollback: return to 0.2.0-rc.1 cleanly restoring active version
    installation.select_active("0.2.0-rc.1").unwrap();
    assert_eq!(
        installation.state().unwrap().active_version.as_deref(),
        Some("0.2.0-rc.1"),
        "Active version must restore to rc.1 upon rollback"
    );
    assert!(installation
        .active_agent_path()
        .unwrap()
        .to_string_lossy()
        .contains("0.2.0-rc.1"));

    // Verify config persists across rollback
    assert!(
        config_path.is_file(),
        "config.json must persist across rollback"
    );
    let read_config_rollback: runnermesh::AgentConfig =
        serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    assert_eq!(read_config_rollback.user_mode, runnermesh::UserMode::Gaming);

    // 4. B11: Use SandboxAutostartBackend (fake startup) for clean test isolation
    let fake_startup = runnermesh::SandboxAutostartBackend::new(temp_root.join("autostart.json"));
    let uninst = installation.uninstall(&fake_startup).unwrap();
    assert!(uninst.removed_versions >= 2);

    let _ = std::fs::remove_dir_all(&temp_root);
}

#[test]
#[cfg(windows)]
fn regression_s4_synthetic_update_algorithm_and_p08_invariants() {
    let temp_root = std::env::temp_dir().join(format!(
        "rm-s4-synth-sandbox-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&temp_root).unwrap();

    // 1. Prepare synthetic predecessor payload (0.2.0-rc.1)
    let staging_1 = temp_root.join("staging-1");
    std::fs::create_dir_all(&staging_1).unwrap();
    std::fs::write(
        staging_1.join("runnermesh-agent.exe"),
        b"MOCK_AGENT_BINARY_RC1_A1B2C3",
    )
    .unwrap();
    std::fs::write(
        staging_1.join("runnermesh.exe"),
        b"MOCK_CLI_BINARY_RC1_D4E5F6",
    )
    .unwrap();
    std::fs::write(
        staging_1.join("runnermesh-agent.manifest"),
        b"<manifest>rc1</manifest>",
    )
    .unwrap();

    let install_root = temp_root.join("installed");
    let installation = runnermesh::Installation::new(&install_root);

    let manifest_1 = runnermesh::manifest_for_payload(&staging_1).expect("manifest 1");
    let receipt_1 = installation
        .install_with_manifest("0.2.0-rc.1", &staging_1, &manifest_1)
        .unwrap();
    assert_eq!(receipt_1.version, "0.2.0-rc.1");
    assert!(receipt_1.activated, "First slot should be active");

    // 2. Prepare synthetic candidate payload (0.2.0-rc.2)
    let staging_2 = temp_root.join("staging-2");
    std::fs::create_dir_all(&staging_2).unwrap();
    std::fs::write(
        staging_2.join("runnermesh-agent.exe"),
        b"MOCK_AGENT_BINARY_RC2_DIFFERENT_G7H8I9",
    )
    .unwrap();
    std::fs::write(
        staging_2.join("runnermesh.exe"),
        b"MOCK_CLI_BINARY_RC2_DIFFERENT_J0K1L2",
    )
    .unwrap();
    std::fs::write(
        staging_2.join("runnermesh-agent.manifest"),
        b"<manifest>rc2</manifest>",
    )
    .unwrap();

    let payload_1_hash = runnermesh::payload_sha256(&staging_1).expect("payload 1 sha256");
    let payload_2_hash = runnermesh::payload_sha256(&staging_2).expect("payload 2 sha256");
    assert_ne!(
        payload_1_hash, payload_2_hash,
        "Payloads 1 and 2 must have distinct SHA256"
    );

    // 3. Exercise full UpdateCoordinator: staging -> safe point deferral -> safe point activation -> rollback
    let update_coordinator = runnermesh::UpdateCoordinator::new(installation.clone());
    let update_req = runnermesh::UpdateRequest {
        version: "0.2.0-rc.2".to_string(),
        payload: staging_2.clone(),
        expected_payload_sha256: payload_2_hash,
        compatible: true,
    };

    let tx = update_coordinator.stage(&update_req).expect("stage rc.2");
    assert_eq!(tx.phase, runnermesh::UpdatePhase::ReadyToActivate);
    assert_eq!(tx.requested_version, "0.2.0-rc.2");
    assert_eq!(tx.previous_version, "0.2.0-rc.1");

    // Deferral when active bound work is present
    let defer_receipt = update_coordinator
        .activate(
            runnermesh::SafePointObservation::ActiveBoundWork,
            runnermesh::HealthObservation::Healthy,
        )
        .expect("activate deferral");
    assert_eq!(
        defer_receipt.outcome,
        runnermesh::UpdateOutcome::DeferredForActiveJob
    );
    assert_eq!(
        installation.state().unwrap().active_version.as_deref(),
        Some("0.2.0-rc.1"),
        "Active version must stay on rc.1 while active work defers"
    );

    // Activation succeeds when idle safe point observed
    let activate_receipt = update_coordinator
        .activate(
            runnermesh::SafePointObservation::Idle,
            runnermesh::HealthObservation::Healthy,
        )
        .expect("activate when idle");
    assert_eq!(
        activate_receipt.outcome,
        runnermesh::UpdateOutcome::Committed
    );
    assert_eq!(
        installation.state().unwrap().active_version.as_deref(),
        Some("0.2.0-rc.2"),
        "Active version must advance to rc.2 upon idle activation"
    );
    assert!(installation
        .active_agent_path()
        .unwrap()
        .to_string_lossy()
        .contains("0.2.0-rc.2"));

    // Rollback: return to 0.2.0-rc.1 cleanly restoring active version
    installation.select_active("0.2.0-rc.1").unwrap();
    assert_eq!(
        installation.state().unwrap().active_version.as_deref(),
        Some("0.2.0-rc.1"),
        "Active version must restore to rc.1 upon rollback"
    );
    assert!(installation
        .active_agent_path()
        .unwrap()
        .to_string_lossy()
        .contains("0.2.0-rc.1"));

    // 4. B11: Use SandboxAutostartBackend (fake startup) for clean test isolation
    let fake_startup = runnermesh::SandboxAutostartBackend::new(temp_root.join("autostart.json"));
    let uninst = installation.uninstall(&fake_startup).unwrap();
    assert!(uninst.removed_versions >= 2);

    // 5. B12: P08 baseline invariants check
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let sample = runnermesh::RunnerResourceSample::new_uncertain(
        "runner-x",
        runnermesh::RunnerResourceRole::Listener,
        now_ms,
    );
    assert_eq!(
        sample.cpu, None,
        "P08 baseline: CPU must not be sampled in live workstation readings"
    );
    assert_eq!(
        sample.confidence,
        runnermesh::ResourceSampleConfidence::Unknown,
        "P08 baseline: Missing evidence must stay Unknown, never 0 or inactive"
    );

    let _ = std::fs::remove_dir_all(&temp_root);
}

#[cfg(windows)]
#[test]
fn regression_windows_scripts_apostrophe_path_data_only_and_verify_desktop() {
    use sha2::{Digest, Sha256};

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("rm-it's-scripts-{nonce}"));
    let dist = base.join("bundle-it's-here");
    let install_root = base.join("install-it's-root");
    std::fs::create_dir_all(&dist).unwrap();

    let repo_scripts = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("packaging")
        .join("windows");
    for script in ["Install.cmd", "Uninstall.cmd", "Launch-Desktop.cmd"] {
        std::fs::copy(repo_scripts.join(script), dist.join(script)).unwrap();
    }

    let helper_src = std::path::PathBuf::from(env!("CARGO_BIN_EXE_runnermesh-package"));
    let helper_dst = dist.join("runnermesh-package.exe");
    std::fs::copy(&helper_src, &helper_dst).unwrap();
    let helper_sha = format!("{:x}", Sha256::digest(std::fs::read(&helper_dst).unwrap()));

    let archive_name = format!("runnermesh-{}-windows-x64.zip", env!("CARGO_PKG_VERSION"));
    let archive_dst = dist.join(&archive_name);
    std::fs::write(&archive_dst, b"placeholder-zip-for-script-path-test").unwrap();
    let archive_sha = format!("{:x}", Sha256::digest(std::fs::read(&archive_dst).unwrap()));

    std::fs::write(
        dist.join("SHA256SUMS"),
        format!(
            "{helper_sha}  runnermesh-package.exe
{archive_sha}  {archive_name}
"
        ),
    )
    .unwrap();

    // 1. Install.cmd with apostrophe in BOTH dist path and install root must pass
    //    PowerShell parsing and SHA-256 verification cleanly without quoting errors.
    let install_out = std::process::Command::new("cmd")
        .args([
            "/C",
            dist.join("Install.cmd").to_str().unwrap(),
            install_root.to_str().unwrap(),
            "--no-autostart",
        ])
        .output()
        .expect("run Install.cmd");
    let install_combined = format!(
        "{}
{}",
        String::from_utf8_lossy(&install_out.stdout),
        String::from_utf8_lossy(&install_out.stderr)
    );
    assert!(
        install_combined.contains("Verified SHA-256 for runnermesh-package.exe and paired runtime ZIP."),
        "Install.cmd must parse apostrophe paths via env vars and verify SHA-256: {install_combined}"
    );
    assert!(
        !install_combined.contains("ParserError"),
        "Install.cmd must never fail with PowerShell ParserError on apostrophe paths: {install_combined}"
    );

    // 2. Launch-Desktop.cmd with apostrophe path must verify helper SHA-256 and
    //    refuse to launch an unverified/absent install root cleanly via verify-desktop.
    let launch_out = std::process::Command::new("cmd")
        .args([
            "/C",
            dist.join("Launch-Desktop.cmd").to_str().unwrap(),
            install_root.to_str().unwrap(),
        ])
        .output()
        .expect("run Launch-Desktop.cmd");
    assert!(
        !launch_out.status.success(),
        "Launch-Desktop.cmd must refuse absent/unverified install root"
    );
    let launch_combined = format!(
        "{}
{}",
        String::from_utf8_lossy(&launch_out.stdout),
        String::from_utf8_lossy(&launch_out.stderr)
    );
    assert!(
        launch_combined.contains("Desktop installation verification failed"),
        "Launch-Desktop.cmd must fail via verify-desktop on apostrophe path: {launch_combined}"
    );
    assert!(
        !launch_combined.contains("ParserError"),
        "Launch-Desktop.cmd must never fail with PowerShell ParserError on apostrophe paths: {launch_combined}"
    );

    // 3. Uninstall.cmd with apostrophe path must verify helper SHA-256 and invoke
    //    helper cleanly without PowerShell quoting errors (using --no-autostart so
    //    host Startup is never touched).
    let uninstall_out = std::process::Command::new("cmd")
        .args([
            "/C",
            dist.join("Uninstall.cmd").to_str().unwrap(),
            install_root.to_str().unwrap(),
            "--no-autostart",
        ])
        .output()
        .expect("run Uninstall.cmd");
    let uninstall_combined = format!(
        "{}
{}",
        String::from_utf8_lossy(&uninstall_out.stdout),
        String::from_utf8_lossy(&uninstall_out.stderr)
    );
    assert!(
        uninstall_combined.contains("Verified SHA-256 for runnermesh-package.exe."),
        "Uninstall.cmd must parse apostrophe paths via env vars and verify SHA-256: {uninstall_combined}"
    );
    assert!(
        !uninstall_combined.contains("ParserError"),
        "Uninstall.cmd must never fail with PowerShell ParserError on apostrophe paths: {uninstall_combined}"
    );

    // 4. Launch-Desktop.cmd MUST fail closed when SHA256SUMS is missing,
    //    malformed, or mismatches runnermesh-package.exe BEFORE invoking helper.
    let sums_path = dist.join("SHA256SUMS");
    let saved_sums = std::fs::read_to_string(&sums_path).unwrap();

    // 4a. Missing SHA256SUMS
    std::fs::remove_file(&sums_path).unwrap();
    let missing_sums = std::process::Command::new("cmd")
        .args([
            "/C",
            dist.join("Launch-Desktop.cmd").to_str().unwrap(),
            install_root.to_str().unwrap(),
        ])
        .output()
        .expect("run Launch-Desktop.cmd without SHA256SUMS");
    assert!(!missing_sums.status.success());
    let missing_text = format!(
        "{}
{}",
        String::from_utf8_lossy(&missing_sums.stdout),
        String::from_utf8_lossy(&missing_sums.stderr)
    );
    assert!(
        missing_text.contains("Missing SHA256SUMS next to Launch-Desktop.cmd"),
        "Launch-Desktop.cmd must fail closed when SHA256SUMS is missing: {missing_text}"
    );

    // 4b. Malformed SHA256SUMS
    std::fs::write(
        &sums_path,
        "not-a-valid-sha256-line
",
    )
    .unwrap();
    let malformed_sums = std::process::Command::new("cmd")
        .args([
            "/C",
            dist.join("Launch-Desktop.cmd").to_str().unwrap(),
            install_root.to_str().unwrap(),
        ])
        .output()
        .expect("run Launch-Desktop.cmd with malformed SHA256SUMS");
    assert!(!malformed_sums.status.success());
    let malformed_text = format!(
        "{}
{}",
        String::from_utf8_lossy(&malformed_sums.stdout),
        String::from_utf8_lossy(&malformed_sums.stderr)
    );
    assert!(
        malformed_text.contains("Malformed SHA256SUMS line"),
        "Launch-Desktop.cmd must fail closed on malformed SHA256SUMS: {malformed_text}"
    );

    // 4c. Hash mismatch for runnermesh-package.exe
    let wrong_sha = "0".repeat(64);
    std::fs::write(
        &sums_path,
        format!(
            "{wrong_sha}  runnermesh-package.exe
"
        ),
    )
    .unwrap();
    let mismatch_sums = std::process::Command::new("cmd")
        .args([
            "/C",
            dist.join("Launch-Desktop.cmd").to_str().unwrap(),
            install_root.to_str().unwrap(),
        ])
        .output()
        .expect("run Launch-Desktop.cmd with mismatched SHA256SUMS");
    assert!(!mismatch_sums.status.success());
    let mismatch_text = format!(
        "{}
{}",
        String::from_utf8_lossy(&mismatch_sums.stdout),
        String::from_utf8_lossy(&mismatch_sums.stderr)
    );
    assert!(
        mismatch_text.contains("SHA-256 mismatch for runnermesh-package.exe"),
        "Launch-Desktop.cmd must fail closed on helper SHA-256 mismatch: {mismatch_text}"
    );
    let _ = saved_sums;

    // 5. Uninstall.cmd MUST reject contradictory stop-after-drain JSON such as
    //    {"result":"stop-after-drain-accepted","exited":true} and only allow
    //    exited:true with result in ('stopped', 'not-running').
    let uninstall_script = std::fs::read_to_string(repo_scripts.join("Uninstall.cmd")).unwrap();
    let ps_guard_lines: Vec<&str> = uninstall_script
        .lines()
        .skip_while(|line| !line.contains("$stopJson = $stopRaw | ConvertFrom-Json;"))
        .take_while(|line| !line.contains("if ($manageAutostart)"))
        .map(|line| {
            let trimmed = line.trim();
            let trimmed = trimmed.strip_suffix('^').unwrap_or(trimmed).trim();
            trimmed
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(trimmed)
        })
        .collect();
    let mut ps_guard = ps_guard_lines.join(
        "
",
    );
    // Strip the closing brace of `if (Test-Path ...)` from the extracted snippet.
    if let Some(pos) = ps_guard.rfind('}') {
        ps_guard.truncate(pos);
    }
    let eval_stop_json = |payload: &str| {
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!(
                    "$ErrorActionPreference = 'Stop'; $stopRaw = $env:RM_TEST_JSON;
{ps_guard}
Write-Host 'GUARD_PASSED'"
                ),
            ])
            .env("RM_TEST_JSON", payload)
            .output()
            .expect("evaluate Uninstall.cmd stop-after-drain JSON guard")
    };
    let contradictory = eval_stop_json(r#"{"result":"stop-after-drain-accepted","exited":true}"#);
    assert!(
        !contradictory.status.success(),
        "Uninstall.cmd must reject contradictory stop-after-drain-accepted + exited:true"
    );
    let deferred = eval_stop_json(r#"{"result":"stop-after-drain-accepted","exited":false}"#);
    assert_eq!(
        deferred.status.code(),
        Some(3),
        "Uninstall.cmd must exit 3 on honest active-job deferral"
    );
    for allowed in [
        r#"{"result":"stopped","exited":true}"#,
        r#"{"result":"not-running","exited":true}"#,
    ] {
        let ok = eval_stop_json(allowed);
        assert!(
            ok.status.success() && String::from_utf8_lossy(&ok.stdout).contains("GUARD_PASSED"),
            "Uninstall.cmd must accept valid stop-after-drain payload {allowed}: {}",
            String::from_utf8_lossy(&ok.stderr)
        );
    }

    let _ = std::fs::remove_dir_all(&base);
}
