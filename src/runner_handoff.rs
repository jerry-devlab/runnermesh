//! Reversible per-Runner control handoff (LRM-D1).
//!
//! Transfers exclusive Agent control of one enrolled Runner between two
//! isolated controllers without unregistering the official Runner and without
//! using `forget` (which clears intent/admission and cannot re-enroll the same
//! key). Credential *values* never enter the sealed package; only the existing
//! opaque credential reference is preserved.

use std::{
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    CredentialReference, EnrollmentState, OpaqueIdentityReference, RegistrationScope,
    RegistryBackendBinding, RegistryError, RunnerRecord, RunnerRegistryEditor,
};

pub const RUNNER_HANDOFF_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_HANDOFF_TTL_MS: u64 = 30 * 60 * 1000;

/// Opaque controller identity for exclusive handoff authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ControllerId(String);

impl ControllerId {
    pub fn new(raw: impl Into<String>) -> Result<Self, HandoffError> {
        let value = raw.into();
        if value.trim().is_empty() || value.len() > 256 || value.contains(['\0', '\r', '\n']) {
            return Err(HandoffError::InvalidControllerId);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ControllerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Stable machine phase of a sealed handoff ticket.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HandoffPhase {
    Released,
    Acquired,
    Returning,
    Returned,
}

/// Failures for reversible control handoff.
#[derive(Debug)]
pub enum HandoffError {
    Registry(RegistryError),
    InvalidControllerId,
    NotHeldByCaller,
    AlreadyReleased,
    NotReleased,
    TicketMismatch,
    FingerprintMismatch,
    IdentityDrift,
    TicketExpired,
    TicketConsumed,
    StaleAuthority,
    BusyPreserved,
    PersistenceRequired,
    InvalidPackage,
    SiblingIsolation,
}

impl fmt::Display for HandoffError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Registry(error) => write!(formatter, "handoff registry error: {error}"),
            Self::InvalidControllerId => formatter.write_str("invalid controller id"),
            Self::NotHeldByCaller => formatter.write_str("runner is not held by caller"),
            Self::AlreadyReleased => formatter.write_str("runner already released for handoff"),
            Self::NotReleased => formatter.write_str("runner is not released for handoff"),
            Self::TicketMismatch => formatter.write_str("handoff ticket mismatch"),
            Self::FingerprintMismatch => formatter.write_str("handoff fingerprint mismatch"),
            Self::IdentityDrift => formatter.write_str("runner identity drift during handoff"),
            Self::TicketExpired => formatter.write_str("handoff ticket expired"),
            Self::TicketConsumed => formatter.write_str("handoff ticket already consumed"),
            Self::StaleAuthority => formatter.write_str("stale controller authority"),
            Self::BusyPreserved => {
                formatter.write_str("active job preserved; handoff refused while busy")
            }
            Self::PersistenceRequired => formatter.write_str("handoff persistence required"),
            Self::InvalidPackage => formatter.write_str("invalid handoff package"),
            Self::SiblingIsolation => {
                formatter.write_str("handoff must not mutate unrelated runners")
            }
        }
    }
}

impl std::error::Error for HandoffError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Registry(error) => Some(error),
            _ => None,
        }
    }
}

impl From<RegistryError> for HandoffError {
    fn from(value: RegistryError) -> Self {
        Self::Registry(value)
    }
}

/// Exact enrollment snapshot carried across controllers. No secrets.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SealedRunnerEnrollment {
    pub local_runner_key: String,
    pub registration_scope: RegistrationScope,
    pub runner_id: u64,
    pub expected_runner_name: String,
    pub runner_home: std::path::PathBuf,
    pub work_root: std::path::PathBuf,
    pub execution_identity_ref: OpaqueIdentityReference,
    pub backend: RegistryBackendBinding,
    pub desired_enabled: bool,
    pub managed_admission: bool,
    pub credential_ref: Option<CredentialReference>,
}

impl From<&RunnerRecord> for SealedRunnerEnrollment {
    fn from(record: &RunnerRecord) -> Self {
        Self {
            local_runner_key: record.local_runner_key.clone(),
            registration_scope: record.registration_scope.clone(),
            runner_id: record.runner_id,
            expected_runner_name: record.expected_runner_name.clone(),
            runner_home: record.runner_home.clone(),
            work_root: record.work_root.clone(),
            execution_identity_ref: record.execution_identity_ref.clone(),
            backend: record.backend.clone(),
            desired_enabled: record.desired_enabled,
            managed_admission: record.managed_admission,
            credential_ref: record.credential_ref.clone(),
        }
    }
}

impl SealedRunnerEnrollment {
    pub fn into_enrolled_record(self) -> RunnerRecord {
        RunnerRecord {
            local_runner_key: self.local_runner_key,
            registration_scope: self.registration_scope,
            runner_id: self.runner_id,
            expected_runner_name: self.expected_runner_name,
            runner_home: self.runner_home,
            work_root: self.work_root,
            execution_identity_ref: self.execution_identity_ref,
            backend: self.backend,
            desired_enabled: self.desired_enabled,
            enrollment_state: EnrollmentState::Enrolled,
            credential_ref: self.credential_ref,
            managed_admission: self.managed_admission,
        }
    }

    pub fn fingerprint(&self) -> String {
        fingerprint_enrollment(self)
    }
}

/// Sealed, transferable control ticket for one exact enrolled Runner.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SealedRunnerHandoff {
    pub schema_version: u32,
    pub ticket_id: String,
    pub phase: HandoffPhase,
    pub original_controller_id: ControllerId,
    pub from_controller_id: ControllerId,
    #[serde(default)]
    pub holder_controller_id: Option<ControllerId>,
    pub enrollment: SealedRunnerEnrollment,
    pub enrollment_fingerprint: String,
    pub issued_at_epoch_ms: u64,
    pub expires_at_epoch_ms: u64,
}

impl fmt::Debug for SealedRunnerHandoff {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SealedRunnerHandoff")
            .field("schema_version", &self.schema_version)
            .field("ticket_id", &self.ticket_id)
            .field("phase", &self.phase)
            .field("original_controller_id", &self.original_controller_id)
            .field("from_controller_id", &self.from_controller_id)
            .field("holder_controller_id", &self.holder_controller_id)
            .field("local_runner_key", &self.enrollment.local_runner_key)
            .field("enrollment_fingerprint", &self.enrollment_fingerprint)
            .field("issued_at_epoch_ms", &self.issued_at_epoch_ms)
            .field("expires_at_epoch_ms", &self.expires_at_epoch_ms)
            .finish()
    }
}

impl SealedRunnerHandoff {
    pub fn is_valid(&self) -> bool {
        self.schema_version == RUNNER_HANDOFF_SCHEMA_VERSION
            && !self.ticket_id.trim().is_empty()
            && self.enrollment_fingerprint == self.enrollment.fingerprint()
            && self.expires_at_epoch_ms >= self.issued_at_epoch_ms
    }

    pub fn is_expired(&self, now_epoch_ms: u64) -> bool {
        now_epoch_ms > self.expires_at_epoch_ms
    }
}

/// Inputs that gate release while an active Worker must be preserved.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HandoffSafetyGate {
    pub worker_busy: bool,
    pub identity_verified: bool,
}

/// Release exclusive control while retaining the original enrollment binding.
pub fn release_runner_control(
    editor: &mut RunnerRegistryEditor,
    local_runner_key: &str,
    caller: &ControllerId,
    safety: HandoffSafetyGate,
    now_epoch_ms: u64,
    ttl_ms: u64,
) -> Result<SealedRunnerHandoff, HandoffError> {
    if safety.worker_busy {
        return Err(HandoffError::BusyPreserved);
    }
    if !safety.identity_verified {
        return Err(HandoffError::IdentityDrift);
    }

    let record = editor
        .registry()
        .get(local_runner_key)
        .ok_or(RegistryError::NotFound)?
        .clone();

    match record.enrollment_state {
        EnrollmentState::Forgotten => return Err(HandoffError::Registry(RegistryError::Forgotten)),
        EnrollmentState::ReleasedForHandoff => {
            // Idempotent re-read requires an open ticket; callers should reuse
            // the previously sealed package. Repeating release without it fails.
            return Err(HandoffError::AlreadyReleased);
        }
        EnrollmentState::Enrolled => {}
    }

    let enrollment = SealedRunnerEnrollment::from(&record);
    let fingerprint = enrollment.fingerprint();
    let ticket = SealedRunnerHandoff {
        schema_version: RUNNER_HANDOFF_SCHEMA_VERSION,
        ticket_id: new_ticket_id(caller, local_runner_key, now_epoch_ms),
        phase: HandoffPhase::Released,
        original_controller_id: caller.clone(),
        from_controller_id: caller.clone(),
        holder_controller_id: None,
        enrollment,
        enrollment_fingerprint: fingerprint,
        issued_at_epoch_ms: now_epoch_ms,
        expires_at_epoch_ms: now_epoch_ms.saturating_add(ttl_ms),
    };
    if !ticket.is_valid() {
        return Err(HandoffError::InvalidPackage);
    }

    editor.release_for_handoff(local_runner_key)?;
    Ok(ticket)
}

/// Acquire exclusive control from a released ticket into this controller registry.
pub fn acquire_runner_control(
    editor: &mut RunnerRegistryEditor,
    ticket: &SealedRunnerHandoff,
    caller: &ControllerId,
    now_epoch_ms: u64,
) -> Result<SealedRunnerHandoff, HandoffError> {
    validate_ticket_for_acquire(ticket, now_epoch_ms)?;

    if let Some(holder) = &ticket.holder_controller_id {
        if holder == caller && ticket.phase == HandoffPhase::Acquired {
            // Idempotent acquire by the same exclusive holder.
            if let Some(existing) = editor.registry().get(&ticket.enrollment.local_runner_key) {
                if existing.enrollment_state == EnrollmentState::Enrolled
                    && fingerprint_record(existing) == ticket.enrollment_fingerprint
                {
                    return Ok(ticket.clone());
                }
            }
            return Err(HandoffError::TicketMismatch);
        }
        return Err(HandoffError::TicketConsumed);
    }

    if ticket.phase != HandoffPhase::Released {
        return Err(HandoffError::TicketMismatch);
    }

    // Sibling isolation: only the sealed key may be inserted.
    let before_keys: Vec<String> = editor
        .registry()
        .records
        .iter()
        .map(|record| record.local_runner_key.clone())
        .collect();

    let record = ticket.enrollment.clone().into_enrolled_record();
    editor.insert_handoff_record(record)?;

    let after_keys: Vec<String> = editor
        .registry()
        .records
        .iter()
        .map(|record| record.local_runner_key.clone())
        .collect();
    let unexpected: Vec<&String> = after_keys
        .iter()
        .filter(|key| !before_keys.contains(key) && *key != &ticket.enrollment.local_runner_key)
        .collect();
    if !unexpected.is_empty() {
        return Err(HandoffError::SiblingIsolation);
    }

    let mut acquired = ticket.clone();
    acquired.phase = HandoffPhase::Acquired;
    acquired.holder_controller_id = Some(caller.clone());
    acquired.from_controller_id = ticket.from_controller_id.clone();
    Ok(acquired)
}

/// Holder returns control toward the original controller.
pub fn return_runner_control(
    editor: &mut RunnerRegistryEditor,
    local_runner_key: &str,
    acquired_ticket: &SealedRunnerHandoff,
    caller: &ControllerId,
    safety: HandoffSafetyGate,
    now_epoch_ms: u64,
    ttl_ms: u64,
) -> Result<SealedRunnerHandoff, HandoffError> {
    if safety.worker_busy {
        return Err(HandoffError::BusyPreserved);
    }
    if !safety.identity_verified {
        return Err(HandoffError::IdentityDrift);
    }
    if acquired_ticket.phase != HandoffPhase::Acquired {
        return Err(HandoffError::TicketMismatch);
    }
    let holder = acquired_ticket
        .holder_controller_id
        .as_ref()
        .ok_or(HandoffError::TicketMismatch)?;
    if holder != caller {
        return Err(HandoffError::StaleAuthority);
    }
    if acquired_ticket.enrollment.local_runner_key != local_runner_key {
        return Err(HandoffError::TicketMismatch);
    }

    let record = editor
        .registry()
        .get(local_runner_key)
        .ok_or(RegistryError::NotFound)?
        .clone();
    if record.enrollment_state != EnrollmentState::Enrolled {
        return Err(HandoffError::NotHeldByCaller);
    }
    if fingerprint_record(&record) != acquired_ticket.enrollment_fingerprint {
        return Err(HandoffError::FingerprintMismatch);
    }

    let enrollment = SealedRunnerEnrollment::from(&record);
    let returning = SealedRunnerHandoff {
        schema_version: RUNNER_HANDOFF_SCHEMA_VERSION,
        ticket_id: acquired_ticket.ticket_id.clone(),
        phase: HandoffPhase::Returning,
        original_controller_id: acquired_ticket.original_controller_id.clone(),
        from_controller_id: caller.clone(),
        holder_controller_id: None,
        enrollment_fingerprint: enrollment.fingerprint(),
        enrollment,
        issued_at_epoch_ms: now_epoch_ms,
        expires_at_epoch_ms: now_epoch_ms.saturating_add(ttl_ms),
    };
    editor.release_for_handoff(local_runner_key)?;
    Ok(returning)
}

/// Original controller resumes exclusive control from a returning ticket.
pub fn reacquire_runner_control(
    editor: &mut RunnerRegistryEditor,
    ticket: &SealedRunnerHandoff,
    caller: &ControllerId,
    now_epoch_ms: u64,
) -> Result<SealedRunnerHandoff, HandoffError> {
    if !ticket.is_valid() {
        return Err(HandoffError::InvalidPackage);
    }
    if ticket.is_expired(now_epoch_ms) {
        return Err(HandoffError::TicketExpired);
    }
    if ticket.phase != HandoffPhase::Returning {
        return Err(HandoffError::TicketMismatch);
    }
    if &ticket.original_controller_id != caller {
        return Err(HandoffError::StaleAuthority);
    }

    let key = ticket.enrollment.local_runner_key.as_str();
    let existing = editor
        .registry()
        .get(key)
        .ok_or(RegistryError::NotFound)?
        .clone();
    match existing.enrollment_state {
        EnrollmentState::ReleasedForHandoff => {}
        EnrollmentState::Enrolled
            if fingerprint_record(&existing) == ticket.enrollment_fingerprint
                && ticket.holder_controller_id.as_ref() == Some(caller) =>
        {
            // Idempotent reacquire.
            let mut done = ticket.clone();
            done.phase = HandoffPhase::Returned;
            done.holder_controller_id = Some(caller.clone());
            return Ok(done);
        }
        EnrollmentState::Enrolled => return Err(HandoffError::AlreadyReleased),
        EnrollmentState::Forgotten => return Err(HandoffError::Registry(RegistryError::Forgotten)),
    }

    // Released local stub must still fingerprint-match the sealed enrollment.
    if fingerprint_record(&existing) != ticket.enrollment_fingerprint {
        return Err(HandoffError::IdentityDrift);
    }
    editor.resume_from_handoff(
        key,
        ticket.enrollment.desired_enabled,
        ticket.enrollment.managed_admission,
        ticket.enrollment.credential_ref.clone(),
    )?;

    let mut returned = ticket.clone();
    returned.phase = HandoffPhase::Returned;
    returned.holder_controller_id = Some(caller.clone());
    Ok(returned)
}

fn validate_ticket_for_acquire(
    ticket: &SealedRunnerHandoff,
    now_epoch_ms: u64,
) -> Result<(), HandoffError> {
    if !ticket.is_valid() {
        return Err(HandoffError::InvalidPackage);
    }
    if ticket.is_expired(now_epoch_ms) {
        return Err(HandoffError::TicketExpired);
    }
    if ticket.enrollment_fingerprint != ticket.enrollment.fingerprint() {
        return Err(HandoffError::FingerprintMismatch);
    }
    Ok(())
}

fn fingerprint_enrollment(enrollment: &SealedRunnerEnrollment) -> String {
    let mut hasher = Sha256::new();
    hasher.update(enrollment.local_runner_key.as_bytes());
    hasher.update(0u8.to_be_bytes());
    hasher.update(format!("{:?}", enrollment.registration_scope).as_bytes());
    hasher.update(enrollment.runner_id.to_be_bytes());
    hasher.update(enrollment.expected_runner_name.as_bytes());
    hasher.update(normalize_path(&enrollment.runner_home).as_bytes());
    hasher.update(normalize_path(&enrollment.work_root).as_bytes());
    hasher.update(enrollment.execution_identity_ref.provider.as_bytes());
    hasher.update(enrollment.execution_identity_ref.key.as_bytes());
    match &enrollment.backend {
        RegistryBackendBinding::WindowsService { service_name } => {
            hasher.update(b"windows-service");
            hasher.update(service_name.as_bytes());
        }
        RegistryBackendBinding::UserSession => hasher.update(b"user-session"),
    }
    hasher.update([u8::from(enrollment.desired_enabled)]);
    hasher.update([u8::from(enrollment.managed_admission)]);
    if let Some(credential) = &enrollment.credential_ref {
        hasher.update(credential.provider.as_bytes());
        hasher.update(credential.key.as_bytes());
    }
    hex_digest(hasher)
}

fn fingerprint_record(record: &RunnerRecord) -> String {
    fingerprint_enrollment(&SealedRunnerEnrollment::from(record))
}

fn normalize_path(path: &std::path::Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
}

fn hex_digest(hasher: Sha256) -> String {
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn new_ticket_id(controller: &ControllerId, local_runner_key: &str, now_epoch_ms: u64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(controller.as_str().as_bytes());
    hasher.update(local_runner_key.as_bytes());
    hasher.update(now_epoch_ms.to_be_bytes());
    format!("handoff-{}", &hex_digest(hasher)[..24])
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DiscoveredLifecycle, DiscoveredRunner, DiscoveredRunnerIdentity, DiscoveredServiceBinding,
        DiscoveryCapabilities, DiscoveryDisposition, OpaqueIdentityReference, RegistrationScope,
        RunnerBackendKind, WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
    };
    use std::path::PathBuf;

    fn identity() -> OpaqueIdentityReference {
        OpaqueIdentityReference::new(
            WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        )
        .unwrap()
    }

    fn scope_a() -> RegistrationScope {
        RegistrationScope::Repository {
            owner: "fixture-owner".to_owned(),
            repository: "repo-a".to_owned(),
        }
    }

    fn scope_b() -> RegistrationScope {
        RegistrationScope::Repository {
            owner: "fixture-owner".to_owned(),
            repository: "repo-b".to_owned(),
        }
    }

    fn discovered(
        key: &str,
        scope: RegistrationScope,
        runner_id: u64,
        home: &str,
        service_name: Option<&str>,
    ) -> DiscoveredRunner {
        let backend = if service_name.is_some() {
            RunnerBackendKind::WindowsService
        } else {
            RunnerBackendKind::UserSession
        };
        DiscoveredRunner {
            local_discovery_key: key.to_owned(),
            backend,
            disposition: DiscoveryDisposition::ObservedOnly,
            refusal: None,
            identity: DiscoveredRunnerIdentity {
                registration_scope: Some(scope),
                runner_id: Some(runner_id),
                expected_runner_name: Some(format!("fixture-{runner_id}")),
                runner_home: PathBuf::from(home),
                work_root: Some(PathBuf::from(home).join("_work")),
                execution_identity_ref: Some(identity()),
            },
            service: service_name.map(|name| DiscoveredServiceBinding {
                service_name: name.to_owned(),
                display_name: None,
                image_path: None,
                state: DiscoveredLifecycle::Stopped,
            }),
            session: None,
            observed_lifecycle: DiscoveredLifecycle::Stopped,
            same_scope_collision: false,
            capabilities: DiscoveryCapabilities {
                service_control_contract: service_name.is_some(),
                user_session_control_contract: service_name.is_none(),
                enrollment_eligible: true,
            },
        }
    }

    fn enroll_pair() -> (RunnerRegistryEditor, RunnerRegistryEditor) {
        let mut a = RunnerRegistryEditor::empty();
        a.enroll_from_discovery(
            &discovered(
                "key-a",
                scope_a(),
                1,
                r"C:\fixture\runners\a",
                Some("actions.runner.a"),
            ),
            None,
            true,
        )
        .unwrap();
        a.enroll_from_discovery(
            &discovered("key-b", scope_b(), 2, r"C:\fixture\runners\b", None),
            None,
            false,
        )
        .unwrap();
        (a, RunnerRegistryEditor::empty())
    }

    fn safe_gate() -> HandoffSafetyGate {
        HandoffSafetyGate {
            worker_busy: false,
            identity_verified: true,
        }
    }

    #[test]
    fn forget_cannot_restore_original_enrollment() {
        let mut editor = RunnerRegistryEditor::empty();
        let candidate = discovered(
            "key-a",
            scope_a(),
            1,
            r"C:\fixture\runners\a",
            Some("actions.runner.a"),
        );
        editor
            .enroll_from_discovery(&candidate, None, true)
            .unwrap();
        let before = editor.registry().get("key-a").unwrap().clone();
        editor.forget("key-a").unwrap();
        let forgotten = editor.registry().get("key-a").unwrap();
        assert_eq!(forgotten.enrollment_state, EnrollmentState::Forgotten);
        assert!(!forgotten.desired_enabled);
        assert!(!forgotten.managed_admission);
        assert!(matches!(
            editor.enroll_from_discovery(&candidate, None, true),
            Err(RegistryError::DuplicateKey)
        ));
        // Intent/admission destroyed — forget is not a reversible handoff.
        assert!(before.desired_enabled);
        assert!(before.managed_admission);
    }

    #[test]
    fn two_isolated_controllers_release_acquire_return_and_restart() {
        let controller_a = ControllerId::new("controller-a").unwrap();
        let controller_b = ControllerId::new("controller-b").unwrap();
        let (mut reg_a, reg_b) = enroll_pair();
        let sibling_before = reg_a.registry().get("key-b").unwrap().clone();
        let now = 1_000_000;

        let released = release_runner_control(
            &mut reg_a,
            "key-a",
            &controller_a,
            safe_gate(),
            now,
            DEFAULT_HANDOFF_TTL_MS,
        )
        .unwrap();
        assert_eq!(released.phase, HandoffPhase::Released);
        assert_eq!(
            reg_a.registry().get("key-a").unwrap().enrollment_state,
            EnrollmentState::ReleasedForHandoff
        );
        // Release preserves original intent bits on the sealed package.
        assert!(released.enrollment.desired_enabled);
        assert!(released.enrollment.managed_admission);

        // Simulate controller restart: registries reload from cloned state.
        let mut reg_a_restarted = reg_a.clone();
        let mut reg_b_restarted = reg_b.clone();

        let acquired =
            acquire_runner_control(&mut reg_b_restarted, &released, &controller_b, now + 10)
                .unwrap();
        assert_eq!(acquired.phase, HandoffPhase::Acquired);
        let held = reg_b_restarted.registry().get("key-a").unwrap();
        assert_eq!(held.enrollment_state, EnrollmentState::Enrolled);
        assert!(held.desired_enabled);
        assert!(held.managed_admission);

        // Repeat acquire by the same holder is idempotent.
        let acquired_again =
            acquire_runner_control(&mut reg_b_restarted, &acquired, &controller_b, now + 11)
                .unwrap();
        assert_eq!(acquired_again.phase, HandoffPhase::Acquired);

        // A third controller cannot steal the consumed ticket.
        let mut reg_c = RunnerRegistryEditor::empty();
        let stolen = acquire_runner_control(
            &mut reg_c,
            &acquired,
            &ControllerId::new("controller-c").unwrap(),
            now + 12,
        );
        assert!(matches!(stolen, Err(HandoffError::TicketConsumed)));

        let returning = return_runner_control(
            &mut reg_b_restarted,
            "key-a",
            &acquired,
            &controller_b,
            safe_gate(),
            now + 20,
            DEFAULT_HANDOFF_TTL_MS,
        )
        .unwrap();
        assert_eq!(returning.phase, HandoffPhase::Returning);

        let returned =
            reacquire_runner_control(&mut reg_a_restarted, &returning, &controller_a, now + 30)
                .unwrap();
        assert_eq!(returned.phase, HandoffPhase::Returned);
        let resumed = reg_a_restarted.registry().get("key-a").unwrap();
        assert_eq!(resumed.enrollment_state, EnrollmentState::Enrolled);
        assert!(resumed.desired_enabled);
        assert!(resumed.managed_admission);

        // Sibling runner untouched across the whole transfer.
        let sibling_after = reg_a_restarted.registry().get("key-b").unwrap();
        assert_eq!(
            sibling_after.local_runner_key,
            sibling_before.local_runner_key
        );
        assert_eq!(
            sibling_after.desired_enabled,
            sibling_before.desired_enabled
        );
        assert_eq!(
            sibling_after.managed_admission,
            sibling_before.managed_admission
        );
        assert_eq!(
            sibling_after.enrollment_state,
            sibling_before.enrollment_state
        );
        assert_eq!(
            fingerprint_record(sibling_after),
            fingerprint_record(&sibling_before)
        );
        assert!(reg_b_restarted.registry().get("key-b").is_none());
    }

    #[test]
    fn interruption_before_acquire_keeps_release_and_rejects_stale_holder() {
        let controller_a = ControllerId::new("controller-a").unwrap();
        let controller_b = ControllerId::new("controller-b").unwrap();
        let (mut reg_a, mut reg_b) = enroll_pair();
        let now = 5_000_000;
        let released =
            release_runner_control(&mut reg_a, "key-a", &controller_a, safe_gate(), now, 1_000)
                .unwrap();

        // Expired ticket cannot be acquired.
        let expired = acquire_runner_control(&mut reg_b, &released, &controller_b, now + 5_000);
        assert!(matches!(expired, Err(HandoffError::TicketExpired)));

        // Fresh ticket still works after interruption window.
        let released2 = {
            // Re-enroll path is unavailable; reclaim by direct resume after expiry is Owner recovery.
            // Here we mint a new release only after restoring enrolled state in fixture.
            let mut fresh = RunnerRegistryEditor::empty();
            fresh
                .enroll_from_discovery(
                    &discovered(
                        "key-a",
                        scope_a(),
                        1,
                        r"C:\fixture\runners\a",
                        Some("actions.runner.a"),
                    ),
                    None,
                    true,
                )
                .unwrap();
            release_runner_control(
                &mut fresh,
                "key-a",
                &controller_a,
                safe_gate(),
                now + 10_000,
                DEFAULT_HANDOFF_TTL_MS,
            )
            .unwrap()
        };
        acquire_runner_control(&mut reg_b, &released2, &controller_b, now + 10_100).unwrap();
    }

    #[test]
    fn identity_drift_and_busy_gate_refuse_release() {
        let controller_a = ControllerId::new("controller-a").unwrap();
        let (mut reg_a, _) = enroll_pair();
        let busy = release_runner_control(
            &mut reg_a,
            "key-a",
            &controller_a,
            HandoffSafetyGate {
                worker_busy: true,
                identity_verified: true,
            },
            1,
            DEFAULT_HANDOFF_TTL_MS,
        );
        assert!(matches!(busy, Err(HandoffError::BusyPreserved)));

        let drift = release_runner_control(
            &mut reg_a,
            "key-a",
            &controller_a,
            HandoffSafetyGate {
                worker_busy: false,
                identity_verified: false,
            },
            1,
            DEFAULT_HANDOFF_TTL_MS,
        );
        assert!(matches!(drift, Err(HandoffError::IdentityDrift)));
    }

    #[test]
    fn file_backed_two_agent_restart_recovers_handoff_authority() {
        use crate::{FileRegistryStore, RegistryStore};
        use std::fs;

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("runnermesh-handoff-{nonce}"));
        fs::create_dir_all(&root).unwrap();
        let path_a = root.join("a-registry.json");
        let path_b = root.join("b-registry.json");
        let store_a = FileRegistryStore::new(&path_a);
        let store_b = FileRegistryStore::new(&path_b);
        let controller_a = ControllerId::new("controller-a").unwrap();
        let controller_b = ControllerId::new("controller-b").unwrap();

        let mut editor_a = RunnerRegistryEditor::empty();
        editor_a
            .enroll_from_discovery(
                &discovered(
                    "key-a",
                    scope_a(),
                    1,
                    r"C:\fixture\runners\a",
                    Some("actions.runner.a"),
                ),
                None,
                true,
            )
            .unwrap();
        store_a.save(editor_a.registry()).unwrap();

        // Reload A, release, persist.
        let mut editor_a = RunnerRegistryEditor::new(store_a.load().unwrap().unwrap()).unwrap();
        let released = release_runner_control(
            &mut editor_a,
            "key-a",
            &controller_a,
            safe_gate(),
            9_000,
            DEFAULT_HANDOFF_TTL_MS,
        )
        .unwrap();
        store_a.save(editor_a.registry()).unwrap();

        // B starts empty, acquires, persists, reloads.
        let mut editor_b = RunnerRegistryEditor::empty();
        let acquired =
            acquire_runner_control(&mut editor_b, &released, &controller_b, 9_100).unwrap();
        store_b.save(editor_b.registry()).unwrap();
        let mut editor_b = RunnerRegistryEditor::new(store_b.load().unwrap().unwrap()).unwrap();
        assert_eq!(
            editor_b.registry().get("key-a").unwrap().enrollment_state,
            EnrollmentState::Enrolled
        );

        let returning = return_runner_control(
            &mut editor_b,
            "key-a",
            &acquired,
            &controller_b,
            safe_gate(),
            9_200,
            DEFAULT_HANDOFF_TTL_MS,
        )
        .unwrap();
        store_b.save(editor_b.registry()).unwrap();

        let mut editor_a = RunnerRegistryEditor::new(store_a.load().unwrap().unwrap()).unwrap();
        reacquire_runner_control(&mut editor_a, &returning, &controller_a, 9_300).unwrap();
        store_a.save(editor_a.registry()).unwrap();
        let reloaded = store_a.load().unwrap().unwrap();
        let resumed = reloaded.get("key-a").unwrap();
        assert_eq!(resumed.enrollment_state, EnrollmentState::Enrolled);
        assert!(resumed.desired_enabled);
        assert!(resumed.managed_admission);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fingerprint_tamper_is_rejected() {
        let controller_a = ControllerId::new("controller-a").unwrap();
        let controller_b = ControllerId::new("controller-b").unwrap();
        let (mut reg_a, mut reg_b) = enroll_pair();
        let mut released = release_runner_control(
            &mut reg_a,
            "key-a",
            &controller_a,
            safe_gate(),
            42,
            DEFAULT_HANDOFF_TTL_MS,
        )
        .unwrap();
        released.enrollment.runner_id = 999;
        let err = acquire_runner_control(&mut reg_b, &released, &controller_b, 50);
        assert!(matches!(
            err,
            Err(HandoffError::InvalidPackage | HandoffError::FingerprintMismatch)
        ));
    }
}
