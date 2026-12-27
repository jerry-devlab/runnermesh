//! Stage 1 (`v1.1.0`) Integration Tests:
//! - Supply Budget & Thermal Cooldown (`SupplyBudgetConfig`, `SupplyBudgetTracker`, `AgentCore`, CLI).
//! - Offline `runnermesh workflow audit` static security & PR-flood scanner + official templates.
//! - Official Grafana dashboard JSON & `packaging/channel/stable.json` release catalog verification.

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use runnermesh::{
    audit_workflow_path, execute_cli, parse_cli, update_check::evaluate_release_manifest_bytes,
    AdmissionDecision, AgentCommand, AgentConfig, AgentCore, AgentObservation, AgentObserver,
    AgentReconciler, AgentResponse, AgentTransport, BuildProvenance, CliCommand, CliError,
    DesiredAdmissionState, HardSafetyState, IpcRequest, IpcResponse, IpcTransportError,
    MemoryConfigStore, ProbeHealth, ProbeId, ProbeRuntimeState, ProbeSnapshot, ReasonCode,
    RunnerPhase, SupplyBudgetConfig, SupplyBudgetState, UpdateCheckStatus, UserMode, ZenOverride,
};

struct ToggleBusyObserver {
    busy: bool,
    now_ms: Arc<AtomicU64>,
}

impl AgentObserver for ToggleBusyObserver {
    fn observe(&mut self) -> Result<AgentObservation, String> {
        let now = self.now_ms.load(Ordering::SeqCst);
        let mut obs = AgentObservation::unobserved();
        obs.hard_safety = HardSafetyState::Clear;
        obs.runner_phase = if self.busy {
            RunnerPhase::Busy
        } else {
            RunnerPhase::Listening
        };
        obs.probes = vec![ProbeSnapshot {
            id: ProbeId::new("user-activity").unwrap(),
            enabled: true,
            runtime_state: ProbeRuntimeState::Inactive,
            health: ProbeHealth::Healthy,
            reason_code: None,
        }];
        obs.workstation_evidence = Some(runnermesh::WorkstationEvidence {
            observed_at_ms: now,
            ..runnermesh::WorkstationEvidence::unavailable(now)
        });
        Ok(obs)
    }
}

struct DummyReconciler;
impl AgentReconciler for DummyReconciler {
    fn reconcile(
        &mut self,
        decision: &AdmissionDecision,
        _observation: &AgentObservation,
    ) -> Result<runnermesh::AdmissionControlSnapshot, String> {
        Ok(runnermesh::AdmissionControlSnapshot::not_configured(
            DesiredAdmissionState::from_decision(decision),
        ))
    }
}

#[test]
fn supply_budget_and_thermal_cooldown_enforce_non_destructive_withdrawal_and_manual_precedence() {
    let cfg = AgentConfig {
        user_mode: UserMode::Auto,
        zen: ZenOverride::Disabled,
        supply_budget: SupplyBudgetConfig {
            enabled: true,
            daily_ci_minutes_budget: 2,
            max_continuous_busy_minutes: 1,
            cooldown_minutes: 1,
            reset_utc_offset_minutes: 0,
        },
        ..AgentConfig::default()
    };

    let clock = Arc::new(AtomicU64::new(1_000));
    let mut core = AgentCore::new(
        ToggleBusyObserver {
            busy: true,
            now_ms: Arc::clone(&clock),
        },
        DummyReconciler,
        MemoryConfigStore::new(cfg),
        BuildProvenance {
            version: "1.1.0".to_owned(),
            commit: "0".repeat(40),
            channel: "stable".to_owned(),
            target: "x86_64-pc-windows-msvc".to_owned(),
        },
    )
    .expect("init AgentCore");

    // First tick primes monotonic clock -> Auto Lite allows new work while within budget.
    let s1 = core.observe_decide_reconcile().expect("tick 1");
    assert_eq!(
        s1.supply_budget_status.state,
        SupplyBudgetState::WithinBudget
    );
    assert!(s1.admission.allow_new_work);

    // Advance 60s while busy -> hits max_continuous_busy_minutes (1m) -> ThermalCooldown withdraws admission.
    clock.store(61_000, Ordering::SeqCst);
    let s2 = core.observe_decide_reconcile().expect("tick 2");
    assert_eq!(
        s2.supply_budget_status.state,
        SupplyBudgetState::ThermalCooldown
    );
    assert!(!s2.admission.allow_new_work);
    assert_eq!(
        s2.admission.reason_code.as_str(),
        "supply-continuous-busy-cooldown"
    );

    // Advance another 60s while busy -> hits daily_ci_minutes_budget (2m) -> BudgetExhausted withdraws admission.
    clock.store(121_000, Ordering::SeqCst);
    let s3 = core.observe_decide_reconcile().expect("tick 3");
    assert_eq!(
        s3.supply_budget_status.state,
        SupplyBudgetState::BudgetExhausted
    );
    assert!(!s3.admission.allow_new_work);
    assert_eq!(
        s3.admission.reason_code.as_str(),
        "supply-daily-budget-exhausted"
    );

    let mut cfg_update = s1.supply_budget.clone();
    cfg_update.daily_ci_minutes_budget = 2;
    let AgentResponse::Accepted {
        snapshot: after_set,
    } = core
        .handle_command(AgentCommand::SetSupplyBudget { budget: cfg_update })
        .expect("set budget")
    else {
        panic!("expected Accepted");
    };
    assert!(after_set.supply_budget.enabled);

    // Invalid budget is rejected cleanly.
    let bad = SupplyBudgetConfig {
        enabled: true,
        daily_ci_minutes_budget: 9999,
        ..SupplyBudgetConfig::default()
    };
    assert!(matches!(
        core.handle_command(AgentCommand::SetSupplyBudget { budget: bad })
            .expect("reject bad budget"),
        AgentResponse::Rejected { .. }
    ));

    // Manual ForceCI overrides budget protection; ResetSupplyBudgetCounters clears usage.
    let AgentResponse::Accepted { snapshot: forced } = core
        .handle_command(AgentCommand::SetMode {
            mode: UserMode::ForceCi,
        })
        .expect("force-ci")
    else {
        panic!("expected Accepted");
    };
    assert!(forced.admission.allow_new_work);

    let AgentResponse::Accepted {
        snapshot: reset_snap,
    } = core
        .handle_command(AgentCommand::ResetSupplyBudgetCounters)
        .expect("reset counters")
    else {
        panic!("expected Accepted");
    };
    assert_eq!(reset_snap.supply_budget_status.daily_used_secs, 0);
    assert!(!reset_snap.supply_budget_status.protecting);
}

#[test]
fn cli_parses_and_executes_budget_and_workflow_audit_commands() {
    let args = |parts: &[&str]| parts.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();

    assert!(matches!(
        parse_cli(&args(&["budget", "status", "--json"])),
        Ok(CliCommand::BudgetStatus { json: true })
    ));
    assert!(matches!(
        parse_cli(&args(&[
            "budget",
            "set",
            "--enabled",
            "true",
            "--daily-minutes",
            "120",
            "--max-continuous-minutes",
            "45",
            "--cooldown-minutes",
            "15"
        ])),
        Ok(CliCommand::BudgetSet {
            enabled: Some(true),
            daily_minutes: Some(120),
            max_continuous_minutes: Some(45),
            cooldown_minutes: Some(15),
            ..
        })
    ));
    assert!(matches!(
        parse_cli(&args(&["budget", "reset"])),
        Ok(CliCommand::BudgetReset { json: false })
    ));
    assert!(matches!(
        parse_cli(&args(&[
            "workflow",
            "audit",
            "templates/workflows",
            "--json"
        ])),
        Ok(CliCommand::WorkflowAudit {
            path: Some(_),
            fix_hint: false,
            json: true,
        })
    ));

    // Audit official bundled templates — must pass with zero CRITICAL/HIGH findings.
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let templates_dir = manifest_dir.join("templates").join("workflows");
    let report = audit_workflow_path(&templates_dir).expect("audit official templates");
    assert_eq!(report.scanned_files, 2);
    assert!(
        report.passed,
        "official templates must pass audit: {report:?}"
    );
    assert_eq!(report.critical_count, 0);
    assert_eq!(report.high_count, 0);

    // Offline CLI execution does not require an Agent IPC transport.
    struct FailingTransport;
    impl AgentTransport for FailingTransport {
        fn call(&self, _request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
            Err(IpcTransportError::Timeout)
        }
    }
    let rendered = execute_cli(
        &args(&[
            "workflow",
            "audit",
            templates_dir.to_str().unwrap(),
            "--json",
        ]),
        &FailingTransport,
        "1.1.0",
    )
    .expect("offline workflow audit CLI");
    assert!(rendered.contains("\"passed\": true"));

    // Verify unsafe workflow fails CLI with WorkflowAuditFailed.
    let bad_dir = std::env::temp_dir().join(format!("rm-v11-wf-audit-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&bad_dir);
    let bad_file = bad_dir.join("bad.yml");
    std::fs::write(
        &bad_file,
        "name: Bad\non:\n  pull_request:\njobs:\n  t:\n    runs-on: [self-hosted, runnermesh-admit]\n    steps:\n      - uses: actions/checkout@v4\n",
    )
    .unwrap();
    let bad_res = execute_cli(
        &args(&["workflow", "audit", bad_file.to_str().unwrap()]),
        &FailingTransport,
        "1.1.0",
    );
    let _ = std::fs::remove_dir_all(&bad_dir);
    assert!(matches!(bad_res, Err(CliError::WorkflowAuditFailed(_))));
}

#[test]
fn official_grafana_dashboard_and_stable_release_channel_catalog_are_valid() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    // 1. Validate monitoring/grafana-dashboard.json structure & exact Hub metric names.
    let dash_raw = std::fs::read_to_string(
        manifest_dir
            .join("monitoring")
            .join("grafana-dashboard.json"),
    )
    .expect("read grafana-dashboard.json");
    let dash: serde_json::Value = serde_json::from_str(&dash_raw).expect("valid grafana JSON");
    assert_eq!(dash["uid"], "runnermesh-hub-v1");
    assert!(dash_raw.contains("runnermesh_hub_nodes_total"));
    assert!(dash_raw.contains("runnermesh_hub_runners_total"));
    assert!(dash_raw.contains("runnermesh_hub_coordination_warm_gap"));
    assert!(dash_raw.contains("runnermesh_hub_sqlite_schema_version"));

    // 2. Validate packaging/channel/stable.json parses cleanly through update_check.
    let catalog_raw = std::fs::read_to_string(
        manifest_dir
            .join("packaging")
            .join("channel")
            .join("stable.json"),
    )
    .expect("read stable.json");
    let up_to_date = evaluate_release_manifest_bytes(
        catalog_raw.as_bytes(),
        "1.2.1",
        "2c5b791b48edf892c236aef515b610b5b45500f4",
        "x86_64-pc-windows-msvc",
    );
    assert_eq!(up_to_date.status, UpdateCheckStatus::UpToDate);
    assert!(up_to_date.provenance_verified);

    let upgrade_avail = evaluate_release_manifest_bytes(
        catalog_raw.as_bytes(),
        "0.7.0-rc.1",
        "6f192829fe493448dad1889d7be558f04c74ec9a",
        "x86_64-pc-windows-msvc",
    );
    assert_eq!(upgrade_avail.status, UpdateCheckStatus::UpdateAvailable);
    assert_eq!(upgrade_avail.latest_version.as_deref(), Some("1.2.1"));
    assert!(upgrade_avail.provenance_verified);

    let mac_avail = evaluate_release_manifest_bytes(
        catalog_raw.as_bytes(),
        "1.0.0",
        "9a984353b3addaf9b56429cd198492ab808f2997",
        "aarch64-apple-darwin",
    );
    assert_eq!(mac_avail.status, UpdateCheckStatus::UpdateAvailable);
    assert_eq!(mac_avail.latest_version.as_deref(), Some("1.2.1"));
    assert!(mac_avail.provenance_verified);
    assert_eq!(
        ReasonCode::new("supply-daily-budget-exhausted")
            .unwrap()
            .as_str(),
        "supply-daily-budget-exhausted"
    );
}
