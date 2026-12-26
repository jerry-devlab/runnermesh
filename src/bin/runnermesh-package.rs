//! Immutable package verification and narrowly bounded user-install operator helper.

use std::{
    env,
    ffi::{OsStr, OsString},
    fs::OpenOptions,
    io::{self, IsTerminal, Read},
    path::{Path, PathBuf},
    process,
    time::Duration,
};

use runnermesh::{
    AgentCommand, AgentResponse, AgentSnapshot, AgentTransport, AutostartBackend,
    DiscoveredLifecycle, HealthObservation, Installation, InstalledRuntimeBinding, IpcClient,
    IpcEndpoint, IpcRequest, IpcResponseBody, LocalAgentTransport, OwnerAuthorizationScope,
    PackageInput, PackageProvenance, PackageVerifier, RunnerCommandReport, RunnerPhase,
    RunnerPresentationStatus, SafePointObservation, TrustedOwnerAuthorizationRequest,
    UpdateCoordinator, UpdateError, UpdateOutcome, VersionManifest, IPC_PROTOCOL_VERSION,
    WINDOWS_X64_TARGET,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[cfg(windows)]
use runnermesh::{
    is_exact_process_image_running, IpcErrorCode, ProcessImagePresence, WindowsUserStartupBackend,
    IPC_LEGACY_READ_ONLY_PROTOCOL_VERSION,
};

fn main() {
    let arguments = env::args_os().skip(1).collect::<Vec<_>>();
    match run(&arguments) {
        Ok(value) => println!("{value}"),
        Err(error) => {
            eprintln!("runnermesh-package: {error}");
            process::exit(2);
        }
    }
}

fn run(arguments: &[OsString]) -> Result<Value, String> {
    match arguments {
        [command] if command == "identity" => Ok(json!({
            "result": "identity",
            "provenance": operator_provenance(),
        })),
        [command, archive] if command == "verify" => {
            PackageVerifier::verify_with_hash(&PathBuf::from(archive))
                .map(|(manifest, archive_sha256)| {
                    json!({
                        "result": "verified",
                        "archive_sha256": archive_sha256,
                        "provenance": manifest.provenance,
                    })
                })
                .map_err(|error| error.to_string())
        }
        [command, archive, destination] if command == "extract" => {
            let destination = PathBuf::from(destination);
            PackageVerifier::extract_runtime(&PathBuf::from(archive), &destination)
                .map(|manifest| {
                    json!({
                        "result": "extracted",
                        "provenance": manifest.provenance,
                    })
                })
                .map_err(|error| error.to_string())
        }
        [command, archive, expected_hash, staging, install_root] if command == "install" => {
            install_accepted_archive(archive, expected_hash, staging, install_root)
        }
        [command, install_root, version] if command == "activate" => {
            activate_installed_version(install_root, version, false)
        }
        [command, install_root, version, flag]
            if command == "activate" && flag == "--allow-observe-only-external-services" =>
        {
            activate_installed_version(install_root, version, true)
        }
        [command, install_root] if command == "reconcile" => reconcile_installation(install_root),
        [command, install_root] if command == "verify-desktop" => {
            verify_desktop_installation(install_root)
        }
        [command, action, install_root] if command == "desktop-tray" => {
            configure_desktop_tray(action, install_root)
        }
        [command, install_root, binding_file, expected_hash] if command == "bind" => {
            bind_runtime(install_root, binding_file, expected_hash)
        }
        [command, action, install_root] if command == "autostart" => {
            configure_autostart(action, install_root)
        }
        [command] if command == "owner-issue" => issue_owner_voucher(),
        [command, archive, accepted_sha, install_root] if command == "owner-submit" => {
            let provenance = accepted_operator_provenance()?;
            let archive = PathBuf::from(archive);
            let root = PathBuf::from(install_root);
            if !archive.is_absolute() || !root.is_absolute() {
                return Err("owner-submit requires absolute paths".to_owned());
            }
            let (manifest, actual_sha) =
                PackageVerifier::verify_with_hash(&archive).map_err(|error| error.to_string())?;
            if accepted_sha.to_str() != Some(&actual_sha) || manifest.provenance != provenance {
                return Err("accepted archive digest or provenance mismatch".to_owned());
            }
            let image_sha256 = manifest
                .files
                .get("runnermesh-agent.exe")
                .ok_or_else(|| "accepted archive has no Agent image".to_owned())?;
            let image = Installation::new(root)
                .owner_submission_agent()
                .map_err(|error| error.to_string())?;
            let client = IpcClient::new(
                IpcEndpoint::for_current_user().map_err(|error| error.to_string())?,
                Duration::from_secs(10),
            );
            submit_owner_voucher(
                &client,
                &image,
                image_sha256,
                &provenance,
                read_private_input()?,
            )
        }
        [command] if command == "stop-after-drain" => request_stop_after_drain(),
        [command, install_root] if command == "stop-after-drain" => {
            request_stop_after_drain_for_installation(install_root, false)
        }
        [command, install_root, flag]
            if command == "stop-after-drain"
                && flag == "--allow-observe-only-external-services" =>
        {
            request_stop_after_drain_for_installation(install_root, true)
        }
        [command, install_root] if command == "uninstall" => uninstall(install_root),
        [command, output, version, commit, channel, cli, agent, manifest]
            if command == "create" =>
        {
            create_package(output, version, commit, channel, cli, agent, manifest, None)
        }
        [command, output, version, commit, channel, cli, agent, manifest, desktop]
            if command == "create" =>
        {
            create_package(
                output,
                version,
                commit,
                channel,
                cli,
                agent,
                manifest,
                Some(desktop),
            )
        }
        _ => Err(usage().to_owned()),
    }
}

fn install_accepted_archive(
    archive: &OsStr,
    expected_hash: &OsStr,
    staging: &OsStr,
    install_root: &OsStr,
) -> Result<Value, String> {
    let expected_hash = exact_sha256(expected_hash)?;
    let provenance = accepted_operator_provenance()?;
    let staging = PathBuf::from(staging);
    let manifest = PackageVerifier::extract_runtime_expected(
        &PathBuf::from(archive),
        &staging,
        &provenance,
        &expected_hash,
    )
    .map_err(|error| error.to_string())?;
    let installation = Installation::new(PathBuf::from(install_root));
    let accepted_members = VersionManifest {
        files: manifest.files.clone(),
    };
    let receipt = installation
        .install_with_manifest(&manifest.provenance.version, &staging, &accepted_members)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "result": "installed",
        "archive_sha256": expected_hash,
        "provenance": manifest.provenance,
        "version": receipt.version,
        "idempotent": receipt.idempotent,
        "activated": receipt.activated,
    }))
}

fn bind_runtime(
    install_root: &OsStr,
    binding_file: &OsStr,
    expected_hash: &OsStr,
) -> Result<Value, String> {
    let expected_hash = exact_sha256(expected_hash)?;
    let binding_path = PathBuf::from(binding_file);
    let bytes = read_bounded_ordinary_file(&binding_path, 128 * 1024, "runtime binding")?;
    let actual_hash = sha256_bytes(&bytes);
    if actual_hash != expected_hash {
        return Err("runtime binding SHA-256 differs from the authorized input".to_owned());
    }
    let binding = serde_json::from_slice::<InstalledRuntimeBinding>(&bytes)
        .map_err(|_| "runtime binding is malformed".to_owned())?;
    let _ = accepted_operator_provenance()?;
    let changed = Installation::new(PathBuf::from(install_root))
        .configure_runtime_binding(&binding)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "result": "bound",
        "binding_sha256": actual_hash,
        "changed": changed,
    }))
}

#[cfg(windows)]
fn activate_installed_version(
    install_root: &OsStr,
    version: &OsStr,
    allow_observe_only_external_services: bool,
) -> Result<Value, String> {
    let _ = accepted_operator_provenance()?;
    let root = PathBuf::from(install_root);
    if !root.is_absolute() {
        return Err("activate requires an absolute install root".to_owned());
    }
    let target_version = token(version, "version")?;
    let installation = Installation::new(root);
    let backend =
        WindowsUserStartupBackend::for_current_user().map_err(|error| error.to_string())?;
    activate_with_observer_and_backend(
        &installation,
        &target_version,
        &backend,
        |inst| {
            observe_live_agent_safe_point_with_policy(inst, allow_observe_only_external_services)
        },
        |inst, ver| verify_activation_postcondition(inst, ver, true),
    )
}

#[cfg(not(windows))]
fn activate_installed_version(
    _install_root: &OsStr,
    _version: &OsStr,
    _allow_observe_only_external_services: bool,
) -> Result<Value, String> {
    Err("current-user activation is supported only on Windows".to_owned())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn verify_activation_postcondition(
    installation: &Installation,
    target_version: &str,
    run_cli_probe: bool,
) -> HealthObservation {
    let state = match installation.state() {
        Ok(state) => state,
        Err(error) => return HealthObservation::Unhealthy(error.to_string()),
    };
    if state.active_version.as_deref() != Some(target_version) {
        return HealthObservation::Unhealthy(format!(
            "active version mismatch after switch: expected {target_version}"
        ));
    }
    let Some(manifest) = state.versions.get(target_version) else {
        return HealthObservation::Unhealthy(format!(
            "missing ledger manifest for {target_version}"
        ));
    };
    let Some(expected_agent_sha) = manifest.files.get("runnermesh-agent.exe") else {
        return HealthObservation::Unhealthy("target slot missing runnermesh-agent.exe".to_owned());
    };
    match sha256_file_bytes(&installation.stable_agent_entry()) {
        Ok(actual) if &actual == expected_agent_sha => {}
        Ok(_) => {
            return HealthObservation::Unhealthy(
                "stable bin/runnermesh-agent.exe SHA-256 differs from target slot".to_owned(),
            );
        }
        Err(error) => return HealthObservation::Unhealthy(error),
    }
    match manifest.files.get("runnermesh-desktop.exe") {
        Some(expected_desktop_sha) => {
            match sha256_file_bytes(&installation.stable_desktop_entry()) {
                Ok(actual) if &actual == expected_desktop_sha => {}
                Ok(_) => {
                    return HealthObservation::Unhealthy(
                        "stable bin/runnermesh-desktop.exe SHA-256 differs from target slot"
                            .to_owned(),
                    );
                }
                Err(error) => return HealthObservation::Unhealthy(error),
            }
        }
        None => {
            if installation.stable_desktop_entry().exists() {
                return HealthObservation::Unhealthy(
                    "unexpected bin/runnermesh-desktop.exe remained after legacy switch".to_owned(),
                );
            }
        }
    }
    if run_cli_probe {
        let cli_path = installation
            .versions_dir()
            .join(target_version)
            .join("runnermesh.exe");
        match process::Command::new(&cli_path).arg("version").output() {
            Ok(output) if output.status.success() => {
                let text = String::from_utf8_lossy(&output.stdout);
                if !text.contains("runnermesh") {
                    return HealthObservation::Unhealthy(format!(
                        "installed CLI version probe returned unexpected output: {}",
                        text.trim()
                    ));
                }
            }
            Ok(output) => {
                return HealthObservation::Unhealthy(format!(
                    "installed CLI version probe exited with {}",
                    output.status
                ));
            }
            Err(error) => {
                return HealthObservation::Unhealthy(format!(
                    "installed CLI version probe failed to execute: {error}"
                ));
            }
        }
    }
    HealthObservation::Healthy
}

#[cfg_attr(not(windows), allow(dead_code))]
fn sha256_file_bytes(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn activate_with_observer_and_backend(
    installation: &Installation,
    target_version: &str,
    backend: &impl AutostartBackend,
    observe_safe_point: impl FnOnce(&Installation) -> Result<SafePointObservation, String>,
    verify_health: impl FnOnce(&Installation, &str) -> HealthObservation,
) -> Result<Value, String> {
    let coordinator = UpdateCoordinator::new(installation.clone());
    // Strictly read-only inspection first: NEVER mutate pending transactions
    // before the live-Agent safe-point guard has run.
    let pending_install_tx = installation
        .has_pending_transaction()
        .map_err(|error| error.to_string())?;
    let pending_update_tx = coordinator
        .transaction()
        .map_err(|error| error.to_string())?
        .is_some_and(|tx| {
            !matches!(
                tx.phase,
                runnermesh::UpdatePhase::Committed
                    | runnermesh::UpdatePhase::RolledBack
                    | runnermesh::UpdatePhase::RecoveredRollback
            )
        });
    if !pending_install_tx && !pending_update_tx {
        let state = installation.state().map_err(|error| error.to_string())?;
        if !state.versions.contains_key(target_version) {
            return Err(format!("unknown installed version {target_version}"));
        }
        if state.active_version.as_deref() == Some(target_version) {
            let desktop_installed = installation
                .active_desktop_path()
                .map_err(|error| error.to_string())?
                .is_some();
            let autostart_converged = installation
                .converge_owned_desktop_autostart(backend)
                .map_err(|error| error.to_string())?;
            return Ok(json!({
                "result": "already-active",
                "active_version": target_version,
                "changed": false,
                "desktop_installed": desktop_installed,
                "autostart_converged": autostart_converged,
            }));
        }
    }

    // Observe and enforce live-Agent safe-point guard BEFORE any recovery or
    // bin/ mutation can occur.
    let safe_point = observe_safe_point(installation)?;
    if pending_install_tx {
        if safe_point != SafePointObservation::Idle {
            return Err(format!(
                "refusing pending installation recovery while Agent safe point is {safe_point:?}"
            ));
        }
        let _ = installation
            .reconcile_pending_transaction()
            .map_err(|error| error.to_string())?;
    }

    let receipt = coordinator
        .activate_installed_slot_with_health_check(target_version, safe_point, verify_health)
        .map_err(|error| error.to_string())?;
    let desktop_installed = installation
        .active_desktop_path()
        .map_err(|error| error.to_string())?
        .is_some();
    let autostart_converged = if matches!(
        receipt.outcome,
        UpdateOutcome::Committed | UpdateOutcome::RolledBack | UpdateOutcome::RecoveredRollback
    ) {
        installation
            .converge_owned_desktop_autostart(backend)
            .map_err(|error| error.to_string())?
    } else {
        false
    };
    let result_label = match receipt.outcome {
        UpdateOutcome::Committed => "activated",
        UpdateOutcome::DeferredForActiveJob => "deferred-for-active-job",
        UpdateOutcome::RolledBack => "rolled-back",
        UpdateOutcome::RecoveredStaged => "recovered-staged",
        UpdateOutcome::RecoveredRollback => "recovered-rollback",
    };
    Ok(json!({
        "result": result_label,
        "transaction_id": receipt.transaction_id,
        "active_version": receipt.active_version,
        "changed": receipt.outcome == UpdateOutcome::Committed,
        "desktop_installed": desktop_installed,
        "autostart_converged": autostart_converged,
        "poststate_reconciled": receipt.poststate_reconciled,
    }))
}

#[cfg(windows)]
fn reconcile_installation(install_root: &OsStr) -> Result<Value, String> {
    let _ = accepted_operator_provenance()?;
    let root = PathBuf::from(install_root);
    if !root.is_absolute() {
        return Err("reconcile requires an absolute install root".to_owned());
    }
    let installation = Installation::new(root);
    let backend =
        WindowsUserStartupBackend::for_current_user().map_err(|error| error.to_string())?;
    reconcile_with_observer_and_backend(&installation, &backend, observe_live_agent_safe_point)
}

#[cfg(not(windows))]
fn reconcile_installation(_install_root: &OsStr) -> Result<Value, String> {
    Err("current-user reconcile is supported only on Windows".to_owned())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn reconcile_with_observer_and_backend(
    installation: &Installation,
    backend: &impl AutostartBackend,
    observe_safe_point: impl FnOnce(&Installation) -> Result<SafePointObservation, String>,
) -> Result<Value, String> {
    let coordinator = UpdateCoordinator::new(installation.clone());
    let pending_install = installation
        .has_pending_transaction()
        .map_err(|error| error.to_string())?;
    let pending_update = coordinator
        .transaction()
        .map_err(|error| error.to_string())?;
    if !pending_install && pending_update.is_none() {
        let state = installation.state().map_err(|error| error.to_string())?;
        let autostart_converged = installation
            .converge_owned_desktop_autostart(backend)
            .map_err(|error| error.to_string())?;
        return Ok(json!({
            "result": "no-pending-transaction",
            "active_version": state.active_version,
            "autostart_converged": autostart_converged,
        }));
    }
    let safe_point = observe_safe_point(installation)?;
    if safe_point != SafePointObservation::Idle {
        return Err(format!(
            "refusing reconcile while Agent safe point is {safe_point:?}"
        ));
    }
    if pending_install {
        let _ = installation
            .reconcile_pending_transaction()
            .map_err(|error| error.to_string())?;
    }
    match coordinator.reconcile() {
        Ok(receipt) => {
            let autostart_converged = installation
                .converge_owned_desktop_autostart(backend)
                .map_err(|error| error.to_string())?;
            Ok(json!({
                "result": "reconciled",
                "transaction_id": receipt.transaction_id,
                "outcome": receipt.outcome,
                "active_version": receipt.active_version,
                "autostart_converged": autostart_converged,
            }))
        }
        Err(UpdateError::NoTransaction) => {
            let state = installation.state().map_err(|error| error.to_string())?;
            let autostart_converged = installation
                .converge_owned_desktop_autostart(backend)
                .map_err(|error| error.to_string())?;
            Ok(json!({
                "result": "reconciled-installation-transaction",
                "active_version": state.active_version,
                "autostart_converged": autostart_converged,
            }))
        }
        Err(error) => Err(error.to_string()),
    }
}

fn verify_desktop_installation(install_root: &OsStr) -> Result<Value, String> {
    let root = PathBuf::from(install_root);
    if !root.is_absolute() {
        return Err("verify-desktop requires an absolute install root".to_owned());
    }
    let installation = Installation::new(root);
    let state = installation.state().map_err(|error| error.to_string())?;
    let stable_desktop = installation
        .verify_stable_desktop()
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "result": "verified-desktop",
        "active_version": state.active_version,
        "desktop_path": stable_desktop,
    }))
}

#[cfg(windows)]
fn configure_desktop_tray(action: &OsStr, install_root: &OsStr) -> Result<Value, String> {
    let _ = accepted_operator_provenance()?;
    let root = PathBuf::from(install_root);
    if !root.is_absolute() {
        return Err("desktop-tray requires an absolute install root".to_owned());
    }
    let installation = Installation::new(root);
    let backend =
        WindowsUserStartupBackend::for_current_user().map_err(|error| error.to_string())?;
    configure_desktop_tray_with_backend(action, &installation, &backend)
}

#[cfg(not(windows))]
fn configure_desktop_tray(_action: &OsStr, _install_root: &OsStr) -> Result<Value, String> {
    Err("desktop-tray management is supported only on Windows".to_owned())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn configure_desktop_tray_with_backend(
    action: &OsStr,
    installation: &Installation,
    backend: &impl AutostartBackend,
) -> Result<Value, String> {
    let (enabled, changed) = if action == "enable" {
        (
            true,
            installation
                .enable_desktop_tray()
                .map_err(|error| error.to_string())?,
        )
    } else if action == "disable" {
        (
            false,
            installation
                .disable_desktop_tray()
                .map_err(|error| error.to_string())?,
        )
    } else {
        return Err(usage().to_owned());
    };
    let autostart_converged = installation
        .converge_owned_desktop_autostart(backend)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "result": "desktop-tray",
        "enabled": enabled,
        "changed": changed,
        "autostart_converged": autostart_converged,
        "marker": installation.desktop_tray_marker_path(),
    }))
}

#[cfg(test)]
fn classify_agent_safe_point(
    snapshot: &AgentSnapshot,
    runners: Option<&RunnerCommandReport>,
) -> SafePointObservation {
    classify_agent_safe_point_with_policy(snapshot, runners, false).0
}

#[cfg_attr(not(windows), allow(dead_code))]
fn classify_agent_safe_point_with_policy(
    snapshot: &AgentSnapshot,
    runners: Option<&RunnerCommandReport>,
    allow_observe_only_external_services: bool,
) -> (SafePointObservation, bool) {
    // Prefer honest aggregate admission_control when managed multi-runner (or
    // legacy) control is configured. Defer on busy/draining; fail closed on
    // unknown/refused; proceed only when genuinely idle / drained / not configured
    // (or when explicitly opted-in, admission lifecycle is strictly Unknown, and
    // EVERY active runner record is positively verified as a disabled external
    // `windows-service` with zero active Workers).
    use runnermesh::AdmissionLifecycleState::{
        Busy, DrainPending, Drained, Listening, NotConfigured, Refused, Unknown, WithdrawRequested,
        WithdrawalBlocked, Withdrawing,
    };
    use runnermesh::AgentHealth;
    if snapshot.health != AgentHealth::Healthy {
        return (SafePointObservation::Unknown, false);
    }
    if snapshot.admission_control.active_bound_worker {
        return (SafePointObservation::ActiveBoundWork, false);
    }
    if matches!(
        snapshot.runner_phase,
        RunnerPhase::Busy | RunnerPhase::DrainPending | RunnerPhase::Stopping
    ) {
        return (SafePointObservation::ActiveBoundWork, false);
    }
    match snapshot.admission_control.lifecycle {
        Busy | DrainPending | WithdrawRequested | Withdrawing => {
            return (SafePointObservation::ActiveBoundWork, false);
        }
        Refused | WithdrawalBlocked => {
            return (SafePointObservation::Unknown, false);
        }
        Unknown | Drained | Listening | NotConfigured => {}
        _ => {}
    }

    let mut only_disabled_idle_external_services = false;
    if let Some(report) = runners {
        let mut all_are_verified_disabled_external_services = !report.records.is_empty();
        for record in &report.records {
            if matches!(
                record.presentation_status,
                RunnerPresentationStatus::Busy | RunnerPresentationStatus::Draining
            ) || record
                .observation
                .as_ref()
                .is_some_and(|obs| obs.worker_present)
            {
                return (SafePointObservation::ActiveBoundWork, false);
            }
            if record.presentation_status == RunnerPresentationStatus::Refused {
                return (SafePointObservation::Unknown, false);
            }
            let verified_disabled_ext =
                runnermesh::is_verified_idle_disabled_external_service(record);
            if !verified_disabled_ext {
                all_are_verified_disabled_external_services = false;
            }
            let obs_unknown = record.presentation_status == RunnerPresentationStatus::Unknown
                || record.observation.as_ref().is_some_and(|obs| {
                    matches!(obs.listener_state, Some(DiscoveredLifecycle::Unknown))
                        || matches!(obs.scm_state, Some(DiscoveredLifecycle::Unknown))
                })
                || (allow_observe_only_external_services && record.observation.is_none());
            if obs_unknown && !(allow_observe_only_external_services && verified_disabled_ext) {
                return (SafePointObservation::Unknown, false);
            }
        }
        only_disabled_idle_external_services =
            allow_observe_only_external_services && all_are_verified_disabled_external_services;
    }

    let aggregate_verified_drained = snapshot.admission_control.achieved_drained();
    let mut used_external_override = false;
    if snapshot.admission_control.lifecycle == Unknown {
        if only_disabled_idle_external_services {
            used_external_override = true;
        } else {
            return (SafePointObservation::Unknown, false);
        }
    }
    if snapshot.runner_phase == RunnerPhase::Unknown && !aggregate_verified_drained {
        if only_disabled_idle_external_services {
            used_external_override = true;
        } else {
            return (SafePointObservation::Unknown, false);
        }
    }
    (SafePointObservation::Idle, used_external_override)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn classify_stable_agent_presence(exists: io::Result<bool>) -> Option<SafePointObservation> {
    match exists {
        Ok(false) => Some(SafePointObservation::Idle),
        Ok(true) => None,
        Err(_) => Some(SafePointObservation::Unknown),
    }
}

#[cfg(windows)]
fn call_verified_with_protocol_negotiation(
    conn: &mut runnermesh::VerifiedAgentConnection,
    protocol: &mut u32,
    request_id: u64,
    command: AgentCommand,
) -> Result<runnermesh::IpcResponse, String> {
    let response = conn
        .call(IpcRequest {
            protocol_version: *protocol,
            request_id,
            command: command.clone(),
        })
        .map_err(|error| error.to_string())?;
    if *protocol == IPC_PROTOCOL_VERSION
        && matches!(
            response.body,
            IpcResponseBody::Failure(ref error)
                if error.code == IpcErrorCode::ProtocolVersionMismatch
                    && error.supported_protocol_version
                        == Some(IPC_LEGACY_READ_ONLY_PROTOCOL_VERSION)
        )
    {
        *protocol = IPC_LEGACY_READ_ONLY_PROTOCOL_VERSION;
        return conn
            .call(IpcRequest {
                protocol_version: *protocol,
                request_id,
                command,
            })
            .map_err(|error| error.to_string());
    }
    Ok(response)
}

#[cfg(windows)]
fn observe_live_agent_safe_point(
    installation: &Installation,
) -> Result<SafePointObservation, String> {
    observe_live_agent_safe_point_with_policy(installation, false)
}

#[cfg(windows)]
fn observe_live_agent_safe_point_with_policy(
    installation: &Installation,
    allow_observe_only_external_services: bool,
) -> Result<SafePointObservation, String> {
    let stable_agent = installation.stable_agent_entry();
    if let Some(early) = classify_stable_agent_presence(stable_agent.try_exists()) {
        return Ok(early);
    }
    let endpoint = IpcEndpoint::for_current_user().map_err(|error| error.to_string())?;
    let client = IpcClient::new(endpoint, Duration::from_secs(5));
    match client.connect_verified_installation_agent(&stable_agent) {
        Ok(Some(mut conn)) => {
            let mut protocol = IPC_PROTOCOL_VERSION;
            let snapshot_resp = match call_verified_with_protocol_negotiation(
                &mut conn,
                &mut protocol,
                1,
                AgentCommand::GetSnapshot,
            ) {
                Ok(resp) if resp.request_id == 1 => resp,
                _ => return Ok(SafePointObservation::Unknown),
            };
            let snapshot = match snapshot_resp.body {
                IpcResponseBody::Success(resp) => match *resp {
                    AgentResponse::Snapshot(snapshot) => snapshot,
                    _ => return Ok(SafePointObservation::Unknown),
                },
                IpcResponseBody::Failure(_) => return Ok(SafePointObservation::Unknown),
            };
            let runners_report = match call_verified_with_protocol_negotiation(
                &mut conn,
                &mut protocol,
                2,
                AgentCommand::RunnersStatus {
                    local_runner_key: None,
                },
            ) {
                Ok(resp) if resp.request_id == 2 => match resp.body {
                    IpcResponseBody::Success(resp) => match *resp {
                        AgentResponse::Runners(report) => Some(report),
                        _ => return Ok(SafePointObservation::Unknown),
                    },
                    IpcResponseBody::Failure(_) if snapshot.build.version.starts_with("0.1.") => {
                        None
                    }
                    IpcResponseBody::Failure(_) => return Ok(SafePointObservation::Unknown),
                },
                _ => return Ok(SafePointObservation::Unknown),
            };
            let (observation, used_external_override) = classify_agent_safe_point_with_policy(
                &snapshot,
                runners_report.as_ref(),
                allow_observe_only_external_services,
            );
            if observation != SafePointObservation::Idle {
                return Ok(observation);
            }
            // Send graceful exit on the SAME peer-authenticated connection and
            // wait strictly on its bound process handle (never force-killing).
            // Only send ExitForUpgrade when the observe-only external-service
            // override actually applied; otherwise use standard ExitAfterDrain.
            let exit_cmd = if used_external_override {
                AgentCommand::ExitForUpgrade {
                    allow_observe_only_external_services: true,
                }
            } else {
                AgentCommand::ExitAfterDrain
            };
            let exit_resp = match call_verified_with_protocol_negotiation(
                &mut conn,
                &mut protocol,
                3,
                exit_cmd,
            ) {
                Ok(resp) if resp.request_id == 3 => resp,
                _ => return Ok(SafePointObservation::Unknown),
            };
            if !matches!(
                exit_resp.body,
                IpcResponseBody::Success(resp) if matches!(*resp, AgentResponse::Accepted { .. })
            ) {
                return Ok(SafePointObservation::Unknown);
            }
            match conn.wait_for_exit(Duration::from_secs(15)) {
                Ok(true) => Ok(SafePointObservation::Idle),
                Ok(false) | Err(_) => Ok(SafePointObservation::Unknown),
            }
        }
        Ok(None) => match is_exact_process_image_running(&stable_agent) {
            Ok(ProcessImagePresence::Absent) => Ok(SafePointObservation::Idle),
            Ok(ProcessImagePresence::Present)
            | Ok(ProcessImagePresence::Unknown { .. })
            | Err(_) => Ok(SafePointObservation::Unknown),
        },
        Err(_) => Ok(SafePointObservation::Unknown),
    }
}

#[cfg(windows)]
fn request_stop_after_drain_for_installation(
    install_root: &OsStr,
    allow_observe_only_external_services: bool,
) -> Result<Value, String> {
    let _ = accepted_operator_provenance()?;
    let root = PathBuf::from(install_root);
    if !root.is_absolute() {
        return Err("stop-after-drain requires an absolute install root".to_owned());
    }
    let installation = Installation::new(root);
    let stable_agent = installation.stable_agent_entry();
    match stable_agent.try_exists() {
        Ok(false) => {
            // Interrupted uninstall may already have quarantined `bin/`; report
            // not-running cleanly so uninstall can resume its durable journal.
            return Ok(json!({ "result": "not-running", "exited": true }));
        }
        Ok(true) => {}
        Err(error) => {
            return Err(format!(
                "could not inspect installed Agent entry {}: {error}",
                stable_agent.display()
            ));
        }
    }
    let endpoint = IpcEndpoint::for_current_user().map_err(|error| error.to_string())?;
    let client = IpcClient::new(endpoint, Duration::from_secs(5));
    match client.connect_verified_installation_agent(&stable_agent) {
        Ok(Some(mut conn)) => {
            let mut protocol = IPC_PROTOCOL_VERSION;
            let exit_cmd = if allow_observe_only_external_services {
                AgentCommand::ExitForUpgrade {
                    allow_observe_only_external_services: true,
                }
            } else {
                AgentCommand::ExitAfterDrain
            };
            let response =
                call_verified_with_protocol_negotiation(&mut conn, &mut protocol, 1, exit_cmd)?;
            if response.request_id != 1 {
                return Err(
                    "Agent returned a mismatched stop-after-drain response identifier".to_owned(),
                );
            }
            match response.body {
                IpcResponseBody::Success(resp)
                    if matches!(*resp, AgentResponse::Accepted { .. }) =>
                {
                    let exited = conn
                        .wait_for_exit(Duration::from_secs(15))
                        .map_err(|error| error.to_string())?;
                    Ok(json!({
                        "result": if exited { "stopped" } else { "stop-after-drain-accepted" },
                        "exited": exited,
                    }))
                }
                IpcResponseBody::Failure(error) => {
                    Err(format!("Agent rejected stop-after-drain: {:?}", error.code))
                }
                _ => Err("Agent returned an unexpected stop-after-drain response".to_owned()),
            }
        }
        Ok(None) => match is_exact_process_image_running(&stable_agent) {
            Ok(ProcessImagePresence::Absent) => {
                Ok(json!({ "result": "not-running", "exited": true }))
            }
            Ok(ProcessImagePresence::Present) => Err(
                "installed Agent process is running without an observable IPC endpoint".to_owned(),
            ),
            Ok(ProcessImagePresence::Unknown { unresolved_count }) => Err(format!(
                "could not verify whether installed Agent is stopped ({unresolved_count} unresolved process image(s))"
            )),
            Err(error) => Err(format!("could not observe installed Agent state: {error}")),
        },
        Err(error) => Err(format!("could not observe installed Agent state: {error}")),
    }
}

#[cfg(not(windows))]
fn request_stop_after_drain_for_installation(
    _install_root: &OsStr,
    _allow_observe_only_external_services: bool,
) -> Result<Value, String> {
    Err("installation-scoped stop-after-drain is supported only on Windows".to_owned())
}

#[cfg(windows)]
fn configure_autostart(action: &OsStr, install_root: &OsStr) -> Result<Value, String> {
    let _ = accepted_operator_provenance()?;
    let installation = Installation::new(PathBuf::from(install_root));
    let backend =
        WindowsUserStartupBackend::for_current_user().map_err(|error| error.to_string())?;
    let changed = if action == "enable" {
        installation.enable_autostart(&backend)
    } else if action == "disable" {
        installation.disable_autostart(&backend)
    } else {
        return Err(usage().to_owned());
    }
    .map_err(|error| error.to_string())?;
    Ok(json!({
        "result": "autostart",
        "enabled": action == "enable",
        "changed": changed,
    }))
}

#[cfg(not(windows))]
fn configure_autostart(_action: &OsStr, _install_root: &OsStr) -> Result<Value, String> {
    Err("current-user autostart is supported only on Windows".to_owned())
}

/// The input/output streams are supplied by the Owner's private channel.
const MAX_OWNER_INPUT_BYTES: u64 = 16 * 1024;

fn read_private_input<T: serde::de::DeserializeOwned>() -> Result<T, String> {
    let input = io::stdin();
    if input.is_terminal() {
        return Err("Owner material requires private redirected input".to_owned());
    }
    let mut bytes = Vec::new();
    let read = input
        .lock()
        .take(MAX_OWNER_INPUT_BYTES + 1)
        .read_to_end(&mut bytes);
    let parsed = match read {
        Ok(size) if size as u64 <= MAX_OWNER_INPUT_BYTES => {
            serde_json::from_slice(&bytes).map_err(|_| "invalid Owner input".to_owned())
        }
        _ => Err("Owner input exceeds the bound or could not be read".to_owned()),
    };
    bytes.fill(0);
    parsed
}

fn issue_owner_voucher() -> Result<Value, String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct IssueInput {
        scope: OwnerAuthorizationScope,
        nonce: String,
        authority_key: [u8; 32],
    }

    if io::stdout().is_terminal() {
        return Err("voucher issuance requires a private redirected output".to_owned());
    }
    let provenance = accepted_operator_provenance()?;
    let mut input: IssueInput = read_private_input()?;
    let issued = if input.scope.candidate_commit == provenance.commit {
        input
            .scope
            .issue_scm_voucher(&input.authority_key, input.nonce)
            .map_err(|_| "Owner scope refused".to_owned())
    } else {
        Err("Owner scope and immutable helper commit differ".to_owned())
    };
    input.authority_key.fill(0);
    serde_json::to_value(issued?).map_err(|_| "could not serialize voucher".to_owned())
}

fn submit_owner_voucher(
    client: &IpcClient,
    image: &Path,
    image_sha256: &str,
    provenance: &PackageProvenance,
    request: TrustedOwnerAuthorizationRequest,
) -> Result<Value, String> {
    if request.candidate_commit != provenance.commit {
        return Err("voucher and immutable helper commit differ".to_owned());
    }
    if request.target_kind != runnermesh::OwnerAuthorizationTargetKind::WindowsService {
        return Err("owner-submit expects an SCM voucher".to_owned());
    }
    let transaction_id = request.transaction_id.clone();
    let service_name = request.service_name.clone();
    let expires_at = request.expires_at_epoch_seconds;
    let response = client
        .submit_owner_authorization(image, image_sha256, provenance, request)
        .map_err(|error| format!("authorization submission unavailable: {error}"))?;
    if response.protocol_version != IPC_PROTOCOL_VERSION || response.request_id != 2 {
        return Err("mismatched authorization response".to_owned());
    }
    if let IpcResponseBody::Success(response) = response.body {
        if let AgentResponse::OwnerAuthorization(report) = *response {
            if report.transaction_id == transaction_id && report.service_name == service_name {
                if report.authorized && report.expires_at_epoch_seconds == expires_at {
                    return Ok(json!({
                        "result": "authorized",
                        "transaction_id": transaction_id,
                        "expires_at_epoch_seconds": expires_at,
                    }));
                }
                if !report.authorized {
                    return Err(format!(
                        "Owner authorization rejected: {}",
                        report
                            .reason_code
                            .as_ref()
                            .map(|code| code.as_str())
                            .unwrap_or("no-reason")
                    ));
                }
            }
        }
    }
    Err("unexpected authorization response".to_owned())
}

fn request_stop_after_drain() -> Result<Value, String> {
    let provenance = accepted_operator_provenance()?;
    let transport = LocalAgentTransport::new(Duration::from_secs(10));
    let observation = transport
        .call(IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: 1,
            command: AgentCommand::GetSnapshot,
        })
        .map_err(|error| error.to_string())?;
    if observation.request_id != 1 {
        return Err("Agent returned a mismatched snapshot response identifier".to_owned());
    }
    match observation.body {
        IpcResponseBody::Success(response) if matches!(&*response, AgentResponse::Snapshot(snapshot) if snapshot_matches(snapshot, &provenance)) =>
            {}
        _ => {
            return Err(
                "active Agent provenance differs from the immutable operator helper".to_owned(),
            )
        }
    }
    let response = transport
        .call(IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: 2,
            command: AgentCommand::ExitAfterDrain,
        })
        .map_err(|error| error.to_string())?;
    if response.request_id != 2 {
        return Err("Agent returned a mismatched stop-after-drain response identifier".to_owned());
    }
    match response.body {
        IpcResponseBody::Success(response) if matches!(&*response, AgentResponse::Accepted { snapshot } if snapshot_matches(snapshot, &provenance)) => {
            Ok(json!({ "result": "stop-after-drain-accepted" }))
        }
        IpcResponseBody::Failure(error) => {
            Err(format!("Agent rejected stop-after-drain: {:?}", error.code))
        }
        _ => Err("Agent returned an unexpected stop-after-drain response".to_owned()),
    }
}

#[cfg(windows)]
fn uninstall(install_root: &OsStr) -> Result<Value, String> {
    let _ = accepted_operator_provenance()?;
    let root = PathBuf::from(install_root);
    if !root.is_absolute() {
        return Err("uninstall requires an absolute install root".to_owned());
    }
    let installation = Installation::new(root);
    let backend =
        WindowsUserStartupBackend::for_current_user().map_err(|error| error.to_string())?;
    uninstall_with_observer_and_backend(&installation, &backend, observe_live_agent_safe_point)
}

#[cfg(not(windows))]
fn uninstall(_install_root: &OsStr) -> Result<Value, String> {
    Err("current-user uninstall is supported only on Windows".to_owned())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn uninstall_with_observer_and_backend(
    installation: &Installation,
    backend: &impl AutostartBackend,
    observe_safe_point: impl FnOnce(&Installation) -> Result<SafePointObservation, String>,
) -> Result<Value, String> {
    match observe_safe_point(installation)? {
        SafePointObservation::Idle => {}
        SafePointObservation::ActiveBoundWork => {
            return Err(
                "cannot uninstall while installed Agent reports active Runner work; drain first"
                    .to_owned(),
            );
        }
        SafePointObservation::Unknown => {
            return Err(
                "cannot uninstall while installed Agent safe-point state is unknown".to_owned(),
            );
        }
    }
    let receipt = installation
        .uninstall(backend)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "result": "uninstalled",
        "removed_versions": receipt.removed_versions,
        "root_removed": receipt.root_removed,
        "foreign_content_preserved": receipt.foreign_content_preserved,
    }))
}

fn operator_provenance() -> PackageProvenance {
    PackageProvenance {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: env!("RUNNERMESH_BUILD_COMMIT").to_owned(),
        channel: env!("RUNNERMESH_BUILD_CHANNEL").to_owned(),
        target: env!("RUNNERMESH_BUILD_TARGET").to_owned(),
    }
}

fn accepted_operator_provenance() -> Result<PackageProvenance, String> {
    let provenance = operator_provenance();
    if provenance.commit.len() != 40
        || !provenance
            .commit
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        || provenance.target != WINDOWS_X64_TARGET
    {
        return Err("operator helper is not an immutable Windows x64 candidate build".to_owned());
    }
    Ok(provenance)
}

fn exact_sha256(value: &OsStr) -> Result<String, String> {
    let value = token(value, "SHA-256")?;
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("expected SHA-256 must be exact lowercase 64-hex".to_owned());
    }
    Ok(value)
}

fn token(value: &OsStr, name: &str) -> Result<String, String> {
    value
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{name} must be Unicode"))
}

fn read_bounded_ordinary_file(path: &Path, maximum: u64, label: &str) -> Result<Vec<u8>, String> {
    if !path.is_absolute() {
        return Err(format!("{label} must be an absolute file path"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(path).map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > maximum {
        return Err(format!("{label} must be a bounded ordinary file"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(format!("{label} cannot be reparse-backed"));
        }
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.by_ref()
        .take(maximum + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > maximum {
        return Err(format!("{label} exceeds the bounded input size"));
    }
    Ok(bytes)
}

fn snapshot_matches(snapshot: &runnermesh::AgentSnapshot, provenance: &PackageProvenance) -> bool {
    snapshot.build.version == provenance.version
        && snapshot.build.commit == provenance.commit
        && snapshot.build.channel == provenance.channel
        && snapshot.build.target == provenance.target
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

#[allow(clippy::too_many_arguments)]
fn create_package(
    output: &OsStr,
    version: &OsStr,
    commit: &OsStr,
    channel: &OsStr,
    cli: &OsStr,
    agent: &OsStr,
    manifest: &OsStr,
    desktop: Option<&OsStr>,
) -> Result<Value, String> {
    PackageVerifier::create(
        &PackageInput {
            provenance: PackageProvenance {
                version: token(version, "version")?,
                commit: token(commit, "commit")?,
                channel: token(channel, "channel")?,
                target: WINDOWS_X64_TARGET.to_owned(),
            },
            cli_binary: PathBuf::from(cli),
            agent_binary: PathBuf::from(agent),
            agent_manifest: PathBuf::from(manifest),
            desktop_binary: desktop.map(PathBuf::from),
        },
        &PathBuf::from(output),
    )
    .map(|receipt| {
        json!({
            "result": "created",
            "archive": receipt.archive,
            "archive_sha256": receipt.archive_sha256,
            "provenance": receipt.manifest.provenance,
            "members": receipt.manifest.files.keys().cloned().collect::<Vec<_>>(),
        })
    })
    .map_err(|error| error.to_string())
}

fn usage() -> &'static str {
    "usage: runnermesh-package identity | create <absolute-output-dir> <version> <exact-40-hex-commit> <channel> <absolute-runnermesh.exe> <absolute-runnermesh-agent.exe> <absolute-runnermesh-agent.manifest> [absolute-runnermesh-desktop.exe] | verify <absolute-archive> | extract <absolute-archive> <new-absolute-sandbox-directory> | install <absolute-archive> <accepted-archive-sha256> <new-absolute-staging-directory> <absolute-install-root> | activate <absolute-install-root> <version> [--allow-observe-only-external-services] | reconcile <absolute-install-root> | verify-desktop <absolute-install-root> | desktop-tray <enable|disable> <absolute-install-root> | bind <absolute-install-root> <absolute-binding-json> <accepted-binding-sha256> | autostart <enable|disable> <absolute-install-root> | owner-issue (private JSON stdin and stdout) | owner-submit <absolute-archive> <accepted-archive-sha256> <absolute-install-root> (private voucher stdin) | stop-after-drain [absolute-install-root [--allow-observe-only-external-services]] | uninstall <absolute-install-root>"
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::{OsStr, OsString},
        fs,
    };

    use super::{run, sha256_bytes};

    #[test]
    fn identity_is_non_mutating_and_reports_compiled_provenance() {
        let value = run(&[OsString::from("identity")]).unwrap();
        assert_eq!(value["result"], "identity");
        assert!(value["provenance"]["version"].is_string());
    }

    #[test]
    fn binding_hash_mismatch_refuses_before_installation_mutation() {
        let root = std::env::temp_dir().join(format!(
            "runnermesh-package-binding-refusal-{}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let binding = root.join("binding.json");
        fs::write(&binding, b"{}").unwrap();
        let actual = sha256_bytes(b"{}");
        let wrong = "f".repeat(64);
        assert_ne!(actual, wrong);
        assert!(run(&[
            OsString::from("bind"),
            root.join("installed").into_os_string(),
            binding.into_os_string(),
            OsString::from(wrong),
        ])
        .unwrap_err()
        .contains("SHA-256 differs"));
        assert!(!root.join("installed").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oversized_binding_refuses_before_installation_mutation() {
        let root = std::env::temp_dir().join(format!(
            "runnermesh-package-binding-size-refusal-{}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let binding = root.join("binding.json");
        let bytes = vec![b'x'; 128 * 1024 + 1];
        fs::write(&binding, &bytes).unwrap();
        let hash = sha256_bytes(&bytes);
        assert!(run(&[
            OsString::from("bind"),
            root.join("installed").into_os_string(),
            binding.into_os_string(),
            OsString::from(hash),
        ])
        .is_err());
        assert!(!root.join("installed").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn classify_agent_safe_point_distinguishes_idle_busy_and_unknown() {
        use runnermesh::{
            AdmissionControlSnapshot, AdmissionDecision, AgentHealth, AgentSnapshot,
            BuildProvenance, DesiredAdmissionState, EffectiveLocale, EffectiveTheme,
            EffectiveUiPreferences, EnrollmentState, NodeState, RunnerCommandReport,
            RunnerObservationEvidence, RunnerPhase, RunnerPresentationStatus, RunnerRecordView,
            SafePointObservation, UiPreferences, UserMode, ZenOverride,
            RUNNER_REGISTRY_SCHEMA_VERSION,
        };

        let make_snapshot = |phase: RunnerPhase| AgentSnapshot {
            schema_version: 1,
            build: BuildProvenance {
                version: "0.2.0-rc.4".to_owned(),
                commit: "a".repeat(40),
                channel: "rc".to_owned(),
                target: "x86_64-pc-windows-msvc".to_owned(),
            },
            health: AgentHealth::Healthy,
            health_reason_code: None,
            zen: ZenOverride::Disabled,
            user_mode: UserMode::Auto,
            desired_node_state: NodeState::Full,
            achieved_node_state: Some(NodeState::Full),
            admission: AdmissionDecision {
                allow_new_work: true,
                desired_node_state: NodeState::Full,
                reason_code: runnermesh::ReasonCode::new("auto-idle-allow").unwrap(),
                drain_requested: false,
            },
            admission_control: AdmissionControlSnapshot::not_configured(
                DesiredAdmissionState::Full,
            ),
            runner_phase: phase,
            links: Vec::new(),
            probes: Vec::new(),
            ui_preferences: UiPreferences::default(),
            effective_ui_preferences: EffectiveUiPreferences {
                theme: EffectiveTheme::Light,
                locale: EffectiveLocale::EnUs,
            },
            start_on_login_preference: false,
            auto_idle_threshold_seconds: 300,
            update_checks_enabled: false,
            resource_policy: runnermesh::ResourcePolicyConfig::default(),
            resource_capabilities: runnermesh::ResourceControlCapabilities::default(),
            active_resource_profile: runnermesh::ResourcePolicyProfileKey::Work,
            active_resource_reason_code: None,
            runner_resource_controls: Vec::new(),
            auto_policy: runnermesh::AutoPolicyConfig::default(),
            auto_policy_status: runnermesh::AutoPolicyStatus::default(),
            policy_history: Vec::new(),
            admission_sync_statuses: Vec::new(),
            mesh_config: runnermesh::MeshConnectorConfig::default(),
            mesh_status: runnermesh::MeshConnectorStatus::default(),
            policy_revision: 1,
            host_metrics: None,
            host_environment: None,
            parent_node_id: None,
            wsl_bridge_status: None,
            supply_budget: runnermesh::SupplyBudgetConfig::default(),
            supply_budget_status: runnermesh::SupplyBudgetStatus::default(),
        };

        assert_eq!(
            super::classify_agent_safe_point(&make_snapshot(RunnerPhase::Listening), None),
            SafePointObservation::Idle
        );
        assert_eq!(
            super::classify_agent_safe_point(&make_snapshot(RunnerPhase::Busy), None),
            SafePointObservation::ActiveBoundWork
        );
        assert_eq!(
            super::classify_agent_safe_point(&make_snapshot(RunnerPhase::DrainPending), None),
            SafePointObservation::ActiveBoundWork
        );
        assert_eq!(
            super::classify_agent_safe_point(&make_snapshot(RunnerPhase::Unknown), None),
            SafePointObservation::Unknown
        );

        let mut degraded = make_snapshot(RunnerPhase::Stopped);
        degraded.health = AgentHealth::Degraded;
        assert_eq!(
            super::classify_agent_safe_point(&degraded, None),
            SafePointObservation::Unknown
        );

        let busy_report = RunnerCommandReport {
            schema_version: RUNNER_REGISTRY_SCHEMA_VERSION,
            read_only: true,
            prepare_only: false,
            applied: false,
            reason_code: None,
            records: vec![RunnerRecordView {
                local_runner_key: "r1".to_owned(),
                runner_id: 1,
                expected_runner_name: "runner-1".to_owned(),
                desired_enabled: true,
                enrollment_state: EnrollmentState::Enrolled,
                managed_admission: true,
                backend_kind: "windows-service".to_owned(),
                presentation_status: RunnerPresentationStatus::Enabled,
                memory_samples: Vec::new(),
                resource_samples: Vec::new(),
                item_applied: None,
                item_reason_code: None,
                observation: Some(RunnerObservationEvidence {
                    scm_state: None,
                    listener_state: None,
                    worker_present: true,
                    ownership_verified: true,
                    selector_present: Some(true),
                    selector_observation_unknown: false,
                    reason_code: None,
                    observed_at_unix_ms: 1,
                }),
                credential_ref_key: None,
            }],
            discovered_keys: Vec::new(),
            same_scope_collisions: 0,
            resource_aggregate: None,
            partial_failure: false,
            discovered_candidates: Vec::new(),
        };
        assert_eq!(
            super::classify_agent_safe_point(
                &make_snapshot(RunnerPhase::Listening),
                Some(&busy_report)
            ),
            SafePointObservation::ActiveBoundWork
        );

        // Disabled runner with Unknown state MUST fail closed (Unknown), never Idle.
        let mut disabled_unknown = busy_report;
        disabled_unknown.records[0].desired_enabled = false;
        disabled_unknown.records[0].presentation_status = RunnerPresentationStatus::Unknown;
        disabled_unknown.records[0].observation = None;
        assert_eq!(
            super::classify_agent_safe_point(
                &make_snapshot(RunnerPhase::Listening),
                Some(&disabled_unknown)
            ),
            SafePointObservation::Unknown
        );

        // Unknown SCM state MUST fail closed (Unknown) even when listener_state
        // is present and non-unknown.
        let mut unknown_scm = disabled_unknown;
        unknown_scm.records[0].presentation_status = RunnerPresentationStatus::Stopped;
        unknown_scm.records[0].observation = Some(RunnerObservationEvidence {
            scm_state: Some(runnermesh::DiscoveredLifecycle::Unknown),
            listener_state: Some(runnermesh::DiscoveredLifecycle::Stopped),
            worker_present: false,
            ownership_verified: true,
            selector_present: Some(false),
            selector_observation_unknown: false,
            reason_code: None,
            observed_at_unix_ms: 1,
        });
        assert_eq!(
            super::classify_agent_safe_point(
                &make_snapshot(RunnerPhase::Listening),
                Some(&unknown_scm)
            ),
            SafePointObservation::Unknown
        );

        // Aggregate admission_control busy/draining/unknown must dominate.
        let mut draining = make_snapshot(RunnerPhase::Listening);
        draining.admission_control = AdmissionControlSnapshot {
            desired: DesiredAdmissionState::Drained,
            lifecycle: runnermesh::AdmissionLifecycleState::Withdrawing,
            selector: runnermesh::AdmissionSelectorState::Present,
            exact_runner_identity: runnermesh::ExactRunnerIdentityState::Verified,
            reserved_label_ownership: runnermesh::ReservedLabelOwnershipState::Verified,
            active_bound_worker: false,
            reason_code: None,
            retry: None,
        };
        draining.achieved_node_state = None;
        assert_eq!(
            super::classify_agent_safe_point(&draining, None),
            SafePointObservation::ActiveBoundWork
        );
        let mut unknown_admission = draining.clone();
        unknown_admission.admission_control.lifecycle =
            runnermesh::AdmissionLifecycleState::Unknown;
        assert_eq!(
            super::classify_agent_safe_point(&unknown_admission, None),
            SafePointObservation::Unknown
        );
        let mut drained = draining;
        drained.admission_control.lifecycle = runnermesh::AdmissionLifecycleState::Drained;
        drained.admission_control.selector = runnermesh::AdmissionSelectorState::Absent;
        drained.achieved_node_state = Some(NodeState::Drained);
        // Registry-only Agents keep legacy runner_phase Unknown after drain.
        drained.runner_phase = RunnerPhase::Unknown;
        assert_eq!(
            super::classify_agent_safe_point(&drained, None),
            SafePointObservation::Idle
        );

        // Lifecycle Drained alone is insufficient when identity/ownership is unverified.
        let mut unverified = drained;
        unverified.admission_control.exact_runner_identity =
            runnermesh::ExactRunnerIdentityState::Unknown;
        unverified.admission_control.reserved_label_ownership =
            runnermesh::ReservedLabelOwnershipState::Unknown;
        unverified.achieved_node_state = None;
        assert!(
            !unverified.admission_control.achieved_drained(),
            "unverified selector/identity/ownership must not claim achieved_drained"
        );
        assert_eq!(
            super::classify_agent_safe_point(&unverified, None),
            SafePointObservation::Unknown
        );

        // Explicit opt-in `--allow-observe-only-external-services`:
        // 1) Disabled external windows-service with verified worker_present=false -> Idle
        let mut ext_unknown_snap = make_snapshot(RunnerPhase::Unknown);
        ext_unknown_snap.admission_control.lifecycle = runnermesh::AdmissionLifecycleState::Unknown;
        let ext_idle_report = RunnerCommandReport {
            schema_version: RUNNER_REGISTRY_SCHEMA_VERSION,
            read_only: true,
            prepare_only: false,
            applied: false,
            reason_code: None,
            records: vec![RunnerRecordView {
                local_runner_key: "svc-ext".to_owned(),
                runner_id: 21,
                expected_runner_name: "svc-runner".to_owned(),
                desired_enabled: false,
                enrollment_state: EnrollmentState::Enrolled,
                managed_admission: true,
                backend_kind: "windows-service".to_owned(),
                presentation_status: RunnerPresentationStatus::Unknown,
                memory_samples: Vec::new(),
                resource_samples: Vec::new(),
                item_applied: None,
                item_reason_code: None,
                observation: Some(RunnerObservationEvidence {
                    scm_state: Some(runnermesh::DiscoveredLifecycle::Listening),
                    listener_state: Some(runnermesh::DiscoveredLifecycle::Listening),
                    worker_present: false,
                    ownership_verified: false,
                    selector_present: None,
                    selector_observation_unknown: true,
                    reason_code: None,
                    observed_at_unix_ms: 1,
                }),
                credential_ref_key: None,
            }],
            discovered_keys: Vec::new(),
            same_scope_collisions: 0,
            resource_aggregate: None,
            partial_failure: false,
            discovered_candidates: Vec::new(),
        };
        // Default remains strictly fail-closed (Unknown).
        assert_eq!(
            super::classify_agent_safe_point(&ext_unknown_snap, Some(&ext_idle_report)),
            SafePointObservation::Unknown
        );
        // Opt-in permits Idle ONLY when worker_present=false AND positive listener_state is observed.
        assert_eq!(
            super::classify_agent_safe_point_with_policy(
                &ext_unknown_snap,
                Some(&ext_idle_report),
                true
            ),
            (SafePointObservation::Idle, true)
        );
        // Opt-in MUST STILL fail closed on AdmissionLifecycleState::Refused or WithdrawalBlocked.
        let mut ext_refused_snap = ext_unknown_snap.clone();
        ext_refused_snap.admission_control.lifecycle = runnermesh::AdmissionLifecycleState::Refused;
        assert_eq!(
            super::classify_agent_safe_point_with_policy(
                &ext_refused_snap,
                Some(&ext_idle_report),
                true
            ),
            (SafePointObservation::Unknown, false)
        );
        ext_refused_snap.admission_control.lifecycle =
            runnermesh::AdmissionLifecycleState::WithdrawalBlocked;
        assert_eq!(
            super::classify_agent_safe_point_with_policy(
                &ext_refused_snap,
                Some(&ext_idle_report),
                true
            ),
            (SafePointObservation::Unknown, false)
        );
        // Opt-in MUST STILL fail closed on worker_present=true (ActiveBoundWork).
        let mut ext_busy = ext_idle_report.clone();
        ext_busy.records[0]
            .observation
            .as_mut()
            .unwrap()
            .worker_present = true;
        assert_eq!(
            super::classify_agent_safe_point_with_policy(&ext_unknown_snap, Some(&ext_busy), true),
            (SafePointObservation::ActiveBoundWork, false)
        );
        // Opt-in MUST STILL fail closed on observation=None even when presentation_status=Disabled.
        let mut ext_no_obs = ext_idle_report.clone();
        ext_no_obs.records[0].presentation_status = RunnerPresentationStatus::Disabled;
        ext_no_obs.records[0].observation = None;
        assert_eq!(
            super::classify_agent_safe_point_with_policy(
                &ext_unknown_snap,
                Some(&ext_no_obs),
                true
            ),
            (SafePointObservation::Unknown, false)
        );
        // Opt-in MUST STILL fail closed when presentation_status=Refused.
        let mut ext_rec_refused = ext_idle_report.clone();
        ext_rec_refused.records[0].presentation_status = RunnerPresentationStatus::Refused;
        assert_eq!(
            super::classify_agent_safe_point_with_policy(
                &ext_unknown_snap,
                Some(&ext_rec_refused),
                true
            ),
            (SafePointObservation::Unknown, false)
        );
        // Opt-in MUST STILL fail closed on incomplete/unavailable observation reason code or listener_state=None/Unknown.
        let mut ext_incomplete = ext_idle_report.clone();
        ext_incomplete.records[0]
            .observation
            .as_mut()
            .unwrap()
            .reason_code =
            Some(runnermesh::ReasonCode::new("runners-process-evidence-incomplete").unwrap());
        assert_eq!(
            super::classify_agent_safe_point_with_policy(
                &ext_unknown_snap,
                Some(&ext_incomplete),
                true
            ),
            (SafePointObservation::Unknown, false)
        );
        let mut ext_no_listener = ext_idle_report.clone();
        ext_no_listener.records[0]
            .observation
            .as_mut()
            .unwrap()
            .listener_state = None;
        assert_eq!(
            super::classify_agent_safe_point_with_policy(
                &ext_unknown_snap,
                Some(&ext_no_listener),
                true
            ),
            (SafePointObservation::Unknown, false)
        );
        // Opt-in MUST STILL fail closed when desired_enabled=true.
        let mut ext_enabled = ext_idle_report.clone();
        ext_enabled.records[0].desired_enabled = true;
        assert_eq!(
            super::classify_agent_safe_point_with_policy(
                &ext_unknown_snap,
                Some(&ext_enabled),
                true
            ),
            (SafePointObservation::Unknown, false)
        );
        // Opt-in MUST NOT set external override flag when an enabled Listening runner is present.
        let mut listening_snap = make_snapshot(RunnerPhase::Listening);
        listening_snap.admission_control.lifecycle = runnermesh::AdmissionLifecycleState::Listening;
        let mut enabled_idle = ext_idle_report.clone();
        enabled_idle.records[0].desired_enabled = true;
        enabled_idle.records[0].presentation_status = RunnerPresentationStatus::Enabled;
        assert_eq!(
            super::classify_agent_safe_point_with_policy(
                &listening_snap,
                Some(&enabled_idle),
                true
            ),
            (SafePointObservation::Idle, false)
        );
        // Opt-in MUST STILL fail closed for user-session Unknown runners.
        let mut user_unknown = ext_idle_report;
        user_unknown.records[0].backend_kind = "user-session".to_owned();
        assert_eq!(
            super::classify_agent_safe_point_with_policy(
                &ext_unknown_snap,
                Some(&user_unknown),
                true
            ),
            (SafePointObservation::Unknown, false)
        );
    }

    #[test]
    fn activate_reconcile_and_desktop_tray_enforce_safe_point_postcondition_and_convergence() {
        use runnermesh::{
            AutostartBackend, HealthObservation, Installation, SafePointObservation,
            SandboxAutostartBackend, UpdateCoordinator, UpdatePhase, DESKTOP_TRAY_MARKER_BYTES,
        };

        let base = std::env::temp_dir().join(format!(
            "runnermesh-pkg-activate-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&base).unwrap();
        let legacy = base.join("legacy");
        let paired = base.join("paired");
        fs::create_dir_all(&legacy).unwrap();
        fs::create_dir_all(&paired).unwrap();
        for dir in [&legacy, &paired] {
            fs::write(dir.join("runnermesh.exe"), b"cli").unwrap();
            fs::write(dir.join("runnermesh-agent.exe"), b"agent").unwrap();
        }
        fs::write(paired.join("runnermesh-desktop.exe"), b"desktop-rc3").unwrap();

        let install = Installation::new(base.join("installed"));
        install.install("0.2.0-rc.2", &legacy).unwrap();
        install.install("0.2.0-rc.4", &paired).unwrap();
        let backend = SandboxAutostartBackend::new(base.join("autostart.json"));
        install.enable_autostart(&backend).unwrap();

        // Busy deferral preserves active 0.2.0-rc.2.
        let deferred = super::activate_with_observer_and_backend(
            &install,
            "0.2.0-rc.4",
            &backend,
            |_| Ok(SafePointObservation::ActiveBoundWork),
            |inst, ver| super::verify_activation_postcondition(inst, ver, false),
        )
        .unwrap();
        assert_eq!(deferred["result"], "deferred-for-active-job");
        assert_eq!(deferred["active_version"], "0.2.0-rc.2");

        // Postcondition failure rolls back cleanly without committing 0.2.0-rc.4.
        let failed_postcond = super::activate_with_observer_and_backend(
            &install,
            "0.2.0-rc.4",
            &backend,
            |_| Ok(SafePointObservation::Idle),
            |_, _| HealthObservation::Unhealthy("injected postcondition failure".to_owned()),
        )
        .unwrap();
        assert_eq!(failed_postcond["result"], "rolled-back");
        assert_eq!(failed_postcond["active_version"], "0.2.0-rc.2");
        assert!(!install.stable_desktop_entry().exists());

        // Idle activates 0.2.0-rc.4 with verified postcondition.
        let activated = super::activate_with_observer_and_backend(
            &install,
            "0.2.0-rc.4",
            &backend,
            |_| Ok(SafePointObservation::Idle),
            |inst, ver| super::verify_activation_postcondition(inst, ver, false),
        )
        .unwrap();
        assert_eq!(activated["result"], "activated");
        assert_eq!(activated["active_version"], "0.2.0-rc.4");
        assert_eq!(activated["desktop_installed"], true);

        // verify-desktop succeeds on verified paired slot and refuses tampering.
        let verified_desk = super::verify_desktop_installation(install.root().as_os_str()).unwrap();
        assert_eq!(verified_desk["result"], "verified-desktop");
        fs::write(install.stable_desktop_entry(), b"tampered").unwrap();
        assert!(super::verify_desktop_installation(install.root().as_os_str()).is_err());
        fs::write(install.stable_desktop_entry(), b"desktop-rc3").unwrap();

        // Enable desktop-tray writes exact LF bytes and converges owned Desktop startup.
        let enabled =
            super::configure_desktop_tray_with_backend(OsStr::new("enable"), &install, &backend)
                .unwrap();
        assert_eq!(enabled["enabled"], true);
        assert_eq!(enabled["changed"], true);
        assert_eq!(enabled["autostart_converged"], true);
        assert_eq!(
            fs::read(install.desktop_tray_marker_path()).unwrap(),
            DESKTOP_TRAY_MARKER_BYTES
        );
        assert!(backend.read_desktop().unwrap().is_some());

        // Simulate an interrupted Switched update transaction; reconcile MUST refuse
        // under ActiveBoundWork, then succeed under Idle and converge Startup.
        let coordinator = UpdateCoordinator::new(install.clone());
        let mut interrupted = coordinator.transaction().unwrap().unwrap();
        interrupted.phase = UpdatePhase::Switched;
        fs::write(
            install.root().join("state").join("update-transaction.json"),
            serde_json::to_vec_pretty(&interrupted).unwrap(),
        )
        .unwrap();
        assert!(
            super::reconcile_with_observer_and_backend(&install, &backend, |_| {
                Ok(SafePointObservation::ActiveBoundWork)
            })
            .is_err()
        );
        assert_eq!(
            install.state().unwrap().active_version.as_deref(),
            Some("0.2.0-rc.4")
        );

        let reconciled = super::reconcile_with_observer_and_backend(&install, &backend, |_| {
            Ok(SafePointObservation::Idle)
        })
        .unwrap();
        assert_eq!(reconciled["result"], "reconciled");
        assert_eq!(reconciled["active_version"], "0.2.0-rc.2");
        assert_eq!(reconciled["autostart_converged"], true);
        assert!(!install.stable_desktop_entry().exists());
        assert!(!install.desktop_tray_marker_path().exists());
        assert_eq!(backend.read_desktop().unwrap(), None);

        // Foreign root's Startup entry is never touched by desktop-tray converge.
        let foreign_backend = SandboxAutostartBackend::new(base.join("foreign-autostart.json"));
        fs::write(
            base.join("foreign-autostart.json"),
            r#"{"RunnerMesh":{"owner":"runnermesh-v01","command":"\"C:\\OtherRoot\\bin\\runnermesh-agent.exe\""}}"#,
        )
        .unwrap();
        let _ = super::activate_with_observer_and_backend(
            &install,
            "0.2.0-rc.4",
            &foreign_backend,
            |_| Ok(SafePointObservation::Idle),
            |inst, ver| super::verify_activation_postcondition(inst, ver, false),
        )
        .unwrap();
        let isolated = super::configure_desktop_tray_with_backend(
            OsStr::new("enable"),
            &install,
            &foreign_backend,
        )
        .unwrap();
        assert_eq!(isolated["autostart_converged"], false);
        assert_eq!(foreign_backend.read_desktop().unwrap(), None);

        // Safe-point inspection error on stable_agent must return Unknown, never Idle.
        assert_eq!(
            super::classify_stable_agent_presence(Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "access denied"
            ))),
            Some(SafePointObservation::Unknown)
        );
        assert_eq!(
            super::classify_stable_agent_presence(Ok(false)),
            Some(SafePointObservation::Idle)
        );
        assert_eq!(super::classify_stable_agent_presence(Ok(true)), None);

        // Uninstall must fail closed on ActiveBoundWork or Unknown safe-point before mutating.
        assert!(
            super::uninstall_with_observer_and_backend(&install, &backend, |_| {
                Ok(SafePointObservation::ActiveBoundWork)
            })
            .is_err()
        );
        assert!(
            super::uninstall_with_observer_and_backend(&install, &backend, |_| {
                Ok(SafePointObservation::Unknown)
            })
            .is_err()
        );
        assert!(install.stable_agent_entry().exists());

        let _ = fs::remove_dir_all(base);
    }
}
