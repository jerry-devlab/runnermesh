//! Protected Linux/Unix file credential store and systemd `LoadCredential` reader (ADR 0010 / v0.6-A G01).
//!
//! Security & fail-closed invariants:
//! - Enforces `0700` vault directory and `0600`/`0400` regular credential files owned by
//!   current effective UID (`geteuid()`).
//! - Rejects symlinks (`symlink_metadata`), wrong UID ownership, and ANY group/other
//!   permission bits (`mode & 0o077 != 0`) fail-closed before reading or writing.
//! - Supports read-only systemd `CREDENTIALS_DIRECTORY` (`LoadCredential`) lookup
//!   with strict non-symlink, regular-file, and permission checks.
//! - Rejects raw secret tokens as key names and rejects path separators / traversal (`..`).
//! - Implements `MeshCredentialStore` strictly restricted to owned `runnermesh-mesh-*` keys,
//!   preserving full parity with `WindowsMeshCredentialStore`.
//! - Scrubs all temporary secret buffers via `secure_zero_bytes`.

#[cfg(unix)]
use std::fs;
use std::path::{Path, PathBuf};

use runnermesh_protocol::looks_like_secret;

#[cfg(unix)]
use crate::admission::secure_zero_bytes;
use crate::{
    looks_like_secret_token, validate_owned_mesh_credential_key, AdmissionBackendError,
    CredentialLease, CredentialProvider, CredentialProviderAdapter, CredentialReference,
    CredentialStore, CredentialStoreError, MeshClientError, MeshCredentialStore, MeshTokenSource,
};

/// Canonical credential provider name for Linux/Unix protected file & systemd `LoadCredential` custody.
pub const LINUX_PROTECTED_FILE_PROVIDER: &str = "linux-protected-file";

/// Maximum credential secret file size accepted (4 KiB + small trailing newline margin).
#[cfg(unix)]
const MAX_CREDENTIAL_FILE_BYTES: u64 = 4200;

/// Validates a safe credential key filename (no path traversal, control chars, or raw secret shape).
pub fn validate_protected_credential_key(key: &str) -> Result<(), &'static str> {
    if key != key.trim()
        || key.is_empty()
        || key.len() > 128
        || key.contains('/')
        || key.contains('\\')
        || key.contains("..")
        || key.starts_with('.')
    {
        return Err("linux-credential-key-invalid");
    }
    if looks_like_secret_token(key) || looks_like_secret(key) {
        return Err("linux-credential-key-invalid");
    }
    if !key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("linux-credential-key-invalid");
    }
    Ok(())
}

/// Resolves the default user-scoped Linux/Unix protected credential vault directory.
pub fn default_linux_credential_dir() -> Result<PathBuf, &'static str> {
    if let Some(explicit) = std::env::var_os("RUNNERMESH_CREDENTIAL_DIR") {
        let path = PathBuf::from(explicit);
        if !path.as_os_str().is_empty() {
            return Ok(path);
        }
    }
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME") {
        let p = PathBuf::from(state_home);
        if !p.as_os_str().is_empty() {
            return Ok(p.join("runnermesh").join("credentials"));
        }
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("home-unavailable")?;
    Ok(home
        .join(".local")
        .join("state")
        .join("runnermesh")
        .join("credentials"))
}

/// Trims at most trailing CR/LF whitespace and validates printable ASCII secret bytes.
/// Scrubs input buffer on error.
#[cfg(unix)]
fn sanitize_secret_bytes(mut raw: Vec<u8>) -> Result<Vec<u8>, CredentialStoreError> {
    while matches!(raw.last(), Some(b'\n' | b'\r')) {
        raw.pop();
    }
    if raw.is_empty() || raw.len() > 4096 || raw.iter().any(|b| !b.is_ascii_graphic()) {
        secure_zero_bytes(&mut raw);
        return Err(CredentialStoreError::Malformed);
    }
    Ok(raw)
}

/// Fail-closed protected file credential store for Linux/Unix.
///
/// Reads from systemd `CREDENTIALS_DIRECTORY` (`LoadCredential`) first if configured,
/// falling back to the `0700` owner-only vault directory (`0600` regular files).
#[derive(Clone, Debug)]
pub struct ProtectedFileCredentialStore {
    vault_dir: PathBuf,
    systemd_credentials_dir: Option<PathBuf>,
}

impl ProtectedFileCredentialStore {
    pub fn with_vault_dir(vault_dir: PathBuf) -> Self {
        Self {
            vault_dir,
            systemd_credentials_dir: std::env::var_os("CREDENTIALS_DIRECTORY")
                .map(PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty()),
        }
    }

    pub fn with_dirs(vault_dir: PathBuf, systemd_credentials_dir: Option<PathBuf>) -> Self {
        Self {
            vault_dir,
            systemd_credentials_dir,
        }
    }

    pub fn default_for_current_user() -> Result<Self, &'static str> {
        Ok(Self::with_vault_dir(default_linux_credential_dir()?))
    }

    pub fn vault_dir(&self) -> &Path {
        &self.vault_dir
    }

    /// Reads an arbitrary validated credential key (used for both Mesh tokens and GitHub PATs).
    pub fn read_secret_bytes(&self, key: &str) -> Result<Vec<u8>, CredentialStoreError> {
        validate_protected_credential_key(key).map_err(|_| CredentialStoreError::Unavailable)?;

        // 1. Optional read-only systemd LoadCredential directory (`CREDENTIALS_DIRECTORY`).
        if let Some(ref cred_dir) = self.systemd_credentials_dir {
            match read_systemd_credential_file(cred_dir, key) {
                Ok(bytes) => return Ok(bytes),
                Err(CredentialStoreError::NotFound) => {}
                Err(other) => return Err(other),
            }
        }

        // 2. Owner-only 0700/0600 vault directory.
        read_vault_credential_file(&self.vault_dir, key)
    }

    /// Writes any validated credential key (including GitHub PATs) atomically with `0600` permissions.
    pub fn write_credential_secret(
        &self,
        key: &str,
        secret: &CredentialLease,
    ) -> Result<(), &'static str> {
        validate_protected_credential_key(key)?;
        write_vault_credential_file(&self.vault_dir, key, secret.expose_for_transport())
    }

    /// Deletes a validated credential key from the vault directory (never touches systemd credentials).
    pub fn delete_credential_secret(&self, key: &str) -> Result<bool, &'static str> {
        validate_protected_credential_key(key)?;
        delete_vault_credential_file(&self.vault_dir, key)
    }
}

impl CredentialStore for ProtectedFileCredentialStore {
    fn read_generic(&mut self, key: &str) -> Result<Vec<u8>, CredentialStoreError> {
        self.read_secret_bytes(key)
    }
}

impl MeshCredentialStore for ProtectedFileCredentialStore {
    fn write_secret(&self, key: &str, secret: &CredentialLease) -> Result<(), &'static str> {
        validate_owned_mesh_credential_key(key)?;
        self.write_credential_secret(key, secret)
    }

    fn delete_secret(&self, key: &str) -> Result<bool, &'static str> {
        validate_owned_mesh_credential_key(key)?;
        self.delete_credential_secret(key)
    }
}

impl MeshTokenSource for ProtectedFileCredentialStore {
    fn resolve_token(&self, credential_key: &str) -> Result<CredentialLease, MeshClientError> {
        let trimmed = credential_key.trim();
        validate_protected_credential_key(trimmed)
            .map_err(|_| MeshClientError::InvalidConfig("mesh-credential-key-invalid"))?;
        let bytes = self.read_secret_bytes(trimmed).map_err(|err| match err {
            CredentialStoreError::NotFound => {
                MeshClientError::CredentialUnavailable("mesh-credential-not-found")
            }
            CredentialStoreError::Unavailable => {
                MeshClientError::CredentialUnavailable("mesh-credential-unavailable")
            }
            CredentialStoreError::Malformed => {
                MeshClientError::CredentialUnavailable("mesh-credential-invalid")
            }
        })?;
        CredentialLease::from_owned_secret(bytes)
            .map_err(|_| MeshClientError::CredentialUnavailable("mesh-credential-invalid"))
    }
}

/// Default current-user Linux/Unix `MeshTokenSource` and `MeshCredentialStore` facade.
#[derive(Clone, Copy, Debug, Default)]
pub struct LinuxMeshCredentialStore;

impl MeshTokenSource for LinuxMeshCredentialStore {
    fn resolve_token(&self, credential_key: &str) -> Result<CredentialLease, MeshClientError> {
        let store = ProtectedFileCredentialStore::default_for_current_user()
            .map_err(|_| MeshClientError::CredentialUnavailable("mesh-credential-unavailable"))?;
        store.resolve_token(credential_key)
    }
}

impl MeshCredentialStore for LinuxMeshCredentialStore {
    fn write_secret(&self, key: &str, secret: &CredentialLease) -> Result<(), &'static str> {
        let store = ProtectedFileCredentialStore::default_for_current_user()
            .map_err(|_| "mesh-vault-dir-unavailable")?;
        store.write_secret(key, secret)
    }

    fn delete_secret(&self, key: &str) -> Result<bool, &'static str> {
        let store = ProtectedFileCredentialStore::default_for_current_user()
            .map_err(|_| "mesh-vault-dir-unavailable")?;
        store.delete_secret(key)
    }
}

/// `CredentialProvider` implementation for `linux-protected-file` GitHub PAT resolution.
pub struct LinuxProtectedFileCredentialProvider {
    inner: Option<CredentialProviderAdapter<ProtectedFileCredentialStore>>,
}

impl LinuxProtectedFileCredentialProvider {
    pub fn new(store: ProtectedFileCredentialStore) -> Self {
        Self {
            inner: Some(CredentialProviderAdapter::new(
                LINUX_PROTECTED_FILE_PROVIDER,
                store,
            )),
        }
    }
}

impl Default for LinuxProtectedFileCredentialProvider {
    fn default() -> Self {
        match ProtectedFileCredentialStore::default_for_current_user() {
            Ok(store) => Self::new(store),
            Err(_) => Self { inner: None },
        }
    }
}

impl CredentialProvider for LinuxProtectedFileCredentialProvider {
    fn resolve(
        &mut self,
        reference: &CredentialReference,
    ) -> Result<CredentialLease, AdmissionBackendError> {
        let Some(ref mut inner) = self.inner else {
            return Err(AdmissionBackendError::CredentialResolutionFailed);
        };
        inner.resolve(reference)
    }
}

#[cfg(unix)]
fn verify_strict_owner_dir(dir: &Path) -> Result<(), CredentialStoreError> {
    use std::os::unix::fs::MetadataExt;
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(CredentialStoreError::NotFound);
        }
        Err(_) => return Err(CredentialStoreError::Unavailable),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(CredentialStoreError::Unavailable);
    }
    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid {
        return Err(CredentialStoreError::Unavailable);
    }
    if (meta.mode() & 0o077) != 0 {
        return Err(CredentialStoreError::Unavailable);
    }
    Ok(())
}

#[cfg(unix)]
fn read_vault_credential_file(
    vault_dir: &Path,
    key: &str,
) -> Result<Vec<u8>, CredentialStoreError> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    verify_strict_owner_dir(vault_dir)?;
    let path = vault_dir.join(key);
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
    {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(CredentialStoreError::NotFound);
        }
        Err(_) => return Err(CredentialStoreError::Unavailable),
    };
    let meta = file
        .metadata()
        .map_err(|_| CredentialStoreError::Unavailable)?;
    if !meta.file_type().is_file() {
        return Err(CredentialStoreError::Unavailable);
    }
    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid || (meta.mode() & 0o077) != 0 {
        return Err(CredentialStoreError::Unavailable);
    }
    if meta.len() > MAX_CREDENTIAL_FILE_BYTES {
        return Err(CredentialStoreError::Malformed);
    }
    let mut raw = Vec::new();
    let read_res = file
        .take(MAX_CREDENTIAL_FILE_BYTES + 1)
        .read_to_end(&mut raw);
    if read_res.is_err() {
        secure_zero_bytes(&mut raw);
        return Err(CredentialStoreError::Unavailable);
    }
    if (raw.len() as u64) > MAX_CREDENTIAL_FILE_BYTES {
        secure_zero_bytes(&mut raw);
        return Err(CredentialStoreError::Malformed);
    }
    sanitize_secret_bytes(raw)
}

#[cfg(unix)]
fn read_systemd_credential_file(
    cred_dir: &Path,
    key: &str,
) -> Result<Vec<u8>, CredentialStoreError> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let dir_meta = match fs::symlink_metadata(cred_dir) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(CredentialStoreError::NotFound);
        }
        Err(_) => return Err(CredentialStoreError::Unavailable),
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.file_type().is_dir() {
        return Err(CredentialStoreError::Unavailable);
    }
    let euid = unsafe { libc::geteuid() };
    if (dir_meta.uid() != euid && dir_meta.uid() != 0)
        || (dir_meta.mode() & 0o007) != 0
        || (dir_meta.mode() & 0o022) != 0
    {
        return Err(CredentialStoreError::Unavailable);
    }
    let path = cred_dir.join(key);
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
    {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(CredentialStoreError::NotFound);
        }
        Err(_) => return Err(CredentialStoreError::Unavailable),
    };
    let meta = file
        .metadata()
        .map_err(|_| CredentialStoreError::Unavailable)?;
    if !meta.file_type().is_file() {
        return Err(CredentialStoreError::Unavailable);
    }
    if (meta.uid() != euid && meta.uid() != 0)
        || (meta.mode() & 0o007) != 0
        || (meta.mode() & 0o022) != 0
    {
        return Err(CredentialStoreError::Unavailable);
    }
    if meta.len() > MAX_CREDENTIAL_FILE_BYTES {
        return Err(CredentialStoreError::Malformed);
    }
    let mut raw = Vec::new();
    let read_res = file
        .take(MAX_CREDENTIAL_FILE_BYTES + 1)
        .read_to_end(&mut raw);
    if read_res.is_err() {
        secure_zero_bytes(&mut raw);
        return Err(CredentialStoreError::Unavailable);
    }
    if (raw.len() as u64) > MAX_CREDENTIAL_FILE_BYTES {
        secure_zero_bytes(&mut raw);
        return Err(CredentialStoreError::Malformed);
    }
    sanitize_secret_bytes(raw)
}

#[cfg(unix)]
fn write_vault_credential_file(
    vault_dir: &Path,
    key: &str,
    secret_bytes: &[u8],
) -> Result<(), &'static str> {
    use std::{
        io::Write,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    };
    if secret_bytes.is_empty() || secret_bytes.len() > 4096 {
        return Err("mesh-credential-invalid");
    }
    if !vault_dir.exists() {
        if let Some(parent) = vault_dir.parent() {
            fs::create_dir_all(parent).map_err(|_| "mesh-vault-dir-create-failed")?;
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .create(vault_dir)
            .map_err(|_| "mesh-vault-dir-create-failed")?;
        // Explicitly chmod 0700 in case umask altered bits.
        fs::set_permissions(vault_dir, fs::Permissions::from_mode(0o700))
            .map_err(|_| "mesh-vault-dir-chmod-failed")?;
    }
    verify_strict_owner_dir(vault_dir).map_err(|_| "mesh-vault-dir-insecure")?;

    let target = vault_dir.join(key);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err("mesh-vault-target-insecure");
        }
    }

    let mut rand_bytes = [0u8; 8];
    getrandom::fill(&mut rand_bytes).map_err(|_| "mesh-entropy-unavailable")?;
    let suffix: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let tmp_path = vault_dir.join(format!(".tmp-{}-{suffix}", std::process::id()));

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp_path)
        .map_err(|_| "mesh-vault-write-failed")?;
    if file
        .set_permissions(fs::Permissions::from_mode(0o600))
        .is_err()
    {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err("mesh-vault-write-failed");
    }
    let write_res = file.write_all(secret_bytes).and_then(|()| file.sync_all());
    drop(file);
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err("mesh-vault-write-failed");
    }
    if fs::rename(&tmp_path, &target).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err("mesh-vault-write-failed");
    }
    Ok(())
}

#[cfg(unix)]
fn delete_vault_credential_file(vault_dir: &Path, key: &str) -> Result<bool, &'static str> {
    match verify_strict_owner_dir(vault_dir) {
        Ok(()) => {}
        Err(CredentialStoreError::NotFound) => return Ok(false),
        Err(_) => return Err("mesh-vault-dir-insecure"),
    }
    let target = vault_dir.join(key);
    let meta = match fs::symlink_metadata(&target) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err("mesh-vault-delete-failed"),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err("mesh-vault-target-insecure");
    }
    fs::remove_file(&target).map_err(|_| "mesh-vault-delete-failed")?;
    Ok(true)
}

#[cfg(not(unix))]
fn read_vault_credential_file(
    _vault_dir: &Path,
    _key: &str,
) -> Result<Vec<u8>, CredentialStoreError> {
    Err(CredentialStoreError::Unavailable)
}

#[cfg(not(unix))]
fn read_systemd_credential_file(
    _cred_dir: &Path,
    _key: &str,
) -> Result<Vec<u8>, CredentialStoreError> {
    Err(CredentialStoreError::NotFound)
}

#[cfg(not(unix))]
fn write_vault_credential_file(
    _vault_dir: &Path,
    _key: &str,
    _secret_bytes: &[u8],
) -> Result<(), &'static str> {
    Err("linux-protected-file-unix-only")
}

#[cfg(not(unix))]
fn delete_vault_credential_file(_vault_dir: &Path, _key: &str) -> Result<bool, &'static str> {
    Err("linux-protected-file-unix-only")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_validation_rejects_traversal_and_raw_secrets() {
        assert!(validate_protected_credential_key("runnermesh-mesh-viewer").is_ok());
        assert!(validate_protected_credential_key("github-pat-runner-1").is_ok());
        assert!(validate_protected_credential_key("../escape").is_err());
        assert!(validate_protected_credential_key("a/b").is_err());
        assert!(validate_protected_credential_key(".hidden").is_err());
        assert!(validate_protected_credential_key("rmn_aaaaaaaaaaaaaaaaaaaa").is_err());
        assert!(validate_protected_credential_key("ghp_secretvalue123456").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn unix_protected_file_store_enforces_0700_0600_symlink_and_systemd_loadcredential() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let base = std::env::temp_dir().join(format!(
            "runnermesh-linux-cred-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let vault = base.join("credentials");
        let systemd_dir = base.join("systemd-creds");
        fs::create_dir_all(&base).unwrap();

        let store =
            ProtectedFileCredentialStore::with_dirs(vault.clone(), Some(systemd_dir.clone()));

        // Missing file -> CredentialUnavailable / NotFound.
        assert!(matches!(
            store.resolve_token("runnermesh-mesh-node-test"),
            Err(MeshClientError::CredentialUnavailable(
                "mesh-credential-not-found"
            ))
        ));

        // Roundtrip write/read/delete.
        let tok = format!("rmn_{}", "a".repeat(64));
        let lease = CredentialLease::from_secret(tok.as_bytes()).unwrap();
        store
            .write_secret("runnermesh-mesh-node-test", &lease)
            .unwrap();
        let dir_mode = fs::metadata(&vault).unwrap().permissions().mode() & 0o777;
        let file_mode = fs::metadata(vault.join("runnermesh-mesh-node-test"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);

        let resolved = store.resolve_token("runnermesh-mesh-node-test").unwrap();
        assert_eq!(resolved.expose_for_transport(), tok.as_bytes());

        // 0644 file MUST be refused fail-closed.
        fs::set_permissions(
            vault.join("runnermesh-mesh-node-test"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        assert!(matches!(
            store.resolve_token("runnermesh-mesh-node-test"),
            Err(MeshClientError::CredentialUnavailable(
                "mesh-credential-unavailable"
            ))
        ));
        fs::set_permissions(
            vault.join("runnermesh-mesh-node-test"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();

        // Symlink MUST be refused fail-closed.
        let outside = base.join("outside.txt");
        fs::write(&outside, &tok).unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&outside, vault.join("runnermesh-mesh-symlink")).unwrap();
        assert!(matches!(
            store.resolve_token("runnermesh-mesh-symlink"),
            Err(MeshClientError::CredentialUnavailable(
                "mesh-credential-unavailable"
            ))
        ));

        // Raw token as key MUST be rejected.
        assert!(store.write_secret(&tok, &lease).is_err());

        // Delete removes owned key cleanly.
        assert!(store.delete_secret("runnermesh-mesh-node-test").unwrap());
        assert!(!store.delete_secret("runnermesh-mesh-node-test").unwrap());

        // Systemd CREDENTIALS_DIRECTORY readback (0500/0400).
        fs::create_dir_all(&systemd_dir).unwrap();
        fs::write(systemd_dir.join("github-pat-key"), format!("{tok}\n")).unwrap();
        fs::set_permissions(
            systemd_dir.join("github-pat-key"),
            fs::Permissions::from_mode(0o400),
        )
        .unwrap();
        fs::set_permissions(&systemd_dir, fs::Permissions::from_mode(0o500)).unwrap();

        let mut provider = LinuxProtectedFileCredentialProvider::new(store);
        let cred_ref =
            CredentialReference::new(LINUX_PROTECTED_FILE_PROVIDER, "github-pat-key").unwrap();
        let pat_lease = provider.resolve(&cred_ref).unwrap();
        assert_eq!(pat_lease.expose_for_transport(), tok.as_bytes());

        // Restore write bit on systemd_dir before cleanup.
        let _ = fs::set_permissions(&systemd_dir, fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&base);
    }
}
