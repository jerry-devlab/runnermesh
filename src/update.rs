//! Sandboxed update staging, activation and deterministic rollback recovery.
//!
//! The coordinator consumes a typed safe-point observation; it never observes,
//! schedules, signals or terminates a GitHub runner Worker.

use std::{
    collections::BTreeMap,
    fmt, fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    installation::{atomic_write, is_reparse_point},
    InstallError, Installation,
};

pub const UPDATE_SCHEMA_VERSION: u32 = 1;
const TRANSACTION_FILE: &str = "update-transaction.json";
const RECEIPT_FILE: &str = "update-receipt.json";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateRequest {
    pub version: String,
    pub payload: PathBuf,
    pub expected_payload_sha256: String,
    pub compatible: bool,
}

impl UpdateRequest {
    pub fn new(
        version: impl Into<String>,
        payload: impl Into<PathBuf>,
        expected_payload_sha256: impl Into<String>,
        compatible: bool,
    ) -> Self {
        Self {
            version: version.into(),
            payload: payload.into(),
            expected_payload_sha256: expected_payload_sha256.into(),
            compatible,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UpdatePhase {
    Intent,
    ReadyToActivate,
    DeferredForActiveJob,
    Switched,
    Committed,
    RolledBack,
    RecoveredRollback,
}

impl UpdatePhase {
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::Committed | Self::RolledBack | Self::RecoveredRollback
        )
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateTransaction {
    pub schema_version: u32,
    pub transaction_id: String,
    pub previous_version: String,
    pub requested_version: String,
    pub payload_sha256: String,
    pub phase: UpdatePhase,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum UpdateOutcome {
    Committed,
    RolledBack,
    DeferredForActiveJob,
    RecoveredStaged,
    RecoveredRollback,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateReceipt {
    pub schema_version: u32,
    pub transaction_id: String,
    pub outcome: UpdateOutcome,
    pub active_version: String,
    pub poststate_reconciled: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReconcileReceipt {
    pub transaction_id: String,
    pub outcome: UpdateOutcome,
    pub active_version: String,
}

/// The update layer's only active-work input. `Unknown` fails closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SafePointObservation {
    Idle,
    ActiveBoundWork,
    Unknown,
}

/// A supplied health result; this source component does not launch a process.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HealthObservation {
    Healthy,
    Unhealthy(String),
    Unknown,
}

#[derive(Clone, Debug)]
pub struct UpdateCoordinator {
    installation: Installation,
}

impl UpdateCoordinator {
    pub fn new(installation: Installation) -> Self {
        Self { installation }
    }

    pub fn installation(&self) -> &Installation {
        &self.installation
    }

    pub fn transaction(&self) -> Result<Option<UpdateTransaction>, UpdateError> {
        let transaction = self.read_json(self.transaction_path())?;
        if let Some(value) = &transaction {
            validate_transaction(value)?;
        }
        Ok(transaction)
    }

    pub fn receipt(&self) -> Result<Option<UpdateReceipt>, UpdateError> {
        let receipt = self.read_json(self.receipt_path())?;
        if let Some(value) = &receipt {
            validate_receipt(value)?;
        }
        Ok(receipt)
    }

    /// `INTENT` is persisted before the immutable slot is written; only a
    /// verified slot advances the durable journal to `READY_TO_ACTIVATE`.
    pub fn stage(&self, request: &UpdateRequest) -> Result<UpdateTransaction, UpdateError> {
        self.stage_with_hooks(request, || {}, || Ok(()))
    }

    #[cfg(test)]
    fn stage_with_verification_hook(
        &self,
        request: &UpdateRequest,
        after_first_digest: impl FnOnce(),
    ) -> Result<UpdateTransaction, UpdateError> {
        self.stage_with_hooks(request, after_first_digest, || Ok(()))
    }

    fn stage_with_hooks(
        &self,
        request: &UpdateRequest,
        after_first_digest: impl FnOnce(),
        after_install: impl FnOnce() -> Result<(), UpdateError>,
    ) -> Result<UpdateTransaction, UpdateError> {
        validate_update_version(&request.version)?;
        if !request.compatible {
            return Err(UpdateError::Incompatible);
        }
        let actual = payload_sha256(&request.payload)?;
        if actual != request.expected_payload_sha256 {
            return Err(UpdateError::ChecksumMismatch {
                expected: request.expected_payload_sha256.clone(),
                actual,
            });
        }
        self.ensure_no_inflight_transaction()?;
        let state = self.installation.state()?;
        let previous = state.active_version.ok_or(UpdateError::NoPreviousVersion)?;
        if previous == request.version {
            return Err(UpdateError::SameVersion(request.version.clone()));
        }
        if let Some(existing) = state.versions.get(&request.version) {
            if crate::installation::manifest_payload_sha256(existing)
                != request.expected_payload_sha256
            {
                return Err(UpdateError::VersionAlreadyInstalled(
                    request.version.clone(),
                ));
            }
        }
        let mut transaction = UpdateTransaction {
            schema_version: UPDATE_SCHEMA_VERSION,
            transaction_id: unique_transaction_id(),
            previous_version: previous,
            requested_version: request.version.clone(),
            payload_sha256: actual,
            phase: UpdatePhase::Intent,
        };
        self.write_transaction(&transaction)?;
        after_first_digest();
        match self.installation.install_with_payload_sha256(
            &request.version,
            &request.payload,
            &request.expected_payload_sha256,
        ) {
            Ok(_) => {}
            Err(InstallError::PayloadChecksumMismatch { expected, actual }) => {
                let active = self.active_version()?;
                if active != transaction.previous_version {
                    return Err(UpdateError::ActiveVersionDrift {
                        expected: transaction.previous_version,
                        actual: active,
                    });
                }
                transaction.phase = UpdatePhase::RecoveredRollback;
                self.write_transaction(&transaction)?;
                self.write_receipt(
                    &transaction,
                    UpdateOutcome::RecoveredRollback,
                    &transaction.previous_version,
                )?;
                return Err(UpdateError::ChecksumMismatch { expected, actual });
            }
            Err(error) => return Err(error.into()),
        }
        after_install()?;
        transaction.phase = UpdatePhase::ReadyToActivate;
        self.write_transaction(&transaction)?;
        Ok(transaction)
    }

    /// Prepares a durable activation transaction for an already-installed,
    /// ledger-verified immutable slot (either a staged upgrade slot or a
    /// retained rollback slot). Refuses active in-flight transactions, missing
    /// slots, same-version no-ops, or drifted slot payloads.
    pub fn begin_installed_activation(
        &self,
        target_version: &str,
    ) -> Result<UpdateTransaction, UpdateError> {
        validate_update_version(target_version)?;
        self.ensure_no_inflight_transaction()?;
        let state = self.installation.state()?;
        let previous = state.active_version.ok_or(UpdateError::NoPreviousVersion)?;
        if previous == target_version {
            return Err(UpdateError::SameVersion(target_version.to_owned()));
        }
        let manifest = state
            .versions
            .get(target_version)
            .ok_or_else(|| InstallError::UnknownVersion(target_version.to_owned()))?;
        let payload_sha256 = crate::installation::manifest_payload_sha256(manifest);
        let mut transaction = UpdateTransaction {
            schema_version: UPDATE_SCHEMA_VERSION,
            transaction_id: unique_transaction_id(),
            previous_version: previous,
            requested_version: target_version.to_owned(),
            payload_sha256: payload_sha256.clone(),
            phase: UpdatePhase::Intent,
        };
        self.write_transaction(&transaction)?;
        let verified_digest = self
            .installation
            .installed_payload_sha256(target_version)?
            .ok_or_else(|| InstallError::UnknownVersion(target_version.to_owned()))?;
        if verified_digest != payload_sha256 {
            transaction.phase = UpdatePhase::RecoveredRollback;
            self.write_transaction(&transaction)?;
            self.write_receipt(
                &transaction,
                UpdateOutcome::RecoveredRollback,
                &transaction.previous_version,
            )?;
            return Err(UpdateError::ChecksumMismatch {
                expected: payload_sha256,
                actual: verified_digest,
            });
        }
        transaction.phase = UpdatePhase::ReadyToActivate;
        self.write_transaction(&transaction)?;
        Ok(transaction)
    }

    /// Executes a durable activation (or rollback) to an already-installed,
    /// ledger-verified immutable slot. Resumes a matching deferred/ready
    /// transaction, reconciles an interrupted non-terminal transaction back to
    /// its safe state before beginning a new transaction, and enforces
    /// active-job deferral and health checks.
    pub fn activate_installed_slot(
        &self,
        target_version: &str,
        safe_point: SafePointObservation,
        health: HealthObservation,
    ) -> Result<UpdateReceipt, UpdateError> {
        self.activate_installed_slot_with_health_check(target_version, safe_point, |_, _| {
            health.clone()
        })
    }

    /// Executes a durable activation (or rollback) to an already-installed,
    /// ledger-verified immutable slot and evaluates `verify_health` AFTER the
    /// slot switch commits to `Switched` so the `Committed` receipt is bound to
    /// an actual postcondition check (rolling back cleanly on failure).
    pub fn activate_installed_slot_with_health_check(
        &self,
        target_version: &str,
        safe_point: SafePointObservation,
        verify_health: impl FnOnce(&Installation, &str) -> HealthObservation,
    ) -> Result<UpdateReceipt, UpdateError> {
        validate_update_version(target_version)?;
        if let Some(existing) = self.transaction()? {
            if !existing.phase.terminal() {
                if matches!(
                    existing.phase,
                    UpdatePhase::ReadyToActivate | UpdatePhase::DeferredForActiveJob
                ) && existing.requested_version == target_version
                {
                    let active = self.active_version()?;
                    if active != existing.previous_version {
                        return Err(UpdateError::ActiveVersionDrift {
                            expected: existing.previous_version,
                            actual: active,
                        });
                    }
                    let actual_digest = self
                        .installation
                        .installed_payload_sha256(target_version)?
                        .ok_or_else(|| InstallError::UnknownVersion(target_version.to_owned()))?;
                    if actual_digest != existing.payload_sha256 {
                        return Err(UpdateError::ChecksumMismatch {
                            expected: existing.payload_sha256,
                            actual: actual_digest,
                        });
                    }
                    return self.activate_with_health_check(safe_point, verify_health);
                }
                if safe_point != SafePointObservation::Idle {
                    return Err(UpdateError::UnreconciledTransaction(existing.phase));
                }
                let recovered = self.reconcile()?;
                if recovered.outcome == UpdateOutcome::RecoveredStaged {
                    let current_tx = self.transaction()?.ok_or(UpdateError::NoTransaction)?;
                    if current_tx.requested_version == target_version {
                        return self.activate_with_health_check(safe_point, verify_health);
                    }
                    return Err(UpdateError::UnreconciledTransaction(current_tx.phase));
                }
            }
        }
        let _ = self.begin_installed_activation(target_version)?;
        self.activate_with_health_check(safe_point, verify_health)
    }

    /// Activates only at a supplied idle safe point. An active job produces a
    /// durable deferral and no process-control action of any kind.
    pub fn activate(
        &self,
        safe_point: SafePointObservation,
        health: HealthObservation,
    ) -> Result<UpdateReceipt, UpdateError> {
        self.activate_with_health_check(safe_point, |_, _| health.clone())
    }

    /// Activates at a verified idle safe point and runs `verify_health` AFTER
    /// switching the active slot so commit receipts reflect real postcondition
    /// verification.
    pub fn activate_with_health_check(
        &self,
        safe_point: SafePointObservation,
        verify_health: impl FnOnce(&Installation, &str) -> HealthObservation,
    ) -> Result<UpdateReceipt, UpdateError> {
        let mut transaction = self.transaction()?.ok_or(UpdateError::NoTransaction)?;
        if !matches!(
            transaction.phase,
            UpdatePhase::ReadyToActivate | UpdatePhase::DeferredForActiveJob
        ) {
            return Err(UpdateError::UnexpectedPhase(transaction.phase));
        }
        match safe_point {
            SafePointObservation::Unknown => return Err(UpdateError::SafePointUnknown),
            SafePointObservation::ActiveBoundWork => {
                transaction.phase = UpdatePhase::DeferredForActiveJob;
                self.write_transaction(&transaction)?;
                return self.write_receipt(
                    &transaction,
                    UpdateOutcome::DeferredForActiveJob,
                    &transaction.previous_version,
                );
            }
            SafePointObservation::Idle => {}
        }
        if transaction.phase == UpdatePhase::DeferredForActiveJob {
            transaction.phase = UpdatePhase::ReadyToActivate;
            self.write_transaction(&transaction)?;
        }
        self.installation
            .select_active(&transaction.requested_version)?;
        transaction.phase = UpdatePhase::Switched;
        self.write_transaction(&transaction)?;
        let health = verify_health(&self.installation, &transaction.requested_version);
        if health != HealthObservation::Healthy {
            self.installation
                .select_active(&transaction.previous_version)?;
            transaction.phase = UpdatePhase::RolledBack;
            self.write_transaction(&transaction)?;
            return self.write_receipt(
                &transaction,
                UpdateOutcome::RolledBack,
                &transaction.previous_version,
            );
        }
        transaction.phase = UpdatePhase::Committed;
        self.write_transaction(&transaction)?;
        self.write_receipt(
            &transaction,
            UpdateOutcome::Committed,
            &transaction.requested_version,
        )
    }

    /// A nonterminal journal is an interruption. Reconciliation returns to the
    /// known previous slot, but refuses third-party active-version drift or a
    /// damaged/missing owned slot.
    pub fn reconcile(&self) -> Result<ReconcileReceipt, UpdateError> {
        let _ = self.installation.reconcile_pending_transaction()?;
        let mut transaction = self.transaction()?.ok_or(UpdateError::NoTransaction)?;
        let current = self.active_version()?;
        if transaction.phase.terminal() {
            let expected = if transaction.phase == UpdatePhase::Committed {
                &transaction.requested_version
            } else {
                &transaction.previous_version
            };
            if &current != expected {
                return Err(UpdateError::ActiveVersionDrift {
                    expected: expected.clone(),
                    actual: current,
                });
            }
            let outcome = match transaction.phase {
                UpdatePhase::Committed => UpdateOutcome::Committed,
                UpdatePhase::RolledBack => UpdateOutcome::RolledBack,
                UpdatePhase::RecoveredRollback => UpdateOutcome::RecoveredRollback,
                _ => unreachable!("terminal update phase matched above"),
            };
            self.ensure_terminal_receipt(&transaction, outcome, expected)?;
            return Ok(ReconcileReceipt {
                transaction_id: transaction.transaction_id,
                outcome,
                active_version: expected.clone(),
            });
        }
        if current != transaction.previous_version && current != transaction.requested_version {
            return Err(UpdateError::ActiveVersionDrift {
                expected: transaction.previous_version,
                actual: current,
            });
        }
        if transaction.phase == UpdatePhase::Intent
            && current == transaction.previous_version
            && self
                .installation
                .installed_payload_sha256(&transaction.requested_version)?
                .as_deref()
                == Some(transaction.payload_sha256.as_str())
        {
            transaction.phase = UpdatePhase::ReadyToActivate;
            self.write_transaction(&transaction)?;
            self.write_receipt(
                &transaction,
                UpdateOutcome::RecoveredStaged,
                &transaction.previous_version,
            )?;
            return Ok(ReconcileReceipt {
                transaction_id: transaction.transaction_id,
                outcome: UpdateOutcome::RecoveredStaged,
                active_version: transaction.previous_version,
            });
        }
        if current != transaction.previous_version {
            self.installation
                .select_active(&transaction.previous_version)?;
        }
        transaction.phase = UpdatePhase::RecoveredRollback;
        self.write_transaction(&transaction)?;
        self.write_receipt(
            &transaction,
            UpdateOutcome::RecoveredRollback,
            &transaction.previous_version,
        )?;
        Ok(ReconcileReceipt {
            transaction_id: transaction.transaction_id,
            outcome: UpdateOutcome::RecoveredRollback,
            active_version: transaction.previous_version,
        })
    }

    pub fn clear_terminal_journal(&self) -> Result<bool, UpdateError> {
        let Some(transaction) = self.transaction()? else {
            return Ok(false);
        };
        if !transaction.phase.terminal() {
            return Err(UpdateError::UnreconciledTransaction(transaction.phase));
        }
        for path in [self.transaction_path(), self.receipt_path()] {
            if is_reparse_point(&path)
                .map_err(|error| UpdateError::DamagedJournal(error.to_string()))?
            {
                return Err(UpdateError::DamagedJournal(format!(
                    "refusing reparse journal {}",
                    path.display()
                )));
            }
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(UpdateError::io(error)),
            }
        }
        Ok(true)
    }

    fn ensure_no_inflight_transaction(&self) -> Result<(), UpdateError> {
        if let Some(transaction) = self.transaction()? {
            if !transaction.phase.terminal() {
                return Err(UpdateError::UnreconciledTransaction(transaction.phase));
            }
        }
        Ok(())
    }

    fn active_version(&self) -> Result<String, UpdateError> {
        self.installation
            .state()?
            .active_version
            .ok_or(UpdateError::NoPreviousVersion)
    }

    fn transaction_path(&self) -> PathBuf {
        self.installation.state_dir().join(TRANSACTION_FILE)
    }

    fn receipt_path(&self) -> PathBuf {
        self.installation.state_dir().join(RECEIPT_FILE)
    }

    fn read_json<T>(&self, path: PathBuf) -> Result<Option<T>, UpdateError>
    where
        T: for<'a> Deserialize<'a>,
    {
        if is_reparse_point(&path)
            .map_err(|error| UpdateError::DamagedJournal(error.to_string()))?
        {
            return Err(UpdateError::DamagedJournal(format!(
                "refusing reparse journal {}",
                path.display()
            )));
        }
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| UpdateError::DamagedJournal(error.to_string())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(UpdateError::io(error)),
        }
    }

    fn write_transaction(&self, transaction: &UpdateTransaction) -> Result<(), UpdateError> {
        validate_transaction(transaction)?;
        self.write_json(self.transaction_path(), transaction)
    }

    fn write_receipt(
        &self,
        transaction: &UpdateTransaction,
        outcome: UpdateOutcome,
        active_version: &str,
    ) -> Result<UpdateReceipt, UpdateError> {
        let receipt = UpdateReceipt {
            schema_version: UPDATE_SCHEMA_VERSION,
            transaction_id: transaction.transaction_id.clone(),
            outcome,
            active_version: active_version.to_owned(),
            poststate_reconciled: true,
        };
        self.write_json(self.receipt_path(), &receipt)?;
        Ok(receipt)
    }

    fn ensure_terminal_receipt(
        &self,
        transaction: &UpdateTransaction,
        outcome: UpdateOutcome,
        active_version: &str,
    ) -> Result<(), UpdateError> {
        if let Some(receipt) = self.receipt()? {
            if receipt.transaction_id == transaction.transaction_id
                && receipt.outcome == outcome
                && receipt.active_version == active_version
                && receipt.poststate_reconciled
            {
                return Ok(());
            }
        }
        self.write_receipt(transaction, outcome, active_version)
            .map(|_| ())
    }

    fn write_json<T: Serialize>(&self, path: PathBuf, value: &T) -> Result<(), UpdateError> {
        let bytes = serde_json::to_vec_pretty(value)
            .map_err(|error| UpdateError::DamagedJournal(error.to_string()))?;
        atomic_write(&path, &bytes).map_err(UpdateError::io)
    }
}

fn validate_transaction(transaction: &UpdateTransaction) -> Result<(), UpdateError> {
    if transaction.schema_version != UPDATE_SCHEMA_VERSION
        || transaction.transaction_id.len() != 39
        || !transaction.transaction_id.starts_with("update-")
        || !transaction.transaction_id[7..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        || validate_update_version(&transaction.previous_version).is_err()
        || validate_update_version(&transaction.requested_version).is_err()
        || transaction.previous_version == transaction.requested_version
        || !is_sha256(&transaction.payload_sha256)
    {
        return Err(UpdateError::DamagedJournal(
            "invalid update transaction contract".to_owned(),
        ));
    }
    Ok(())
}

fn validate_receipt(receipt: &UpdateReceipt) -> Result<(), UpdateError> {
    if receipt.schema_version != UPDATE_SCHEMA_VERSION
        || receipt.transaction_id.len() != 39
        || !receipt.transaction_id.starts_with("update-")
        || !receipt.transaction_id[7..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        || validate_update_version(&receipt.active_version).is_err()
        || !receipt.poststate_reconciled
    {
        return Err(UpdateError::DamagedJournal(
            "invalid update receipt contract".to_owned(),
        ));
    }
    Ok(())
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

#[derive(Debug, Eq, PartialEq)]
pub enum UpdateError {
    Installation(InstallError),
    Io(String),
    ChecksumMismatch { expected: String, actual: String },
    Incompatible,
    NoPreviousVersion,
    SameVersion(String),
    VersionAlreadyInstalled(String),
    NoTransaction,
    UnexpectedPhase(UpdatePhase),
    UnreconciledTransaction(UpdatePhase),
    ActiveVersionDrift { expected: String, actual: String },
    HealthCheckFailed(String),
    SafePointUnknown,
    DamagedJournal(String),
    InvalidPayload(String),
}

impl UpdateError {
    fn io(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

impl From<InstallError> for UpdateError {
    fn from(error: InstallError) -> Self {
        Self::Installation(error)
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Installation(error) => write!(formatter, "installation failed: {error}"),
            Self::Io(error) => write!(formatter, "update I/O failed: {error}"),
            Self::ChecksumMismatch { expected, actual } => write!(
                formatter,
                "checksum mismatch: expected {expected}, got {actual}"
            ),
            Self::Incompatible => formatter.write_str("candidate is incompatible"),
            Self::NoPreviousVersion => formatter.write_str("no prior active version"),
            Self::SameVersion(version) => write!(formatter, "version already active: {version}"),
            Self::VersionAlreadyInstalled(version) => {
                write!(formatter, "version already installed: {version}")
            }
            Self::NoTransaction => formatter.write_str("no update transaction exists"),
            Self::UnexpectedPhase(phase) => write!(formatter, "operation not valid in {phase:?}"),
            Self::UnreconciledTransaction(phase) => write!(
                formatter,
                "transaction requires reconciliation from {phase:?}"
            ),
            Self::ActiveVersionDrift { expected, actual } => write!(
                formatter,
                "active version drift: expected {expected}, got {actual}"
            ),
            Self::HealthCheckFailed(reason) => {
                write!(formatter, "candidate health failed: {reason}")
            }
            Self::SafePointUnknown => formatter.write_str("safe point is unknown"),
            Self::DamagedJournal(reason) => write!(formatter, "damaged update journal: {reason}"),
            Self::InvalidPayload(reason) => write!(formatter, "invalid update payload: {reason}"),
        }
    }
}

impl std::error::Error for UpdateError {}

/// Hashes a directory in stable relative-path order and rejects links,
/// traversal and non-file entries rather than dereferencing them.
pub fn payload_sha256(payload: &Path) -> Result<String, UpdateError> {
    if !payload.is_dir() {
        return Err(UpdateError::InvalidPayload(format!(
            "not a directory: {}",
            payload.display()
        )));
    }
    let mut files = BTreeMap::new();
    collect_payload_hashes(payload, payload, &mut files)?;
    if files.is_empty() {
        return Err(UpdateError::InvalidPayload("payload is empty".to_owned()));
    }
    let mut hasher = Sha256::new();
    for (path, digest) in files {
        hasher.update(path.as_bytes());
        hasher.update([0]);
        hasher.update(digest.as_bytes());
        hasher.update([0]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn collect_payload_hashes(
    root: &Path,
    current: &Path,
    files: &mut BTreeMap<String, String>,
) -> Result<(), UpdateError> {
    for entry in fs::read_dir(current).map_err(UpdateError::io)? {
        let entry = entry.map_err(UpdateError::io)?;
        let path = entry.path();
        if entry.file_type().map_err(UpdateError::io)?.is_symlink() {
            return Err(UpdateError::InvalidPayload(format!(
                "link refused: {}",
                path.display()
            )));
        }
        if path.is_dir() {
            collect_payload_hashes(root, &path, files)?;
        } else if path.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|error| UpdateError::InvalidPayload(error.to_string()))?;
            let key = relative_key(relative)?;
            files.insert(key, sha256_path(&path)?);
        } else {
            return Err(UpdateError::InvalidPayload(format!(
                "unsupported entry: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn relative_key(path: &Path) -> Result<String, UpdateError> {
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(UpdateError::InvalidPayload(path.display().to_string()));
    }
    path.to_str()
        .map(|value| value.replace('\\', "/"))
        .ok_or_else(|| UpdateError::InvalidPayload(path.display().to_string()))
}

fn validate_update_version(version: &str) -> Result<(), UpdateError> {
    if version.is_empty()
        || version.len() > 128
        || version.starts_with('.')
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(UpdateError::InvalidPayload(
            "invalid requested version".to_owned(),
        ));
    }
    Ok(())
}

fn sha256_path(path: &Path) -> Result<String, UpdateError> {
    let mut file = fs::File::open(path).map_err(UpdateError::io)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(UpdateError::io)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn unique_transaction_id() -> String {
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("update-{suffix:032x}")
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{payload_sha256, HealthObservation, UPDATE_SCHEMA_VERSION};
    use crate::{
        Installation, SafePointObservation, UpdateCoordinator, UpdateError, UpdateOutcome,
        UpdatePhase, UpdateRequest, UpdateTransaction,
    };

    fn root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "runnermesh-update-{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn payload(root: &Path, name: &str) -> PathBuf {
        let path = root.join(format!("payload-{name}"));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("runnermesh.exe"), format!("cli-{name}")).unwrap();
        fs::write(path.join("runnermesh-agent.exe"), format!("agent-{name}")).unwrap();
        path
    }

    fn prepared(name: &str) -> (PathBuf, UpdateCoordinator, PathBuf) {
        let root = root(name);
        let installation = Installation::new(root.join("installed"));
        installation
            .install("0.1.0", &payload(&root, "old"))
            .unwrap();
        let candidate = payload(&root, "new");
        (root, UpdateCoordinator::new(installation), candidate)
    }

    #[test]
    fn stage_is_checksum_compatible_and_durable_before_activation() {
        let (_root, update, payload) = prepared("stage");
        assert_eq!(
            update.stage(&UpdateRequest::new("0.2.0", &payload, "wrong", true)),
            Err(UpdateError::ChecksumMismatch {
                expected: "wrong".to_owned(),
                actual: payload_sha256(&payload).unwrap()
            })
        );
        assert_eq!(
            update.stage(&UpdateRequest::new(
                "0.2.0",
                &payload,
                payload_sha256(&payload).unwrap(),
                false
            )),
            Err(UpdateError::Incompatible)
        );
        assert_eq!(update.transaction().unwrap(), None);
        let transaction = update
            .stage(&UpdateRequest::new(
                "0.2.0",
                &payload,
                payload_sha256(&payload).unwrap(),
                true,
            ))
            .unwrap();
        assert_eq!(transaction.phase, UpdatePhase::ReadyToActivate);
        assert_eq!(
            update.transaction().unwrap().unwrap().phase,
            UpdatePhase::ReadyToActivate
        );
        assert_eq!(
            update
                .installation()
                .state()
                .unwrap()
                .active_version
                .as_deref(),
            Some("0.1.0")
        );

        let (_root, raced, raced_payload) = prepared("stage-second-digest");
        let expected = payload_sha256(&raced_payload).unwrap();
        assert!(matches!(
            raced.stage_with_verification_hook(
                &UpdateRequest::new("0.2.0", &raced_payload, &expected, true),
                || fs::write(raced_payload.join("runnermesh-agent.exe"), b"changed").unwrap()
            ),
            Err(UpdateError::ChecksumMismatch { .. })
        ));
        assert_eq!(
            raced.transaction().unwrap().unwrap().phase,
            UpdatePhase::RecoveredRollback
        );
        assert_eq!(
            raced.receipt().unwrap().unwrap().outcome,
            UpdateOutcome::RecoveredRollback
        );
        assert!(!raced.installation().versions_dir().join("0.2.0").exists());

        let (_root, interrupted, interrupted_payload) = prepared("stage-interrupted");
        let expected = payload_sha256(&interrupted_payload).unwrap();
        assert!(matches!(
            interrupted.stage_with_hooks(
                &UpdateRequest::new("0.2.0", &interrupted_payload, &expected, true),
                || {},
                || Err(UpdateError::InvalidPayload(
                    "injected interruption".to_owned()
                ))
            ),
            Err(UpdateError::InvalidPayload(_))
        ));
        assert!(interrupted
            .installation()
            .versions_dir()
            .join("0.2.0")
            .is_dir());
        assert_eq!(
            interrupted.reconcile().unwrap().outcome,
            UpdateOutcome::RecoveredStaged
        );
        assert_eq!(
            interrupted.transaction().unwrap().unwrap().phase,
            UpdatePhase::ReadyToActivate
        );
        assert_eq!(
            interrupted
                .activate(SafePointObservation::Idle, HealthObservation::Healthy)
                .unwrap()
                .outcome,
            UpdateOutcome::Committed
        );
    }

    #[test]
    fn active_work_defers_and_health_failure_rolls_back() {
        let (_root, update, payload) = prepared("activation");
        update
            .stage(&UpdateRequest::new(
                "0.2.0",
                &payload,
                payload_sha256(&payload).unwrap(),
                true,
            ))
            .unwrap();
        assert_eq!(
            update
                .activate(
                    SafePointObservation::ActiveBoundWork,
                    HealthObservation::Healthy
                )
                .unwrap()
                .outcome,
            UpdateOutcome::DeferredForActiveJob
        );
        assert_eq!(
            update.transaction().unwrap().unwrap().phase,
            UpdatePhase::DeferredForActiveJob
        );
        assert_eq!(
            update
                .installation()
                .state()
                .unwrap()
                .active_version
                .as_deref(),
            Some("0.1.0")
        );
        assert_eq!(
            update
                .activate(
                    SafePointObservation::Idle,
                    HealthObservation::Unhealthy("fixture".to_owned())
                )
                .unwrap()
                .outcome,
            UpdateOutcome::RolledBack
        );
        assert_eq!(
            update
                .installation()
                .state()
                .unwrap()
                .active_version
                .as_deref(),
            Some("0.1.0")
        );
    }

    #[test]
    fn interruptions_drift_corruption_and_duplicate_transaction_fail_closed() {
        let (_root, update, payload) = prepared("reconcile");
        update
            .stage(&UpdateRequest::new(
                "0.2.0",
                &payload,
                payload_sha256(&payload).unwrap(),
                true,
            ))
            .unwrap();
        assert!(matches!(
            update.stage(&UpdateRequest::new(
                "0.3.0",
                &payload,
                payload_sha256(&payload).unwrap(),
                true
            )),
            Err(UpdateError::UnreconciledTransaction(_))
        ));
        assert_eq!(
            update.reconcile().unwrap().outcome,
            UpdateOutcome::RecoveredRollback
        );
        assert_eq!(
            update.reconcile().unwrap().outcome,
            UpdateOutcome::RecoveredRollback
        );
        update.clear_terminal_journal().unwrap();
        fs::write(
            update
                .installation()
                .state_dir()
                .join("update-transaction.json"),
            b"{",
        )
        .unwrap();
        assert!(matches!(
            update.reconcile(),
            Err(UpdateError::DamagedJournal(_))
        ));

        let (_root, invalid, invalid_payload) = prepared("invalid-schema-before-mutation");
        let invalid_active = invalid
            .installation()
            .state()
            .unwrap()
            .active_version
            .unwrap();
        let transaction = UpdateTransaction {
            schema_version: UPDATE_SCHEMA_VERSION + 1,
            transaction_id: "update-00000000000000000000000000000002".to_owned(),
            previous_version: invalid_active.clone(),
            requested_version: "0.2.0".to_owned(),
            payload_sha256: payload_sha256(&invalid_payload).unwrap(),
            phase: UpdatePhase::Switched,
        };
        fs::write(
            invalid
                .installation()
                .state_dir()
                .join("update-transaction.json"),
            serde_json::to_vec(&transaction).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            invalid.reconcile(),
            Err(UpdateError::DamagedJournal(_))
        ));
        assert_eq!(
            invalid
                .installation()
                .state()
                .unwrap()
                .active_version
                .as_deref(),
            Some(invalid_active.as_str())
        );
    }

    #[test]
    fn intent_ready_switched_and_third_party_drift_reconcile_truthfully() {
        let (_root, update, candidate_payload) = prepared("interruption-phases");
        let intent = UpdateTransaction {
            schema_version: UPDATE_SCHEMA_VERSION,
            transaction_id: "update-00000000000000000000000000000001".to_owned(),
            previous_version: "0.1.0".to_owned(),
            requested_version: "0.2.0".to_owned(),
            payload_sha256: payload_sha256(&candidate_payload).unwrap(),
            phase: UpdatePhase::Intent,
        };
        fs::write(
            update
                .installation()
                .state_dir()
                .join("update-transaction.json"),
            serde_json::to_vec(&intent).unwrap(),
        )
        .unwrap();
        assert_eq!(
            update.reconcile().unwrap().outcome,
            UpdateOutcome::RecoveredRollback
        );
        update.clear_terminal_journal().unwrap();

        update
            .stage(&UpdateRequest::new(
                "0.2.0",
                &candidate_payload,
                payload_sha256(&candidate_payload).unwrap(),
                true,
            ))
            .unwrap();
        update.installation().select_active("0.2.0").unwrap();
        assert_eq!(
            update.reconcile().unwrap().outcome,
            UpdateOutcome::RecoveredRollback
        );

        let (_root, drift, candidate) = prepared("third-party-drift");
        let third = payload(drift.installation().root().parent().unwrap(), "third");
        drift.installation().install("0.3.0", &third).unwrap();
        drift
            .stage(&UpdateRequest::new(
                "0.2.0",
                &candidate,
                payload_sha256(&candidate).unwrap(),
                true,
            ))
            .unwrap();
        drift.installation().select_active("0.3.0").unwrap();
        assert!(matches!(
            drift.reconcile(),
            Err(UpdateError::ActiveVersionDrift { .. })
        ));
    }

    #[test]
    fn unknown_safe_point_and_missing_old_slot_refuse() {
        let (_root, update, payload) = prepared("drift");
        update
            .stage(&UpdateRequest::new(
                "0.2.0",
                &payload,
                payload_sha256(&payload).unwrap(),
                true,
            ))
            .unwrap();
        assert_eq!(
            update.activate(SafePointObservation::Unknown, HealthObservation::Healthy),
            Err(UpdateError::SafePointUnknown)
        );
        fs::remove_dir_all(update.installation().versions_dir().join("0.1.0")).unwrap();
        assert!(matches!(
            update.reconcile(),
            Err(UpdateError::Installation(_))
        ));
    }

    #[test]
    fn activate_installed_slot_supports_upgrade_deferral_reconcile_and_legacy_rollback() {
        let base = root("installed-slot-activate");
        let install = Installation::new(base.join("installed"));
        let legacy = payload(&base, "rc2");
        let paired = payload(&base, "rc3");
        fs::write(paired.join("runnermesh-desktop.exe"), b"desktop-rc3").unwrap();

        install.install("0.2.0-rc.2", &legacy).unwrap();
        install.install("0.2.0-rc.3", &paired).unwrap();
        let coordinator = UpdateCoordinator::new(install.clone());

        // Unknown safe point fails closed without modifying active slot.
        assert_eq!(
            coordinator.activate_installed_slot(
                "0.2.0-rc.3",
                SafePointObservation::Unknown,
                HealthObservation::Healthy,
            ),
            Err(UpdateError::SafePointUnknown)
        );
        assert_eq!(
            install.state().unwrap().active_version.as_deref(),
            Some("0.2.0-rc.2")
        );

        // Active bound work defers durably without switching.
        let deferred = coordinator
            .activate_installed_slot(
                "0.2.0-rc.3",
                SafePointObservation::ActiveBoundWork,
                HealthObservation::Healthy,
            )
            .unwrap();
        assert_eq!(deferred.outcome, UpdateOutcome::DeferredForActiveJob);
        assert_eq!(deferred.active_version, "0.2.0-rc.2");
        assert_eq!(
            coordinator.transaction().unwrap().unwrap().phase,
            UpdatePhase::DeferredForActiveJob
        );

        // Once idle, resumes the deferred transaction and installs bin/runnermesh-desktop.exe.
        let committed = coordinator
            .activate_installed_slot(
                "0.2.0-rc.3",
                SafePointObservation::Idle,
                HealthObservation::Healthy,
            )
            .unwrap();
        assert_eq!(committed.outcome, UpdateOutcome::Committed);
        assert_eq!(committed.active_version, "0.2.0-rc.3");
        assert_eq!(committed.transaction_id, deferred.transaction_id);
        assert_eq!(
            fs::read(install.stable_desktop_entry()).unwrap(),
            b"desktop-rc3"
        );
        install.enable_desktop_tray().unwrap();

        // Simulate an interrupted Switched transaction before rolling back to legacy rc.2.
        let mut interrupted = coordinator.transaction().unwrap().unwrap();
        interrupted.phase = UpdatePhase::Switched;
        fs::write(
            install.state_dir().join("update-transaction.json"),
            serde_json::to_vec_pretty(&interrupted).unwrap(),
        )
        .unwrap();
        // Reconcile recovers back to 0.2.0-rc.2 cleanly and removes Desktop + tray marker.
        let reconciled = coordinator.reconcile().unwrap();
        assert_eq!(reconciled.outcome, UpdateOutcome::RecoveredRollback);
        assert_eq!(reconciled.active_version, "0.2.0-rc.2");
        assert!(!install.stable_desktop_entry().exists());
        assert!(!install.desktop_tray_marker_path().exists());

        // Forward activate again, then explicit rollback to already-installed legacy slot.
        let forward = coordinator
            .activate_installed_slot(
                "0.2.0-rc.3",
                SafePointObservation::Idle,
                HealthObservation::Healthy,
            )
            .unwrap();
        assert_eq!(forward.outcome, UpdateOutcome::Committed);
        install.enable_desktop_tray().unwrap();

        let rollback = coordinator
            .activate_installed_slot(
                "0.2.0-rc.2",
                SafePointObservation::Idle,
                HealthObservation::Healthy,
            )
            .unwrap();
        assert_eq!(rollback.outcome, UpdateOutcome::Committed);
        assert_eq!(rollback.active_version, "0.2.0-rc.2");
        assert!(!install.stable_desktop_entry().exists());
        assert!(!install.desktop_tray_marker_path().exists());
    }
}
