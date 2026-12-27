//! v1.3 End-to-End Integration Tests:
//! - Pillar 1: `workflow init` + `workflow audit --fix-hint`
//! - Pillar 2: `runners setup` standard-user preflight & reversible scaffold
//! - Pillar 3: `insights` local capacity & protection ledger over AgentCore/CLI

use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
    sync::Mutex,
};

use runnermesh::{
    audit_workflow_path, execute_cli, parse_cli, AdmissionControlSnapshot, AdmissionDecision,
    AgentCommand, AgentConfig, AgentCore, AgentObservation, AgentObserver, AgentReconciler,
    AgentResponse, AgentTransport, BuildProvenance, CliCommand, DesiredAdmissionState,
    HardSafetyState, IpcRequest, IpcResponse, IpcResponseBody, IpcTransportError,
    LocalInsightsSummary, MemoryConfigStore, ReasonCode, RunnerPhase, RunnerSetupMode,
    RunnerSetupReport, SupplyBudgetConfig, UserMode, WorkflowInitFileStatus, WorkflowInitPreset,
    WorkflowInitReport,
};
use sha2::{Digest, Sha256};

#[derive(Default)]
struct InMemoryObserver;
impl AgentObserver for InMemoryObserver {
    fn observe(&mut self) -> Result<AgentObservation, String> {
        let mut obs = AgentObservation::unobserved();
        obs.hard_safety = HardSafetyState::Clear;
        obs.runner_phase = RunnerPhase::Listening;
        Ok(obs)
    }
}

#[derive(Default)]
struct InMemoryReconciler;
impl AgentReconciler for InMemoryReconciler {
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

struct InMemoryTransport {
    core: Mutex<AgentCore<InMemoryObserver, InMemoryReconciler, MemoryConfigStore>>,
}

impl InMemoryTransport {
    fn new() -> Self {
        let core = AgentCore::new(
            InMemoryObserver,
            InMemoryReconciler,
            MemoryConfigStore::new(AgentConfig::default()),
            BuildProvenance {
                version: "1.3.0".to_owned(),
                commit: "0000000000000000000000000000000000000000".to_owned(),
                channel: "ci".to_owned(),
                target: "x86_64-pc-windows-msvc".to_owned(),
            },
        )
        .expect("initialize AgentCore");
        Self {
            core: Mutex::new(core),
        }
    }
}

impl AgentTransport for InMemoryTransport {
    fn call(&self, request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
        let mut core = self.core.lock().unwrap();
        let resp = core.handle_command(request.command);
        let body = match resp {
            Ok(ok) => IpcResponseBody::Success(Box::new(ok)),
            Err(_err) => IpcResponseBody::Success(Box::new(AgentResponse::Rejected {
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
        "rm-v13-e2e-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&p);
    p
}

#[test]
fn workflow_init_generates_clean_templates_and_audit_fix_hint_prints_patches() {
    let dir = temp_dir("wf");
    let transport = InMemoryTransport::new();

    // 1. CLI `workflow init --preset all --output-dir <dir> --json`
    let args = vec![
        "workflow".to_owned(),
        "init".to_owned(),
        "--preset".to_owned(),
        "all".to_owned(),
        "--output-dir".to_owned(),
        dir.to_string_lossy().into_owned(),
        "--json".to_owned(),
    ];
    let cmd = parse_cli(&args).expect("parse workflow init");
    assert_eq!(
        cmd,
        CliCommand::WorkflowInit {
            preset: WorkflowInitPreset::All,
            output_dir: Some(dir.clone()),
            force: false,
            json: true,
        }
    );
    let out = execute_cli(&args, &transport, "1.3.0").expect("execute workflow init");
    let report: WorkflowInitReport = serde_json::from_str(&out).expect("valid init json");
    assert_eq!(report.files.len(), 2);
    assert!(report
        .files
        .iter()
        .all(|f| f.status == WorkflowInitFileStatus::Created));

    // 2. Generated templates MUST pass `workflow audit` with zero findings!
    let audit = audit_workflow_path(&dir).expect("audit generated dir");
    assert!(audit.passed);
    assert_eq!(audit.scanned_files, 2);
    assert!(audit.findings.is_empty());

    // 3. Re-running without --force preserves existing files.
    let out2 = execute_cli(&args, &transport, "1.3.0").unwrap();
    let report2: WorkflowInitReport = serde_json::from_str(&out2).unwrap();
    assert!(report2
        .files
        .iter()
        .all(|f| f.status == WorkflowInitFileStatus::SkippedExisting));

    // 4. `workflow audit <bad.yml> --fix-hint` prints concrete YAML patch hints.
    let bad_file = dir.join("unsafe-oss.yml");
    fs::write(
        &bad_file,
        "name: Unsafe\non:\n  pull_request:\njobs:\n  build:\n    runs-on: [self-hosted, runnermesh-admit]\n",
    )
    .unwrap();
    let audit_args = vec![
        "workflow".to_owned(),
        "audit".to_owned(),
        bad_file.to_string_lossy().into_owned(),
        "--fix-hint".to_owned(),
    ];
    let err =
        execute_cli(&audit_args, &transport, "1.3.0").expect_err("unsafe workflow must fail audit");
    let rendered = err.to_string();
    assert!(rendered.contains("RM-WF-002"));
    assert!(rendered.contains("patch-hint:"));
    assert!(rendered.contains("self-hosted-ok"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn runners_setup_cli_dry_run_apply_and_verified_zip_extraction() {
    let root = temp_dir("setup");
    fs::create_dir_all(&root).unwrap();
    let target = root.join("my-user-runner");
    let zip_path = root.join("actions-runner-synthetic.zip");
    {
        let f = File::create(&zip_path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        zw.start_file("run.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"synthetic-runner-entry").unwrap();
        zw.finish().unwrap();
    }
    let sha: String = Sha256::digest(fs::read(&zip_path).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    let transport = InMemoryTransport::new();

    // Dry-run validates without mutating filesystem.
    let dry_args = vec![
        "runners".to_owned(),
        "setup".to_owned(),
        "--dir".to_owned(),
        target.to_string_lossy().into_owned(),
        "--runner-archive".to_owned(),
        zip_path.to_string_lossy().into_owned(),
        "--expected-sha256".to_owned(),
        sha.clone(),
        "--json".to_owned(),
    ];
    let dry_out = execute_cli(&dry_args, &transport, "1.3.0").unwrap();
    let dry_rep: RunnerSetupReport = serde_json::from_str(&dry_out).unwrap();
    assert_eq!(dry_rep.mode, RunnerSetupMode::DryRun);
    assert_eq!(dry_rep.archive_verified, Some(true));
    assert!(!target.exists());

    // Apply creates `_work`, instructions, launcher, and extracts verified archive.
    let mut apply_args = dry_args.clone();
    apply_args.push("--apply".to_owned());
    let apply_out = execute_cli(&apply_args, &transport, "1.3.0").unwrap();
    let apply_rep: RunnerSetupReport = serde_json::from_str(&apply_out).unwrap();
    assert_eq!(apply_rep.mode, RunnerSetupMode::Applied);
    assert!(target.join("_work").is_dir());
    assert!(target.join("SETUP-INSTRUCTIONS.txt").is_file());
    assert!(target.join("run.txt").is_file());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn local_insights_cli_and_agent_command_return_privacy_safe_summary() {
    let transport = InMemoryTransport::new();

    // Enable supply budget and switch to Work mode so policy history records a protection event.
    {
        let mut core = transport.core.lock().unwrap();
        let _ = core
            .handle_command(AgentCommand::SetSupplyBudget {
                budget: SupplyBudgetConfig {
                    enabled: true,
                    daily_ci_minutes_budget: 120,
                    max_continuous_busy_minutes: 30,
                    cooldown_minutes: 10,
                    reset_utc_offset_minutes: 0,
                },
            })
            .unwrap();
        let _ = core
            .handle_command(AgentCommand::SetMode {
                mode: UserMode::Work,
            })
            .unwrap();
    }

    let args = vec!["insights".to_owned(), "--json".to_owned()];
    let out = execute_cli(&args, &transport, "1.3.0").unwrap();
    let summary: LocalInsightsSummary = serde_json::from_str(&out).unwrap();
    assert_eq!(summary.schema_version, 1);
    assert!(summary.supply_budget_enabled);
    assert_eq!(summary.daily_ci_budget_secs, 7_200);
    assert_eq!(summary.daily_budget_utilization_percent, Some(0));

    let text_args = vec!["insights".to_owned()];
    let text = execute_cli(&text_args, &transport, "1.3.0").unwrap();
    assert!(text.contains("local insights"));
    assert!(text.contains("daily_ci=0m/120m (0%)"));
}
