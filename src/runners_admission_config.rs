//! Normal managed-admission configuration (R02).
//!
//! Ordinary enroll never attaches credentials or managed admission. This module
//! owns the fail-closed enable/disable gates behind
//! `AgentCommand::RunnersConfigureAdmission`.

use crate::{
    AdmissionBackendError, CredentialProvider, CredentialReference, DiscoveredLifecycle,
    RegistrationScope, RegistryError, ReservedLabelOwnership, RunnerObservationEvidence,
    RunnerRecord, RunnerRegistryEditor, RESERVED_ADMISSION_LABEL,
    WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
};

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

/// Resolves an opaque credential reference and drops the lease immediately.
/// Never returns or logs secret plaintext.
pub fn prove_credential_resolvable(
    credentials: &mut dyn CredentialProvider,
    reference: &CredentialReference,
) -> Result<(), RegistryError> {
    if !reference.is_valid() || reference.provider != WINDOWS_CREDENTIAL_MANAGER_PROVIDER {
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
    observation: Option<&RunnerObservationEvidence>,
) -> Result<(), RegistryError> {
    let Some(obs) = observation else {
        return Err(RegistryError::ProcessEvidenceIncomplete);
    };
    if !obs.ownership_verified {
        return Err(RegistryError::OwnershipUnverified);
    }
    let incomplete = obs.scm_state == Some(DiscoveredLifecycle::Unknown)
        || obs.listener_state == Some(DiscoveredLifecycle::Unknown)
        || (obs.scm_state.is_none() && obs.listener_state.is_none());
    if incomplete {
        return Err(RegistryError::ProcessEvidenceIncomplete);
    }
    Ok(())
}

pub fn prove_disable_withdrawal_complete(
    was_managed: bool,
    observation: Option<&RunnerObservationEvidence>,
) -> Result<(), RegistryError> {
    if !was_managed {
        return Ok(());
    }
    let Some(obs) = observation else {
        return Err(RegistryError::AdmissionWithdrawalPending);
    };
    if obs.worker_present || obs.selector_observation_unknown || obs.selector_present != Some(false)
    {
        return Err(RegistryError::AdmissionWithdrawalPending);
    }
    Ok(())
}

/// Structural + live enable/disable gates before registry mutation.
pub fn validate_configure_admission(
    editor: &RunnerRegistryEditor,
    local_runner_key: &str,
    managed_admission: bool,
    credential_ref: &Option<CredentialReference>,
    observation: Option<&RunnerObservationEvidence>,
    credentials: &mut dyn CredentialProvider,
    identity: &mut dyn AdmissionIdentityProbe,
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

    if managed_admission {
        let Some(reference) = credential_ref.as_ref() else {
            return Err(RegistryError::AdmissionCredentialMissing);
        };
        if !reference.is_valid() || reference.provider != WINDOWS_CREDENTIAL_MANAGER_PROVIDER {
            return Err(RegistryError::AdmissionCredentialInvalid);
        }
        if editor.registry().active_records().any(|existing| {
            existing.local_runner_key != local_runner_key
                && existing.managed_admission
                && existing.registration_scope == record.registration_scope
        }) {
            return Err(RegistryError::SameScopeManagedAdmissionCollision);
        }
        prove_credential_resolvable(credentials, reference)?;
        prove_local_control_evidence(observation)?;
        identity.prove_exact_runner(
            &record.registration_scope,
            record.runner_id,
            &record.expected_runner_name,
            reference,
        )?;
        Ok(())
    } else {
        prove_disable_withdrawal_complete(record.managed_admission, observation)
    }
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
        };
        editor
            .enroll_with_intent(&candidate, None, false, false)
            .unwrap();
        editor
    }

    fn complete_obs() -> RunnerObservationEvidence {
        RunnerObservationEvidence {
            scm_state: None,
            listener_state: Some(DiscoveredLifecycle::Listening),
            worker_present: false,
            ownership_verified: true,
            selector_present: Some(false),
            selector_observation_unknown: false,
            reason_code: None,
            observed_at_unix_ms: 1,
        }
    }

    #[test]
    fn enable_happy_path_passes_all_gates() {
        let editor = enrolled_editor();
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key").unwrap();
        let obs = complete_obs();
        let mut credentials = OkCredentials;
        let mut identity = OkIdentity;
        validate_configure_admission(
            &editor,
            "key-a",
            true,
            &Some(cred),
            Some(&obs),
            &mut credentials,
            &mut identity,
        )
        .unwrap();
    }

    #[test]
    fn missing_credential_is_refused() {
        let editor = enrolled_editor();
        let mut credentials = MissingCredentials;
        let mut identity = OkIdentity;
        let obs = complete_obs();
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "missing").unwrap();
        let err = validate_configure_admission(
            &editor,
            "key-a",
            true,
            &Some(cred),
            Some(&obs),
            &mut credentials,
            &mut identity,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionCredentialMissing));
    }

    #[test]
    fn scope_mismatch_is_refused() {
        let editor = enrolled_editor();
        let mut credentials = OkCredentials;
        let mut identity = DriftIdentity;
        let obs = complete_obs();
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key").unwrap();
        let err = validate_configure_admission(
            &editor,
            "key-a",
            true,
            &Some(cred),
            Some(&obs),
            &mut credentials,
            &mut identity,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionScopeMismatch));
    }

    #[test]
    fn incomplete_evidence_is_refused() {
        let editor = enrolled_editor();
        let mut credentials = OkCredentials;
        let mut identity = OkIdentity;
        let mut obs = complete_obs();
        obs.listener_state = Some(DiscoveredLifecycle::Unknown);
        let cred =
            CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "fixture-key").unwrap();
        let err = validate_configure_admission(
            &editor,
            "key-a",
            true,
            &Some(cred),
            Some(&obs),
            &mut credentials,
            &mut identity,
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
        let mut credentials = OkCredentials;
        let mut identity = OkIdentity;
        let mut obs = complete_obs();
        obs.selector_present = Some(true);
        let err = validate_configure_admission(
            &editor,
            "key-a",
            false,
            &None,
            Some(&obs),
            &mut credentials,
            &mut identity,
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
        let mut credentials = OkCredentials;
        let mut identity = OkIdentity;
        let mut obs = complete_obs();
        obs.worker_present = true;
        let err = validate_configure_admission(
            &editor,
            "key-a",
            false,
            &None,
            Some(&obs),
            &mut credentials,
            &mut identity,
        )
        .unwrap_err();
        assert!(matches!(err, RegistryError::AdmissionWithdrawalPending));
    }
}
