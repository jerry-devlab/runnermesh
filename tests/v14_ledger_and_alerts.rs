//! v1.4 End-to-End Integration Tests:
//! - Persistent 7-day local contribution ledger surviving Agent restarts
//! - Enriched `LocalInsightsSummary` (`total_7d_ci_secs` & `daily_history`)
//! - CLI parsing for `mesh alerts status` & `mesh alerts test`

use std::{fs, path::PathBuf, sync::Mutex};

use runnermesh::{
    execute_cli, load_budget_ledger, local_day_key, parse_cli, save_budget_ledger,
    AdmissionControlSnapshot, AdmissionDecision, AgentCommand, AgentConfig, AgentCore,
    AgentObservation, AgentObserver, AgentReconciler, AgentResponse, AgentTransport,
    BuildProvenance, CliCommand, DesiredAdmissionState, HardSafetyState, IpcRequest, IpcResponse,
    IpcResponseBody, IpcTransportError, LocalContributionLedger, LocalInsightsSummary,
    MemoryConfigStore, ReasonCode, RunnerPhase, SupplyBudgetConfig, UserMode,
};

#[derive(Default)]
struct BusyObserver {
    busy: bool,
}

impl AgentObserver for BusyObserver {
    fn observe(&mut self) -> Result<AgentObservation, String> {
        let mut obs = AgentObservation::unobserved();
        obs.hard_safety = HardSafetyState::Clear;
        obs.runner_phase = if self.busy {
            RunnerPhase::Busy
        } else {
            RunnerPhase::Listening
        };
        Ok(obs)
    }
}

#[derive(Default)]
struct DummyReconciler;
impl AgentReconciler for DummyReconciler {
    fn reconcile(
        &mut self,
        decision: &AdmissionDecision,
        _observation: &AgentObservation,
    ) -> Result<AdmissionControlSnapshot, String> {
        Ok(AdmissionControlSnapshot::not_configured(
            DesiredAdmissionState::from_decision(decision),
        ))
    }
}

struct CoreTransport {
    core: Mutex<AgentCore<BusyObserver, DummyReconciler, MemoryConfigStore>>,
}

impl AgentTransport for CoreTransport {
    fn call(&self, request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
        let mut core = self.core.lock().unwrap();
        let body = match core.handle_command(request.command) {
            Ok(ok) => IpcResponseBody::Success(Box::new(ok)),
            Err(_) => IpcResponseBody::Success(Box::new(AgentResponse::Rejected {
                reason_code: ReasonCode::new("agent-error").unwrap(),
            })),
        };
        Ok(IpcResponse {
            protocol_version: request.protocol_version,
            request_id: request.request_id,
            body,
        })
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "rm-v14-e2e-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn persistent_budget_ledger_survives_agent_restart_and_populates_local_insights() {
    let dir = temp_dir("ledger-restart");
    let ledger_path = dir.join("budget-ledger.json");

    let wall_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let today_key = local_day_key(wall_unix_ms, 0);

    // Seed a 3-day persisted ledger (including 1800s = 30m already contributed today).
    let mut seed = LocalContributionLedger::default();
    seed.record_day_usage(today_key - 2, 1_200, wall_unix_ms);
    seed.record_day_usage(today_key - 1, 2_400, wall_unix_ms);
    seed.record_day_usage(today_key, 1_800, wall_unix_ms);
    save_budget_ledger(&ledger_path, &seed).unwrap();

    // Start a fresh AgentCore (simulating process restart) and attach the ledger path.
    let cfg = AgentConfig {
        user_mode: UserMode::Auto,
        supply_budget: SupplyBudgetConfig {
            enabled: true,
            daily_ci_minutes_budget: 60, // 3600s -> 1800s == 50%
            max_continuous_busy_minutes: 30,
            cooldown_minutes: 10,
            reset_utc_offset_minutes: 0,
        },
        ..AgentConfig::default()
    };
    let mut core = AgentCore::new(
        BusyObserver { busy: false },
        DummyReconciler,
        MemoryConfigStore::new(cfg),
        BuildProvenance {
            version: "1.4.0".to_owned(),
            commit: "0000000000000000000000000000000000000000".to_owned(),
            channel: "ci".to_owned(),
            target: "x86_64-pc-windows-msvc".to_owned(),
        },
    )
    .unwrap();
    core.attach_budget_ledger_path(ledger_path.clone());
    let _ = core.observe_decide_reconcile();

    let transport = CoreTransport {
        core: Mutex::new(core),
    };
    let out = execute_cli(
        &["insights".to_owned(), "--json".to_owned()],
        &transport,
        "1.4.0",
    )
    .unwrap();
    let summary: LocalInsightsSummary = serde_json::from_str(&out).unwrap();
    assert_eq!(summary.daily_ci_used_secs, 1_800);
    assert_eq!(summary.daily_budget_utilization_percent, Some(50));
    assert_eq!(summary.daily_history.len(), 3);
    assert_eq!(summary.total_7d_ci_secs, 5_400);

    // Explicit counter reset zeroes today's usage on disk while preserving prior days!
    {
        let mut guard = transport.core.lock().unwrap();
        let _ = guard
            .handle_command(AgentCommand::ResetSupplyBudgetCounters)
            .unwrap();
    }
    let reloaded = load_budget_ledger(&ledger_path).unwrap().unwrap();
    assert_eq!(reloaded.daily_used_secs_for(today_key), 0);
    assert_eq!(reloaded.daily_used_secs_for(today_key - 1), 2_400);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_parses_mesh_alerts_status_and_test_subcommands() {
    let st_cmd = parse_cli(&[
        "mesh".to_owned(),
        "alerts".to_owned(),
        "status".to_owned(),
        "--json".to_owned(),
    ]);
    assert!(matches!(st_cmd, Ok(CliCommand::Mesh { json: true, .. })));

    let test_cmd = parse_cli(&[
        "mesh".to_owned(),
        "alerts".to_owned(),
        "test".to_owned(),
        "--json".to_owned(),
    ]);
    assert!(matches!(test_cmd, Ok(CliCommand::Mesh { json: true, .. })));
}
