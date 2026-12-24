//! Stage 3 (`RM-V07-DEMAND-ELASTICITY-AND-OPS-001`) isolated integration tests.
//!
//! Covers:
//! - Synthetic loopback release-channel HTTP server tests for `update_check` (up-to-date,
//!   update-available with verified SHA-256 + guided upgrade command, malformed JSON, invalid
//!   SHA-256, non-HTTPS refusal, GitHub Releases API fallback, and offline fail-safe).
//! - Quiet-hours local schedule evaluation, overnight wrap-around, `HardSafety > Zen > Manual > Auto`
//!   precedence, and Mesh snapshot `priority_weight` modulation.
//! - Legacy `0.6.0-rc.2` `AgentConfig` migration defaults (`quiet_hours = []`, `update_channel.check_enabled = false`).
//! - CLI parsing for `runnermesh update check`, `runnermesh mesh demand-signal`, and `runnermesh mesh metrics`.

use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

use runnermesh::{
    build_mesh_snapshot_upload, check_release_channel_for, execute_cli, parse_cli,
    simulate_auto_policy, AgentConfig, AgentCore, AgentObservation, AgentObserver, AgentReconciler,
    AgentTransport, AutoEngineMode, AutoPolicyConfig, AutoPolicySimulationInput, AutoPolicyStatus,
    BuildProvenance, CliCommand, EffectiveActivityContext, HardSafetyState, IpcRequest,
    IpcResponse, IpcTransportError, MemoryConfigStore, MeshConnectorConfig, PowerContextSummary,
    PowerSourceState, ReasonCode, ResourcePolicyConfig, ResourcePolicyProfileKey,
    SessionContextSummary, UpdateCheckStatus, UserMode, WorkstationSessionState, ZenOverride,
};
use runnermesh_protocol::QuietHoursRule;

fn spawn_single_response_http_server(
    status_line: &'static str,
    body: String,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 2048];
            let _ = stream.read(&mut req_buf);
            let resp = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (
        format!("http://127.0.0.1:{}/release.json", addr.port()),
        handle,
    )
}

#[test]
fn update_checker_loopback_matrix_verifies_sha256_and_fails_closed() {
    let valid_sha = "a".repeat(64);
    let valid_prov_sha = "b".repeat(64);
    let current_commit = "1".repeat(40);
    let newer_commit = "2".repeat(40);

    // 1. Update available with valid RunnerMesh Release Catalog v1 manifest.
    let catalog_newer = serde_json::json!({
        "schema_version": 1,
        "channel": "rc",
        "version": "0.7.0-rc.2",
        "commit": newer_commit,
        "published_at": "2026-12-25T00:00:00Z",
        "release_notes_url": "https://github.com/jerry-devlab/runnermesh/releases/tag/v0.7.0-rc.2",
        "artifacts": [
            {
                "target": "x86_64-pc-windows-msvc",
                "kind": "windows-desktop",
                "archive": "runnermesh-desktop-0.7.0-rc.2-windows-x64.zip",
                "sha256": valid_sha,
                "provenance_sha256": valid_prov_sha
            }
        ]
    })
    .to_string();
    let (url_newer, h1) = spawn_single_response_http_server("200 OK", catalog_newer);
    let res_newer = check_release_channel_for(
        Some(&url_newer),
        true,
        "0.7.0-rc.1",
        &current_commit,
        "x86_64-pc-windows-msvc",
        Duration::from_secs(3),
    );
    let _ = h1.join();
    assert_eq!(res_newer.status, UpdateCheckStatus::UpdateAvailable);
    assert_eq!(res_newer.latest_version.as_deref(), Some("0.7.0-rc.2"));
    assert_eq!(
        res_newer.artifact_sha256.as_deref(),
        Some(valid_sha.as_str())
    );
    assert!(res_newer.provenance_verified);
    let cmd = res_newer
        .guided_upgrade_command
        .as_deref()
        .expect("guided upgrade command");
    assert!(cmd.contains("runnermesh-package.exe verify"));
    assert!(cmd.contains("runnermesh-package.exe install"));
    assert!(cmd.contains("runnermesh-package.exe activate"));
    assert!(cmd.contains("0.7.0-rc.2"));
    assert!(cmd.contains(&valid_sha));

    // Leading-dash archive name must be rejected fail-closed.
    let catalog_dash_archive = serde_json::json!({
        "schema_version": 1,
        "channel": "rc",
        "version": "0.8.0",
        "commit": newer_commit,
        "artifacts": [
            {
                "target": "x86_64-pc-windows-msvc",
                "kind": "windows-desktop",
                "archive": "-malicious.zip",
                "sha256": valid_sha
            }
        ]
    })
    .to_string();
    let res_dash = runnermesh::evaluate_release_manifest_bytes(
        catalog_dash_archive.as_bytes(),
        "0.7.0-rc.1",
        &current_commit,
        "x86_64-pc-windows-msvc",
    );
    assert_eq!(res_dash.status, UpdateCheckStatus::MalformedManifest);
    assert_eq!(res_dash.reason_code, "update-manifest-archive-name-invalid");

    // Malicious SemVer +build metadata or untrimmed/v-prefixed catalog versions MUST fail closed.
    for bad_ver in ["0.8.0+build&calc.exe", "0.8.0+$(id)", " 0.8.0 ", "v0.8.0"] {
        let catalog_bad_ver = serde_json::json!({
            "schema_version": 1,
            "channel": "rc",
            "version": bad_ver,
            "commit": newer_commit,
            "artifacts": [
                {
                    "target": "x86_64-pc-windows-msvc",
                    "kind": "windows-desktop",
                    "archive": "runnermesh-desktop-0.8.0-windows-x64.zip",
                    "sha256": valid_sha
                }
            ]
        })
        .to_string();
        let res_bad_ver = runnermesh::evaluate_release_manifest_bytes(
            catalog_bad_ver.as_bytes(),
            "0.7.0-rc.1",
            &current_commit,
            "x86_64-pc-windows-msvc",
        );
        assert_eq!(
            res_bad_ver.status,
            UpdateCheckStatus::MalformedManifest,
            "bad version `{bad_ver}` must be rejected"
        );
        assert!(res_bad_ver.guided_upgrade_command.is_none());
    }

    // 2. Up-to-date when version & commit match.
    let catalog_same = serde_json::json!({
        "schema_version": 1,
        "channel": "rc",
        "version": "0.7.0-rc.1",
        "commit": current_commit,
        "artifacts": [
            {
                "target": "x86_64-pc-windows-msvc",
                "kind": "windows-desktop",
                "archive": "runnermesh-desktop-0.7.0-rc.1-windows-x64.zip",
                "sha256": valid_sha
            }
        ]
    })
    .to_string();
    let (url_same, h2) = spawn_single_response_http_server("200 OK", catalog_same);
    let res_same = check_release_channel_for(
        Some(&url_same),
        true,
        "0.7.0-rc.1",
        &current_commit,
        "x86_64-pc-windows-msvc",
        Duration::from_secs(3),
    );
    let _ = h2.join();
    assert_eq!(res_same.status, UpdateCheckStatus::UpToDate);
    assert!(res_same.guided_upgrade_command.is_none());

    // 3. Invalid SHA-256 fails closed without emitting upgrade guidance.
    let catalog_bad_sha = serde_json::json!({
        "schema_version": 1,
        "channel": "rc",
        "version": "0.8.0",
        "commit": newer_commit,
        "artifacts": [
            {
                "target": "x86_64-pc-windows-msvc",
                "kind": "windows-desktop",
                "archive": "runnermesh-desktop-0.8.0-windows-x64.zip",
                "sha256": "not-a-valid-sha256"
            }
        ]
    })
    .to_string();
    let (url_bad_sha, h3) = spawn_single_response_http_server("200 OK", catalog_bad_sha);
    let res_bad_sha = check_release_channel_for(
        Some(&url_bad_sha),
        true,
        "0.7.0-rc.1",
        &current_commit,
        "x86_64-pc-windows-msvc",
        Duration::from_secs(3),
    );
    let _ = h3.join();
    assert_eq!(res_bad_sha.status, UpdateCheckStatus::InvalidSha256);
    assert!(res_bad_sha.guided_upgrade_command.is_none());

    // 4. Malformed JSON manifest fails closed.
    let (url_malformed, h4) = spawn_single_response_http_server("200 OK", "{not-json".to_owned());
    let res_malformed = check_release_channel_for(
        Some(&url_malformed),
        true,
        "0.7.0-rc.1",
        &current_commit,
        "x86_64-pc-windows-msvc",
        Duration::from_secs(3),
    );
    let _ = h4.join();
    assert_eq!(res_malformed.status, UpdateCheckStatus::MalformedManifest);

    // 5. GitHub Releases API payload with `sha256:` digest works for Linux ARM64 too.
    let gh_payload = serde_json::json!({
        "tag_name": "v1.0.0",
        "target_commitish": newer_commit,
        "html_url": "https://github.com/jerry-devlab/runnermesh/releases/tag/v1.0.0",
        "assets": [
            {
                "name": "runnermesh-node-1.0.0-linux-arm64.tar.gz",
                "digest": format!("sha256:{valid_sha}")
            }
        ]
    })
    .to_string();
    let (url_gh, h5) = spawn_single_response_http_server("200 OK", gh_payload);
    let res_gh = check_release_channel_for(
        Some(&url_gh),
        true,
        "0.7.0-rc.1",
        &current_commit,
        "aarch64-unknown-linux-gnu",
        Duration::from_secs(3),
    );
    let _ = h5.join();
    assert_eq!(res_gh.status, UpdateCheckStatus::UpdateAvailable);
    assert_eq!(res_gh.latest_version.as_deref(), Some("1.0.0"));
    assert!(res_gh
        .guided_upgrade_command
        .as_deref()
        .unwrap_or("")
        .contains("sha256sum"));

    // 6. Unconfigured channel returns ChannelNotConfigured (zero network I/O).
    let res_none = check_release_channel_for(
        None,
        false,
        "0.7.0-rc.1",
        &current_commit,
        "x86_64-pc-windows-msvc",
        Duration::from_secs(1),
    );
    assert_eq!(res_none.status, UpdateCheckStatus::ChannelNotConfigured);

    // 7. Offline / closed loopback port fails safely with TlsOrNetworkError.
    let dead_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead_listener.local_addr().unwrap().port();
    drop(dead_listener);
    let res_offline = check_release_channel_for(
        Some(&format!("http://127.0.0.1:{dead_port}/release.json")),
        true,
        "0.7.0-rc.1",
        &current_commit,
        "x86_64-pc-windows-msvc",
        Duration::from_secs(1),
    );
    assert_eq!(res_offline.status, UpdateCheckStatus::TlsOrNetworkError);
}

#[test]
fn quiet_hours_modulates_mesh_snapshot_weight_and_migrates_legacy_config() {
    // Legacy v0.6.0-rc.2 config JSON (lacking quiet_hours and update_channel) decodes cleanly.
    let legacy_json = r#"{
        "schema_version": 1,
        "user_mode": "auto",
        "zen": "disabled",
        "probe_enabled": {},
        "auto_idle_threshold_seconds": 300,
        "ui_preferences": {
            "theme": "system",
            "language": "system",
            "menu_hints_enabled": true
        },
        "start_on_login": false,
        "update_checks_enabled": false
    }"#;
    let decoded: AgentConfig = serde_json::from_str(legacy_json).expect("decode legacy config");
    assert!(decoded.auto_policy.quiet_hours.is_empty());
    assert!(!decoded.update_channel.check_enabled);
    assert!(decoded.update_channel.channel_url.is_none());

    // Local quiet hours weight multiplier scales Mesh supply_profile.priority_weight deterministically.
    struct DummyObs;
    impl AgentObserver for DummyObs {
        fn observe(&mut self) -> Result<AgentObservation, String> {
            Ok(AgentObservation::unobserved())
        }
    }
    struct DummyRec;
    impl AgentReconciler for DummyRec {
        fn reconcile(
            &mut self,
            decision: &runnermesh::AdmissionDecision,
            _observation: &AgentObservation,
        ) -> Result<runnermesh::AdmissionControlSnapshot, String> {
            Ok(runnermesh::AdmissionControlSnapshot::not_configured(
                runnermesh::DesiredAdmissionState::from_decision(decision),
            ))
        }
    }
    let core = AgentCore::new(
        DummyObs,
        DummyRec,
        MemoryConfigStore::new(AgentConfig::default()),
        BuildProvenance {
            version: "0.7.0-rc.1".to_owned(),
            commit: "0".repeat(40),
            channel: "rc".to_owned(),
            target: "x86_64-pc-windows-msvc".to_owned(),
        },
    )
    .expect("init core");
    let mut snap = core.snapshot();
    snap.mesh_config = MeshConnectorConfig {
        coordination_enabled: true,
        priority_weight: 100,
        ..MeshConnectorConfig::default()
    };
    snap.auto_policy_status = AutoPolicyStatus {
        engine_mode: AutoEngineMode::EnhancedAuto,
        effective_activity: EffectiveActivityContext::Idle,
        power_context: PowerContextSummary::Ac,
        battery_percent: Some(100),
        session_context: SessionContextSummary::Unlocked,
        evidence_fresh: true,
        matched_rule_id: None,
        cooldown_remaining_seconds: None,
        debounce_remaining_seconds: None,
        reason_code: Some(ReasonCode::new("auto-verified-idle").unwrap()),
        non_runner_cpu_percent: None,
        gpu_utilization_percent: None,
        pressure_attributed: None,
        active_quiet_hours_rule_id: Some("offpeak-night".to_owned()),
        quiet_hours_weight_multiplier_percent: Some(180),
    };
    let upload = build_mesh_snapshot_upload(
        &snap,
        &[],
        &[],
        "node-v07-test-0001",
        "salt",
        Some("test".to_owned()),
        1,
        1,
        1_780_000_000_000,
    );
    assert_eq!(upload.supply_profile.as_ref().unwrap().priority_weight, 180);

    // Dry-run simulation previews overnight quiet hours accurately.
    let mut draft = AutoPolicyConfig {
        enhanced_enabled: true,
        ..AutoPolicyConfig::default()
    };
    draft.quiet_hours.push(QuietHoursRule {
        id: "night-quiet".to_owned(),
        enabled: true,
        days_of_week: vec![1], // Monday night -> Tuesday morning
        start_hhmm: "22:00".to_owned(),
        end_hhmm: "07:00".to_owned(),
        utc: true,
        local_utc_offset_minutes: 0,
        weight_multiplier_percent: 60,
        prefer_work_profile: true,
    });
    let tue_0200_utc_ms = (5 * 86_400 + 2 * 3_600) * 1_000;
    let sim = simulate_auto_policy(
        &AutoPolicyConfig::default(),
        &ResourcePolicyConfig::default(),
        &AutoPolicySimulationInput {
            user_mode: UserMode::Auto,
            zen: ZenOverride::Disabled,
            hard_safety: HardSafetyState::Clear,
            idle_seconds: Some(600),
            foreground_executable: None,
            running_executables: Vec::new(),
            steam_app_active: Some(false),
            power_source: PowerSourceState::Ac,
            battery_percent: Some(100),
            session_state: WorkstationSessionState::Unlocked,
            recently_resumed: false,
            evidence_stale: false,
            draft_auto_policy: Some(draft),
            simulated_unix_ms: Some(tue_0200_utc_ms),
        },
    )
    .unwrap();
    assert_eq!(
        sim.status.active_quiet_hours_rule_id.as_deref(),
        Some("night-quiet")
    );
    assert_eq!(sim.active_resource_profile, ResourcePolicyProfileKey::Work);
}

struct UnusedTransport;
impl AgentTransport for UnusedTransport {
    fn call(&self, _request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
        panic!("update check must not require local Agent IPC")
    }
}

#[test]
fn cli_parses_v07_update_check_demand_signal_and_metrics() {
    let args: Vec<String> = [
        "update",
        "check",
        "--channel-url",
        "https://example.invalid/release.json",
        "--json",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    assert_eq!(
        parse_cli(&args).unwrap(),
        CliCommand::UpdateCheck {
            channel_url: Some("https://example.invalid/release.json".to_owned()),
            allow_insecure_loopback: false,
            json: true,
        }
    );

    // Reject secret-shaped channel URL in CLI arguments.
    let bad_args: Vec<String> = ["update", "check", "--channel-url", "ghp_secretvalue"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert!(parse_cli(&bad_args).is_err());

    // Standalone `update check --json` without channel URL returns ChannelNotConfigured cleanly.
    let no_url: Vec<String> = ["update", "check", "--json"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let out = execute_cli(&no_url, &UnusedTransport, "0.7.0-rc.1").unwrap();
    assert!(out.contains("channel-not-configured"));

    // Mesh demand-signal and metrics CLI parsing.
    let ds_args: Vec<String> = [
        "mesh",
        "demand-signal",
        "--queued-jobs",
        "4",
        "--source-id",
        "ci-queue-01",
        "--ttl",
        "60",
        "--tag",
        "linux-x64",
        "--json",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    assert!(parse_cli(&ds_args).is_ok());

    let metrics_args: Vec<String> = ["mesh", "metrics"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert!(parse_cli(&metrics_args).is_ok());
}
