//! Normal managed-admission configuration (R02).
//!
//! Ordinary enroll never attaches credentials or managed admission. This module
//! owns the fail-closed enable/disable gates behind
//! `AgentCommand::RunnersConfigureAdmission`.

use crate::{
    looks_like_secret_token, AdmissionBackendError, CredentialProvider, CredentialReference,
    DiscoveredLifecycle, RegistrationScope, RegistryBackendBinding, RegistryError,
    ReservedLabelOwnership, RunnerRecord, RunnerRegistryEditor, RESERVED_ADMISSION_LABEL,
    WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
};

/// Local evidence consumed by configure-admission enable/disable gates.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigureAdmissionLocalEvidence {
    pub scm_state: Option<DiscoveredLifecycle>,
    pub listener_state: Option<DiscoveredLifecycle>,
    pub worker_present: bool,
    pub ownership_verified: bool,
    pub process_evidence_complete: bool,
    pub selector_present: Option<bool>,
    pub selector_observation_unknown: bool,
    pub remote_busy: Option<bool>,
}

/// Remote exact-runner identity probe used while enabling managed admission.
pub trait AdmissionIdentityProbe {
    fn prove_exact_runner(
        &mut self,
        scope: &RegistrationScope,
        runner_id: u64,
        expected_runner_name: &str,
        credential_ref: &CredentialReference,
    ) -> Result<(), RegistryError>;
}

/// Local `.runner` metadata probe used while enabling managed admission.
pub trait LocalRunnerMetadataProbe {
    fn prove_local_metadata(
        &mut self,
        record: &RunnerRecord,
        credential_ref: &CredentialReference,
    ) -> Result<(), RegistryError>;
}

/// Resolves an opaque credential reference and drops the lease immediately.
/// Never returns or logs secret plaintext.
pub fn prove_credential_resolvable(
    credentials: &mut dyn CredentialProvider,
    reference: &CredentialReference,
) -> Result<(), RegistryError> {
    if !reference.is_valid()
        || !matches!(
            reference.provider.as_str(),
            WINDOWS_CREDENTIAL_MANAGER_PROVIDER | crate::LINUX_PROTECTED_FILE_PROVIDER
        )
        || looks_like_secret_token(&reference.key)
    {
        return Err(RegistryError::AdmissionCredentialInvalid);
    }
    match credentials.resolve(reference) {
        Ok(lease) => {
            drop(lease);
            Ok(())
        }
        Err(AdmissionBackendError::CredentialUnavailable) => {
            Err(RegistryError::AdmissionCredentialMissing)
        }
        Err(AdmissionBackendError::CredentialResolutionFailed)
        | Err(AdmissionBackendError::CredentialMalformed)
        | Err(AdmissionBackendError::AuthenticationFailed) => {
            Err(RegistryError::AdmissionCredentialInvalid)
        }
        Err(_) => Err(RegistryError::AdmissionProbeUnavailable),
    }
}

pub fn prove_local_control_evidence(
    record: &RunnerRecord,
    observation: Option<&ConfigureAdmissionLocalEvidence>,
) -> Result<(), RegistryError> {
    let Some(obs) = observation else {
        return Err(RegistryError::ProcessEvidenceIncomplete);
    };
    if !obs.ownership_verified {
        return Err(RegistryError::OwnershipUnverified);
    }
    if !obs.process_evidence_complete {
        return Err(RegistryError::ProcessEvidenceIncomplete);
    }
    let service_backed = matches!(
        record.backend,
        RegistryBackendBinding::WindowsService { .. }
    );
    let incomplete = obs.listener_state == Some(DiscoveredLifecycle::Unknown)
        || obs.listener_state.is_none()
        || (service_backed
            && (obs.scm_state.is_none() || obs.scm_state == Some(DiscoveredLifecycle::Unknown)));
    if incomplete {
        return Err(RegistryError::ProcessEvidenceIncomplete);
    }
    Ok(())
}

pub fn prove_disable_withdrawal_complete(
    was_managed: bool,
    record: &RunnerRecord,
    observation: Option<&ConfigureAdmissionLocalEvidence>,
) -> Result<(), RegistryError> {
    if !was_managed {
        return Ok(());
    }
    let Some(obs) = observation else {
        return Err(RegistryError::AdmissionWithdrawalPending);
    };
    if obs.selector_observation_unknown || obs.selector_present != Some(false) {
        return Err(RegistryError::AdmissionWithdrawalPending);
    }
    if obs.remote_busy != Some(false) {
        return Err(RegistryError::AdmissionWithdrawalPending);
    }
    if !obs.ownership_verified {
        return Err(RegistryError::OwnershipUnverified);
    }
    if obs.worker_present || !obs.process_evidence_complete {
        return Err(RegistryError::AdmissionWithdrawalPending);
    }
    prove_local_control_evidence(record, Some(obs))?;
    Ok(())
}

/// Structural + live enable/disable gates before registry mutation.
#[allow(clippy::too_many_arguments)]
pub fn validate_configure_admission(
    editor: &RunnerRegistryEditor,
    local_runner_key: &str,
    managed_admission: bool,
    credential_ref: &Option<CredentialReference>,
    observation: Option<&ConfigureAdmissionLocalEvidence>,
    credentials: &mut dyn CredentialProvider,
    identity: &mut dyn AdmissionIdentityProbe,
    local_metadata: &mut dyn LocalRunnerMetadataProbe,
) -> Result<(), RegistryError> {
    let record = editor
        .registry()
        .get(local_runner_key)
        .ok_or(RegistryError::NotFound)?;
    if !record.is_active_enrollment() {
        return Err(RegistryError::Forgotten);
    }
    if !record.is_valid() {
        return Err(RegistryError::InvalidRecord("record failed validation"));
    }

    if !managed_admission {
        if credential_ref.is_some() {
            return Err(RegistryError::AdmissionCredentialInvalid);
        }
        return prove_disable_withdrawal_complete(record.managed_admission, record, observation);
    }

    let Some(reference) = credential_ref.as_ref() else {
        return Err(RegistryError::AdmissionCredentialMissing);
    };
    if !reference.is_valid()
        || !matches!(
            reference.provider.as_str(),
            WINDOWS_CREDENTIAL_MANAGER_PROVIDER | crate::LINUX_PROTECTED_FILE_PROVIDER
        )
        || looks_like_secret_token(&reference.key)
    {
        return Err(RegistryError::AdmissionCredentialInvalid);
    }
    if editor.registry().active_records().any(|existing| {
        existing.local_runner_key != local_runner_key
            && existing.managed_admission
            && existing
                .registration_scope
                .same_scope_as(&record.registration_scope)
    }) {
        return Err(RegistryError::SameScopeManagedAdmissionCollision);
    }
    prove_credential_resolvable(credentials, reference)?;
    prove_local_control_evidence(record, observation)?;
    local_metadata.prove_local_metadata(record, reference)?;
    identity.prove_exact_runner(
        &record.registration_scope,
        record.runner_id,
        &record.expected_runner_name,
        reference,
    )?;
    Ok(())
}

/// Builds the ownership-bearing admission binding used by identity probes.
pub fn admission_binding_for_record(
    record: &RunnerRecord,
    credential_ref: &CredentialReference,
) -> Result<crate::AdmissionBinding, RegistryError> {
    let ownership = Some(ReservedLabelOwnership {
        scope: record.registration_scope.clone(),
        runner_id: record.runner_id,
        label: RESERVED_ADMISSION_LABEL.to_owned(),
    });
    crate::AdmissionBinding::new(
        record.registration_scope.clone(),
        record.runner_id,
        record.expected_runner_name.clone(),
        credential_ref.clone(),
        ownership,
    )
    .map_err(|_| RegistryError::AdmissionCredentialInvalid)
}

/// Maps GitHub admission backend errors onto configure-admission reason codes.
pub fn map_identity_probe_error(error: AdmissionBackendError) -> RegistryError {
    match error {
        AdmissionBackendError::RunnerIdentityDrift | AdmissionBackendError::RunnerNotFound => {
            RegistryError::AdmissionScopeMismatch
        }
        AdmissionBackendError::CredentialUnavailable => RegistryError::AdmissionCredentialMissing,
        AdmissionBackendError::CredentialResolutionFailed
        | AdmissionBackendError::CredentialMalformed
        | AdmissionBackendError::AuthenticationFailed
        | AdmissionBackendError::BindingInvalid => RegistryError::AdmissionCredentialInvalid,
        _ => RegistryError::AdmissionProbeUnavailable,
    }
}

/// Production Windows probe: resolve credential then observe exact runner via REST.
#[cfg(windows)]
pub struct WindowsAdmissionIdentityProbe;

#[cfg(windows)]
impl AdmissionIdentityProbe for WindowsAdmissionIdentityProbe {
    fn prove_exact_runner(
        &mut self,
        scope: &RegistrationScope,
        runner_id: u64,
        expected_runner_name: &str,
        credential_ref: &CredentialReference,
    ) -> Result<(), RegistryError> {
        use crate::AdmissionControlBackend;
        let ownership = Some(ReservedLabelOwnership {
            scope: scope.clone(),
            runner_id,
            label: RESERVED_ADMISSION_LABEL.to_owned(),
        });
        let binding = crate::AdmissionBinding::new(
            scope.clone(),
            runner_id,
            expected_runner_name.to_owned(),
            credential_ref.clone(),
            ownership,
        )
        .map_err(map_identity_probe_error)?;
        let mut backend =
            crate::windows_github_admission_backend(binding).map_err(map_identity_probe_error)?;
        backend
            .observe_admission_selector()
            .map(|_| ())
            .map_err(map_identity_probe_error)
    }
}

/// Production probe: verify on-disk `.runner` still matches the enrolled record.
#[cfg(windows)]
pub struct WindowsLocalRunnerMetadataProbe;

#[cfg(windows)]
impl LocalRunnerMetadataProbe for WindowsLocalRunnerMetadataProbe {
    fn prove_local_metadata(
        &mut self,
        record: &RunnerRecord,
        credential_ref: &CredentialReference,
    ) -> Result<(), RegistryError> {
        crate::runner_observer::verify_enrolled_runner_metadata(record, credential_ref)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        OpaqueIdentityReference, RunnerRegistryEditor, WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
    };
    use std::path::PathBuf;

    struct OkCredentials;
    impl CredentialProvider for OkCredentials {
        fn resolve(
            &mut self,
            _reference: &CredentialReference,
        ) -> Result<crate::CredentialLease, AdmissionBackendError> {
            crate::CredentialLease::from_secret(b"synthetic-token-shape")
                .map_err(|_| AdmissionBackendError::CredentialMalformed)
        }
    }

    struct MissingCredentials;
    impl CredentialProvider for MissingCredentials {
        fn resolve(
            &mut self,
            _reference: &CredentialReference,
        ) -> Result<crate::CredentialLease, AdmissionBackendError> {
            Err(AdmissionBackendError::CredentialUnavailable)
        }
    }

    struct OkIdentity;
    impl AdmissionIdentityProbe for OkIdentity {
        fn prove_exact_runner(
            &mut self,
            _scope: &RegistrationScope,
            _runner_id: u64,
            _expected_runner_name: &str,
            _credential_ref: &CredentialReference,
        ) -> Result<(), RegistryError> {
            Ok(())
        }
    }

    struct DriftIdentity;
    impl AdmissionIdentityProbe for DriftIdentity {
        fn prove_exact_runner(
            &mut self,
            _scope: &RegistrationScope,
            _runner_id: u64,
            _expected_runner_name: &str,
            _credential_ref: &CredentialReference,
        ) -> Result<(), RegistryError> {
            Err(RegistryError::AdmissionScopeMismatch)
        }
    }

    struct OkMetadata;
    impl LocalRunnerMetadataProbe for OkMetadata {
        fn prove_local_metadata(
            &mut self,
            _record: &RunnerRecord,
            _credential_ref: &CredentialReference,
        ) -> Result<(), RegistryError> {
            Ok(())
        }
    }

    struct StaleMetadata;
    impl LocalRunnerMetadataProbe for StaleMetadata {
        fn prove_local_metadata(
            &mut self,
            _record: &RunnerRecord,
            _credential_ref: &CredentialReference,
        ) -> Result<(), RegistryError> {
            Err(RegistryError::AdmissionScopeMismatch)
        }
    }

    fn enrolled_editor() -> RunnerRegistryEditor {
        use crate::{
            DiscoveredRunner, DiscoveredRunnerIdentity, DiscoveryCapabilities,
            DiscoveryDisposition, RunnerBackendKind,
        };
        let mut editor = RunnerRegistryEditor::empty();
        let candidate = DiscoveredRunner {
            local_discovery_key: "key-a".to_owned(),
            backend: RunnerBackendKind::UserSession,
            disposition: DiscoveryDisposition::ObservedOnly,
            refusal: None,
            identity: DiscoveredRunnerIdentity {
                registration_scope: Some(RegistrationScope::Repository {
                    owner: "fixture-owner".to_owned(),
                    repository: "repo-a".to_owned(),
                }),
                runner_id: Some(7),
                expected_runner_name: Some("fixture-7".to_owned()),
                runner_home: PathBuf::from(r"C:\fixture\a"),
                work_root: Some(PathBuf::from(r"C:\fixture\a\_work")),
                execution_identity_ref: Some(
                    OpaqueIdentityReference::new(
                        WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
                        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    )
                    .unwrap(),
                ),
            },
            service: None,
            session: None,
            observed_lifecycle: DiscoveredLifecycle::Stopped,
            same_scope_collision: false,
            capabilities: DiscoveryCapabilities {
                service_control_contract: false,
                user_session_control_contract: true,
                enrollment_eligible: true,
            },
            process_evidence_complete: true,
        };
        editor
            .enroll_with_intent(&candidate, None, false, false)
            .unwrap();
        editor
    }

    fn complete_obs() -> ConfigureAdmissionLocalEvidence {
        ConfigureAdmissionLocalEvidence {
            scm_state: None,
            listener_state: Some(DiscoveredLifecycle::Listening),
            worker_present: false,
            ownership_verified: true,
            process_evidence_complete: true,
            selector_present: Some(false),
            selector_observation_unknown: false,
            remote_busy: Some(false),
        }
    }

    fn validate(
        editor: &RunnerRegistryEditor,
        managed: bool,
        cred: Option<CredentialReference>,
        obs: Option<&ConfigureAdmissionLocalEvidence>,
        credentials: &mut dyn CredentialProvider,
        identity: &mut dyn AdmissionIdentityProbe,
        metadata: &mut dyn LocalRunnerMetadataProbe,
    ) -> Result<(), RegistryError> {
        validate_configure_admission(
            editor,
            "key-a",
            managed,
            &cred,
            obs,
            credentials,
            identity,
            metadata,
        )
    }

    #[test]
    fn enable_happy_path_passes_all_gates() {
        let editor = enrolled_editor();
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key").unwrap();
        let obs = complete_obs();
        validate(
            &editor,
            true,
            Some(cred),
            Some(&obs),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap();
    }

    #[test]
    fn missing_credential_is_refused() {
        let editor = enrolled_editor();
        let obs = complete_obs();
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "missing").unwrap();
        let err = validate(
            &editor,
            true,
            Some(cred),
            Some(&obs),
            &mut MissingCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionCredentialMissing));
    }

    #[test]
    fn scope_mismatch_is_refused() {
        let editor = enrolled_editor();
        let obs = complete_obs();
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key").unwrap();
        let err = validate(
            &editor,
            true,
            Some(cred),
            Some(&obs),
            &mut OkCredentials,
            &mut DriftIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionScopeMismatch));
    }

    #[test]
    fn stale_local_metadata_is_refused() {
        let editor = enrolled_editor();
        let obs = complete_obs();
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key").unwrap();
        let err = validate(
            &editor,
            true,
            Some(cred),
            Some(&obs),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut StaleMetadata,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionScopeMismatch));
    }

    #[test]
    fn incomplete_evidence_is_refused() {
        let editor = enrolled_editor();
        let mut obs = complete_obs();
        obs.listener_state = Some(DiscoveredLifecycle::Unknown);
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key").unwrap();
        let err = validate(
            &editor,
            true,
            Some(cred),
            Some(&obs),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::ProcessEvidenceIncomplete));
    }

    #[test]
    fn unfinished_withdrawal_is_refused() {
        let mut editor = enrolled_editor();
        editor
            .configure_managed_admission(
                "key-a",
                true,
                Some(
                    CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key")
                        .unwrap(),
                ),
            )
            .unwrap();
        let mut obs = complete_obs();
        obs.selector_present = Some(true);
        let err = validate(
            &editor,
            false,
            None,
            Some(&obs),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionWithdrawalPending));
    }

    #[test]
    fn busy_worker_blocks_disable() {
        let mut editor = enrolled_editor();
        editor
            .configure_managed_admission(
                "key-a",
                true,
                Some(
                    CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key")
                        .unwrap(),
                ),
            )
            .unwrap();
        let mut obs = complete_obs();
        obs.worker_present = true;
        let err = validate(
            &editor,
            false,
            None,
            Some(&obs),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionWithdrawalPending));
    }

    #[test]
    fn failed_scm_query_refuses_disable_even_when_selector_absent() {
        use crate::{
            DiscoveredRunner, DiscoveredRunnerIdentity, DiscoveredServiceBinding,
            DiscoveryCapabilities, DiscoveryDisposition, RunnerBackendKind,
        };
        let mut editor = RunnerRegistryEditor::empty();
        let candidate = DiscoveredRunner {
            local_discovery_key: "svc-a".to_owned(),
            backend: RunnerBackendKind::WindowsService,
            disposition: DiscoveryDisposition::ObservedOnly,
            refusal: None,
            identity: DiscoveredRunnerIdentity {
                registration_scope: Some(RegistrationScope::Repository {
                    owner: "fixture-owner".to_owned(),
                    repository: "repo-svc".to_owned(),
                }),
                runner_id: Some(9),
                expected_runner_name: Some("fixture-9".to_owned()),
                runner_home: PathBuf::from(r"C:\fixture\svc"),
                work_root: Some(PathBuf::from(r"C:\fixture\svc\_work")),
                execution_identity_ref: Some(
                    OpaqueIdentityReference::new(
                        WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
                        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    )
                    .unwrap(),
                ),
            },
            service: Some(DiscoveredServiceBinding {
                service_name: "fixture.svc.a".to_owned(),
                display_name: None,
                image_path: None,
                state: DiscoveredLifecycle::Stopped,
            }),
            session: None,
            observed_lifecycle: DiscoveredLifecycle::Stopped,
            same_scope_collision: false,
            capabilities: DiscoveryCapabilities {
                service_control_contract: true,
                user_session_control_contract: false,
                enrollment_eligible: true,
            },
            process_evidence_complete: true,
        };
        editor
            .enroll_with_intent(&candidate, None, false, false)
            .unwrap();
        editor
            .configure_managed_admission(
                "svc-a",
                true,
                Some(
                    CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key")
                        .unwrap(),
                ),
            )
            .unwrap();
        let obs = ConfigureAdmissionLocalEvidence {
            scm_state: Some(DiscoveredLifecycle::Unknown),
            listener_state: Some(DiscoveredLifecycle::Stopped),
            worker_present: false,
            ownership_verified: false,
            process_evidence_complete: false,
            selector_present: Some(false),
            selector_observation_unknown: false,
            remote_busy: Some(false),
        };
        let err = validate_configure_admission(
            &editor,
            "svc-a",
            false,
            &None,
            Some(&obs),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            RegistryError::OwnershipUnverified | RegistryError::ProcessEvidenceIncomplete
        ));
    }

    #[test]
    fn credential_ref_on_disable_is_rejected() {
        let mut editor = enrolled_editor();
        editor
            .configure_managed_admission(
                "key-a",
                true,
                Some(
                    CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key")
                        .unwrap(),
                ),
            )
            .unwrap();
        let obs = complete_obs();
        let err = validate(
            &editor,
            false,
            Some(
                CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "other-key").unwrap(),
            ),
            Some(&obs),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionCredentialInvalid));
    }

    #[test]
    fn pat_shaped_credential_key_is_rejected() {
        let ghp_example = ["ghp", "example_key"].join("_");
        let github_pat_example = ["github", "pat", "example_key"].join("_");
        assert!(looks_like_secret_token(&ghp_example));
        assert!(looks_like_secret_token(&github_pat_example));
        assert!(
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, &ghp_example).is_err()
        );
    }

    #[test]
    fn busy_with_incomplete_process_evidence_refuses_enable() {
        let editor = enrolled_editor();
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key").unwrap();
        let mut obs = complete_obs();
        obs.listener_state = Some(DiscoveredLifecycle::Busy);
        obs.worker_present = true;
        obs.process_evidence_complete = false;
        let err = validate(
            &editor,
            true,
            Some(cred),
            Some(&obs),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::ProcessEvidenceIncomplete));
    }

    #[test]
    fn remote_busy_or_unknown_refuses_disable() {
        let mut editor = enrolled_editor();
        editor
            .configure_managed_admission(
                "key-a",
                true,
                Some(
                    CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key")
                        .unwrap(),
                ),
            )
            .unwrap();
        let mut busy = complete_obs();
        busy.remote_busy = Some(true);
        let err = validate(
            &editor,
            false,
            None,
            Some(&busy),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionWithdrawalPending));

        let mut unknown = complete_obs();
        unknown.remote_busy = None;
        let err = validate(
            &editor,
            false,
            None,
            Some(&unknown),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionWithdrawalPending));
    }

    #[test]
    fn case_insensitive_scope_collision_refuses_second_enable() {
        use crate::{
            DiscoveredRunner, DiscoveredRunnerIdentity, DiscoveryCapabilities,
            DiscoveryDisposition, RunnerBackendKind,
        };
        let mut editor = RunnerRegistryEditor::empty();
        let make = |key: &str, owner: &str, repo: &str, id: u64, home: &str| DiscoveredRunner {
            local_discovery_key: key.to_owned(),
            backend: RunnerBackendKind::UserSession,
            disposition: DiscoveryDisposition::ObservedOnly,
            refusal: None,
            identity: DiscoveredRunnerIdentity {
                registration_scope: Some(RegistrationScope::Repository {
                    owner: owner.to_owned(),
                    repository: repo.to_owned(),
                }),
                runner_id: Some(id),
                expected_runner_name: Some(format!("fixture-{id}")),
                runner_home: PathBuf::from(home),
                work_root: Some(PathBuf::from(format!("{home}\\_work"))),
                execution_identity_ref: Some(
                    OpaqueIdentityReference::new(
                        WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
                        "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
                    )
                    .unwrap(),
                ),
            },
            service: None,
            session: None,
            observed_lifecycle: DiscoveredLifecycle::Stopped,
            same_scope_collision: false,
            capabilities: DiscoveryCapabilities {
                service_control_contract: false,
                user_session_control_contract: true,
                enrollment_eligible: true,
            },
            process_evidence_complete: true,
        };
        editor
            .enroll_with_intent(
                &make("mixed-a", "Owner", "Repo", 21, r"C:\fixture\mixed-a"),
                None,
                false,
                false,
            )
            .unwrap();
        editor
            .enroll_with_intent(
                &make("mixed-b", "owner", "repo", 22, r"C:\fixture\mixed-b"),
                None,
                false,
                false,
            )
            .unwrap();
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key").unwrap();
        let obs = complete_obs();
        validate_configure_admission(
            &editor,
            "mixed-a",
            true,
            &Some(cred.clone()),
            Some(&obs),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap();
        editor
            .configure_managed_admission("mixed-a", true, Some(cred.clone()))
            .unwrap();
        let err = validate_configure_admission(
            &editor,
            "mixed-b",
            true,
            &Some(cred),
            Some(&obs),
            &mut OkCredentials,
            &mut OkIdentity,
            &mut OkMetadata,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            RegistryError::SameScopeManagedAdmissionCollision
        ));
    }
}
