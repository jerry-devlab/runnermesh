//! Stage 2 (`v1.2.0`) Integration Tests:
//! - Clean User-Session Runner Guided Onboarding & Preflight (`src/runner_onboarding.rs`, `AgentCore`, CLI).
//! - macOS Apple Silicon (`macos-workstation`) profile, read-only `vm_stat` / `pmset` / `ioreg` / `ps` parsers.
//! - Shipped macOS LaunchAgent / WinGet / Scoop packaging templates & verified SHA-256 consistency.

use std::path::{Path, PathBuf};

use runnermesh::{
    build_runner_onboarding_report, execute_cli,
    linux_runner_observer::{
        classify_linux_runner_processes, hash_macos_lstart, parse_macos_ps_output,
    },
    parse_cli, parse_macos_hid_idle_ns, parse_macos_pmset_batt, parse_macos_vm_stat_available_mib,
    render_runner_onboarding_text, AdmissionControlSnapshot, AdmissionDecision, AgentCommand,
    AgentConfig, AgentCore, AgentObservation, AgentObserver, AgentReconciler, AgentResponse,
    AgentTransport, BuildProvenance, CliCommand, DesiredAdmissionState, HardSafetyState,
    IpcRequest, IpcResponse, IpcTransportError, MemoryConfigStore, NodeProfile,
    ObservationValidity, OnboardingReadiness, PowerSourceState, RunnerPhase, SystemPreferences,
    ENV_MACOS_WORKSTATION,
};

struct StaticObserver;

impl AgentObserver for StaticObserver {
    fn observe(&mut self) -> Result<AgentObservation, String> {
        let mut obs = AgentObservation::unobserved();
        obs.hard_safety = HardSafetyState::Clear;
        obs.runner_phase = RunnerPhase::Listening;
        obs.system_preferences = SystemPreferences::default();
        Ok(obs)
    }
}

struct NoopReconciler;

impl AgentReconciler for NoopReconciler {
    fn reconcile(
        &mut self,
        decision: &AdmissionDecision,
        observation: &AgentObservation,
    ) -> Result<AdmissionControlSnapshot, String> {
        Ok(observation
            .admission_control
            .clone()
            .with_desired(DesiredAdmissionState::from_decision(decision)))
    }
}

struct InMemoryTransport(
    std::cell::RefCell<AgentCore<StaticObserver, NoopReconciler, MemoryConfigStore>>,
);

impl AgentTransport for InMemoryTransport {
    fn call(&self, request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
        let mut core = self.0.borrow_mut();
        let body = match core.handle_command(request.command) {
            Ok(resp) => runnermesh::IpcResponseBody::Success(Box::new(resp)),
            Err(_) => return Err(IpcTransportError::Timeout),
        };
        Ok(IpcResponse {
            protocol_version: request.protocol_version,
            request_id: request.request_id,
            body,
        })
    }
}

fn new_core() -> AgentCore<StaticObserver, NoopReconciler, MemoryConfigStore> {
    let mut core = AgentCore::new(
        StaticObserver,
        NoopReconciler,
        MemoryConfigStore::new(AgentConfig::default()),
        BuildProvenance {
            version: "1.2.0".to_owned(),
            commit: "0000000000000000000000000000000000000000".to_owned(),
            channel: "ci".to_owned(),
            target: "aarch64-apple-darwin".to_owned(),
        },
    )
    .expect("create AgentCore");
    core.observe_decide_reconcile().expect("initial reconcile");
    core
}

#[test]
fn runner_onboarding_agent_ipc_and_cli_roundtrip() {
    let core = new_core();
    let transport = InMemoryTransport(std::cell::RefCell::new(core));

    let json_args = [
        "runners".to_owned(),
        "onboarding".to_owned(),
        "--json".to_owned(),
    ];
    let cmd = parse_cli(&json_args).expect("parse runners onboarding --json");
    assert_eq!(cmd, CliCommand::RunnersOnboarding { json: true });

    let json_out =
        execute_cli(&json_args, &transport, "1.2.0").expect("execute runners onboarding");
    let report: runnermesh::RunnerOnboardingReport =
        serde_json::from_str(&json_out).expect("deserialize RunnerOnboardingReport");
    assert_eq!(report.schema_version, 1);
    assert_eq!(
        report.readiness,
        OnboardingReadiness::NeedsUserSessionRunner
    );
    assert!(report.steps.len() >= 3);
    assert!(!json_out.contains("ghp_"));
    assert!(!json_out.contains("github_pat_"));

    let text_args = ["runners".to_owned(), "onboarding".to_owned()];
    let text_out =
        execute_cli(&text_args, &transport, "1.2.0").expect("execute runners onboarding text");
    assert!(text_out.contains("NEEDS_USER_SESSION_RUNNER"));
    assert!(text_out.contains("runnermesh-github-admission"));

    // Verify direct AgentCommand::GetRunnerOnboarding response variant.
    let resp = transport
        .0
        .borrow_mut()
        .handle_command(AgentCommand::GetRunnerOnboarding)
        .expect("direct onboarding command");
    assert!(matches!(resp, AgentResponse::RunnerOnboarding(_)));
}

#[test]
fn macos_profile_vm_stat_pmset_hid_and_ps_parsers_are_deterministic_and_safe() {
    assert_eq!(
        NodeProfile::parse_cli("macos-workstation"),
        Some(NodeProfile::MacosWorkstation)
    );
    assert_eq!(
        NodeProfile::MacosWorkstation.as_env_str(),
        Some(ENV_MACOS_WORKSTATION)
    );

    // Apple Silicon 16 KiB pages vm_stat sample:
    // (65536 + 131072 + 0 + 65536) = 262144 pages * 16384 B = 4096 MiB.
    let vm_sample = "\
Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                               65536.
Pages active:                            200000.
Pages inactive:                          131072.
Pages speculative:                            0.
Pages throttled:                              0.
Pages wired down:                        100000.
Pages purgeable:                          65536.
";
    assert_eq!(parse_macos_vm_stat_available_mib(vm_sample), Some(4096));
    assert_eq!(parse_macos_vm_stat_available_mib("corrupted output"), None);

    // pmset -g batt on MacBook AC & Battery & headless Mac mini.
    let ac = parse_macos_pmset_batt(
        "Now drawing from 'AC Power'\n -InternalBattery-0 (id=12345)\t92%; charging; 0:25 remaining\n",
        1000,
    );
    assert_eq!(ac.validity, ObservationValidity::Valid);
    assert_eq!(ac.source, PowerSourceState::Ac);
    assert_eq!(ac.battery_percent, Some(92));

    let batt = parse_macos_pmset_batt(
        "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=12345)\t54%; discharging; 4:10 remaining\n",
        2000,
    );
    assert_eq!(batt.validity, ObservationValidity::Valid);
    assert_eq!(batt.source, PowerSourceState::Battery);
    assert_eq!(batt.battery_percent, Some(54));

    let headless = parse_macos_pmset_batt("", 3000);
    assert_eq!(headless.validity, ObservationValidity::Unavailable);
    assert_eq!(headless.source, PowerSourceState::Unavailable);

    // ioreg HIDIdleTime parser.
    let ioreg = "    | |   \"HIDIdleTime\" = 45000000000\n";
    assert_eq!(parse_macos_hid_idle_ns(ioreg), Some(45_000_000_000));
    assert_eq!(parse_macos_hid_idle_ns("no idle time"), None);

    // macOS ps parser + Runner classification (same UID vs cross-UID + prefix collision).
    let ps_out = "\
  100     1   501  24576 Sat Dec 27 02:15:00 2026 /opt/runner-a/bin/Runner.Listener run
  200   100   501  81920 Sat Dec 27 02:16:01 2026 /opt/runner-a/bin/Runner.Worker spawnclient 10 11
  201   200   501  40960 Sat Dec 27 02:16:05 2026 /usr/bin/clang -O2 main.c
  300     1   501  12288 Sat Dec 27 02:10:00 2026 /opt/runner-a2/bin/Runner.Worker spawnclient 1 2
";
    let entries = parse_macos_ps_output(ps_out);
    assert_eq!(entries.len(), 4);
    assert_eq!(
        entries[1].start_ticks,
        hash_macos_lstart("Sat Dec 27 02:16:01 2026")
    );
    assert_eq!(entries[1].vm_rss_bytes, Some(81920 * 1024));

    let home = Path::new("/opt/runner-a");
    let obs = classify_linux_runner_processes(home, 501, true, &entries);
    assert_eq!(obs.listener_pid, Some(100));
    assert_eq!(obs.worker_pid, Some(200));
    assert_eq!(obs.descendant_pids.len(), 1);
    assert_eq!(obs.descendant_pids[0].0, 201);
    assert!(obs.ownership_verified);
    assert!(!obs.cross_uid_external);

    // Cross-UID must degrade to OBSERVE_ONLY and never collect descendants.
    let cross = classify_linux_runner_processes(home, 502, true, &entries);
    assert!(cross.cross_uid_external);
    assert!(!cross.ownership_verified);
    assert!(cross.descendant_pids.is_empty());

    // macOS onboarding steps validate cleanly.
    let core = new_core();
    let report = build_runner_onboarding_report(&core.snapshot(), &[], "macos");
    let rendered = render_runner_onboarding_text(&report);
    assert!(rendered.contains("macos-workstation"));
}

#[test]
fn shipped_macos_winget_and_scoop_packaging_manifests_are_valid_and_hash_consistent() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    // 1. macOS node packaging templates.
    let plist =
        std::fs::read_to_string(root.join("packaging/macos-node/com.runnermesh.agent.plist"))
            .expect("read macOS plist");
    assert!(plist.contains("com.runnermesh.agent"));
    assert!(plist.contains("macos-workstation"));

    let mac_cfg_raw =
        std::fs::read_to_string(root.join("packaging/macos-node/config.example.json"))
            .expect("read macOS config.example.json");
    let mac_cfg: runnermesh::AgentConfig =
        serde_json::from_str(&mac_cfg_raw).expect("macOS config.example.json must parse cleanly");
    assert_eq!(mac_cfg.node_profile, NodeProfile::MacosWorkstation);
    assert!(!mac_cfg.mesh.enabled);

    // 2. Verify WinGet & Scoop hashes exactly match packaging/channel/stable.json (v1.0.0).
    let stable_raw = std::fs::read_to_string(root.join("packaging/channel/stable.json"))
        .expect("read stable.json");
    let stable: serde_json::Value = serde_json::from_str(&stable_raw).expect("parse stable.json");
    let expected_win_sha = stable["artifacts"][0]["sha256"]
        .as_str()
        .expect("windows sha256 in stable.json");

    let scoop_raw =
        std::fs::read_to_string(root.join("packaging/scoop/runnermesh.json")).expect("read scoop");
    let scoop: serde_json::Value = serde_json::from_str(&scoop_raw).expect("parse scoop JSON");
    assert_eq!(scoop["version"], "1.0.0");
    assert_eq!(
        scoop["architecture"]["64bit"]["hash"].as_str(),
        Some(expected_win_sha)
    );

    let winget_inst = std::fs::read_to_string(
        root.join("packaging/winget/JerryDevLab.RunnerMesh.installer.yaml"),
    )
    .expect("read winget installer yaml");
    assert!(winget_inst.contains(&expected_win_sha.to_ascii_uppercase()));
    assert!(winget_inst.contains("ManifestVersion: 1.6.0"));
}
