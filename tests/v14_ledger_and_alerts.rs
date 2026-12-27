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

#[test]
fn corrupt_or_newer_schema_budget_ledger_is_never_overwritten_and_exhausted_restart_does_not_double_count(
) {
    let dir = temp_dir("fail-closed-and-no-double-count");

    // 1. Corrupt ledger file MUST remain untouched after AgentCore startup & ticks.
    let corrupt_path = dir.join("corrupt-ledger.json");
    let raw_corrupt = b"{\"schema_version\": 99, \"future\": true}";
    fs::write(&corrupt_path, raw_corrupt).unwrap();
    let cfg = AgentConfig {
        user_mode: UserMode::Auto,
        supply_budget: SupplyBudgetConfig {
            enabled: true,
            daily_ci_minutes_budget: 30,
            max_continuous_busy_minutes: 30,
            cooldown_minutes: 10,
            reset_utc_offset_minutes: 0,
        },
        ..AgentConfig::default()
    };
    let mut core_corrupt = AgentCore::new(
        BusyObserver { busy: false },
        DummyReconciler,
        MemoryConfigStore::new(cfg.clone()),
        BuildProvenance {
            version: "1.4.0".to_owned(),
            commit: "0000000000000000000000000000000000000000".to_owned(),
            channel: "ci".to_owned(),
            target: "x86_64-pc-windows-msvc".to_owned(),
        },
    )
    .unwrap();
    core_corrupt.attach_budget_ledger_path(corrupt_path.clone());
    let _ = core_corrupt.observe_decide_reconcile();
    core_corrupt.flush_budget_ledger();
    assert_eq!(fs::read(&corrupt_path).unwrap(), raw_corrupt);

    // 2. Restarting with an already-exhausted day MUST NOT double-count budget_exhausted_events.
    let exhausted_path = dir.join("exhausted-ledger.json");
    let wall_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let today_key = local_day_key(wall_unix_ms, 0);
    let mut seed = LocalContributionLedger::default();
    seed.record_day_usage(today_key, 1_800, wall_unix_ms); // 30m == 100% of 30m budget
    seed.record_event(today_key, 1, 0, 1, wall_unix_ms);
    save_budget_ledger(&exhausted_path, &seed).unwrap();

    let mut core_exhausted = AgentCore::new(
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
    core_exhausted.attach_budget_ledger_path(exhausted_path.clone());
    let _ = core_exhausted.observe_decide_reconcile();
    core_exhausted.flush_budget_ledger();
    let after = load_budget_ledger(&exhausted_path).unwrap().unwrap();
    let rec = after
        .days
        .iter()
        .find(|d| d.day_key == today_key)
        .expect("today record present");
    assert_eq!(rec.budget_exhausted_events, 1);

    // 3. audit_workflow_path refuses parent-dir traversal and ancestor NTFS junctions.
    assert!(runnermesh::audit_workflow_path(&dir.join("..")).is_err());
    #[cfg(windows)]
    {
        let real = dir.join("real-wf");
        let junc = dir.join("junc-wf");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("ci.yml"), "name: CI\non: [push]\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo ok\n").unwrap();
        let st = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junc)
            .arg(&real)
            .status()
            .unwrap();
        if st.success() {
            assert!(runnermesh::audit_workflow_path(&junc.join("ci.yml")).is_err());
            let _ = std::process::Command::new("cmd")
                .args(["/C", "rmdir"])
                .arg(&junc)
                .status();
        }
    }

    let _ = fs::remove_dir_all(&dir);
}
