//! Isolated, non-mutating Agent proof for RM-LRM-SCAN-EVIDENCE-001.
//! Starts from a seeded cache, reads statuses before the first full scan,
//! retries process evidence, then waits for one periodic scan.
#[cfg(not(windows))]
fn main() {
    eprintln!("scan_evidence_isolation_proof requires Windows");
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use runnermesh::{
        agent_runtime::start_inventory_observation_sandbox, AgentCommand, AgentResponse,
        InventorySource, IpcClient, IpcEndpoint, IpcRequest, IpcResponseBody, RunnerInventory,
    };
    use std::{
        fs,
        path::PathBuf,
        thread,
        time::{Duration, Instant},
    };

    let args: Vec<_> = std::env::args().skip(1).collect();
    let [scope, root, output] = args.as_slice() else {
        return Err(
            "usage: scan_evidence_isolation_proof <32 hex> <new absolute root> <output dir>".into(),
        );
    };
    let root = PathBuf::from(root);
    let output = PathBuf::from(output);
    if scope.len() != 32
        || !scope.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !root.is_absolute()
        || !output.is_absolute()
    {
        return Err("invalid scope/root/output".into());
    }
    fs::create_dir_all(&output)?;
    fs::create_dir(&root)?;
    let seed: RunnerInventory = serde_json::from_value(serde_json::json!({
        "schema_version": 1,
        "scanned_at_unix_ms": 1_700_000_000_000u64,
        "service_enumeration": "ok",
        "session_enumeration": "ok",
        "process_observation": "incomplete",
        "cache_write_failed": false,
        "full_scan_statuses": {
            "services": "ok",
            "sessions": "ok",
            "processes": "incomplete"
        },
        "full_scan_process_evidence": {
            "candidates": 3,
            "verified": 1,
            "reason_counts": { "process-state-unverified": 2 }
        },
        "retried_sources": {},
        "retry_results": {},
        "entries": [
            {
                "candidate": {
                    "local_discovery_key": "fixture-verified",
                    "backend_kind": "windows-service",
                    "disposition": "OBSERVED_ONLY",
                    "refusal_reason": null,
                    "enrollment_eligible": false,
                    "same_scope_collision": false
                },
                "locations": {
                    "runner_name": "fixture-verified",
                    "runner_home": "C:\\fixture\\runners\\verified",
                    "work_root": null,
                    "entrypoint": "C:\\fixture\\runners\\verified\\bin\\RunnerService.exe",
                    "service_name": "runnermesh.fixture.service-verified"
                },
                "last_seen_unix_ms": 1_700_000_000_000u64,
                "stale": false
            },
            {
                "candidate": {
                    "local_discovery_key": "fixture-unverified",
                    "backend_kind": "windows-service",
                    "disposition": "OBSERVED_ONLY",
                    "refusal_reason": null,
                    "enrollment_eligible": false,
                    "same_scope_collision": false
                },
                "locations": {
                    "runner_name": "fixture-unverified",
                    "runner_home": "C:\\fixture\\runners\\unverified",
                    "work_root": null,
                    "entrypoint": null,
                    "service_name": "runnermesh.fixture.service-unverified"
                },
                "last_seen_unix_ms": 1_700_000_000_000u64,
                "stale": false
            },
            {
                "candidate": {
                    "local_discovery_key": "fixture-pending",
                    "backend_kind": "user-session",
                    "disposition": "OBSERVED_ONLY",
                    "refusal_reason": null,
                    "enrollment_eligible": false,
                    "same_scope_collision": false
                },
                "locations": {
                    "runner_name": "fixture-pending",
                    "runner_home": "C:\\fixture\\runners\\pending",
                    "work_root": null,
                    "entrypoint": null,
                    "service_name": null
                },
                "last_seen_unix_ms": 1_699_999_900_000u64,
                "stale": false
            }
        ]
    }))?;
    // Cache load marks rows stale and clears enrollment authority.
    fs::write(
        root.join("seed-runner-inventory.json"),
        serde_json::to_vec_pretty(&seed)?,
    )?;

    let endpoint = IpcEndpoint::for_test_scope(format!("scan-evidence-{scope}"));
    let interval = Duration::from_secs(8);
    let mut runtime =
        start_inventory_observation_sandbox(root.clone(), endpoint.clone(), interval)?;
    let client = IpcClient::new(endpoint, Duration::from_secs(10));

    let inventory = |client: &IpcClient| -> Result<RunnerInventory, Box<dyn std::error::Error>> {
        let response = client.call(IpcRequest::new(AgentCommand::GetRunnerInventory {
            directory: false,
        }))?;
        match response.body {
            IpcResponseBody::Success(body) => match *body {
                AgentResponse::RunnerInventory(inventory) => Ok(inventory),
                other => Err(format!("unexpected inventory response: {other:?}").into()),
            },
            IpcResponseBody::Failure(error) => Err(error.reason_code.as_str().into()),
        }
    };

    let baseline = inventory(&client)?;
    assert_eq!(baseline.scanned_at_unix_ms, Some(1_700_000_000_000));
    assert_eq!(
        baseline
            .full_scan_process_evidence
            .as_ref()
            .map(|evidence| (evidence.candidates, evidence.verified)),
        Some((3, 1))
    );
    assert!(baseline.entries.iter().all(|entry| entry.stale));
    assert!(baseline
        .entries
        .iter()
        .all(|entry| !entry.candidate.enrollment_eligible));

    let statuses = client.call(IpcRequest::new(AgentCommand::GetInventoryStatuses {
        directory: false,
    }))?;
    let IpcResponseBody::Success(status_body) = statuses.body else {
        return Err("status call failed".into());
    };
    let AgentResponse::InventoryStatuses(status_rows) = *status_body else {
        return Err("unexpected status payload".into());
    };
    assert_eq!(status_rows.len(), 3);
    assert!(status_rows.iter().all(|row| {
        row.reason.as_deref() != Some("inventory-evidence-stale")
            && (row.lifecycle == runnermesh::DiscoveredLifecycle::Unknown || row.reason.is_none())
    }));

    let retry = client.call(IpcRequest::new(AgentCommand::RetryInventorySource {
        source: InventorySource::Processes,
    }))?;
    let IpcResponseBody::Success(retry_body) = retry.body else {
        return Err("retry failed".into());
    };
    let AgentResponse::RunnerInventory(after_retry) = *retry_body else {
        return Err("unexpected retry payload".into());
    };
    let retry_at = *after_retry
        .retried_sources
        .get(&InventorySource::Processes)
        .ok_or("missing retry timestamp")?;
    let retry_receipt = after_retry
        .retry_results
        .get(&InventorySource::Processes)
        .cloned()
        .ok_or("missing retry receipt")?;
    assert_eq!(after_retry.scanned_at_unix_ms, baseline.scanned_at_unix_ms);
    let retry_evidence = retry_receipt
        .process_evidence
        .as_ref()
        .ok_or("retry missing process evidence")?;
    assert_eq!(retry_evidence.candidates, 3);

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut periodic = None;
    while Instant::now() < deadline {
        let current = inventory(&client)?;
        if current
            .scanned_at_unix_ms
            .is_some_and(|at| at > baseline.scanned_at_unix_ms.unwrap_or(0))
        {
            periodic = Some(current);
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
    let periodic = periodic.ok_or("periodic scan did not refresh")?;
    assert_eq!(
        periodic.retried_sources.get(&InventorySource::Processes),
        Some(&retry_at)
    );
    assert_eq!(
        periodic.retry_results.get(&InventorySource::Processes),
        Some(&retry_receipt)
    );

    let proof = serde_json::json!({
        "result": "PASS",
        "production_mutation": false,
        "cache_startup": {
            "verified": 1,
            "candidates": 3,
            "stale_rows": true,
            "enrollment_eligible": false,
            "status_rows": status_rows.len(),
            "status_reasons": status_rows.iter().map(|row| row.reason.clone()).collect::<Vec<_>>()
        },
        "retry": {
            "at": retry_at,
            "status": format!("{:?}", retry_receipt.status).to_ascii_lowercase(),
            "previous_scan": baseline.scanned_at_unix_ms,
            "evidence": retry_receipt.process_evidence
        },
        "periodic": {
            "at": periodic.scanned_at_unix_ms,
            "retry_preserved_at": periodic.retried_sources.get(&InventorySource::Processes),
            "process_status": format!("{:?}", periodic.process_observation).to_ascii_lowercase()
        }
    });
    fs::write(
        output.join("agent-isolation-acceptance.json"),
        format!("{}\n", serde_json::to_string_pretty(&proof)?),
    )?;
    fs::write(root.join("shutdown"), b"")?;
    runtime.shutdown_with_timeout(Duration::from_secs(6))?;
    Ok(())
}
