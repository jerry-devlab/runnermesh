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
    AgentCommand, AgentResponse, AgentSnapshot, AgentTransport, AutostartBackend, EnrollmentState,
    HealthObservation, Installation, InstalledRuntimeBinding, IpcClient, IpcEndpoint, IpcRequest,
    IpcResponseBody, LocalAgentTransport, OwnerAuthorizationScope, PackageInput, PackageProvenance,
    PackageVerifier, RunnerCommandReport, RunnerPhase, RunnerPresentationStatus,
    SafePointObservation, TrustedOwnerAuthorizationRequest, UpdateCoordinator, UpdateError,
    UpdateOutcome, VersionManifest, IPC_PROTOCOL_VERSION, WINDOWS_X64_TARGET,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[cfg(windows)]
use runnermesh::{is_exact_process_image_running, WindowsUserStartupBackend};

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
            activate_installed_version(install_root, version)
        }
        [command, install_root] if command == "reconcile" => reconcile_installation(install_root),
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
            request_stop_after_drain_for_installation(install_root)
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
fn activate_installed_version(install_root: &OsStr, version: &OsStr) -> Result<Value, String> {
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
        observe_live_agent_safe_point,
    )
}

#[cfg(not(windows))]
fn activate_installed_version(_install_root: &OsStr, _version: &OsStr) -> Result<Value, String> {
    Err("current-user activation is supported only on Windows".to_owned())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn activate_with_observer_and_backend(
    installation: &Installation,
    target_version: &str,
    backend: &impl AutostartBackend,
    observe_safe_point: impl FnOnce(&Installation) -> Result<SafePointObservation, String>,
) -> Result<Value, String> {
    let coordinator = UpdateCoordinator::new(installation.clone());
    let state = installation.state().map_err(|error| error.to_string())?;
    if !state.versions.contains_key(target_version) {
        return Err(format!("unknown installed version {target_version}"));
    }
    let has_pending_tx = coordinator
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
    if !has_pending_tx && state.active_version.as_deref() == Some(target_version) {
        let desktop_installed = installation
            .active_desktop_path()
            .map_err(|error| error.to_string())?
            .is_some();
        return Ok(json!({
            "result": "already-active",
            "active_version": target_version,
            "changed": false,
            "desktop_installed": desktop_installed,
        }));
    }

    let safe_point = observe_safe_point(installation)?;
    let receipt = coordinator
        .activate_installed_slot(target_version, safe_point, HealthObservation::Healthy)
        .map_err(|error| error.to_string())?;
    let desktop_installed = installation
        .active_desktop_path()
        .map_err(|error| error.to_string())?
        .is_some();
    if receipt.outcome == UpdateOutcome::Committed && !desktop_installed {
        let expected_desktop = installation.expected_desktop_autostart_entry();
        if matches!(backend.read_desktop(), Ok(Some(ref actual)) if actual == &expected_desktop) {
            let _ = backend
                .remove_desktop_exact(&expected_desktop)
                .map_err(|error| error.to_string())?;
        }
    }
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
        "poststate_reconciled": receipt.poststate_reconciled,
    }))
}

fn reconcile_installation(install_root: &OsStr) -> Result<Value, String> {
    let _ = accepted_operator_provenance()?;
    let root = PathBuf::from(install_root);
    if !root.is_absolute() {
        return Err("reconcile requires an absolute install root".to_owned());
    }
    let installation = Installation::new(root);
    let coordinator = UpdateCoordinator::new(installation.clone());
    match coordinator.reconcile() {
        Ok(receipt) => Ok(json!({
            "result": "reconciled",
            "transaction_id": receipt.transaction_id,
            "outcome": receipt.outcome,
            "active_version": receipt.active_version,
        })),
        Err(UpdateError::NoTransaction) => {
            let state = installation.state().map_err(|error| error.to_string())?;
            Ok(json!({
                "result": "no-pending-transaction",
                "active_version": state.active_version,
            }))
        }
        Err(error) => Err(error.to_string()),
    }
}

fn configure_desktop_tray(action: &OsStr, install_root: &OsStr) -> Result<Value, String> {
    let _ = accepted_operator_provenance()?;
    let root = PathBuf::from(install_root);
    if !root.is_absolute() {
        return Err("desktop-tray requires an absolute install root".to_owned());
    }
    let installation = Installation::new(root);
    configure_desktop_tray_for_installation(action, &installation)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn configure_desktop_tray_for_installation(
    action: &OsStr,
    installation: &Installation,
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
    Ok(json!({
        "result": "desktop-tray",
        "enabled": enabled,
        "changed": changed,
        "marker": installation.desktop_tray_marker_path(),
    }))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn classify_agent_safe_point(
    snapshot: &AgentSnapshot,
    runners: Option<&RunnerCommandReport>,
) -> SafePointObservation {
    match snapshot.runner_phase {
        RunnerPhase::Busy | RunnerPhase::DrainPending | RunnerPhase::Stopping => {
            return SafePointObservation::ActiveBoundWork;
        }
        RunnerPhase::Unknown => return SafePointObservation::Unknown,
        RunnerPhase::Stopped | RunnerPhase::Starting | RunnerPhase::Listening => {}
    }
    if let Some(report) = runners {
        for record in &report.records {
            if matches!(
                record.presentation_status,
                RunnerPresentationStatus::Busy | RunnerPresentationStatus::Draining
            ) || record
                .observation
                .as_ref()
                .is_some_and(|obs| obs.worker_present)
            {
                return SafePointObservation::ActiveBoundWork;
            }
            if record.enrollment_state == EnrollmentState::Enrolled
                && record.desired_enabled
                && record.presentation_status == RunnerPresentationStatus::Unknown
            {
                return SafePointObservation::Unknown;
            }
        }
    }
    SafePointObservation::Idle
}

#[cfg(windows)]
fn observe_live_agent_safe_point(
    installation: &Installation,
) -> Result<SafePointObservation, String> {
    let stable_agent = installation.stable_agent_entry();
    let canonical_agent =
        std::fs::canonicalize(&stable_agent).map_err(|error| error.to_string())?;
    let endpoint = IpcEndpoint::for_current_user().map_err(|error| error.to_string())?;
    let probe_client = IpcClient::new(endpoint.clone(), Duration::from_secs(2));
    match probe_client.probe_server_image() {
        Ok(Some(peer_image)) if peer_image == canonical_agent => {
            let transport = LocalAgentTransport::new(Duration::from_secs(5));
            let snapshot_resp = match transport.call(IpcRequest {
                protocol_version: IPC_PROTOCOL_VERSION,
                request_id: 1,
                command: AgentCommand::GetSnapshot,
            }) {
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
            let runners_report = match transport.call(IpcRequest {
                protocol_version: IPC_PROTOCOL_VERSION,
                request_id: 2,
                command: AgentCommand::RunnersStatus {
                    local_runner_key: None,
                },
            }) {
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
            let observation = classify_agent_safe_point(&snapshot, runners_report.as_ref());
            if observation != SafePointObservation::Idle {
                return Ok(observation);
            }
            // Active installation Agent is idle: request graceful ExitAfterDrain
            // so the running executable releases its file handle without ever
            // force-killing Agent or any Worker.
            let exit_resp = match transport.call(IpcRequest {
                protocol_version: IPC_PROTOCOL_VERSION,
                request_id: 3,
                command: AgentCommand::ExitAfterDrain,
            }) {
                Ok(resp) if resp.request_id == 3 => resp,
                _ => return Ok(SafePointObservation::Unknown),
            };
            if !matches!(
                exit_resp.body,
                IpcResponseBody::Success(resp) if matches!(*resp, AgentResponse::Accepted { .. })
            ) {
                return Ok(SafePointObservation::Unknown);
            }
            if wait_for_agent_image_exit(&canonical_agent, Duration::from_secs(15))? {
                Ok(SafePointObservation::Idle)
            } else {
                Ok(SafePointObservation::Unknown)
            }
        }
        Ok(Some(_)) | Ok(None) => {
            // Either no Agent pipe exists or another installation root owns it;
            // never touch another root's Agent. Verify our own stable Agent
            // executable is not running before returning Idle.
            match is_exact_process_image_running(&canonical_agent) {
                Ok(false) => Ok(SafePointObservation::Idle),
                Ok(true) | Err(_) => Ok(SafePointObservation::Unknown),
            }
        }
        Err(_) => Ok(SafePointObservation::Unknown),
    }
}

#[cfg(windows)]
fn wait_for_agent_image_exit(canonical_agent: &Path, timeout: Duration) -> Result<bool, String> {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if !is_exact_process_image_running(canonical_agent).map_err(|error| error.to_string())? {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(false)
}

#[cfg(windows)]
fn request_stop_after_drain_for_installation(install_root: &OsStr) -> Result<Value, String> {
    let _ = accepted_operator_provenance()?;
    let root = PathBuf::from(install_root);
    if !root.is_absolute() {
        return Err("stop-after-drain requires an absolute install root".to_owned());
    }
    let installation = Installation::new(root);
    let _ = installation.state().map_err(|error| error.to_string())?;
    let stable_agent = installation.stable_agent_entry();
    let canonical_agent =
        std::fs::canonicalize(&stable_agent).map_err(|error| error.to_string())?;
    let endpoint = IpcEndpoint::for_current_user().map_err(|error| error.to_string())?;
    let probe_client = IpcClient::new(endpoint, Duration::from_secs(2));
    match probe_client.probe_server_image() {
        Ok(Some(peer_image)) if peer_image == canonical_agent => {
            let transport = LocalAgentTransport::new(Duration::from_secs(10));
            let response = transport
                .call(IpcRequest {
                    protocol_version: IPC_PROTOCOL_VERSION,
                    request_id: 1,
                    command: AgentCommand::ExitAfterDrain,
                })
                .map_err(|error| error.to_string())?;
            if response.request_id != 1 {
                return Err(
                    "Agent returned a mismatched stop-after-drain response identifier".to_owned(),
                );
            }
            match response.body {
                IpcResponseBody::Success(resp)
                    if matches!(*resp, AgentResponse::Accepted { .. }) =>
                {
                    let exited =
                        wait_for_agent_image_exit(&canonical_agent, Duration::from_secs(15))?;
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
        Ok(Some(_)) | Ok(None) => {
            if is_exact_process_image_running(&canonical_agent)
                .map_err(|error| error.to_string())?
            {
                Err(
                    "installed Agent process is running without an observable IPC endpoint"
                        .to_owned(),
                )
            } else {
                Ok(json!({ "result": "not-running", "exited": true }))
            }
        }
        Err(error) => Err(format!("could not observe installed Agent state: {error}")),
    }
}

#[cfg(not(windows))]
fn request_stop_after_drain_for_installation(_install_root: &OsStr) -> Result<Value, String> {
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
    let installation = Installation::new(PathBuf::from(install_root));
    let backend =
        WindowsUserStartupBackend::for_current_user().map_err(|error| error.to_string())?;
    let receipt = installation
        .uninstall(&backend)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "result": "uninstalled",
        "removed_versions": receipt.removed_versions,
        "root_removed": receipt.root_removed,
        "foreign_content_preserved": receipt.foreign_content_preserved,
    }))
}

#[cfg(not(windows))]
fn uninstall(_install_root: &OsStr) -> Result<Value, String> {
    Err("current-user uninstall is supported only on Windows".to_owned())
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
    "usage: runnermesh-package identity | create <absolute-output-dir> <version> <exact-40-hex-commit> <channel> <absolute-runnermesh.exe> <absolute-runnermesh-agent.exe> <absolute-runnermesh-agent.manifest> [absolute-runnermesh-desktop.exe] | verify <absolute-archive> | extract <absolute-archive> <new-absolute-sandbox-directory> | install <absolute-archive> <accepted-archive-sha256> <new-absolute-staging-directory> <absolute-install-root> | activate <absolute-install-root> <version> | reconcile <absolute-install-root> | desktop-tray <enable|disable> <absolute-install-root> | bind <absolute-install-root> <absolute-binding-json> <accepted-binding-sha256> | autostart <enable|disable> <absolute-install-root> | owner-issue (private JSON stdin and stdout) | owner-submit <absolute-archive> <accepted-archive-sha256> <absolute-install-root> (private voucher stdin) | stop-after-drain [absolute-install-root] | uninstall <absolute-install-root>"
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
                version: "0.2.0-rc.3".to_owned(),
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
    }

    #[test]
    fn activate_and_desktop_tray_helpers_enforce_deferral_rollback_and_drift_refusal() {
        use runnermesh::{
            AutostartBackend, Installation, SafePointObservation, SandboxAutostartBackend,
            DESKTOP_TRAY_MARKER_BYTES,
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
        install.install("0.2.0-rc.3", &paired).unwrap();
        let backend = SandboxAutostartBackend::new(base.join("autostart.json"));
        install.enable_autostart(&backend).unwrap();

        // Busy deferral preserves active 0.2.0-rc.2.
        let deferred =
            super::activate_with_observer_and_backend(&install, "0.2.0-rc.3", &backend, |_| {
                Ok(SafePointObservation::ActiveBoundWork)
            })
            .unwrap();
        assert_eq!(deferred["result"], "deferred-for-active-job");
        assert_eq!(deferred["active_version"], "0.2.0-rc.2");

        // Idle activates 0.2.0-rc.3 and installs bin/runnermesh-desktop.exe.
        let activated =
            super::activate_with_observer_and_backend(&install, "0.2.0-rc.3", &backend, |_| {
                Ok(SafePointObservation::Idle)
            })
            .unwrap();
        assert_eq!(activated["result"], "activated");
        assert_eq!(activated["active_version"], "0.2.0-rc.3");
        assert_eq!(activated["desktop_installed"], true);

        // Enable desktop-tray writes exact LF bytes, and autostart enable registers Desktop startup.
        let enabled =
            super::configure_desktop_tray_for_installation(OsStr::new("enable"), &install).unwrap();
        assert_eq!(enabled["enabled"], true);
        assert_eq!(enabled["changed"], true);
        assert_eq!(
            fs::read(install.desktop_tray_marker_path()).unwrap(),
            DESKTOP_TRAY_MARKER_BYTES
        );
        assert!(install.enable_autostart(&backend).unwrap());
        assert!(backend.read_desktop().unwrap().is_some());

        // Rollback to already-installed legacy 0.2.0-rc.2 cleans Desktop binary,
        // desktop-tray marker, and Desktop startup entry.
        let rolled_back =
            super::activate_with_observer_and_backend(&install, "0.2.0-rc.2", &backend, |_| {
                Ok(SafePointObservation::Idle)
            })
            .unwrap();
        assert_eq!(rolled_back["result"], "activated");
        assert_eq!(rolled_back["active_version"], "0.2.0-rc.2");
        assert_eq!(rolled_back["desktop_installed"], false);
        assert!(!install.stable_desktop_entry().exists());
        assert!(!install.desktop_tray_marker_path().exists());
        assert_eq!(backend.read_desktop().unwrap(), None);

        let _ = fs::remove_dir_all(base);
    }
}
