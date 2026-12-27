//! Explicit-root, sandboxable versioned installation and user-session autostart.
//!
//! This module never discovers a production location.  A caller must supply a
//! root and tests use a caller-owned temporary directory plus a file-backed
//! autostart backend.  The installed runtime is copied into immutable slots;
//! no activation path can point back to a source checkout or build output.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(windows)]
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const INSTALLATION_SCHEMA_VERSION: u32 = 2;
const LEDGER_FILE: &str = ".runnermesh-installation.json";
const CURRENT_FILE: &str = "current.json";
const VERSIONS_DIR: &str = "versions";
const BIN_DIR: &str = "bin";
const CONFIG_DIR: &str = "config";
const STATE_DIR: &str = "state";
const LOGS_DIR: &str = "logs";
const STABLE_AGENT_ENTRY: &str = "runnermesh-agent.exe";
const STABLE_DESKTOP_ENTRY: &str = "runnermesh-desktop.exe";
pub const DESKTOP_TRAY_MARKER_FILE: &str = "desktop-tray.enabled";
pub const DESKTOP_TRAY_MARKER_BYTES: &[u8] = b"runnermesh-tauri-tray-v1\n";
const RUNTIME_BINDING_FILE: &str = "runtime-binding.json";
#[cfg(windows)]
const AGENT_CONFIG_FILE: &str = "agent.json";
const INSTALL_TRANSACTION_FILE: &str = "installation-transaction.json";
const INSTALL_TRANSACTION_SCHEMA_VERSION: u32 = 1;
const UNINSTALL_TRANSACTION_FILE: &str = "uninstall-transaction.json";
const UNINSTALL_RECEIPT_FILE: &str = "uninstall-receipt.json";
const UNINSTALL_TRANSACTION_SCHEMA_VERSION: u32 = 1;
const AUTOSTART_OWNER: &str = "runnermesh-v01";
const AUTOSTART_VALUE: &str = "RunnerMesh";
static SANDBOX_AUTOSTART_LOCK: Mutex<()> = Mutex::new(());

/// A caller-provided install root. Constructing this value has no side effect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Installation {
    root: PathBuf,
}

impl Installation {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn versions_dir(&self) -> PathBuf {
        self.root.join(VERSIONS_DIR)
    }

    pub fn stable_agent_entry(&self) -> PathBuf {
        self.root.join(BIN_DIR).join(STABLE_AGENT_ENTRY)
    }

    pub fn stable_desktop_entry(&self) -> PathBuf {
        self.root.join(BIN_DIR).join(STABLE_DESKTOP_ENTRY)
    }

    pub(crate) fn state_dir(&self) -> PathBuf {
        self.root.join(STATE_DIR)
    }

    pub fn agent_state_dir(&self) -> PathBuf {
        self.state_dir().join("agent")
    }

    pub fn desktop_tray_marker_path(&self) -> PathBuf {
        self.agent_state_dir().join(DESKTOP_TRAY_MARKER_FILE)
    }

    #[cfg(windows)]
    pub(crate) fn agent_config_path(&self) -> PathBuf {
        self.root.join(CONFIG_DIR).join(AGENT_CONFIG_FILE)
    }

    pub fn runtime_binding_path(&self) -> PathBuf {
        self.root.join(CONFIG_DIR).join(RUNTIME_BINDING_FILE)
    }

    /// Copy a verified payload into an immutable slot. Repeating identical
    /// bytes is idempotent; a version collision with different bytes refuses.
    pub fn install(&self, version: &str, payload: &Path) -> Result<InstallReceipt, InstallError> {
        self.install_expected(version, payload, None, None)
    }

    /// Installs only when the caller-provided, previously verified member
    /// manifest still matches the complete payload directory. The immutable
    /// slot is verified against the same manifest after copying.
    pub fn install_with_manifest(
        &self,
        version: &str,
        payload: &Path,
        expected_manifest: &VersionManifest,
    ) -> Result<InstallReceipt, InstallError> {
        self.install_expected(version, payload, Some(expected_manifest), None)
    }

    pub(crate) fn install_with_payload_sha256(
        &self,
        version: &str,
        payload: &Path,
        expected_payload_sha256: &str,
    ) -> Result<InstallReceipt, InstallError> {
        self.install_expected(version, payload, None, Some(expected_payload_sha256))
    }

    fn install_expected(
        &self,
        version: &str,
        payload: &Path,
        expected_manifest: Option<&VersionManifest>,
        expected_payload_sha256: Option<&str>,
    ) -> Result<InstallReceipt, InstallError> {
        let ancestor_guards = guard_existing_directories(&self.root)?;
        ancestor_guards.verify()?;
        validate_version(version)?;
        self.assert_runtime_root_safe()?;
        self.assert_payload_safe(payload)?;
        let manifest = manifest_for_payload(payload)?;
        validate_install_manifest(&manifest)?;
        if expected_manifest.is_some_and(|expected| expected != &manifest) {
            return Err(InstallError::PayloadManifestMismatch);
        }
        let payload_sha256 = manifest_payload_sha256(&manifest);
        if let Some(expected) = expected_payload_sha256 {
            if payload_sha256 != expected {
                return Err(InstallError::PayloadChecksumMismatch {
                    expected: expected.to_owned(),
                    actual: payload_sha256,
                });
            }
        }
        let mut state = self.open_or_initialize()?;
        let owned_guards = self.guard_owned_directories()?;
        owned_guards.verify()?;
        self.verify_state(&state)?;

        if let Some(existing) = state.versions.get(version) {
            if existing == &manifest {
                return Ok(InstallReceipt {
                    version: version.to_owned(),
                    idempotent: true,
                    activated: state.active_version.as_deref() == Some(version),
                });
            }
            return Err(InstallError::VersionConflict(version.to_owned()));
        }

        let destination = self.versions_dir().join(version);
        if destination.exists() {
            return Err(InstallError::ForeignContent(destination));
        }
        let staging_name = format!(".install-{version}-{}", unique_suffix());
        let staging = self.state_dir().join(&staging_name);
        let previous = state.clone();
        state.versions.insert(version.to_owned(), manifest.clone());
        let activated = state.active_version.is_none();
        if activated {
            state.active_version = Some(version.to_owned());
        }
        let mut transaction = InstallationTransaction {
            schema_version: INSTALL_TRANSACTION_SCHEMA_VERSION,
            previous,
            desired: state,
            staging_name: Some(staging_name),
            phase: InstallationTransactionPhase::Intent,
        };
        self.begin_transaction(&transaction)?;
        let result = (|| {
            fs::create_dir(&staging).map_err(InstallError::io)?;
            copy_payload(payload, &staging, &manifest)?;
            verify_manifest(&staging, &manifest)?;
            transaction.phase = InstallationTransactionPhase::SlotReady;
            self.write_transaction(&transaction)?;
            owned_guards.verify()?;
            fs::rename(&staging, &destination).map_err(InstallError::io)?;
            transaction.phase = InstallationTransactionPhase::SlotCommitted;
            self.write_transaction(&transaction)?;
            self.finish_transaction(&mut transaction)
        })();
        if let Err(error) = result {
            if let Err(recovery) = self.recover_pending_transaction() {
                return Err(InstallError::RecoveryFailed(format!(
                    "operation={error}; recovery={recovery}"
                )));
            }
            return Err(error);
        }
        Ok(InstallReceipt {
            version: version.to_owned(),
            idempotent: false,
            activated,
        })
    }

    /// Selects a pre-existing immutable slot. It never modifies a slot.
    pub fn select_active(&self, version: &str) -> Result<(), InstallError> {
        let owned_guards = self.guard_owned_directories()?;
        owned_guards.verify()?;
        let mut state = self.open_existing()?;
        self.verify_state(&state)?;
        if !state.versions.contains_key(version) {
            return Err(InstallError::UnknownVersion(version.to_owned()));
        }
        if state.active_version.as_deref() == Some(version) {
            return Ok(());
        }
        let previous = state.clone();
        state.active_version = Some(version.to_owned());
        let mut transaction = InstallationTransaction {
            schema_version: INSTALL_TRANSACTION_SCHEMA_VERSION,
            previous,
            desired: state,
            staging_name: None,
            phase: InstallationTransactionPhase::Intent,
        };
        self.ensure_activation_artifacts_known(&transaction)?;
        self.begin_transaction(&transaction)?;
        if let Err(error) = self.finish_transaction(&mut transaction) {
            if let Err(recovery) = self.recover_pending_transaction() {
                return Err(InstallError::RecoveryFailed(format!(
                    "operation={error}; recovery={recovery}"
                )));
            }
            return Err(error);
        }
        Ok(())
    }

    /// Strictly read-only inspection of the verified installation state.
    /// Never completes or mutates a pending installation or uninstall
    /// transaction; callers must explicitly reconcile pending transactions
    /// under a verified safe-point guard.
    pub fn state(&self) -> Result<InstallationState, InstallError> {
        self.assert_runtime_root_safe()?;
        let owned_guards = self.guard_owned_directories()?;
        owned_guards.verify()?;
        if self.read_uninstall_transaction()?.is_some() {
            return Err(InstallError::UninstallInProgress);
        }
        if self.read_transaction()?.is_some() {
            return Err(InstallError::UnreconciledTransaction);
        }
        let state = self.read_state_file()?;
        self.verify_state(&state)?;
        Ok(state)
    }

    /// Strictly read-only check for an interrupted installation transaction.
    pub fn has_pending_transaction(&self) -> Result<bool, InstallError> {
        self.assert_runtime_root_safe()?;
        Ok(self.read_transaction()?.is_some())
    }

    /// Explicitly reconciles an interrupted installation transaction. Callers
    /// invoking this against a live installation must enforce the live-Agent
    /// safe-point guard first.
    pub fn reconcile_pending_transaction(&self) -> Result<bool, InstallError> {
        self.assert_runtime_root_safe()?;
        let owned_guards = self.guard_owned_directories()?;
        owned_guards.verify()?;
        if self.read_uninstall_transaction()?.is_some() {
            return Err(InstallError::UninstallInProgress);
        }
        if self.read_transaction()?.is_none() {
            return Ok(false);
        }
        self.recover_pending_transaction()?;
        Ok(true)
    }

    /// Read-only verification of the stable installed Desktop executable
    /// against the ledger and active immutable slot manifest.
    pub fn verify_stable_desktop(&self) -> Result<PathBuf, InstallError> {
        let state = self.state()?;
        let version = state
            .active_version
            .as_deref()
            .ok_or(InstallError::NoActiveVersion)?;
        let expected_digest =
            active_desktop_digest(&state, version)?.ok_or(InstallError::DesktopNotInstalled)?;
        let stable_desktop = self.stable_desktop_entry();
        if !stable_desktop.is_file()
            || is_reparse_point(&stable_desktop)?
            || sha256_file(&stable_desktop).map_err(InstallError::io)? != expected_digest
        {
            return Err(InstallError::OwnershipDrift(stable_desktop));
        }
        Ok(stable_desktop)
    }

    /// Returns the verified stable Agent path for credential submission.
    /// An activation or uninstall transaction must be resolved separately.
    pub fn owner_submission_agent(&self) -> Result<PathBuf, InstallError> {
        self.assert_runtime_root_safe()?;
        let guards = self.guard_owned_directories()?;
        guards.verify()?;
        if self.read_uninstall_transaction()?.is_some() {
            return Err(InstallError::UninstallInProgress);
        }
        if self.read_transaction()?.is_some() {
            return Err(InstallError::UnreconciledTransaction);
        }
        let state = self.read_state_file()?;
        self.verify_state(&state)?;
        state.active_version.ok_or(InstallError::NoActiveVersion)?;
        Ok(self.stable_agent_entry())
    }

    pub fn active_agent_path(&self) -> Result<PathBuf, InstallError> {
        let state = self.state()?;
        let version = state.active_version.ok_or(InstallError::NoActiveVersion)?;
        let path = self
            .versions_dir()
            .join(version)
            .join("runnermesh-agent.exe");
        if !path.is_file() || is_reparse_point(&path)? {
            return Err(InstallError::OwnershipDrift(path));
        }
        Ok(path)
    }

    /// Returns the active immutable Desktop executable when the active slot is
    /// a paired package, or `None` for legacy three-member slots.
    pub fn active_desktop_path(&self) -> Result<Option<PathBuf>, InstallError> {
        let state = self.state()?;
        let version = state
            .active_version
            .as_deref()
            .ok_or(InstallError::NoActiveVersion)?;
        self.active_desktop_path_without_state(&state, version)
    }

    /// Enables external Desktop tray mode for this installation root by
    /// atomically writing the exact owned marker under `<install-root>/state/agent/desktop-tray.enabled`.
    /// Requires the active immutable slot to include an owned `runnermesh-desktop.exe`.
    pub fn enable_desktop_tray(&self) -> Result<bool, InstallError> {
        self.assert_runtime_root_safe()?;
        let owned_guards = self.guard_owned_directories()?;
        owned_guards.verify()?;
        let state = self.state()?;
        let version = state
            .active_version
            .as_deref()
            .ok_or(InstallError::NoActiveVersion)?;
        if self
            .active_desktop_path_without_state(&state, version)?
            .is_none()
        {
            return Err(InstallError::DesktopNotInstalled);
        }
        let agent_state = self.agent_state_dir();
        if agent_state.exists() {
            if !agent_state.is_dir() || is_reparse_point(&agent_state)? {
                return Err(InstallError::OwnershipDrift(agent_state));
            }
        } else {
            owned_guards.verify()?;
            fs::create_dir(&agent_state).map_err(InstallError::io)?;
        }
        let state_guards = guard_existing_directories(&agent_state)?;
        state_guards.verify()?;
        let marker = self.desktop_tray_marker_path();
        if is_reparse_point(&marker)? {
            return Err(InstallError::OwnershipDrift(marker));
        }
        match durable_create_new(&marker, DESKTOP_TRAY_MARKER_BYTES) {
            Ok(()) => {
                owned_guards.verify()?;
                state_guards.verify()?;
                if read_optional_owned_file(&marker)?.as_deref() != Some(DESKTOP_TRAY_MARKER_BYTES)
                {
                    return Err(InstallError::OwnershipDrift(marker));
                }
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if read_optional_owned_file(&marker)?.as_deref() == Some(DESKTOP_TRAY_MARKER_BYTES)
                {
                    Ok(false)
                } else {
                    Err(InstallError::OwnershipDrift(marker))
                }
            }
            Err(error) => Err(InstallError::io(error)),
        }
    }

    /// Removes only the exact owned `desktop-tray.enabled` marker under this
    /// installation root, refusing reparse points or unexpected foreign bytes.
    pub fn disable_desktop_tray(&self) -> Result<bool, InstallError> {
        self.assert_runtime_root_safe()?;
        let owned_guards = self.guard_owned_directories()?;
        owned_guards.verify()?;
        let _ = self.state()?;
        self.remove_owned_desktop_tray_marker()
    }

    /// Reports whether the exact owned `desktop-tray.enabled` marker is present.
    /// Reparse points or foreign marker bytes fail closed with `OwnershipDrift`.
    pub fn is_desktop_tray_enabled(&self) -> Result<bool, InstallError> {
        let agent_state = self.agent_state_dir();
        if !agent_state.exists() {
            return Ok(false);
        }
        if !agent_state.is_dir() || is_reparse_point(&agent_state)? {
            return Err(InstallError::OwnershipDrift(agent_state));
        }
        let marker = self.desktop_tray_marker_path();
        match read_optional_owned_file(&marker)? {
            None => Ok(false),
            Some(bytes) if bytes == DESKTOP_TRAY_MARKER_BYTES => Ok(true),
            Some(_) => Err(InstallError::OwnershipDrift(marker)),
        }
    }

    fn remove_owned_desktop_tray_marker(&self) -> Result<bool, InstallError> {
        let agent_state = self.agent_state_dir();
        if !agent_state.exists() {
            return Ok(false);
        }
        if !agent_state.is_dir() || is_reparse_point(&agent_state)? {
            return Err(InstallError::OwnershipDrift(agent_state));
        }
        let state_guards = guard_existing_directories(&agent_state)?;
        state_guards.verify()?;
        let marker = self.desktop_tray_marker_path();
        if is_reparse_point(&marker)? {
            return Err(InstallError::OwnershipDrift(marker));
        }
        #[cfg(windows)]
        {
            match delete_windows_file_if_exact(&marker, DESKTOP_TRAY_MARKER_BYTES)
                .map_err(InstallError::io)?
            {
                AutostartChange::Changed => Ok(true),
                AutostartChange::Unchanged => Ok(false),
                AutostartChange::Drift => Err(InstallError::OwnershipDrift(marker)),
            }
        }
        #[cfg(not(windows))]
        {
            let Some(bytes) = read_optional_owned_file(&marker)? else {
                return Ok(false);
            };
            if bytes != DESKTOP_TRAY_MARKER_BYTES {
                return Err(InstallError::OwnershipDrift(marker));
            }
            remove_owned_file(&marker)?;
            Ok(true)
        }
    }

    /// Reads the optional non-secret runtime binding from persistent config.
    /// Absence is a valid unconfigured state; malformed or unsafe content
    /// fails closed.
    pub fn runtime_binding(&self) -> Result<Option<crate::InstalledRuntimeBinding>, InstallError> {
        let state = self.state()?;
        let Some(expected_digest) = state.runtime_binding_sha256.as_deref() else {
            return Ok(None);
        };
        let path = self.runtime_binding_path();
        let Some(bytes) = read_optional_owned_file(&path)? else {
            return Err(InstallError::RuntimeBindingDrift);
        };
        if bytes.len() > 128 * 1024 || sha256_bytes(&bytes) != expected_digest {
            return Err(InstallError::DamagedRuntimeBinding);
        }
        let binding = serde_json::from_slice::<crate::InstalledRuntimeBinding>(&bytes)
            .map_err(|_| InstallError::DamagedRuntimeBinding)?;
        if !binding.is_valid() {
            return Err(InstallError::DamagedRuntimeBinding);
        }
        Ok(Some(binding))
    }

    /// Establishes the exact installed-runtime binding once. Repeating the
    /// same bytes is idempotent; a different existing binding is an explicit
    /// trust drift and is never overwritten implicitly.
    pub fn configure_runtime_binding(
        &self,
        binding: &crate::InstalledRuntimeBinding,
    ) -> Result<bool, InstallError> {
        if !binding.is_valid() {
            return Err(InstallError::DamagedRuntimeBinding);
        }
        let mut state = self.state()?;
        let guards = self.guard_owned_directories()?;
        let path = self.runtime_binding_path();
        let bytes =
            serde_json::to_vec_pretty(binding).map_err(|_| InstallError::DamagedRuntimeBinding)?;
        let digest = sha256_bytes(&bytes);
        match state.runtime_binding_sha256.as_deref() {
            Some(existing) if existing == digest => return Ok(false),
            Some(_) => return Err(InstallError::RuntimeBindingDrift),
            None => {
                if read_optional_owned_file(&path)?.is_some() {
                    return Err(InstallError::RuntimeBindingDrift);
                }
            }
        }
        guards.verify()?;
        durable_create_new(&path, &bytes).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                InstallError::RuntimeBindingDrift
            } else {
                InstallError::io(error)
            }
        })?;
        guards.verify()?;
        if read_optional_owned_file(&path)?.as_deref() != Some(bytes.as_slice()) {
            return Err(InstallError::RuntimeBindingDrift);
        }
        state.runtime_binding_sha256 = Some(digest);
        self.write_state(&state)?;
        guards.verify()?;
        self.verify_state(&state)?;
        Ok(true)
    }

    pub(crate) fn installed_payload_sha256(
        &self,
        version: &str,
    ) -> Result<Option<String>, InstallError> {
        let state = self.state()?;
        Ok(state.versions.get(version).map(manifest_payload_sha256))
    }

    /// Enables exactly the RunnerMesh named autostart value, and only when it
    /// references the stable installed activation entry. When the active slot
    /// includes owned Desktop and `desktop-tray.enabled` is present, also
    /// enables the owned installed stable Desktop startup entry (`--start-in-tray`).
    pub fn enable_autostart(&self, backend: &impl AutostartBackend) -> Result<bool, InstallError> {
        self.assert_runtime_root_safe()?;
        let _ = self.active_agent_path()?;
        let expected = self.expected_autostart_entry();
        if is_development_or_worktree_path(&self.stable_agent_entry())
            || is_development_or_worktree_path(&self.stable_desktop_entry())
        {
            return Err(InstallError::SourceRuntimeOverlap);
        }
        let agent_changed = match backend.install_exact(&expected).map_err(InstallError::io)? {
            AutostartChange::Changed => true,
            AutostartChange::Unchanged => false,
            AutostartChange::Drift => return Err(InstallError::AutostartDrift),
        };
        let desktop_changed = self.sync_desktop_autostart_assuming_agent_enabled(backend)?;
        Ok(agent_changed || desktop_changed)
    }

    /// Synchronizes the optional owned Desktop startup entry ONLY when Agent
    /// autostart (`RunnerMesh.vbs`) is verified to belong to THIS exact
    /// installation root, or removes an owned Desktop startup entry pointing to
    /// THIS exact installation root when Desktop tray is disabled / legacy slot
    /// is active. Never touches or fails on another installation root's Startup
    /// entries.
    pub fn converge_owned_desktop_autostart(
        &self,
        backend: &impl AutostartBackend,
    ) -> Result<bool, InstallError> {
        self.assert_runtime_root_safe()?;
        let expected_agent = self.expected_autostart_entry();
        let expected_desktop = self.expected_desktop_autostart_entry();
        let current_agent = backend.read().map_err(InstallError::io)?;
        let agent_owned_by_this_root = current_agent.as_ref() == Some(&expected_agent);
        let should_enable_desktop = agent_owned_by_this_root
            && self.active_desktop_path()?.is_some()
            && self.is_desktop_tray_enabled()?;
        if should_enable_desktop {
            if is_development_or_worktree_path(&self.stable_desktop_entry()) {
                return Err(InstallError::SourceRuntimeOverlap);
            }
            match backend
                .install_desktop_exact(&expected_desktop)
                .map_err(InstallError::io)?
            {
                AutostartChange::Changed => Ok(true),
                AutostartChange::Unchanged => Ok(false),
                AutostartChange::Drift => Err(InstallError::AutostartDrift),
            }
        } else {
            let current_desktop = backend.read_desktop().map_err(InstallError::io)?;
            if current_desktop.as_ref() == Some(&expected_desktop) {
                match backend
                    .remove_desktop_exact(&expected_desktop)
                    .map_err(InstallError::io)?
                {
                    AutostartChange::Changed => Ok(true),
                    AutostartChange::Unchanged => Ok(false),
                    AutostartChange::Drift => Err(InstallError::AutostartDrift),
                }
            } else {
                Ok(false)
            }
        }
    }

    /// Synchronizes the optional owned Desktop startup entry when Agent
    /// autostart is already enabled (or removes owned Desktop startup when
    /// Desktop tray is disabled or a legacy slot is active).
    pub fn sync_desktop_autostart(
        &self,
        backend: &impl AutostartBackend,
    ) -> Result<bool, InstallError> {
        self.assert_runtime_root_safe()?;
        let expected_agent = self.expected_autostart_entry();
        let agent_enabled = match backend.read() {
            Ok(Some(actual)) if actual == expected_agent => true,
            Ok(Some(_)) => return Err(InstallError::AutostartDrift),
            Ok(None) => false,
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                return Err(InstallError::AutostartDrift);
            }
            Err(error) => return Err(InstallError::io(error)),
        };
        if agent_enabled {
            self.sync_desktop_autostart_assuming_agent_enabled(backend)
        } else {
            let expected_desktop = self.expected_desktop_autostart_entry();
            match backend
                .remove_desktop_exact(&expected_desktop)
                .map_err(InstallError::io)?
            {
                AutostartChange::Changed => Ok(true),
                AutostartChange::Unchanged => Ok(false),
                AutostartChange::Drift => Err(InstallError::AutostartDrift),
            }
        }
    }

    fn sync_desktop_autostart_assuming_agent_enabled(
        &self,
        backend: &impl AutostartBackend,
    ) -> Result<bool, InstallError> {
        let expected_desktop = self.expected_desktop_autostart_entry();
        let should_enable_desktop =
            self.active_desktop_path()?.is_some() && self.is_desktop_tray_enabled()?;
        let change = if should_enable_desktop {
            if is_development_or_worktree_path(&self.stable_desktop_entry()) {
                return Err(InstallError::SourceRuntimeOverlap);
            }
            backend
                .install_desktop_exact(&expected_desktop)
                .map_err(InstallError::io)?
        } else {
            backend
                .remove_desktop_exact(&expected_desktop)
                .map_err(InstallError::io)?
        };
        match change {
            AutostartChange::Changed => Ok(true),
            AutostartChange::Unchanged => Ok(false),
            AutostartChange::Drift => Err(InstallError::AutostartDrift),
        }
    }

    /// Disables only the exact owned RunnerMesh Agent and optional Desktop
    /// startup entries. A foreign value refuses.
    pub fn disable_autostart(&self, backend: &impl AutostartBackend) -> Result<bool, InstallError> {
        let expected_agent = self.expected_autostart_entry();
        let expected_desktop = self.expected_desktop_autostart_entry();
        let agent_changed = match backend
            .remove_exact(&expected_agent)
            .map_err(InstallError::io)?
        {
            AutostartChange::Changed => true,
            AutostartChange::Unchanged => false,
            AutostartChange::Drift => return Err(InstallError::AutostartDrift),
        };
        let desktop_changed = match backend
            .remove_desktop_exact(&expected_desktop)
            .map_err(InstallError::io)?
        {
            AutostartChange::Changed => true,
            AutostartChange::Unchanged => false,
            AutostartChange::Drift => return Err(InstallError::AutostartDrift),
        };
        Ok(agent_changed || desktop_changed)
    }

    /// Removes only ledger-verified runtime content, including an anchored
    /// runtime binding. Unrelated config, state, logs and root content remain
    /// untouched.
    pub fn uninstall(
        &self,
        backend: &impl AutostartBackend,
    ) -> Result<UninstallReceipt, InstallError> {
        if !self.root.exists() {
            if let Some(receipt) = self.cleanup_detached_uninstall()? {
                return Ok(receipt);
            }
            return Ok(UninstallReceipt {
                removed_versions: 0,
                root_removed: true,
                foreign_content_preserved: false,
            });
        }
        let detached = self.detached_uninstall_path()?;
        if detached.exists() {
            return Err(InstallError::ForeignContent(detached));
        }
        if is_empty_dir(&self.root)? {
            fs::remove_dir(&self.root).map_err(InstallError::io)?;
            return Ok(UninstallReceipt {
                removed_versions: 0,
                root_removed: true,
                foreign_content_preserved: false,
            });
        }
        let existing_transaction = self.read_uninstall_transaction()?;
        if existing_transaction.is_none() {
            if let Some(receipt) = self.read_uninstall_receipt()? {
                return Ok(UninstallReceipt {
                    removed_versions: receipt.removed_versions,
                    root_removed: false,
                    foreign_content_preserved: true,
                });
            }
        }
        let mut transaction = {
            let _root_guards = guard_existing_directories(&self.state_dir())?;
            match existing_transaction {
                Some(transaction) => transaction,
                None => {
                    // Use strictly read-only `state()` so uninstall NEVER
                    // silently completes a pending activation transaction or
                    // rewrites `bin/` outside the safe-point guard.
                    let state = self.state()?;
                    self.verify_state(&state)?;
                    let transaction = UninstallTransaction {
                        schema_version: UNINSTALL_TRANSACTION_SCHEMA_VERSION,
                        transaction_id: format!("uninstall-{:032x}", unique_suffix()),
                        state,
                        phase: UninstallPhase::Intent,
                    };
                    durable_create_new(
                        &self.uninstall_transaction_path(),
                        &serde_json::to_vec_pretty(&transaction)
                            .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?,
                    )
                    .map_err(InstallError::io)?;
                    transaction
                }
            }
        };
        self.resume_uninstall(backend, &mut transaction)
    }

    pub(crate) fn expected_autostart_entry(&self) -> AutostartEntry {
        AutostartEntry {
            owner: AUTOSTART_OWNER.to_owned(),
            command: format!("\"{}\"", self.stable_agent_entry().display()),
        }
    }

    pub fn expected_desktop_autostart_entry(&self) -> AutostartEntry {
        AutostartEntry {
            owner: AUTOSTART_OWNER.to_owned(),
            command: format!(
                "\"{}\" --start-in-tray",
                self.stable_desktop_entry().display()
            ),
        }
    }

    fn assert_runtime_root_safe(&self) -> Result<(), InstallError> {
        let root = validate_explicit_path(&self.root)?;
        if is_development_or_worktree_path(&root) {
            return Err(InstallError::SourceRuntimeOverlap);
        }
        if let Some(source) = canonicalize_optional_source(Path::new(env!("CARGO_MANIFEST_DIR")))? {
            let build = source.join("target");
            if root.starts_with(&source) || root.starts_with(&build) {
                return Err(InstallError::SourceRuntimeOverlap);
            }
        }
        if self.root.exists() && (!self.root.is_dir() || is_reparse_point(&self.root)?) {
            return Err(InstallError::ForeignContent(self.root.clone()));
        }
        Ok(())
    }

    fn assert_payload_safe(&self, payload: &Path) -> Result<(), InstallError> {
        if !payload.is_dir() || is_reparse_point(payload)? {
            return Err(InstallError::InvalidPayload(format!(
                "payload is not an ordinary directory: {}",
                payload.display()
            )));
        }
        let root = validate_explicit_path(&self.root)?;
        let payload = validate_explicit_path(payload)?;
        if payload.starts_with(&root) || root.starts_with(&payload) {
            return Err(InstallError::SourceRuntimeOverlap);
        }
        Ok(())
    }

    fn open_or_initialize(&self) -> Result<InstallationState, InstallError> {
        self.assert_runtime_root_safe()?;
        if !self.root.exists() {
            let parent = self
                .root
                .parent()
                .ok_or_else(|| InstallError::OwnershipDrift(self.root.clone()))?;
            let parent_guards = guard_existing_directories(parent)?;
            parent_guards.verify()?;
            if !parent.is_dir() || is_reparse_point(parent)? {
                return Err(InstallError::OwnershipDrift(parent.to_path_buf()));
            }
            let leaf = self
                .root
                .file_name()
                .and_then(|value| value.to_str())
                .ok_or_else(|| InstallError::OwnershipDrift(self.root.clone()))?;
            let staging = parent.join(format!(".{leaf}.runnermesh-init-{:032x}", unique_suffix()));
            fs::create_dir(&staging)
                .map_err(|error| InstallError::Io(format!("create init staging: {error}")))?;
            let result = (|| {
                for directory in [VERSIONS_DIR, BIN_DIR, CONFIG_DIR, STATE_DIR, LOGS_DIR] {
                    fs::create_dir(staging.join(directory)).map_err(|error| {
                        InstallError::Io(format!("create init directory {directory}: {error}"))
                    })?;
                }
                let state = initial_installation_state();
                atomic_write(
                    &staging.join(LEDGER_FILE),
                    &serde_json::to_vec_pretty(&state)
                        .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?,
                )
                .map_err(|error| InstallError::Io(format!("write init ledger: {error}")))?;
                parent_guards.verify()?;
                fs::rename(&staging, &self.root)
                    .map_err(|error| InstallError::Io(format!("commit init root: {error}")))?;
                Ok::<_, InstallError>(state)
            })();
            if result.is_err() && staging.exists() && !is_reparse_point(&staging)? {
                let _ = fs::remove_dir_all(&staging);
            }
            return result;
        }
        let ledger = self.root.join(LEDGER_FILE);
        if ledger.exists() {
            return self.open_existing_for_staging();
        }
        if fs::read_dir(&self.root)
            .map_err(InstallError::io)?
            .next()
            .is_some()
        {
            return Err(InstallError::ForeignContent(self.root.clone()));
        }
        Err(InstallError::ForeignContent(self.root.clone()))
    }

    fn open_existing_for_staging(&self) -> Result<InstallationState, InstallError> {
        self.assert_runtime_root_safe()?;
        if self.read_uninstall_transaction()?.is_some() {
            return Err(InstallError::UninstallInProgress);
        }
        if let Some(pending) = self.read_transaction()? {
            // Never silently finish an activation transaction during inactive
            // slot staging; activation recovery must run under the safe-point guard.
            if pending.previous.active_version != pending.desired.active_version {
                return Err(InstallError::UnreconciledTransaction);
            }
            self.recover_pending_transaction()?;
        }
        self.read_state_file()
    }

    fn open_existing(&self) -> Result<InstallationState, InstallError> {
        self.assert_runtime_root_safe()?;
        if self.read_uninstall_transaction()?.is_some() {
            return Err(InstallError::UninstallInProgress);
        }
        self.recover_pending_transaction()?;
        self.read_state_file()
    }

    fn guard_owned_directories(&self) -> Result<ExistingDirectoryGuards, InstallError> {
        let mut guards = guard_existing_directories(&self.root)?;
        for directory in [VERSIONS_DIR, BIN_DIR, CONFIG_DIR, STATE_DIR, LOGS_DIR] {
            guards.extend(guard_existing_directories(&self.root.join(directory))?);
        }
        Ok(guards)
    }

    fn uninstall_transaction_path(&self) -> PathBuf {
        self.state_dir().join(UNINSTALL_TRANSACTION_FILE)
    }

    fn uninstall_receipt_path(&self) -> PathBuf {
        self.state_dir().join(UNINSTALL_RECEIPT_FILE)
    }

    fn read_uninstall_transaction(&self) -> Result<Option<UninstallTransaction>, InstallError> {
        let path = self.uninstall_transaction_path();
        let Some(bytes) = read_optional_owned_file(&path)? else {
            return Ok(None);
        };
        let transaction = serde_json::from_slice::<UninstallTransaction>(&bytes)
            .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?;
        validate_uninstall_transaction(&transaction)?;
        Ok(Some(transaction))
    }

    fn read_uninstall_receipt(&self) -> Result<Option<DurableUninstallReceipt>, InstallError> {
        let path = self.uninstall_receipt_path();
        let Some(bytes) = read_optional_owned_file(&path)? else {
            return Ok(None);
        };
        let receipt = serde_json::from_slice::<DurableUninstallReceipt>(&bytes)
            .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?;
        if receipt.schema_version != UNINSTALL_TRANSACTION_SCHEMA_VERSION
            || self.root.join(LEDGER_FILE).exists()
            || self.root.join(CURRENT_FILE).exists()
            || self.versions_dir().exists()
            || self.root.join(BIN_DIR).exists()
        {
            return Err(InstallError::DamagedMetadata(
                "invalid uninstall completion receipt".to_owned(),
            ));
        }
        Ok(Some(receipt))
    }

    fn write_uninstall_transaction(
        &self,
        transaction: &UninstallTransaction,
    ) -> Result<(), InstallError> {
        validate_uninstall_transaction(transaction)?;
        atomic_write(
            &self.uninstall_transaction_path(),
            &serde_json::to_vec_pretty(transaction)
                .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?,
        )
        .map_err(InstallError::io)
    }

    fn resume_uninstall(
        &self,
        backend: &impl AutostartBackend,
        transaction: &mut UninstallTransaction,
    ) -> Result<UninstallReceipt, InstallError> {
        self.resume_uninstall_with_hook(backend, transaction, || Ok(()))
    }

    fn resume_uninstall_with_hook(
        &self,
        backend: &impl AutostartBackend,
        transaction: &mut UninstallTransaction,
        after_root_detached: impl FnOnce() -> Result<(), InstallError>,
    ) -> Result<UninstallReceipt, InstallError> {
        let root_guards = guard_existing_directories(&self.state_dir())?;
        root_guards.verify()?;
        validate_uninstall_transaction(transaction)?;
        if transaction.phase == UninstallPhase::Intent {
            let _ = self.disable_autostart(backend)?;
            transaction.phase = UninstallPhase::AutostartRemoved;
            self.write_uninstall_transaction(transaction)?;
        }
        if transaction.phase == UninstallPhase::AutostartRemoved {
            root_guards.verify()?;
            self.quarantine_uninstall_content(transaction)?;
            transaction.phase = UninstallPhase::Quarantined;
            self.write_uninstall_transaction(transaction)?;
        }
        if transaction.phase == UninstallPhase::Quarantined {
            root_guards.verify()?;
            self.cleanup_uninstall_quarantine(transaction)?;
            transaction.phase = UninstallPhase::Cleaned;
            self.write_uninstall_transaction(transaction)?;
        }

        let removed_versions = transaction.state.versions.len();
        atomic_write(
            &self.uninstall_receipt_path(),
            &serde_json::to_vec_pretty(&DurableUninstallReceipt {
                schema_version: UNINSTALL_TRANSACTION_SCHEMA_VERSION,
                removed_versions,
            })
            .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?,
        )
        .map_err(InstallError::io)?;
        remove_owned_file(&self.uninstall_transaction_path())?;
        #[cfg(windows)]
        drop(root_guards);
        for directory in [CONFIG_DIR, LOGS_DIR] {
            let directory = self.root.join(directory);
            if directory.exists() && is_empty_dir(&directory)? {
                fs::remove_dir(&directory).map_err(InstallError::io)?;
            }
        }
        let agent_state = self.agent_state_dir();
        if agent_state.exists() && !is_reparse_point(&agent_state)? && is_empty_dir(&agent_state)? {
            fs::remove_dir(&agent_state).map_err(InstallError::io)?;
        }

        let state_entries = fs::read_dir(self.state_dir())
            .map_err(InstallError::io)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(InstallError::io)?;
        let only_receipt = state_entries.len() == 1
            && state_entries[0].file_name().to_string_lossy() == UNINSTALL_RECEIPT_FILE;
        let root_entries = fs::read_dir(&self.root)
            .map_err(InstallError::io)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(InstallError::io)?;
        let only_state =
            root_entries.len() == 1 && root_entries[0].file_name().to_string_lossy() == STATE_DIR;
        let root_removed = only_receipt && only_state;
        if root_removed {
            let detached = self.detached_uninstall_path()?;
            if detached.exists() {
                return Err(InstallError::ForeignContent(detached));
            }
            fs::rename(&self.root, &detached).map_err(InstallError::io)?;
            after_root_detached()?;
            let recovered = self
                .cleanup_detached_uninstall()?
                .ok_or(InstallError::OwnershipDrift(detached))?;
            if recovered.removed_versions != removed_versions {
                return Err(InstallError::DamagedMetadata(
                    "detached uninstall receipt changed".to_owned(),
                ));
            }
        }
        Ok(UninstallReceipt {
            removed_versions,
            root_removed,
            foreign_content_preserved: !root_removed,
        })
    }

    fn detached_uninstall_path(&self) -> Result<PathBuf, InstallError> {
        let parent = self
            .root
            .parent()
            .ok_or_else(|| InstallError::OwnershipDrift(self.root.clone()))?;
        let leaf = self
            .root
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| InstallError::OwnershipDrift(self.root.clone()))?;
        Ok(parent.join(format!(".{leaf}.runnermesh-uninstall-detached")))
    }

    fn cleanup_detached_uninstall(&self) -> Result<Option<UninstallReceipt>, InstallError> {
        self.assert_runtime_root_safe()?;
        let detached = self.detached_uninstall_path()?;
        if !detached.exists() {
            return Ok(None);
        }
        let receipt = {
            let parent_guards = guard_existing_directories(&detached)?;
            parent_guards.verify()?;
            if !detached.is_dir() || is_reparse_point(&detached)? {
                return Err(InstallError::OwnershipDrift(detached));
            }
            let root_entries = fs::read_dir(&detached)
                .map_err(InstallError::io)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(InstallError::io)?;
            if root_entries.len() != 1 || root_entries[0].file_name().to_string_lossy() != STATE_DIR
            {
                return Err(InstallError::OwnershipDrift(detached));
            }
            let state = detached.join(STATE_DIR);
            if !state.is_dir() || is_reparse_point(&state)? {
                return Err(InstallError::OwnershipDrift(state));
            }
            let state_entries = fs::read_dir(&state)
                .map_err(InstallError::io)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(InstallError::io)?;
            if state_entries.len() != 1
                || state_entries[0].file_name().to_string_lossy() != UNINSTALL_RECEIPT_FILE
            {
                return Err(InstallError::OwnershipDrift(state));
            }
            let receipt_path = state.join(UNINSTALL_RECEIPT_FILE);
            let bytes = read_optional_owned_file(&receipt_path)?
                .ok_or_else(|| InstallError::OwnershipDrift(receipt_path.clone()))?;
            let receipt = serde_json::from_slice::<DurableUninstallReceipt>(&bytes)
                .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?;
            if receipt.schema_version != UNINSTALL_TRANSACTION_SCHEMA_VERSION {
                return Err(InstallError::DamagedMetadata(
                    "invalid detached uninstall completion receipt".to_owned(),
                ));
            }
            parent_guards.verify()?;
            receipt
        };
        fs::remove_dir_all(&detached).map_err(InstallError::io)?;
        Ok(Some(UninstallReceipt {
            removed_versions: receipt.removed_versions,
            root_removed: true,
            foreign_content_preserved: false,
        }))
    }

    fn quarantine_uninstall_content(
        &self,
        transaction: &UninstallTransaction,
    ) -> Result<(), InstallError> {
        let quarantine = uninstall_quarantine_paths(self, transaction);
        quarantine_versions(
            &self.versions_dir(),
            &quarantine.versions,
            &transaction.state,
        )?;
        quarantine_bin(
            &self.root.join(BIN_DIR),
            &quarantine.bin,
            &transaction.state,
        )?;
        if let Some(artifacts) = activation_artifacts(&transaction.state)? {
            quarantine_file(
                &self.root.join(CURRENT_FILE),
                &quarantine.current,
                &artifacts.current_bytes,
            )?;
        } else if self.root.join(CURRENT_FILE).exists() || quarantine.current.exists() {
            return Err(InstallError::OwnershipDrift(self.root.join(CURRENT_FILE)));
        }
        quarantine_desktop_tray_marker(self, &quarantine.desktop_tray_marker)?;
        quarantine_runtime_binding(self, transaction, &quarantine.binding)?;
        quarantine_file(
            &self.root.join(LEDGER_FILE),
            &quarantine.ledger,
            &serde_json::to_vec_pretty(&transaction.state)
                .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?,
        )
    }

    fn cleanup_uninstall_quarantine(
        &self,
        transaction: &UninstallTransaction,
    ) -> Result<(), InstallError> {
        let quarantine = uninstall_quarantine_paths(self, transaction);
        for directory in [quarantine.versions, quarantine.bin] {
            if directory.exists() {
                if !directory.is_dir() || is_reparse_point(&directory)? {
                    return Err(InstallError::OwnershipDrift(directory));
                }
                fs::remove_dir_all(&directory).map_err(InstallError::io)?;
            }
        }
        for file in [
            quarantine.current,
            quarantine.desktop_tray_marker,
            quarantine.binding,
            quarantine.ledger,
        ] {
            remove_owned_file(&file)?;
        }
        Ok(())
    }

    fn read_state_file(&self) -> Result<InstallationState, InstallError> {
        let ledger = self.root.join(LEDGER_FILE);
        if is_reparse_point(&ledger)? {
            return Err(InstallError::OwnershipDrift(ledger));
        }
        let bytes = fs::read(&ledger).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                InstallError::MissingLedger
            } else {
                InstallError::io(error)
            }
        })?;
        let state = serde_json::from_slice::<InstallationState>(&bytes)
            .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?;
        validate_installation_state_contract(&state)?;
        Ok(state)
    }

    fn transaction_path(&self) -> PathBuf {
        self.state_dir().join(INSTALL_TRANSACTION_FILE)
    }

    fn read_transaction(&self) -> Result<Option<InstallationTransaction>, InstallError> {
        let path = self.transaction_path();
        if is_reparse_point(&path)? {
            return Err(InstallError::OwnershipDrift(path));
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(InstallError::io(error)),
        };
        let transaction = serde_json::from_slice::<InstallationTransaction>(&bytes)
            .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?;
        if transaction.schema_version != INSTALL_TRANSACTION_SCHEMA_VERSION
            || transaction.desired.active_version.is_none()
        {
            return Err(InstallError::DamagedMetadata(
                "invalid installation transaction".to_owned(),
            ));
        }
        validate_installation_state_contract(&transaction.previous)?;
        validate_installation_state_contract(&transaction.desired)?;
        Ok(Some(transaction))
    }

    fn begin_transaction(&self, transaction: &InstallationTransaction) -> Result<(), InstallError> {
        if self.read_transaction()?.is_some() {
            return Err(InstallError::UnreconciledTransaction);
        }
        let bytes = serde_json::to_vec_pretty(transaction)
            .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?;
        durable_create_new(&self.transaction_path(), &bytes).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                InstallError::UnreconciledTransaction
            } else {
                InstallError::io(error)
            }
        })
    }

    fn write_transaction(&self, transaction: &InstallationTransaction) -> Result<(), InstallError> {
        let bytes = serde_json::to_vec_pretty(transaction)
            .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?;
        atomic_write(&self.transaction_path(), &bytes).map_err(InstallError::io)
    }

    fn remove_transaction(&self) -> Result<(), InstallError> {
        remove_owned_file(&self.transaction_path())
    }

    fn finish_transaction(
        &self,
        transaction: &mut InstallationTransaction,
    ) -> Result<(), InstallError> {
        let activation_changed =
            transaction.previous.active_version != transaction.desired.active_version;
        if activation_changed {
            self.ensure_activation_artifacts_known(transaction)?;
        }
        self.write_state(&transaction.desired)?;
        if activation_changed {
            let previous_desktop_digest = transaction
                .previous
                .active_version
                .as_deref()
                .map(|version| active_desktop_digest(&transaction.previous, version))
                .transpose()?
                .flatten();
            self.write_activation(&transaction.desired, previous_desktop_digest.as_deref())?;
        }
        transaction.phase = InstallationTransactionPhase::MetadataCommitted;
        self.write_transaction(transaction)?;
        self.verify_state(&transaction.desired)?;
        self.remove_transaction()
    }

    fn ensure_activation_artifacts_known(
        &self,
        transaction: &InstallationTransaction,
    ) -> Result<(), InstallError> {
        let previous = activation_artifacts(&transaction.previous)?;
        let desired = activation_artifacts(&transaction.desired)?;
        let path = self.root.join(CURRENT_FILE);
        {
            let previous_bytes = previous
                .as_ref()
                .map(|value| value.current_bytes.as_slice());
            let desired_bytes = desired.as_ref().map(|value| value.current_bytes.as_slice());
            if is_reparse_point(&path)? {
                return Err(InstallError::OwnershipDrift(path.clone()));
            }
            let observed = match fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(InstallError::io(error)),
            };
            let known = match observed.as_deref() {
                Some(bytes) => previous_bytes == Some(bytes) || desired_bytes == Some(bytes),
                None => previous_bytes.is_none() || desired_bytes.is_none(),
            };
            if !known {
                return Err(InstallError::OwnershipDrift(path));
            }
        }
        let path = self.stable_agent_entry();
        if is_reparse_point(&path)? {
            return Err(InstallError::OwnershipDrift(path));
        }
        let observed = match fs::read(&path) {
            Ok(bytes) => Some(sha256_bytes(&bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(InstallError::io(error)),
        };
        let known = match observed.as_deref() {
            Some(digest) => {
                previous.as_ref().map(|value| value.agent_digest.as_str()) == Some(digest)
                    || desired.as_ref().map(|value| value.agent_digest.as_str()) == Some(digest)
            }
            None => previous.is_none() || desired.is_none(),
        };
        if !known {
            return Err(InstallError::OwnershipDrift(path));
        }

        let desktop_path = self.stable_desktop_entry();
        if is_reparse_point(&desktop_path)? {
            return Err(InstallError::OwnershipDrift(desktop_path));
        }
        let observed_desktop = match fs::read(&desktop_path) {
            Ok(bytes) => Some(sha256_bytes(&bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(InstallError::io(error)),
        };
        let previous_desktop = previous
            .as_ref()
            .and_then(|value| value.desktop_digest.as_deref());
        let desired_desktop = desired
            .as_ref()
            .and_then(|value| value.desktop_digest.as_deref());
        let desktop_known = observed_desktop.as_deref() == previous_desktop
            || observed_desktop.as_deref() == desired_desktop;
        if !desktop_known {
            return Err(InstallError::OwnershipDrift(desktop_path));
        }
        if desired_desktop.is_none() {
            // Rolling back or switching to a legacy slot removes only an owned
            // desktop-tray marker; fail closed before mutating ledger if foreign.
            let _ = self.is_desktop_tray_enabled()?;
        }
        Ok(())
    }

    fn recover_pending_transaction(&self) -> Result<(), InstallError> {
        let Some(mut transaction) = self.read_transaction()? else {
            return Ok(());
        };
        let current = self.read_state_file()?;
        if current != transaction.previous && current != transaction.desired {
            return Err(InstallError::DamagedMetadata(
                "installation ledger differs from both transaction states".to_owned(),
            ));
        }

        let added_versions = transaction
            .desired
            .versions
            .keys()
            .filter(|version| !transaction.previous.versions.contains_key(*version))
            .cloned()
            .collect::<Vec<_>>();
        let removed_versions = transaction
            .previous
            .versions
            .keys()
            .filter(|version| !transaction.desired.versions.contains_key(*version))
            .count();

        match &transaction.staging_name {
            Some(staging_name) => {
                let staging_relative = safe_relative(staging_name)?;
                if staging_relative.components().count() != 1
                    || !staging_name.starts_with(".install-")
                    || added_versions.len() != 1
                    || removed_versions != 0
                {
                    return Err(InstallError::DamagedMetadata(
                        "invalid installation slot transaction".to_owned(),
                    ));
                }
                let version = &added_versions[0];
                let manifest = transaction.desired.versions.get(version).ok_or_else(|| {
                    InstallError::DamagedMetadata("missing desired manifest".to_owned())
                })?;
                let staging = self.state_dir().join(staging_relative);
                let destination = self.versions_dir().join(version);
                let staging_exists = staging.exists();
                let destination_exists = destination.exists();
                if staging_exists && destination_exists {
                    return Err(InstallError::OwnershipDrift(destination));
                }
                if destination_exists {
                    verify_manifest(&destination, manifest)?;
                } else if transaction.phase == InstallationTransactionPhase::Intent {
                    if current != transaction.previous {
                        return Err(InstallError::DamagedMetadata(
                            "intent ledger advanced without a committed slot".to_owned(),
                        ));
                    }
                    if staging_exists {
                        if !staging.is_dir() || is_reparse_point(&staging)? {
                            return Err(InstallError::OwnershipDrift(staging));
                        }
                        fs::remove_dir_all(&staging).map_err(InstallError::io)?;
                    }
                    self.verify_state(&transaction.previous)?;
                    return self.remove_transaction();
                } else if transaction.phase == InstallationTransactionPhase::SlotReady
                    && staging_exists
                {
                    verify_manifest(&staging, manifest)?;
                    fs::rename(&staging, &destination).map_err(InstallError::io)?;
                    transaction.phase = InstallationTransactionPhase::SlotCommitted;
                    self.write_transaction(&transaction)?;
                } else {
                    return Err(InstallError::OwnershipDrift(destination));
                }
            }
            None => {
                if !added_versions.is_empty()
                    || removed_versions != 0
                    || transaction.previous.versions != transaction.desired.versions
                    || transaction.previous.active_version == transaction.desired.active_version
                {
                    return Err(InstallError::DamagedMetadata(
                        "invalid activation-only transaction".to_owned(),
                    ));
                }
            }
        }

        for (version, manifest) in &transaction.desired.versions {
            validate_version(version)?;
            verify_manifest(&self.versions_dir().join(version), manifest)?;
        }
        let expected = transaction
            .desired
            .versions
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        if directory_names(&self.versions_dir())? != expected {
            return Err(InstallError::OwnershipDrift(self.versions_dir()));
        }
        self.finish_transaction(&mut transaction)
    }

    fn verify_state(&self, state: &InstallationState) -> Result<(), InstallError> {
        for directory in [VERSIONS_DIR, BIN_DIR, CONFIG_DIR, STATE_DIR, LOGS_DIR] {
            let path = self.root.join(directory);
            if !path.is_dir() || is_reparse_point(&path)? {
                return Err(InstallError::OwnershipDrift(path));
            }
        }
        for (version, manifest) in &state.versions {
            validate_version(version)?;
            verify_manifest(&self.versions_dir().join(version), manifest)?;
        }
        let expected = state.versions.keys().cloned().collect::<BTreeSet<_>>();
        if directory_names(&self.versions_dir())? != expected {
            return Err(InstallError::OwnershipDrift(self.versions_dir()));
        }
        let bin_expected = expected_bin_files(state);
        if file_names(&self.root.join(BIN_DIR))? != bin_expected {
            return Err(InstallError::OwnershipDrift(self.root.join(BIN_DIR)));
        }
        match &state.active_version {
            None if self.root.join(CURRENT_FILE).exists() => {
                Err(InstallError::OwnershipDrift(self.root.join(CURRENT_FILE)))
            }
            None => Ok(()),
            Some(version) => {
                if !state.versions.contains_key(version) {
                    return Err(InstallError::DamagedMetadata(
                        "active version is absent from ledger".to_owned(),
                    ));
                }
                let current_path = self.root.join(CURRENT_FILE);
                if is_reparse_point(&current_path)? {
                    return Err(InstallError::OwnershipDrift(current_path));
                }
                let current: ActiveVersion =
                    serde_json::from_slice(&fs::read(&current_path).map_err(InstallError::io)?)
                        .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?;
                if current.version != *version {
                    return Err(InstallError::OwnershipDrift(current_path));
                }
                let stable = self.stable_agent_entry();
                if !stable.is_file()
                    || is_reparse_point(&stable)?
                    || sha256_file(&stable).map_err(InstallError::io)?
                        != active_agent_digest(state, version)?
                {
                    return Err(InstallError::OwnershipDrift(stable));
                }
                self.active_agent_path_without_state(version)?;
                if let Some(expected_desktop_digest) = active_desktop_digest(state, version)? {
                    let stable_desktop = self.stable_desktop_entry();
                    if !stable_desktop.is_file()
                        || is_reparse_point(&stable_desktop)?
                        || sha256_file(&stable_desktop).map_err(InstallError::io)?
                            != expected_desktop_digest
                    {
                        return Err(InstallError::OwnershipDrift(stable_desktop));
                    }
                    let _ = self.active_desktop_path_without_state(state, version)?;
                }
                Ok(())
            }
        }?;
        match state.runtime_binding_sha256.as_deref() {
            None if self.runtime_binding_path().exists() => Err(InstallError::RuntimeBindingDrift),
            None => Ok(()),
            Some(expected) => {
                let bytes = read_optional_owned_file(&self.runtime_binding_path())?
                    .ok_or(InstallError::RuntimeBindingDrift)?;
                if bytes.len() > 128 * 1024 || sha256_bytes(&bytes) != expected {
                    return Err(InstallError::RuntimeBindingDrift);
                }
                Ok(())
            }
        }
    }

    fn active_agent_path_without_state(&self, version: &str) -> Result<PathBuf, InstallError> {
        let path = self
            .versions_dir()
            .join(version)
            .join("runnermesh-agent.exe");
        if !path.is_file() || is_reparse_point(&path)? {
            return Err(InstallError::OwnershipDrift(path));
        }
        Ok(path)
    }

    fn active_desktop_path_without_state(
        &self,
        state: &InstallationState,
        version: &str,
    ) -> Result<Option<PathBuf>, InstallError> {
        if active_desktop_digest(state, version)?.is_none() {
            return Ok(None);
        }
        let path = self.versions_dir().join(version).join(STABLE_DESKTOP_ENTRY);
        if !path.is_file() || is_reparse_point(&path)? {
            return Err(InstallError::OwnershipDrift(path));
        }
        Ok(Some(path))
    }

    fn write_activation(
        &self,
        state: &InstallationState,
        previous_desktop_digest: Option<&str>,
    ) -> Result<(), InstallError> {
        let version = state
            .active_version
            .as_deref()
            .ok_or(InstallError::NoActiveVersion)?;
        let _ = self.active_agent_path_without_state(version)?;
        atomic_write(
            &self.root.join(CURRENT_FILE),
            &serde_json::to_vec_pretty(&ActiveVersion {
                version: version.to_owned(),
            })
            .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?,
        )
        .map_err(InstallError::io)?;
        let active_agent = self.active_agent_path_without_state(version)?;
        let bytes = fs::read(active_agent).map_err(InstallError::io)?;
        atomic_write(&self.stable_agent_entry(), &bytes).map_err(InstallError::io)?;
        if let Some(active_desktop) = self.active_desktop_path_without_state(state, version)? {
            let desktop_bytes = fs::read(active_desktop).map_err(InstallError::io)?;
            atomic_write(&self.stable_desktop_entry(), &desktop_bytes).map_err(InstallError::io)?;
        } else {
            remove_owned_desktop_by_digest(&self.stable_desktop_entry(), previous_desktop_digest)?;
            let _ = self.remove_owned_desktop_tray_marker()?;
        }
        Ok(())
    }

    fn write_state(&self, state: &InstallationState) -> Result<(), InstallError> {
        let bytes = serde_json::to_vec_pretty(state)
            .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?;
        atomic_write(&self.root.join(LEDGER_FILE), &bytes).map_err(InstallError::io)
    }
}

fn canonicalize_optional_source(path: &Path) -> Result<Option<PathBuf>, InstallError> {
    match fs::canonicalize(path) {
        Ok(source) => Ok(Some(source)),
        // An immutable release artifact normally runs on a machine where its
        // build checkout does not exist. The absent historical build path
        // cannot overlap the local runtime root; every observable path still
        // passes the ordinary ownership and reparse-point checks below.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(InstallError::io(error)),
    }
}

pub(crate) fn is_development_or_worktree_path(path: &Path) -> bool {
    let lower_str = path.to_string_lossy().to_ascii_lowercase();
    if lower_str.contains("target\\debug")
        || lower_str.contains("target/debug")
        || lower_str.contains("target\\release")
        || lower_str.contains("target/release")
    {
        return true;
    }
    let lower_components: Vec<_> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    if lower_components.iter().any(|c| c == ".git") {
        return true;
    }
    if let Ok(Some(source)) = canonicalize_optional_source(Path::new(env!("CARGO_MANIFEST_DIR"))) {
        if let Ok(canonical) = fs::canonicalize(path) {
            if canonical.starts_with(&source) || canonical.starts_with(source.join("target")) {
                return true;
            }
        } else if path.starts_with(&source) || path.starts_with(source.join("target")) {
            return true;
        }
    }
    let mut current = Some(path);
    while let Some(dir) = current {
        if dir.join(".git").exists() || dir.join("Cargo.toml").exists() {
            return true;
        }
        current = dir.parent();
    }
    false
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstallationState {
    pub schema_version: u32,
    pub active_version: Option<String>,
    pub versions: BTreeMap<String, VersionManifest>,
    pub runtime_binding_sha256: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct VersionManifest {
    pub files: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct ActiveVersion {
    version: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstallReceipt {
    pub version: String,
    pub idempotent: bool,
    pub activated: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum InstallationTransactionPhase {
    Intent,
    SlotReady,
    SlotCommitted,
    MetadataCommitted,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct InstallationTransaction {
    schema_version: u32,
    previous: InstallationState,
    desired: InstallationState,
    staging_name: Option<String>,
    phase: InstallationTransactionPhase,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum UninstallPhase {
    Intent,
    AutostartRemoved,
    Quarantined,
    Cleaned,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct UninstallTransaction {
    schema_version: u32,
    transaction_id: String,
    state: InstallationState,
    phase: UninstallPhase,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct DurableUninstallReceipt {
    schema_version: u32,
    removed_versions: usize,
}

struct UninstallQuarantinePaths {
    versions: PathBuf,
    bin: PathBuf,
    current: PathBuf,
    desktop_tray_marker: PathBuf,
    binding: PathBuf,
    ledger: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UninstallReceipt {
    pub removed_versions: usize,
    pub root_removed: bool,
    pub foreign_content_preserved: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AutostartEntry {
    pub owner: String,
    pub command: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutostartChange {
    Changed,
    Unchanged,
    Drift,
}

/// A backend owns only the RunnerMesh value it addresses; it cannot enumerate
/// or rewrite unrelated startup values.
pub trait AutostartBackend {
    fn read(&self) -> io::Result<Option<AutostartEntry>>;
    fn install_exact(&self, entry: &AutostartEntry) -> io::Result<AutostartChange>;
    fn remove_exact(&self, expected: &AutostartEntry) -> io::Result<AutostartChange>;

    fn read_desktop(&self) -> io::Result<Option<AutostartEntry>> {
        Ok(None)
    }

    fn install_desktop_exact(&self, _entry: &AutostartEntry) -> io::Result<AutostartChange> {
        Ok(AutostartChange::Unchanged)
    }

    fn remove_desktop_exact(&self, _expected: &AutostartEntry) -> io::Result<AutostartChange> {
        Ok(AutostartChange::Unchanged)
    }
}

/// JSON-backed named-value store used solely for deterministic sandbox tests.
#[derive(Clone, Debug)]
pub struct SandboxAutostartBackend {
    path: PathBuf,
    value_name: String,
}

impl SandboxAutostartBackend {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::for_value(path, AUTOSTART_VALUE)
    }

    /// This is useful for fixtures proving that unrelated entries are retained.
    pub fn for_value(path: impl Into<PathBuf>, value_name: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            value_name: value_name.into(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn load(&self) -> io::Result<BTreeMap<String, AutostartEntry>> {
        match fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(error),
        }
    }

    fn store(&self, entries: &BTreeMap<String, AutostartEntry>) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(entries)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        atomic_write(&self.path, &bytes)
    }
}

impl SandboxAutostartBackend {
    fn desktop_value_name(&self) -> String {
        format!("{}Desktop", self.value_name)
    }

    fn install_named_exact(
        &self,
        key: &str,
        entry: &AutostartEntry,
    ) -> io::Result<AutostartChange> {
        if entry.owner != AUTOSTART_OWNER {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "autostart owner is not RunnerMesh",
            ));
        }
        let _guard = SANDBOX_AUTOSTART_LOCK
            .lock()
            .map_err(|_| io::Error::other("autostart lock poisoned"))?;
        let mut entries = self.load()?;
        match entries.get(key) {
            Some(actual) if actual == entry => return Ok(AutostartChange::Unchanged),
            Some(_) => return Ok(AutostartChange::Drift),
            None => {}
        }
        entries.insert(key.to_owned(), entry.clone());
        self.store(&entries)?;
        Ok(AutostartChange::Changed)
    }

    fn remove_named_exact(
        &self,
        key: &str,
        expected: &AutostartEntry,
    ) -> io::Result<AutostartChange> {
        let _guard = SANDBOX_AUTOSTART_LOCK
            .lock()
            .map_err(|_| io::Error::other("autostart lock poisoned"))?;
        let mut entries = self.load()?;
        match entries.get(key) {
            None => return Ok(AutostartChange::Unchanged),
            Some(actual) if actual != expected => return Ok(AutostartChange::Drift),
            Some(_) => {}
        }
        entries.remove(key);
        self.store(&entries)?;
        Ok(AutostartChange::Changed)
    }
}

impl AutostartBackend for SandboxAutostartBackend {
    fn read(&self) -> io::Result<Option<AutostartEntry>> {
        Ok(self.load()?.remove(&self.value_name))
    }

    fn install_exact(&self, entry: &AutostartEntry) -> io::Result<AutostartChange> {
        self.install_named_exact(&self.value_name, entry)
    }

    fn remove_exact(&self, expected: &AutostartEntry) -> io::Result<AutostartChange> {
        self.remove_named_exact(&self.value_name, expected)
    }

    fn read_desktop(&self) -> io::Result<Option<AutostartEntry>> {
        Ok(self.load()?.remove(&self.desktop_value_name()))
    }

    fn install_desktop_exact(&self, entry: &AutostartEntry) -> io::Result<AutostartChange> {
        self.install_named_exact(&self.desktop_value_name(), entry)
    }

    fn remove_desktop_exact(&self, expected: &AutostartEntry) -> io::Result<AutostartChange> {
        self.remove_named_exact(&self.desktop_value_name(), expected)
    }
}

/// Production-capable Windows user-session backend. The caller supplies the
/// exact current-user Startup directory; this type never discovers or mutates
/// any broader startup scope. The exact VBS entry launches the GUI-subsystem
/// stable Agent without a visible console. Creation is create-new only, and
/// removal verifies bytes and deletes the same locked file handle so concurrent
/// replacement cannot turn an owned delete into a foreign delete.
#[cfg(windows)]
#[derive(Clone, Debug)]
pub struct WindowsUserStartupBackend {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
}

#[cfg(windows)]
impl WindowsUserStartupBackend {
    /// Resolve the operating system's Startup known folder for the current
    /// logon token. This is read-only; no entry is created until
    /// `Installation::enable_autostart` calls the conditional backend method.
    pub fn for_current_user() -> io::Result<Self> {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr};
        use windows_sys::Win32::{
            System::Com::CoTaskMemFree,
            UI::Shell::{FOLDERID_Startup, SHGetKnownFolderPath},
        };

        let mut raw = ptr::null_mut();
        // SAFETY: `raw` is a valid out pointer. A null token requests the
        // current user's known folder; the returned allocation is freed below.
        let result =
            unsafe { SHGetKnownFolderPath(&FOLDERID_Startup, 0, ptr::null_mut(), &mut raw) };
        if result < 0 || raw.is_null() {
            return Err(io::Error::other(format!(
                "current-user Startup resolution failed: HRESULT 0x{:08x}",
                result as u32
            )));
        }
        let mut length = 0_usize;
        // SAFETY: a successful `SHGetKnownFolderPath` returns a nul-terminated
        // UTF-16 string. We scan to the terminator before copying.
        unsafe {
            while *raw.add(length) != 0 {
                length += 1;
            }
        }
        // SAFETY: the slice is bounded by the terminator found above.
        let directory = unsafe { OsString::from_wide(std::slice::from_raw_parts(raw, length)) };
        // SAFETY: `raw` is the allocation returned by `SHGetKnownFolderPath`.
        unsafe { CoTaskMemFree(raw.cast()) };
        let backend = Self::new(PathBuf::from(directory));
        backend.validate_path()?;
        Ok(backend)
    }

    pub fn new(startup_directory: impl Into<PathBuf>) -> Self {
        Self {
            path: startup_directory.into().join("RunnerMesh.vbs"),
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn desktop_path(&self) -> PathBuf {
        self.path
            .parent()
            .map(|parent| parent.join("RunnerMeshDesktop.vbs"))
            .unwrap_or_else(|| PathBuf::from("RunnerMeshDesktop.vbs"))
    }

    fn validate_entry_path(path: &Path) -> io::Result<()> {
        validate_explicit_path(path)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "startup path has no parent")
        })?;
        if !parent.is_dir() || is_reparse_point(parent).map_err(io::Error::other)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "startup directory is not an ordinary directory",
            ));
        }
        Ok(())
    }

    fn validate_path(&self) -> io::Result<()> {
        Self::validate_entry_path(&self.path)
    }
}

#[cfg(windows)]
impl AutostartBackend for WindowsUserStartupBackend {
    fn read(&self) -> io::Result<Option<AutostartEntry>> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| io::Error::other("autostart lock poisoned"))?;
        Self::read_unlocked_at(&self.path)
    }

    fn install_exact(&self, entry: &AutostartEntry) -> io::Result<AutostartChange> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| io::Error::other("autostart lock poisoned"))?;
        Self::install_exact_at(&self.path, ".RunnerMesh", entry)
    }

    fn remove_exact(&self, expected: &AutostartEntry) -> io::Result<AutostartChange> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| io::Error::other("autostart lock poisoned"))?;
        Self::remove_exact_at(&self.path, expected)
    }

    fn read_desktop(&self) -> io::Result<Option<AutostartEntry>> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| io::Error::other("autostart lock poisoned"))?;
        Self::read_unlocked_at(&self.desktop_path())
    }

    fn install_desktop_exact(&self, entry: &AutostartEntry) -> io::Result<AutostartChange> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| io::Error::other("autostart lock poisoned"))?;
        Self::install_exact_at(&self.desktop_path(), ".RunnerMeshDesktop", entry)
    }

    fn remove_desktop_exact(&self, expected: &AutostartEntry) -> io::Result<AutostartChange> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| io::Error::other("autostart lock poisoned"))?;
        Self::remove_exact_at(&self.desktop_path(), expected)
    }
}

#[cfg(windows)]
impl WindowsUserStartupBackend {
    fn read_unlocked_at(path: &Path) -> io::Result<Option<AutostartEntry>> {
        Self::validate_entry_path(path)?;
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if bytes.len() > 32 * 1024 || is_reparse_point(path).map_err(io::Error::other)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "startup entry is foreign or unsafe",
            ));
        }
        parse_windows_startup_entry(&bytes).map(Some)
    }

    fn install_exact_at(
        path: &Path,
        staging_prefix: &str,
        entry: &AutostartEntry,
    ) -> io::Result<AutostartChange> {
        Self::validate_entry_path(path)?;
        let directory_guards = guard_existing_directories(path)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        directory_guards
            .verify()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let bytes = windows_startup_entry_bytes(entry)?;
        match Self::read_unlocked_at(path) {
            Ok(Some(actual)) if actual == *entry => return Ok(AutostartChange::Unchanged),
            Ok(Some(_)) => return Ok(AutostartChange::Drift),
            Ok(None) => {}
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                return Ok(AutostartChange::Drift);
            }
            Err(error) => return Err(error),
        }
        let parent = path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "startup path has no parent")
        })?;
        let staging = parent.join(format!("{staging_prefix}.{:032x}.tmp", unique_suffix()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staging)?;
        let write_result = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        if let Err(error) = write_result {
            let _ = fs::remove_file(&staging);
            return Err(error);
        }
        directory_guards
            .verify()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        match fs::rename(&staging, path) {
            Ok(()) => match Self::read_unlocked_at(path)? {
                Some(actual) if actual == *entry => Ok(AutostartChange::Changed),
                _ => Ok(AutostartChange::Drift),
            },
            Err(error) => {
                let _ = fs::remove_file(&staging);
                match Self::read_unlocked_at(path) {
                    Ok(Some(actual)) if actual == *entry => Ok(AutostartChange::Unchanged),
                    Ok(Some(_)) => Ok(AutostartChange::Drift),
                    Ok(None) => Err(error),
                    Err(read_error) if read_error.kind() == io::ErrorKind::InvalidData => {
                        Ok(AutostartChange::Drift)
                    }
                    Err(read_error) => Err(read_error),
                }
            }
        }
    }

    fn remove_exact_at(path: &Path, expected: &AutostartEntry) -> io::Result<AutostartChange> {
        Self::validate_entry_path(path)?;
        let directory_guards = guard_existing_directories(path)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        directory_guards
            .verify()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        delete_windows_file_if_exact(path, &windows_startup_entry_bytes(expected)?)
    }
}

#[cfg(windows)]
fn windows_startup_entry_bytes(entry: &AutostartEntry) -> io::Result<Vec<u8>> {
    if entry.owner != AUTOSTART_OWNER
        || entry.command.is_empty()
        || entry.command.contains(['\r', '\n'])
        || entry.command.len() > 16 * 1024
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid RunnerMesh startup entry",
        ));
    }
    let command = entry.command.replace('"', "\"\"");
    Ok(format!(
        "' RunnerMesh owner={AUTOSTART_OWNER}\r\nCreateObject(\"WScript.Shell\").Run \"{command}\", 0, False\r\n"
    )
    .into_bytes())
}

#[cfg(windows)]
fn parse_windows_startup_entry(bytes: &[u8]) -> io::Result<AutostartEntry> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "startup entry is not UTF-8"))?;
    let prefix =
        format!("' RunnerMesh owner={AUTOSTART_OWNER}\r\nCreateObject(\"WScript.Shell\").Run \"");
    let encoded = text
        .strip_prefix(&prefix)
        .and_then(|value| value.strip_suffix("\", 0, False\r\n"))
        .filter(|value| !value.is_empty() && !value.contains(['\r', '\n']))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "startup entry is foreign"))?;
    let entry = AutostartEntry {
        owner: AUTOSTART_OWNER.to_owned(),
        command: encoded.replace("\"\"", "\""),
    };
    if windows_startup_entry_bytes(&entry)? != bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "startup entry is not canonical",
        ));
    }
    Ok(entry)
}

#[cfg(windows)]
fn delete_windows_file_if_exact(path: &Path, expected: &[u8]) -> io::Result<AutostartChange> {
    use std::{
        os::windows::{
            ffi::OsStrExt,
            fs::MetadataExt,
            io::{AsRawHandle, FromRawHandle},
        },
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{
            CreateFileW, FileDispositionInfo, SetFileInformationByHandle, DELETE,
            FILE_ATTRIBUTE_NORMAL, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_GENERIC_READ, FILE_SHARE_READ, OPEN_EXISTING,
        },
    };

    let wide = path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // SAFETY: the path is nul-terminated and all pointer arguments remain valid
    // for the call. The returned handle is immediately owned by `File` below.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_GENERIC_READ | DELETE,
            FILE_SHARE_READ,
            ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(2 | 3)) {
            return Ok(AutostartChange::Unchanged);
        }
        return Err(error);
    }
    // SAFETY: `handle` is valid and uniquely transferred into `File`.
    let mut file = unsafe { File::from_raw_handle(handle) };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & 0x400 != 0 {
        return Ok(AutostartChange::Drift);
    }
    let mut bytes = Vec::new();
    (&mut file).take(32 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes != expected {
        return Ok(AutostartChange::Drift);
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the handle belongs to `file`; the fixed-size disposition buffer
    // is valid for this synchronous call. Deletion applies to this exact handle.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            &disposition as *const _ as *const _,
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    drop(file);
    Ok(AutostartChange::Changed)
}

#[derive(Debug, Eq, PartialEq)]
pub enum InstallError {
    Io(String),
    MissingLedger,
    DamagedMetadata(String),
    InvalidPayload(String),
    InvalidVersion(String),
    SourceRuntimeOverlap,
    ForeignContent(PathBuf),
    OwnershipDrift(PathBuf),
    VersionConflict(String),
    UnknownVersion(String),
    NoActiveVersion,
    AutostartDrift,
    UnreconciledTransaction,
    UninstallInProgress,
    PayloadChecksumMismatch { expected: String, actual: String },
    PayloadManifestMismatch,
    DamagedRuntimeBinding,
    RuntimeBindingDrift,
    DesktopNotInstalled,
    RecoveryFailed(String),
}

impl InstallError {
    fn io(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

impl fmt::Display for InstallError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "installation I/O failed: {error}"),
            Self::MissingLedger => formatter.write_str("installation ownership ledger is absent"),
            Self::DamagedMetadata(error) => {
                write!(formatter, "installation ledger is damaged: {error}")
            }
            Self::InvalidPayload(error) => write!(formatter, "invalid payload: {error}"),
            Self::InvalidVersion(version) => write!(formatter, "invalid version: {version}"),
            Self::SourceRuntimeOverlap => {
                formatter.write_str("source/build and installed runtime overlap")
            }
            Self::ForeignContent(path) => {
                write!(formatter, "foreign content at {}", path.display())
            }
            Self::OwnershipDrift(path) => {
                write!(formatter, "ownership drift at {}", path.display())
            }
            Self::VersionConflict(version) => {
                write!(formatter, "immutable slot conflict for {version}")
            }
            Self::UnknownVersion(version) => {
                write!(formatter, "unknown installed version {version}")
            }
            Self::NoActiveVersion => formatter.write_str("no active installed version"),
            Self::AutostartDrift => formatter.write_str("autostart entry is foreign or changed"),
            Self::UnreconciledTransaction => {
                formatter.write_str("installation transaction requires reconciliation")
            }
            Self::UninstallInProgress => {
                formatter.write_str("uninstall transaction requires reconciliation")
            }
            Self::PayloadChecksumMismatch { expected, actual } => write!(
                formatter,
                "payload checksum mismatch: expected {expected}, got {actual}"
            ),
            Self::PayloadManifestMismatch => {
                formatter.write_str("payload members differ from the accepted manifest")
            }
            Self::DamagedRuntimeBinding => {
                formatter.write_str("installed runtime binding is damaged or invalid")
            }
            Self::RuntimeBindingDrift => {
                formatter.write_str("installed runtime binding differs from the accepted binding")
            }
            Self::DesktopNotInstalled => {
                formatter.write_str("active installation slot does not include RunnerMesh Desktop")
            }
            Self::RecoveryFailed(error) => {
                write!(formatter, "installation recovery failed: {error}")
            }
        }
    }
}

impl std::error::Error for InstallError {}

fn initial_installation_state() -> InstallationState {
    InstallationState {
        schema_version: INSTALLATION_SCHEMA_VERSION,
        active_version: None,
        versions: BTreeMap::new(),
        runtime_binding_sha256: None,
    }
}

fn validate_installation_state_contract(state: &InstallationState) -> Result<(), InstallError> {
    if state.schema_version != INSTALLATION_SCHEMA_VERSION {
        return Err(InstallError::DamagedMetadata(
            "unsupported installation schema".to_owned(),
        ));
    }
    if state.versions.is_empty() != state.active_version.is_none() {
        return Err(InstallError::DamagedMetadata(
            "installation active-version contract is inconsistent".to_owned(),
        ));
    }
    if state
        .runtime_binding_sha256
        .as_deref()
        .is_some_and(|digest| !is_lower_hex_digest(digest, 64))
    {
        return Err(InstallError::DamagedMetadata(
            "runtime binding digest is invalid".to_owned(),
        ));
    }
    for (version, manifest) in &state.versions {
        validate_version(version)?;
        if manifest.files.is_empty() || !manifest.files.contains_key("runnermesh-agent.exe") {
            return Err(InstallError::DamagedMetadata(
                "installation manifest is incomplete".to_owned(),
            ));
        }
        for (path, digest) in &manifest.files {
            safe_relative(path)?;
            if !is_lower_hex_digest(digest, 64) {
                return Err(InstallError::DamagedMetadata(
                    "installation manifest digest is invalid".to_owned(),
                ));
            }
        }
    }
    if let Some(active) = &state.active_version {
        validate_version(active)?;
        if !state.versions.contains_key(active) {
            return Err(InstallError::DamagedMetadata(
                "active version is absent from installation state".to_owned(),
            ));
        }
    }
    Ok(())
}

fn validate_uninstall_transaction(transaction: &UninstallTransaction) -> Result<(), InstallError> {
    if transaction.schema_version != UNINSTALL_TRANSACTION_SCHEMA_VERSION
        || transaction.transaction_id.len() != 42
        || !transaction.transaction_id.starts_with("uninstall-")
        || !transaction.transaction_id[10..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(InstallError::DamagedMetadata(
            "invalid uninstall transaction contract".to_owned(),
        ));
    }
    validate_installation_state_contract(&transaction.state)?;
    for (version, manifest) in &transaction.state.versions {
        validate_version(version)?;
        if manifest.files.is_empty()
            || !manifest
                .files
                .values()
                .all(|digest| is_lower_hex_digest(digest, 64))
        {
            return Err(InstallError::DamagedMetadata(
                "invalid uninstall manifest".to_owned(),
            ));
        }
    }
    if let Some(active) = transaction.state.active_version.as_deref() {
        if !transaction.state.versions.contains_key(active) {
            return Err(InstallError::DamagedMetadata(
                "uninstall active version is absent".to_owned(),
            ));
        }
    }
    Ok(())
}

fn is_lower_hex_digest(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn read_optional_owned_file(path: &Path) -> Result<Option<Vec<u8>>, InstallError> {
    if is_reparse_point(path)? {
        return Err(InstallError::OwnershipDrift(path.to_path_buf()));
    }
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(InstallError::io(error)),
    }
}

fn uninstall_quarantine_paths(
    installation: &Installation,
    transaction: &UninstallTransaction,
) -> UninstallQuarantinePaths {
    let prefix = format!(".{}", transaction.transaction_id);
    UninstallQuarantinePaths {
        versions: installation.state_dir().join(format!("{prefix}-versions")),
        bin: installation.state_dir().join(format!("{prefix}-bin")),
        current: installation
            .state_dir()
            .join(format!("{prefix}-current.json")),
        desktop_tray_marker: installation
            .state_dir()
            .join(format!("{prefix}-desktop-tray.enabled")),
        binding: installation
            .state_dir()
            .join(format!("{prefix}-runtime-binding.json")),
        ledger: installation
            .state_dir()
            .join(format!("{prefix}-ledger.json")),
    }
}

fn quarantine_desktop_tray_marker(
    installation: &Installation,
    destination: &Path,
) -> Result<(), InstallError> {
    let source = installation.desktop_tray_marker_path();
    let agent_state = installation.agent_state_dir();
    if agent_state.exists() && (!agent_state.is_dir() || is_reparse_point(&agent_state)?) {
        return Err(InstallError::OwnershipDrift(agent_state));
    }
    match (source.exists(), destination.exists()) {
        (false, false) => Ok(()),
        (true, true) => Err(InstallError::OwnershipDrift(destination.to_path_buf())),
        (true, false) | (false, true) => {
            quarantine_file(&source, destination, DESKTOP_TRAY_MARKER_BYTES)
        }
    }
}

fn quarantine_runtime_binding(
    installation: &Installation,
    transaction: &UninstallTransaction,
    destination: &Path,
) -> Result<(), InstallError> {
    let source = installation.runtime_binding_path();
    let Some(expected_digest) = transaction.state.runtime_binding_sha256.as_deref() else {
        if source.exists() || destination.exists() {
            return Err(InstallError::RuntimeBindingDrift);
        }
        return Ok(());
    };
    let observed_path = match (source.exists(), destination.exists()) {
        (true, false) => source.as_path(),
        (false, true) => destination,
        _ => return Err(InstallError::RuntimeBindingDrift),
    };
    let bytes =
        read_optional_owned_file(observed_path)?.ok_or(InstallError::RuntimeBindingDrift)?;
    if bytes.len() > 128 * 1024 || sha256_bytes(&bytes) != expected_digest {
        return Err(InstallError::RuntimeBindingDrift);
    }
    quarantine_file(&source, destination, &bytes)
}

fn quarantine_versions(
    source: &Path,
    destination: &Path,
    state: &InstallationState,
) -> Result<(), InstallError> {
    match (source.exists(), destination.exists()) {
        (true, true) => return Err(InstallError::OwnershipDrift(destination.to_path_buf())),
        (false, false) => {
            return Err(InstallError::OwnershipDrift(source.to_path_buf()));
        }
        (true, false) => {
            verify_versions_root(source, state)?;
            fs::rename(source, destination).map_err(InstallError::io)?;
        }
        (false, true) => {}
    }
    verify_versions_root(destination, state)
}

fn verify_versions_root(root: &Path, state: &InstallationState) -> Result<(), InstallError> {
    if !root.is_dir() || is_reparse_point(root)? {
        return Err(InstallError::OwnershipDrift(root.to_path_buf()));
    }
    for (version, manifest) in &state.versions {
        verify_manifest(&root.join(version), manifest)?;
    }
    let expected = state.versions.keys().cloned().collect::<BTreeSet<_>>();
    if directory_names(root)? != expected {
        return Err(InstallError::OwnershipDrift(root.to_path_buf()));
    }
    Ok(())
}

fn quarantine_bin(
    source: &Path,
    destination: &Path,
    state: &InstallationState,
) -> Result<(), InstallError> {
    match (source.exists(), destination.exists()) {
        (true, true) => return Err(InstallError::OwnershipDrift(destination.to_path_buf())),
        (false, false) => return Err(InstallError::OwnershipDrift(source.to_path_buf())),
        (true, false) => {
            verify_bin_root(source, state)?;
            fs::rename(source, destination).map_err(InstallError::io)?;
        }
        (false, true) => {}
    }
    verify_bin_root(destination, state)
}

fn verify_bin_root(root: &Path, state: &InstallationState) -> Result<(), InstallError> {
    if !root.is_dir() || is_reparse_point(root)? {
        return Err(InstallError::OwnershipDrift(root.to_path_buf()));
    }
    let expected_files = expected_bin_files(state);
    if file_names(root)? != expected_files {
        return Err(InstallError::OwnershipDrift(root.to_path_buf()));
    }
    if let Some(active) = state.active_version.as_deref() {
        let stable = root.join(STABLE_AGENT_ENTRY);
        if !stable.is_file()
            || is_reparse_point(&stable)?
            || sha256_file(&stable).map_err(InstallError::io)?
                != active_agent_digest(state, active)?
        {
            return Err(InstallError::OwnershipDrift(stable));
        }
        if let Some(expected_desktop_digest) = active_desktop_digest(state, active)? {
            let stable_desktop = root.join(STABLE_DESKTOP_ENTRY);
            if !stable_desktop.is_file()
                || is_reparse_point(&stable_desktop)?
                || sha256_file(&stable_desktop).map_err(InstallError::io)?
                    != expected_desktop_digest
            {
                return Err(InstallError::OwnershipDrift(stable_desktop));
            }
        }
    }
    Ok(())
}

fn quarantine_file(source: &Path, destination: &Path, expected: &[u8]) -> Result<(), InstallError> {
    match (source.exists(), destination.exists()) {
        (true, true) => return Err(InstallError::OwnershipDrift(destination.to_path_buf())),
        (false, false) => return Err(InstallError::OwnershipDrift(source.to_path_buf())),
        (true, false) => {
            if read_optional_owned_file(source)?.as_deref() != Some(expected) {
                return Err(InstallError::OwnershipDrift(source.to_path_buf()));
            }
            fs::rename(source, destination).map_err(InstallError::io)?;
        }
        (false, true) => {}
    }
    if read_optional_owned_file(destination)?.as_deref() != Some(expected) {
        return Err(InstallError::OwnershipDrift(destination.to_path_buf()));
    }
    Ok(())
}

fn validate_version(version: &str) -> Result<(), InstallError> {
    if version.is_empty()
        || version.len() > 128
        || version.starts_with('.')
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(InstallError::InvalidVersion(version.to_owned()));
    }
    Ok(())
}

pub fn manifest_for_payload(payload: &Path) -> Result<VersionManifest, InstallError> {
    let mut files = BTreeMap::new();
    collect_manifest(payload, payload, &mut files)?;
    if files.is_empty() {
        return Err(InstallError::InvalidPayload("payload is empty".to_owned()));
    }
    Ok(VersionManifest { files })
}

fn validate_install_manifest(manifest: &VersionManifest) -> Result<(), InstallError> {
    if manifest.files.is_empty() || !manifest.files.contains_key("runnermesh-agent.exe") {
        return Err(InstallError::InvalidPayload(
            "payload must contain runnermesh-agent.exe".to_owned(),
        ));
    }
    for (path, digest) in &manifest.files {
        safe_relative(path)?;
        if !is_lower_hex_digest(digest, 64) {
            return Err(InstallError::InvalidPayload(
                "payload manifest digest is invalid".to_owned(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn manifest_payload_sha256(manifest: &VersionManifest) -> String {
    let mut hasher = Sha256::new();
    for (path, digest) in &manifest.files {
        hasher.update(path.as_bytes());
        hasher.update([0]);
        hasher.update(digest.as_bytes());
        hasher.update([0]);
    }
    format!("{:x}", hasher.finalize())
}

fn collect_manifest(
    root: &Path,
    current: &Path,
    files: &mut BTreeMap<String, String>,
) -> Result<(), InstallError> {
    for entry in fs::read_dir(current).map_err(InstallError::io)? {
        let entry = entry.map_err(InstallError::io)?;
        let path = entry.path();
        if is_reparse_point(&path)? {
            return Err(InstallError::InvalidPayload(format!(
                "reparse point is not allowed: {}",
                path.display()
            )));
        }
        if path.is_dir() {
            collect_manifest(root, &path, files)?;
        } else if path.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|error| InstallError::InvalidPayload(error.to_string()))?;
            let key = relative_key(relative)?;
            if files
                .insert(key.clone(), sha256_file(&path).map_err(InstallError::io)?)
                .is_some()
            {
                return Err(InstallError::InvalidPayload(format!(
                    "duplicate payload path {key}"
                )));
            }
        } else {
            return Err(InstallError::InvalidPayload(format!(
                "unsupported payload entry: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn copy_payload(
    source_root: &Path,
    destination_root: &Path,
    manifest: &VersionManifest,
) -> Result<(), InstallError> {
    for relative in manifest.files.keys() {
        let relative = safe_relative(relative)?;
        let source = source_root.join(&relative);
        let destination = destination_root.join(&relative);
        if is_reparse_point(&source)? || !source.is_file() {
            return Err(InstallError::InvalidPayload(source.display().to_string()));
        }
        let parent = destination
            .parent()
            .ok_or_else(|| InstallError::InvalidPayload("payload file has no parent".to_owned()))?;
        fs::create_dir_all(parent).map_err(InstallError::io)?;
        fs::copy(source, destination).map_err(InstallError::io)?;
    }
    Ok(())
}

fn verify_manifest(root: &Path, manifest: &VersionManifest) -> Result<(), InstallError> {
    if !root.is_dir() || is_reparse_point(root)? {
        return Err(InstallError::OwnershipDrift(root.to_path_buf()));
    }
    let observed = manifest_for_payload(root)?;
    if &observed != manifest {
        return Err(InstallError::OwnershipDrift(root.to_path_buf()));
    }
    Ok(())
}

fn directory_names(path: &Path) -> Result<BTreeSet<String>, InstallError> {
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(path).map_err(InstallError::io)? {
        let entry = entry.map_err(InstallError::io)?;
        let candidate = entry.path();
        if !candidate.is_dir() || is_reparse_point(&candidate)? {
            return Err(InstallError::OwnershipDrift(path.to_path_buf()));
        }
        names.insert(entry.file_name().to_string_lossy().into_owned());
    }
    Ok(names)
}

fn file_names(path: &Path) -> Result<BTreeSet<String>, InstallError> {
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(path).map_err(InstallError::io)? {
        let entry = entry.map_err(InstallError::io)?;
        let candidate = entry.path();
        if !candidate.is_file() || is_reparse_point(&candidate)? {
            return Err(InstallError::OwnershipDrift(path.to_path_buf()));
        }
        names.insert(entry.file_name().to_string_lossy().into_owned());
    }
    Ok(names)
}

fn safe_relative(value: &str) -> Result<PathBuf, InstallError> {
    let path = Path::new(value);
    if path.components().any(|component| {
        !matches!(component, Component::Normal(_))
            || matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
    }) {
        return Err(InstallError::InvalidPayload(value.to_owned()));
    }
    Ok(path.to_path_buf())
}

fn relative_key(path: &Path) -> Result<String, InstallError> {
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(InstallError::InvalidPayload(path.display().to_string()));
    }
    path.to_str()
        .map(|value| value.replace('\\', "/"))
        .ok_or_else(|| InstallError::InvalidPayload(path.display().to_string()))
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, io::Error> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(crate) fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn expected_bin_files(state: &InstallationState) -> BTreeSet<String> {
    let Some(active) = state.active_version.as_deref() else {
        return BTreeSet::new();
    };
    let mut expected = BTreeSet::from([STABLE_AGENT_ENTRY.to_owned()]);
    if state
        .versions
        .get(active)
        .is_some_and(|manifest| manifest.files.contains_key(STABLE_DESKTOP_ENTRY))
    {
        expected.insert(STABLE_DESKTOP_ENTRY.to_owned());
    }
    expected
}

fn active_agent_digest(state: &InstallationState, version: &str) -> Result<String, InstallError> {
    state
        .versions
        .get(version)
        .and_then(|manifest| manifest.files.get("runnermesh-agent.exe"))
        .cloned()
        .ok_or_else(|| {
            InstallError::DamagedMetadata("active Agent is absent from manifest".to_owned())
        })
}

fn active_desktop_digest(
    state: &InstallationState,
    version: &str,
) -> Result<Option<String>, InstallError> {
    let manifest = state.versions.get(version).ok_or_else(|| {
        InstallError::DamagedMetadata("active version is absent from ledger".to_owned())
    })?;
    Ok(manifest.files.get(STABLE_DESKTOP_ENTRY).cloned())
}

struct ActivationArtifacts {
    current_bytes: Vec<u8>,
    agent_digest: String,
    desktop_digest: Option<String>,
}

fn activation_artifacts(
    state: &InstallationState,
) -> Result<Option<ActivationArtifacts>, InstallError> {
    let Some(version) = state.active_version.as_deref() else {
        return Ok(None);
    };
    validate_version(version)?;
    if !state.versions.contains_key(version) {
        return Err(InstallError::DamagedMetadata(
            "active version is absent from ledger".to_owned(),
        ));
    }
    let current_bytes = serde_json::to_vec_pretty(&ActiveVersion {
        version: version.to_owned(),
    })
    .map_err(|error| InstallError::DamagedMetadata(error.to_string()))?;
    Ok(Some(ActivationArtifacts {
        current_bytes,
        agent_digest: active_agent_digest(state, version)?,
        desktop_digest: active_desktop_digest(state, version)?,
    }))
}

/// Persist a complete replacement without deleting the destination first.
/// Windows uses a write-through replace operation because `rename` cannot
/// safely replace an existing destination there.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory_guards = guard_existing_directories(path)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;
    if path.exists()
        && is_reparse_point(path)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing reparse destination",
        ));
    }
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("runnermesh"),
        unique_suffix()
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        directory_guards
            .verify()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        replace_file(&temporary, path)
    })();
    if result.is_err() && temporary.exists() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn durable_create_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory_guards = guard_existing_directories(path)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;
    directory_guards
        .verify()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(windows)]
fn replace_file(temporary: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let temporary = validate_explicit_path(temporary)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let destination = validate_explicit_path(destination)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let temporary: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // SAFETY: both buffers are nul-terminated and alive for this call.
    if unsafe {
        MoveFileExW(
            temporary.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace_file(temporary: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(temporary, destination)
}

/// Returns `true` strictly for Apple's immutable root-owned Darwin Sealed System Volume
/// root compatibility symlinks (`/var -> private/var`, `/tmp -> private/tmp`, `/etc -> private/etc`)
/// so standard macOS paths (including `$TMPDIR` under `/var/folders/...`) do not false-positive
/// as user-writable ownership drift, while every user-created symlink still fails closed.
#[cfg(target_os = "macos")]
pub(crate) fn is_macos_sealed_root_symlink(path: &Path, metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    if !metadata.file_type().is_symlink() || metadata.uid() != 0 {
        return false;
    }
    let expected = if path == Path::new("/var") {
        "private/var"
    } else if path == Path::new("/tmp") {
        "private/tmp"
    } else if path == Path::new("/etc") {
        "private/etc"
    } else {
        return false;
    };
    let Ok(target) = fs::read_link(path) else {
        return false;
    };
    let target_str = target.to_string_lossy();
    let normalized = target_str.trim_start_matches('/');
    normalized == expected
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn is_macos_sealed_root_symlink(_path: &Path, _metadata: &fs::Metadata) -> bool {
    false
}

pub(crate) fn is_reparse_or_symlink_meta(path: &Path, metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = path;
        metadata.file_type().is_symlink() || (metadata.file_attributes() & 0x400) != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink() && !is_macos_sealed_root_symlink(path, metadata)
    }
}

pub(crate) fn is_reparse_point(path: &Path) -> Result<bool, InstallError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(is_reparse_or_symlink_meta(path, &metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(InstallError::io(error)),
    }
}

pub(crate) struct ExistingDirectoryGuards {
    #[cfg(windows)]
    handles: Vec<GuardedDirectory>,
}

impl ExistingDirectoryGuards {
    fn empty() -> Self {
        Self {
            #[cfg(windows)]
            handles: Vec::new(),
        }
    }

    fn extend(&mut self, other: Self) {
        #[cfg(windows)]
        self.handles.extend(other.handles);
        #[cfg(not(windows))]
        let _ = other;
    }

    pub(crate) fn verify(&self) -> Result<(), InstallError> {
        #[cfg(windows)]
        for guarded in &self.handles {
            let observed = open_guarded_directory(&guarded.path)?;
            if guarded.identity != observed.identity {
                return Err(InstallError::OwnershipDrift(guarded.path.clone()));
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
struct GuardedDirectory {
    path: PathBuf,
    identity: (u32, u32, u32),
    _file: File,
}

/// Retain an identity handle for every currently existing directory in a path.
/// Mutation boundaries re-open and compare those identities so a renamed or
/// junction-replaced ancestor fails closed. This narrow primitive is used only
/// by install/package ownership operations.
pub(crate) fn guard_existing_directories(
    path: &Path,
) -> Result<ExistingDirectoryGuards, InstallError> {
    let normalized = validate_explicit_path(path)?;
    #[cfg(windows)]
    {
        let mut guards = ExistingDirectoryGuards::empty();
        let mut directories = normalized
            .ancestors()
            .filter(|candidate| candidate.is_dir())
            .map(Path::to_path_buf)
            .collect::<Vec<_>>();
        directories.reverse();
        directories.dedup();
        for directory in directories {
            guards.handles.push(open_guarded_directory(&directory)?);
        }
        Ok(guards)
    }
    #[cfg(not(windows))]
    {
        let _ = normalized;
        Ok(ExistingDirectoryGuards::empty())
    }
}

#[cfg(windows)]
fn open_guarded_directory(path: &Path) -> Result<GuardedDirectory, InstallError> {
    use std::os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    };
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{
            CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
    };

    let wide = path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // SAFETY: `wide` is a live nul-terminated UTF-16 path. Omitting
    // FILE_SHARE_DELETE denies ordinary delete-sharing while the retained
    // handle also supplies a stable identity for explicit boundary readback.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(InstallError::io(io::Error::last_os_error()));
    }
    // SAFETY: the valid handle is transferred exactly once into `File`.
    let file = unsafe { File::from_raw_handle(handle) };
    let mut information = unsafe { std::mem::zeroed::<BY_HANDLE_FILE_INFORMATION>() };
    // SAFETY: `information` is a correctly sized writable output buffer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(InstallError::io(io::Error::last_os_error()));
    }
    if information.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(InstallError::OwnershipDrift(path.to_path_buf()));
    }
    Ok(GuardedDirectory {
        path: path.to_path_buf(),
        identity: (
            information.dwVolumeSerialNumber,
            information.nFileIndexHigh,
            information.nFileIndexLow,
        ),
        _file: file,
    })
}

pub(crate) fn validate_explicit_path(path: &Path) -> Result<PathBuf, InstallError> {
    if !path.is_absolute()
        || path.components().any(|component| match component {
            Component::CurDir | Component::ParentDir => true,
            Component::Normal(value) => {
                let value = value.to_string_lossy();
                value.contains(':') || value.ends_with('.') || value.ends_with(' ')
            }
            Component::Prefix(_) | Component::RootDir => false,
        })
    {
        return Err(InstallError::OwnershipDrift(path.to_path_buf()));
    }

    let existing = path
        .ancestors()
        .find(|candidate| fs::symlink_metadata(candidate).is_ok())
        .ok_or_else(|| InstallError::OwnershipDrift(path.to_path_buf()))?;
    for ancestor in existing.ancestors() {
        if is_reparse_point(ancestor)? {
            return Err(InstallError::OwnershipDrift(ancestor.to_path_buf()));
        }
    }
    let canonical = fs::canonicalize(existing).map_err(InstallError::io)?;
    let suffix = path
        .strip_prefix(existing)
        .map_err(|_| InstallError::OwnershipDrift(path.to_path_buf()))?;
    if suffix.as_os_str().is_empty() {
        Ok(canonical)
    } else {
        Ok(canonical.join(suffix))
    }
}

fn remove_owned_desktop_by_digest(
    path: &Path,
    expected_sha256: Option<&str>,
) -> Result<(), InstallError> {
    let Some(expected) = expected_sha256 else {
        if path.exists() || is_reparse_point(path)? {
            return Err(InstallError::OwnershipDrift(path.to_path_buf()));
        }
        return Ok(());
    };
    if is_reparse_point(path)? {
        return Err(InstallError::OwnershipDrift(path.to_path_buf()));
    }
    #[cfg(windows)]
    {
        match delete_windows_file_if_sha256_matches(path, expected).map_err(InstallError::io)? {
            AutostartChange::Changed | AutostartChange::Unchanged => Ok(()),
            AutostartChange::Drift => Err(InstallError::OwnershipDrift(path.to_path_buf())),
        }
    }
    #[cfg(not(windows))]
    {
        if !path.exists() {
            return Ok(());
        }
        if !path.is_file() || is_reparse_point(path)? {
            return Err(InstallError::OwnershipDrift(path.to_path_buf()));
        }
        if sha256_file(path).map_err(InstallError::io)? != expected {
            return Err(InstallError::OwnershipDrift(path.to_path_buf()));
        }
        fs::remove_file(path).map_err(InstallError::io)
    }
}

#[cfg(windows)]
fn delete_windows_file_if_sha256_matches(
    path: &Path,
    expected_sha256: &str,
) -> io::Result<AutostartChange> {
    use std::{
        os::windows::{
            ffi::OsStrExt,
            fs::MetadataExt,
            io::{AsRawHandle, FromRawHandle},
        },
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{
            CreateFileW, FileDispositionInfo, SetFileInformationByHandle, DELETE,
            FILE_ATTRIBUTE_NORMAL, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_GENERIC_READ, OPEN_EXISTING,
        },
    };

    let wide = path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // SAFETY: `wide` is nul-terminated and alive for this call. Share mode 0
    // denies concurrent replacement while hashing and marking delete-on-close
    // through this exact verified file handle.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_GENERIC_READ | DELETE,
            0,
            ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(2 | 3)) {
            return Ok(AutostartChange::Unchanged);
        }
        return Err(error);
    }
    // SAFETY: `handle` is valid and uniquely transferred into `File`.
    let mut file = unsafe { File::from_raw_handle(handle) };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & 0x400 != 0 {
        return Ok(AutostartChange::Drift);
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 16 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual = format!("{:x}", hasher.finalize());
    if actual != expected_sha256 {
        return Ok(AutostartChange::Drift);
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: `file` owns this exact verified handle; deletion applies strictly
    // to this handle rather than re-resolving the path.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            &disposition as *const _ as *const _,
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    drop(file);
    Ok(AutostartChange::Changed)
}

fn remove_owned_file(path: &Path) -> Result<(), InstallError> {
    if path.exists() {
        if !path.is_file() || is_reparse_point(path)? {
            return Err(InstallError::OwnershipDrift(path.to_path_buf()));
        }
        fs::remove_file(path).map_err(InstallError::io)?;
    }
    Ok(())
}

fn is_empty_dir(path: &Path) -> Result<bool, InstallError> {
    Ok(path.is_dir()
        && fs::read_dir(path)
            .map_err(InstallError::io)?
            .next()
            .is_none())
}

fn unique_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{
        canonicalize_optional_source, manifest_for_payload, sha256_bytes, AutostartBackend,
        AutostartChange, AutostartEntry, InstallError, Installation, InstallationTransaction,
        InstallationTransactionPhase, SandboxAutostartBackend, UninstallPhase,
        UninstallTransaction, INSTALL_TRANSACTION_SCHEMA_VERSION,
        UNINSTALL_TRANSACTION_SCHEMA_VERSION,
    };
    #[cfg(windows)]
    use super::{guard_existing_directories, WindowsUserStartupBackend};

    fn root(name: &str) -> PathBuf {
        let value = std::env::temp_dir().join(format!(
            "runnermesh-installation-{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&value).unwrap();
        value
    }

    fn payload(root: &Path, name: &str) -> PathBuf {
        let payload = root.join(format!("payload-{name}"));
        fs::create_dir_all(&payload).unwrap();
        fs::write(payload.join("runnermesh.exe"), format!("cli-{name}")).unwrap();
        fs::write(
            payload.join("runnermesh-agent.exe"),
            format!("agent-{name}"),
        )
        .unwrap();
        payload
    }

    fn runtime_binding(root: &Path) -> crate::InstalledRuntimeBinding {
        let scope = crate::RegistrationScope::Repository {
            owner: "fixture-owner".to_owned(),
            repository: "fixture-repository".to_owned(),
        };
        crate::InstalledRuntimeBinding::new(
            crate::AdmissionBinding::new(
                scope.clone(),
                42,
                "fixture-runner",
                crate::CredentialReference::new("windows-credential-manager", "fixture-reference")
                    .unwrap(),
                Some(crate::ReservedLabelOwnership::for_runner(scope, 42)),
            )
            .unwrap(),
            crate::ExactLocalRunnerBinding::new(
                root.join("runner"),
                root.join("work"),
                crate::OpaqueIdentityReference::new(
                    crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
                    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                )
                .unwrap(),
            )
            .unwrap(),
            vec!["fixture.exe".to_owned()],
        )
        .unwrap()
    }

    #[test]
    fn immutable_slots_and_stable_autostart_are_sandboxed() {
        let root = root("stable");
        let install = Installation::new(root.join("installed"));
        let payload = payload(&root, "one");
        assert!(install.install("0.1.0", &payload).unwrap().activated);
        assert!(install.install("0.1.0", &payload).unwrap().idempotent);
        let backend = SandboxAutostartBackend::new(root.join("autostart.json"));
        assert!(install.enable_autostart(&backend).unwrap());
        assert!(!install.enable_autostart(&backend).unwrap());
        assert_eq!(
            backend.read().unwrap().unwrap().command,
            format!("\"{}\"", install.stable_agent_entry().display())
        );
        assert!(!backend
            .read()
            .unwrap()
            .unwrap()
            .command
            .contains("target\\debug"));
        assert_eq!(
            fs::read(install.stable_agent_entry()).unwrap(),
            fs::read(payload.join("runnermesh-agent.exe")).unwrap()
        );
        assert_eq!(
            install
                .stable_agent_entry()
                .extension()
                .and_then(|value| value.to_str()),
            Some("exe")
        );
    }

    #[test]
    fn runtime_binding_is_idempotent_drift_safe_and_owned_on_uninstall() {
        let root = root("runtime-binding");
        let install = Installation::new(root.join("installed"));
        install.install("0.1.0", &payload(&root, "one")).unwrap();
        let binding = runtime_binding(&root);
        assert!(install.configure_runtime_binding(&binding).unwrap());
        assert!(!install.configure_runtime_binding(&binding).unwrap());
        assert!(install.runtime_binding().unwrap().unwrap() == binding);
        let state = install.state().unwrap();
        assert_eq!(
            state.runtime_binding_sha256,
            Some(sha256_bytes(
                &fs::read(install.runtime_binding_path()).unwrap()
            ))
        );

        let mut drift = binding;
        drift.process_probe_executables = vec!["other.exe".to_owned()];
        assert_eq!(
            install.configure_runtime_binding(&drift),
            Err(InstallError::RuntimeBindingDrift)
        );

        let receipt = install
            .uninstall(&SandboxAutostartBackend::new(root.join("autostart.json")))
            .unwrap();
        assert!(receipt.root_removed);
        assert!(!install.root().exists());
    }

    #[test]
    fn unanchored_or_replaced_runtime_binding_fails_closed() {
        let root = root("runtime-binding-drift");
        let install = Installation::new(root.join("installed"));
        install.install("0.1.0", &payload(&root, "one")).unwrap();
        let binding = runtime_binding(&root);
        let bytes = serde_json::to_vec_pretty(&binding).unwrap();
        fs::write(install.runtime_binding_path(), &bytes).unwrap();
        assert_eq!(install.state(), Err(InstallError::RuntimeBindingDrift));

        fs::remove_file(install.runtime_binding_path()).unwrap();
        assert!(install.configure_runtime_binding(&binding).unwrap());
        let mut replacement = binding;
        replacement.process_probe_executables = vec!["replacement.exe".to_owned()];
        fs::write(
            install.runtime_binding_path(),
            serde_json::to_vec_pretty(&replacement).unwrap(),
        )
        .unwrap();
        assert_eq!(install.state(), Err(InstallError::RuntimeBindingDrift));
        assert_eq!(
            install.uninstall(&SandboxAutostartBackend::new(root.join("autostart.json"))),
            Err(InstallError::RuntimeBindingDrift)
        );
    }

    #[test]
    fn conflicts_corruption_and_foreign_roots_refuse() {
        let root = root("refusal");
        let install = Installation::new(root.join("installed"));
        install.install("0.1.0", &payload(&root, "one")).unwrap();
        assert!(matches!(
            install.install("0.1.0", &payload(&root, "two")),
            Err(InstallError::VersionConflict(_))
        ));
        fs::write(install.root().join(".runnermesh-installation.json"), b"{").unwrap();
        assert!(matches!(
            install.state(),
            Err(InstallError::DamagedMetadata(_))
        ));

        let foreign = root.join("foreign");
        fs::create_dir_all(&foreign).unwrap();
        fs::write(foreign.join("unrelated.txt"), b"keep").unwrap();
        assert!(matches!(
            Installation::new(&foreign).install("0.1.0", &payload(&root, "three")),
            Err(InstallError::ForeignContent(_))
        ));
    }

    #[test]
    fn autostart_drift_and_unrelated_entries_are_preserved() {
        let root = root("autostart");
        let install = Installation::new(root.join("installed"));
        install.install("0.1.0", &payload(&root, "one")).unwrap();
        let backend = SandboxAutostartBackend::new(root.join("startup.json"));
        let unrelated = SandboxAutostartBackend::for_value(root.join("startup.json"), "OtherApp");
        unrelated
            .install_exact(&AutostartEntry {
                owner: "other".to_owned(),
                command: "other.exe".to_owned(),
            })
            .unwrap_err();
        fs::write(
            root.join("startup.json"),
            r#"{"OtherApp":{"owner":"other","command":"other.exe"}}"#,
        )
        .unwrap();
        install.enable_autostart(&backend).unwrap();
        assert!(install.disable_autostart(&backend).unwrap());
        assert!(
            std::str::from_utf8(&fs::read(root.join("startup.json")).unwrap())
                .unwrap()
                .contains("OtherApp")
        );
        backend
            .install_exact(&AutostartEntry {
                owner: "runnermesh-v01".to_owned(),
                command: "foreign.exe".to_owned(),
            })
            .map(|change| assert_eq!(change, AutostartChange::Changed))
            .unwrap();
        assert_eq!(
            install.enable_autostart(&backend),
            Err(InstallError::AutostartDrift)
        );
    }

    #[test]
    fn uninstall_preserves_unrelated_content_and_source_root_refuses() {
        let root = root("uninstall");
        let install = Installation::new(root.join("installed"));
        install.install("0.1.0", &payload(&root, "one")).unwrap();
        fs::write(install.root().join("keep.txt"), b"unrelated").unwrap();
        let result = install
            .uninstall(&SandboxAutostartBackend::new(root.join("auto.json")))
            .unwrap();
        assert!(result.foreign_content_preserved);
        assert!(install.root().join("keep.txt").is_file());
        assert!(matches!(
            Installation::new(env!("CARGO_MANIFEST_DIR")).install("0.1.0", &payload(&root, "two")),
            Err(InstallError::SourceRuntimeOverlap)
        ));
    }

    #[test]
    fn absent_build_checkout_is_not_required_by_an_installed_runtime() {
        let missing = root("absent-build-checkout").join("never-created");
        assert_eq!(canonicalize_optional_source(&missing).unwrap(), None);
    }

    #[test]
    fn interrupted_initialization_debris_does_not_strand_the_exact_root() {
        let root = root("initialization-interruption");
        let installation_root = root.join("installed");
        let debris = root.join(".installed.runnermesh-init-interrupted");
        fs::create_dir(&debris).unwrap();
        fs::write(debris.join("partial"), b"partial").unwrap();
        let install = Installation::new(&installation_root);
        assert_eq!(
            install.open_or_initialize().unwrap(),
            super::initial_installation_state()
        );
        install.install("0.1.0", &payload(&root, "one")).unwrap();
        assert_eq!(
            install.state().unwrap().active_version.as_deref(),
            Some("0.1.0")
        );
        assert!(debris.is_dir());
    }

    #[test]
    fn interrupted_uninstall_resumes_from_verified_quarantine() {
        let root = root("uninstall-interruption");
        let install = Installation::new(root.join("installed"));
        install.install("0.1.0", &payload(&root, "one")).unwrap();
        install
            .configure_runtime_binding(&runtime_binding(&root))
            .unwrap();
        let backend = SandboxAutostartBackend::new(root.join("autostart.json"));
        install.enable_autostart(&backend).unwrap();
        let mut transaction = UninstallTransaction {
            schema_version: UNINSTALL_TRANSACTION_SCHEMA_VERSION,
            transaction_id: "uninstall-00000000000000000000000000000001".to_owned(),
            state: install.state().unwrap(),
            phase: UninstallPhase::Intent,
        };
        install.write_uninstall_transaction(&transaction).unwrap();
        install.disable_autostart(&backend).unwrap();
        transaction.phase = UninstallPhase::AutostartRemoved;
        install.write_uninstall_transaction(&transaction).unwrap();
        install.quarantine_uninstall_content(&transaction).unwrap();
        assert!(!install.runtime_binding_path().exists());

        let receipt = install.uninstall(&backend).unwrap();
        assert_eq!(receipt.removed_versions, 1);
        assert!(receipt.root_removed);
        assert!(!install.root().exists());
        assert_eq!(backend.read().unwrap(), None);
    }

    #[test]
    fn empty_install_and_final_detach_window_remain_recoverable() {
        let empty_root = root("uninstall-empty");
        let empty = Installation::new(empty_root.join("installed"));
        assert_eq!(
            empty.open_or_initialize().unwrap(),
            super::initial_installation_state()
        );
        let empty_receipt = empty
            .uninstall(&SandboxAutostartBackend::new(
                empty_root.join("autostart.json"),
            ))
            .unwrap();
        assert_eq!(empty_receipt.removed_versions, 0);
        assert!(empty_receipt.root_removed);
        assert!(!empty.root().exists());

        let root = root("uninstall-final-detach");
        let install = Installation::new(root.join("installed"));
        install.install("0.1.0", &payload(&root, "one")).unwrap();
        let backend = SandboxAutostartBackend::new(root.join("autostart.json"));
        let mut transaction = UninstallTransaction {
            schema_version: UNINSTALL_TRANSACTION_SCHEMA_VERSION,
            transaction_id: "uninstall-00000000000000000000000000000002".to_owned(),
            state: install.state().unwrap(),
            phase: UninstallPhase::Intent,
        };
        install.write_uninstall_transaction(&transaction).unwrap();
        assert!(matches!(
            install.resume_uninstall_with_hook(&backend, &mut transaction, || Err(
                InstallError::Io("injected after root detach".to_owned())
            )),
            Err(InstallError::Io(_))
        ));
        assert!(!install.root().exists());
        assert!(install.detached_uninstall_path().unwrap().exists());
        assert!(install.uninstall(&backend).unwrap().root_removed);
        assert!(!install.detached_uninstall_path().unwrap().exists());
    }

    #[test]
    fn accepted_manifest_refuses_staging_tamper_before_installation_mutation() {
        let root = root("accepted-manifest-tamper");
        let source = payload(&root, "one");
        let expected = manifest_for_payload(&source).unwrap();
        fs::write(source.join("runnermesh-agent.exe"), b"changed").unwrap();
        let install = Installation::new(root.join("installed"));
        assert_eq!(
            install.install_with_manifest("0.1.0", &source, &expected),
            Err(InstallError::PayloadManifestMismatch)
        );
        assert!(!install.root().exists());
    }

    #[test]
    fn pending_activation_and_partial_slot_are_deterministically_recovered() {
        let root = root("transaction-recovery");
        let install = Installation::new(root.join("installed"));
        install.install("0.1.0", &payload(&root, "old")).unwrap();
        install.install("0.2.0", &payload(&root, "new")).unwrap();

        let previous = install.state().unwrap();
        let mut desired = previous.clone();
        desired.active_version = Some("0.2.0".to_owned());
        let activation = InstallationTransaction {
            schema_version: INSTALL_TRANSACTION_SCHEMA_VERSION,
            previous: previous.clone(),
            desired: desired.clone(),
            staging_name: None,
            phase: InstallationTransactionPhase::Intent,
        };
        install.begin_transaction(&activation).unwrap();
        install.write_state(&desired).unwrap();
        // `state()` is strictly read-only and must refuse until explicit reconcile.
        assert_eq!(install.state(), Err(InstallError::UnreconciledTransaction));
        assert!(install.transaction_path().exists());
        assert!(install.reconcile_pending_transaction().unwrap());
        assert_eq!(
            install.state().unwrap().active_version.as_deref(),
            Some("0.2.0")
        );
        assert!(!install.transaction_path().exists());

        let previous = install.state().unwrap();
        let next_payload = payload(&root, "third");
        let mut desired = previous.clone();
        desired.versions.insert(
            "0.3.0".to_owned(),
            manifest_for_payload(&next_payload).unwrap(),
        );
        let staging_name = ".install-0.3.0-fixture".to_owned();
        let slot = InstallationTransaction {
            schema_version: INSTALL_TRANSACTION_SCHEMA_VERSION,
            previous: previous.clone(),
            desired,
            staging_name: Some(staging_name.clone()),
            phase: InstallationTransactionPhase::Intent,
        };
        install.begin_transaction(&slot).unwrap();
        let staging = install.state_dir().join(staging_name);
        fs::create_dir(&staging).unwrap();
        fs::write(staging.join("partial"), b"partial").unwrap();
        assert_eq!(install.state(), Err(InstallError::UnreconciledTransaction));
        assert!(install.reconcile_pending_transaction().unwrap());
        assert_eq!(install.state().unwrap(), previous);
        assert!(!staging.exists());
        assert!(!install.transaction_path().exists());
    }

    #[test]
    fn relative_parent_alias_and_second_digest_drift_are_refused() {
        let root = root("path-and-digest");
        let source = payload(&root, "source");
        assert!(matches!(
            Installation::new(PathBuf::from("relative-installed")).install("0.1.0", &source),
            Err(InstallError::OwnershipDrift(_))
        ));
        assert!(matches!(
            Installation::new(root.join("parent").join("..").join("escaped"))
                .install("0.1.0", &source),
            Err(InstallError::OwnershipDrift(_))
        ));

        let install = Installation::new(root.join("installed"));
        let expected = super::manifest_payload_sha256(&manifest_for_payload(&source).unwrap());
        fs::write(
            source.join("runnermesh-agent.exe"),
            b"changed-after-first-digest",
        )
        .unwrap();
        assert!(matches!(
            install.install_with_payload_sha256("0.1.0", &source, &expected),
            Err(InstallError::PayloadChecksumMismatch { .. })
        ));
        assert!(!install.versions_dir().join("0.1.0").exists());
    }

    #[cfg(windows)]
    #[test]
    fn windows_user_startup_backend_is_create_new_handle_bound_and_drift_safe() {
        let root = root("windows-startup");
        let install = Installation::new(root.join("installed"));
        install.install("0.1.0", &payload(&root, "one")).unwrap();
        let startup = root.join("Startup");
        fs::create_dir(&startup).unwrap();
        fs::write(startup.join("OtherApp.cmd"), b"keep").unwrap();
        let backend = WindowsUserStartupBackend::new(&startup);

        let interrupted_staging = startup.join(".RunnerMesh.interrupted.tmp");
        fs::write(&interrupted_staging, b"partial").unwrap();

        assert!(install.enable_autostart(&backend).unwrap());
        assert!(!install.enable_autostart(&backend).unwrap());
        assert_eq!(
            backend.read().unwrap().unwrap(),
            install.expected_autostart_entry()
        );
        let startup_source = fs::read_to_string(backend.path()).unwrap();
        assert!(startup_source.contains("WScript.Shell"));
        assert!(!startup_source.to_ascii_lowercase().contains("cmd.exe"));
        assert_eq!(
            backend.path().extension().and_then(|value| value.to_str()),
            Some("vbs")
        );
        assert!(install.disable_autostart(&backend).unwrap());
        assert!(startup.join("OtherApp.cmd").is_file());
        assert_eq!(fs::read(&interrupted_staging).unwrap(), b"partial");
        assert!(!backend.path().exists());

        assert!(install.enable_autostart(&backend).unwrap());
        fs::write(backend.path(), b"foreign").unwrap();
        assert_eq!(
            install.disable_autostart(&backend),
            Err(InstallError::AutostartDrift)
        );
        assert_eq!(fs::read(backend.path()).unwrap(), b"foreign");
    }

    #[cfg(windows)]
    #[test]
    fn guarded_directory_identity_drift_is_detected_before_mutation() {
        let root = root("directory-guard");
        let protected = root.join("protected");
        fs::create_dir(&protected).unwrap();
        let guard = guard_existing_directories(&protected.join("future")).unwrap();
        let moved = root.join("moved");
        fs::rename(&protected, &moved).unwrap();
        assert!(matches!(guard.verify(), Err(InstallError::Io(_))));
    }

    #[test]
    fn autostart_refuses_target_debug_and_git_worktree_paths() {
        let base = root("worktree-refusal");
        let source = payload(&base, "source");

        // Target debug path refusal
        let debug_root = base.join("target").join("debug").join("installed");
        let debug_install = Installation::new(&debug_root);
        assert_eq!(
            debug_install.install("0.1.0", &source),
            Err(InstallError::SourceRuntimeOverlap)
        );
        let backend = SandboxAutostartBackend::new(base.join("autostart.json"));
        assert_eq!(
            debug_install.enable_autostart(&backend),
            Err(InstallError::SourceRuntimeOverlap)
        );

        // Git worktree path refusal
        let git_root = base.join(".git").join("worktrees").join("installed");
        let git_install = Installation::new(&git_root);
        assert_eq!(
            git_install.install("0.1.0", &source),
            Err(InstallError::SourceRuntimeOverlap)
        );
        assert_eq!(
            git_install.enable_autostart(&backend),
            Err(InstallError::SourceRuntimeOverlap)
        );
    }

    fn paired_payload(root: &Path, name: &str) -> PathBuf {
        let dir = payload(root, name);
        fs::write(
            dir.join("runnermesh-desktop.exe"),
            format!("desktop-{name}"),
        )
        .unwrap();
        dir
    }

    #[test]
    fn paired_slot_activation_tracks_stable_desktop_and_legacy_rollback_cleans_only_owned_files() {
        let base = root("paired-lifecycle");
        let install = Installation::new(base.join("installed"));
        let legacy = payload(&base, "rc2");
        let paired = paired_payload(&base, "rc3");

        assert!(install.install("0.2.0-rc.2", &legacy).unwrap().activated);
        assert!(!install.stable_desktop_entry().exists());
        assert_eq!(install.active_desktop_path().unwrap(), None);
        assert_eq!(
            install.enable_desktop_tray(),
            Err(InstallError::DesktopNotInstalled)
        );

        assert!(!install.install("0.2.0-rc.4", &paired).unwrap().activated);
        assert!(!install.stable_desktop_entry().exists());

        install.select_active("0.2.0-rc.4").unwrap();
        assert_eq!(
            fs::read(install.stable_desktop_entry()).unwrap(),
            b"desktop-rc3"
        );
        assert_eq!(
            install.active_desktop_path().unwrap(),
            Some(
                install
                    .versions_dir()
                    .join("0.2.0-rc.4")
                    .join("runnermesh-desktop.exe")
            )
        );

        assert!(install.enable_desktop_tray().unwrap());
        assert!(!install.enable_desktop_tray().unwrap());
        assert_eq!(
            fs::read(install.desktop_tray_marker_path()).unwrap(),
            super::DESKTOP_TRAY_MARKER_BYTES
        );
        assert!(install.is_desktop_tray_enabled().unwrap());

        let unrelated = install.agent_state_dir().join("keep-user-state.json");
        fs::write(&unrelated, b"{\"keep\":true}").unwrap();

        // Rollback to legacy slot removes ONLY owned bin/runnermesh-desktop.exe
        // and owned desktop-tray.enabled, preserving unrelated state files.
        install.select_active("0.2.0-rc.2").unwrap();
        assert!(!install.stable_desktop_entry().exists());
        assert!(!install.desktop_tray_marker_path().exists());
        assert!(!install.is_desktop_tray_enabled().unwrap());
        assert_eq!(fs::read(&unrelated).unwrap(), b"{\"keep\":true}");
        assert_eq!(
            fs::read(install.stable_agent_entry()).unwrap(),
            b"agent-rc2"
        );

        // Switch back to paired, enable tray, then uninstall cleanly removing
        // owned Desktop binary + marker while preserving unrelated file.
        install.select_active("0.2.0-rc.4").unwrap();
        assert!(install.enable_desktop_tray().unwrap());
        let startup = SandboxAutostartBackend::new(base.join("autostart.json"));
        let receipt = install.uninstall(&startup).unwrap();
        assert_eq!(receipt.removed_versions, 2);
        assert!(receipt.foreign_content_preserved);
        assert!(!install.desktop_tray_marker_path().exists());
        assert!(!install.stable_desktop_entry().exists());
        assert_eq!(fs::read(&unrelated).unwrap(), b"{\"keep\":true}");
    }

    #[test]
    fn foreign_desktop_binary_and_foreign_tray_marker_refuse_with_ownership_drift() {
        let base = root("paired-drift");
        let install = Installation::new(base.join("installed"));
        let legacy = payload(&base, "rc2");
        let paired = paired_payload(&base, "rc3");
        install.install("0.2.0-rc.2", &legacy).unwrap();
        install.install("0.2.0-rc.4", &paired).unwrap();
        install.select_active("0.2.0-rc.4").unwrap();

        // Tampered bin/runnermesh-desktop.exe fails verification & rollback.
        fs::write(install.stable_desktop_entry(), b"foreign-desktop").unwrap();
        assert!(matches!(
            install.state(),
            Err(InstallError::OwnershipDrift(_))
        ));
        assert!(matches!(
            install.select_active("0.2.0-rc.2"),
            Err(InstallError::OwnershipDrift(_))
        ));
        assert_eq!(
            fs::read(install.stable_desktop_entry()).unwrap(),
            b"foreign-desktop"
        );

        // Restore owned desktop binary, then plant foreign desktop-tray.enabled.
        fs::write(install.stable_desktop_entry(), b"desktop-rc3").unwrap();
        fs::create_dir_all(install.agent_state_dir()).unwrap();
        fs::write(install.desktop_tray_marker_path(), b"foreign-marker\r\n").unwrap();
        assert!(matches!(
            install.enable_desktop_tray(),
            Err(InstallError::OwnershipDrift(_))
        ));
        assert!(matches!(
            install.disable_desktop_tray(),
            Err(InstallError::OwnershipDrift(_))
        ));
        assert!(matches!(
            install.select_active("0.2.0-rc.2"),
            Err(InstallError::OwnershipDrift(_))
        ));
        assert!(matches!(
            install.uninstall(&SandboxAutostartBackend::new(base.join("auto.json"))),
            Err(InstallError::OwnershipDrift(_))
        ));
        assert_eq!(
            fs::read(install.desktop_tray_marker_path()).unwrap(),
            b"foreign-marker\r\n"
        );
    }

    #[test]
    fn interrupted_paired_activation_and_legacy_rollback_reconcile_deterministically() {
        let base = root("paired-recovery");
        let install = Installation::new(base.join("installed"));
        install
            .install("0.2.0-rc.2", &payload(&base, "rc2"))
            .unwrap();
        install
            .install("0.2.0-rc.4", &paired_payload(&base, "rc3"))
            .unwrap();

        let previous = install.state().unwrap();
        let mut desired = previous.clone();
        desired.active_version = Some("0.2.0-rc.4".to_owned());
        let tx = InstallationTransaction {
            schema_version: INSTALL_TRANSACTION_SCHEMA_VERSION,
            previous: previous.clone(),
            desired: desired.clone(),
            staging_name: None,
            phase: InstallationTransactionPhase::Intent,
        };
        install.begin_transaction(&tx).unwrap();
        install.write_state(&desired).unwrap();
        // Simulate crash before bin/runnermesh-desktop.exe was written.
        // Read-only `state()` must not silently finish activation.
        assert_eq!(install.state(), Err(InstallError::UnreconciledTransaction));
        assert!(!install.stable_desktop_entry().exists());
        assert!(install.reconcile_pending_transaction().unwrap());
        assert_eq!(
            install.state().unwrap().active_version.as_deref(),
            Some("0.2.0-rc.4")
        );
        assert_eq!(
            fs::read(install.stable_desktop_entry()).unwrap(),
            b"desktop-rc3"
        );

        install.enable_desktop_tray().unwrap();
        let previous = install.state().unwrap();
        let mut rollback = previous.clone();
        rollback.active_version = Some("0.2.0-rc.2".to_owned());
        let tx = InstallationTransaction {
            schema_version: INSTALL_TRANSACTION_SCHEMA_VERSION,
            previous,
            desired: rollback.clone(),
            staging_name: None,
            phase: InstallationTransactionPhase::Intent,
        };
        install.begin_transaction(&tx).unwrap();
        install.write_state(&rollback).unwrap();
        // Simulate crash before bin/runnermesh-desktop.exe and marker were removed.
        assert_eq!(install.state(), Err(InstallError::UnreconciledTransaction));
        assert!(install.stable_desktop_entry().exists());
        assert!(install.reconcile_pending_transaction().unwrap());
        assert_eq!(
            install.state().unwrap().active_version.as_deref(),
            Some("0.2.0-rc.2")
        );
        assert!(!install.stable_desktop_entry().exists());
        assert!(!install.desktop_tray_marker_path().exists());
    }

    #[test]
    fn inactive_staging_never_rewrites_live_bin_entries_and_handle_delete_refuses_drift() {
        let base = root("inactive-staging-no-bin-write");
        let install = Installation::new(base.join("installed"));
        let rc2 = payload(&base, "rc2");
        let rc3 = paired_payload(&base, "rc3");
        assert!(install.install("0.2.0-rc.2", &rc2).unwrap().activated);

        // Hold an exclusive-delete lock (read-only share, mimicking a running
        // Windows executable) on bin/runnermesh-agent.exe while staging rc.3.
        #[cfg(windows)]
        let _locked_live_agent = {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
            fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(install.stable_agent_entry())
                .unwrap()
        };
        let receipt = install.install("0.2.0-rc.4", &rc3).unwrap();
        assert!(!receipt.activated);
        assert!(!install.stable_desktop_entry().exists());
        assert_eq!(
            fs::read(install.stable_agent_entry()).unwrap(),
            b"agent-rc2"
        );
        #[cfg(windows)]
        drop(_locked_live_agent);

        // Handle-bound Desktop deletion refuses foreign digest without deleting.
        install.select_active("0.2.0-rc.4").unwrap();
        let desktop_path = install.stable_desktop_entry();
        fs::write(&desktop_path, b"foreign-replacement").unwrap();
        let expected_owned_digest = sha256_bytes(b"desktop-rc3");
        assert_eq!(
            super::remove_owned_desktop_by_digest(&desktop_path, Some(&expected_owned_digest)),
            Err(InstallError::OwnershipDrift(desktop_path.clone()))
        );
        assert_eq!(fs::read(&desktop_path).unwrap(), b"foreign-replacement");

        // Matching owned bytes delete cleanly through the verified handle.
        fs::write(&desktop_path, b"desktop-rc3").unwrap();
        super::remove_owned_desktop_by_digest(&desktop_path, Some(&expected_owned_digest)).unwrap();
        assert!(!desktop_path.exists());
    }

    #[test]
    fn desktop_autostart_coordinates_with_desktop_tray_and_cleans_on_uninstall() {
        let base = root("paired-autostart");
        let install = Installation::new(base.join("installed"));
        install
            .install("0.2.0-rc.4", &paired_payload(&base, "rc3"))
            .unwrap();
        let backend = SandboxAutostartBackend::new(base.join("startup.json"));

        // Before desktop-tray is enabled, autostart enables Agent only.
        assert!(install.enable_autostart(&backend).unwrap());
        assert_eq!(
            backend.read().unwrap(),
            Some(install.expected_autostart_entry())
        );
        assert_eq!(backend.read_desktop().unwrap(), None);

        // Enabling desktop-tray + syncing enables Desktop --start-in-tray.
        assert!(install.enable_desktop_tray().unwrap());
        assert!(install.sync_desktop_autostart(&backend).unwrap());
        let desktop_entry = backend.read_desktop().unwrap().unwrap();
        assert_eq!(desktop_entry, install.expected_desktop_autostart_entry());
        assert!(desktop_entry.command.ends_with("--start-in-tray"));
        assert!(desktop_entry
            .command
            .contains(&install.stable_desktop_entry().display().to_string()));
        assert!(!desktop_entry.command.contains("versions"));

        // Disabling desktop-tray + syncing removes Desktop startup while keeping Agent startup.
        assert!(install.disable_desktop_tray().unwrap());
        assert!(install.sync_desktop_autostart(&backend).unwrap());
        assert_eq!(backend.read_desktop().unwrap(), None);
        assert_eq!(
            backend.read().unwrap(),
            Some(install.expected_autostart_entry())
        );

        // Re-enable both, then uninstall cleanly removes root + both startup entries.
        assert!(install.enable_desktop_tray().unwrap());
        assert!(install.sync_desktop_autostart(&backend).unwrap());
        let receipt = install.uninstall(&backend).unwrap();
        assert!(receipt.root_removed);
        assert_eq!(backend.read().unwrap(), None);
        assert_eq!(backend.read_desktop().unwrap(), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_startup_backend_manages_owned_desktop_entry_and_refuses_drift() {
        let base = root("windows-paired-startup");
        let install = Installation::new(base.join("installed"));
        install
            .install("0.2.0-rc.4", &paired_payload(&base, "rc3"))
            .unwrap();
        install.enable_desktop_tray().unwrap();
        let startup = base.join("Startup");
        fs::create_dir(&startup).unwrap();
        fs::write(startup.join("OtherApp.cmd"), b"keep").unwrap();
        let backend = WindowsUserStartupBackend::new(&startup);

        assert!(install.enable_autostart(&backend).unwrap());
        assert!(backend.path().is_file());
        assert!(backend.desktop_path().is_file());
        let desktop_vbs = fs::read_to_string(backend.desktop_path()).unwrap();
        assert!(desktop_vbs.contains("--start-in-tray"));
        assert!(desktop_vbs.contains("runnermesh-desktop.exe"));
        assert!(!desktop_vbs.contains("versions"));

        assert!(install.disable_autostart(&backend).unwrap());
        assert!(!backend.path().exists());
        assert!(!backend.desktop_path().exists());
        assert_eq!(fs::read(startup.join("OtherApp.cmd")).unwrap(), b"keep");

        // Foreign RunnerMeshDesktop.vbs must refuse disable/enable with AutostartDrift.
        fs::write(backend.desktop_path(), b"foreign-vbs").unwrap();
        assert_eq!(
            install.enable_autostart(&backend),
            Err(InstallError::AutostartDrift)
        );
        assert_eq!(
            install.disable_autostart(&backend),
            Err(InstallError::AutostartDrift)
        );
        assert_eq!(fs::read(backend.desktop_path()).unwrap(), b"foreign-vbs");
    }

    #[test]
    fn uninstall_refuses_pending_activation_without_rewriting_live_bin() {
        let base = root("uninstall-pending-tx");
        let install = Installation::new(base.join("installed"));
        install
            .install("0.2.0-rc.2", &payload(&base, "rc2"))
            .unwrap();
        install
            .install("0.2.0-rc.4", &paired_payload(&base, "rc3"))
            .unwrap();
        let live_agent_before = fs::read(install.stable_agent_entry()).unwrap();

        // Simulate an interrupted activation transaction from rc.2 -> rc.3.
        let previous = install.state().unwrap();
        let mut desired = previous.clone();
        desired.active_version = Some("0.2.0-rc.4".to_owned());
        let pending = InstallationTransaction {
            schema_version: INSTALL_TRANSACTION_SCHEMA_VERSION,
            previous,
            desired,
            staging_name: None,
            phase: InstallationTransactionPhase::MetadataCommitted,
        };
        fs::write(
            install.transaction_path(),
            serde_json::to_vec_pretty(&pending).unwrap(),
        )
        .unwrap();

        let backend = SandboxAutostartBackend::new(base.join("autostart.json"));
        assert_eq!(
            install.uninstall(&backend),
            Err(InstallError::UnreconciledTransaction),
            "uninstall must fail closed on a pending activation transaction"
        );
        assert_eq!(
            fs::read(install.stable_agent_entry()).unwrap(),
            live_agent_before,
            "uninstall refusal must never rewrite live bin/runnermesh-agent.exe"
        );
        assert!(
            !install.stable_desktop_entry().exists(),
            "uninstall refusal must never publish staged rc.3 Desktop binary into bin/"
        );
        assert!(install.transaction_path().exists());
    }

    #[test]
    fn converge_owned_desktop_autostart_propagates_backend_read_errors() {
        struct FailingReadBackend {
            fail_agent_read: bool,
            fail_desktop_read: bool,
        }
        impl AutostartBackend for FailingReadBackend {
            fn read(&self) -> std::io::Result<Option<AutostartEntry>> {
                if self.fail_agent_read {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "agent startup read denied",
                    ))
                } else {
                    Ok(None)
                }
            }
            fn install_exact(&self, _entry: &AutostartEntry) -> std::io::Result<AutostartChange> {
                Ok(AutostartChange::Unchanged)
            }
            fn remove_exact(&self, _entry: &AutostartEntry) -> std::io::Result<AutostartChange> {
                Ok(AutostartChange::Unchanged)
            }
            fn read_desktop(&self) -> std::io::Result<Option<AutostartEntry>> {
                if self.fail_desktop_read {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "desktop startup read denied",
                    ))
                } else {
                    Ok(None)
                }
            }
        }

        let base = root("converge-read-err");
        let install = Installation::new(base.join("installed"));
        install
            .install("0.2.0-rc.4", &paired_payload(&base, "rc3"))
            .unwrap();

        let fail_agent = FailingReadBackend {
            fail_agent_read: true,
            fail_desktop_read: false,
        };
        assert!(matches!(
            install.converge_owned_desktop_autostart(&fail_agent),
            Err(InstallError::Io(_))
        ));

        let fail_desktop = FailingReadBackend {
            fail_agent_read: false,
            fail_desktop_read: true,
        };
        assert!(matches!(
            install.converge_owned_desktop_autostart(&fail_desktop),
            Err(InstallError::Io(_))
        ));
    }
}
