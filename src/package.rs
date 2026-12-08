//! Explicit-input Windows x64 package construction, verification and doctor.
//!
//! This is an artifact helper only. It neither discovers an installation nor
//! uploads, publishes, activates, or starts a runtime.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::{self, OpenOptions},
    io::{self, Cursor, Read, Write},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use crate::{
    installation::{
        guard_existing_directories, is_reparse_point, sha256_bytes, validate_explicit_path,
    },
    AutostartBackend, Installation, UpdateCoordinator, UpdatePhase,
};

pub const PACKAGE_SCHEMA_VERSION: u32 = 1;
pub const WINDOWS_X64_TARGET: &str = "x86_64-pc-windows-msvc";
const MANIFEST_NAME: &str = "PACKAGE-MANIFEST.json";
const CHECKSUMS_NAME: &str = "SHA256SUMS";
const MAX_PACKAGE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_MEMBER_BYTES: u64 = 64 * 1024 * 1024;
const CORE_RUNTIME_NAMES: [&str; 3] = [
    "runnermesh.exe",
    "runnermesh-agent.exe",
    "runnermesh-agent.manifest",
];
const DESKTOP_RUNTIME_NAME: &str = "runnermesh-desktop.exe";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PackageProvenance {
    pub version: String,
    pub commit: String,
    pub channel: String,
    pub target: String,
}

/// All package source paths are explicit file inputs; directories are never
/// scanned and no installed runtime is discovered implicitly.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageInput {
    pub provenance: PackageProvenance,
    pub cli_binary: PathBuf,
    pub agent_binary: PathBuf,
    pub agent_manifest: PathBuf,
    /// When set, the archive is an LRM paired RC that also carries Desktop.
    pub desktop_binary: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PackageManifest {
    pub schema_version: u32,
    pub provenance: PackageProvenance,
    /// SHA-256 for each runtime package member, keyed by archive name.
    pub files: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageReceipt {
    pub archive: PathBuf,
    pub archive_sha256: String,
    pub manifest: PackageManifest,
}

struct VerifiedArchive {
    manifest: PackageManifest,
    contents: BTreeMap<String, Vec<u8>>,
    archive_sha256: String,
}

pub struct PackageVerifier;

impl PackageVerifier {
    /// Creates one immutable archive. A pre-existing archive name is foreign
    /// output and is never overwritten.
    pub fn create(
        input: &PackageInput,
        output_directory: &Path,
    ) -> Result<PackageReceipt, PackageError> {
        let output_guards = guard_existing_directories(output_directory)
            .map_err(|_| PackageError::ForeignOutput(output_directory.to_path_buf()))?;
        output_guards
            .verify()
            .map_err(|_| PackageError::ForeignOutput(output_directory.to_path_buf()))?;
        validate_provenance(&input.provenance)?;
        let mut contents = BTreeMap::new();
        contents.insert(
            "runnermesh.exe".to_owned(),
            read_required_file(&input.cli_binary)?,
        );
        contents.insert(
            "runnermesh-agent.exe".to_owned(),
            read_required_file(&input.agent_binary)?,
        );
        contents.insert(
            "runnermesh-agent.manifest".to_owned(),
            read_required_file(&input.agent_manifest)?,
        );
        if let Some(desktop) = &input.desktop_binary {
            contents.insert(
                DESKTOP_RUNTIME_NAME.to_owned(),
                read_required_file(desktop)?,
            );
        }
        let files = contents
            .iter()
            .map(|(name, bytes)| (name.clone(), sha256_bytes(bytes)))
            .collect();
        let manifest = PackageManifest {
            schema_version: PACKAGE_SCHEMA_VERSION,
            provenance: input.provenance.clone(),
            files,
        };
        contents.insert(
            MANIFEST_NAME.to_owned(),
            serde_json::to_vec_pretty(&manifest)
                .map_err(|error| PackageError::MalformedManifest(error.to_string()))?,
        );
        contents.insert(
            CHECKSUMS_NAME.to_owned(),
            checksum_file(&contents).into_bytes(),
        );

        validate_explicit_path(output_directory)
            .map_err(|_| PackageError::ForeignOutput(output_directory.to_path_buf()))?;
        if output_directory.exists()
            && (!output_directory.is_dir()
                || is_reparse_point(output_directory)
                    .map_err(|error| PackageError::MalformedManifest(error.to_string()))?)
        {
            return Err(PackageError::ForeignOutput(output_directory.to_path_buf()));
        }
        if !output_directory.exists() {
            fs::create_dir(output_directory).map_err(PackageError::io)?;
        }
        let created_output_guards = guard_existing_directories(output_directory)
            .map_err(|_| PackageError::ForeignOutput(output_directory.to_path_buf()))?;
        created_output_guards
            .verify()
            .map_err(|_| PackageError::ForeignOutput(output_directory.to_path_buf()))?;
        validate_explicit_path(output_directory)
            .map_err(|_| PackageError::ForeignOutput(output_directory.to_path_buf()))?;
        let archive = output_directory.join(format!(
            "runnermesh-{}-windows-x64.zip",
            input.provenance.version
        ));
        if archive.exists() {
            return Err(PackageError::ForeignOutput(archive));
        }
        write_zip(&archive, &contents)?;
        let verified = read_verified_archive(&archive)?;
        if verified.manifest != manifest {
            return Err(PackageError::MalformedManifest(
                "post-write manifest changed".to_owned(),
            ));
        }
        Ok(PackageReceipt {
            archive,
            archive_sha256: verified.archive_sha256,
            manifest,
        })
    }

    /// Validates archive member names, duplicate entries, exact content set,
    /// package checksums and schema/provenance semantics.
    pub fn verify(archive: &Path) -> Result<PackageManifest, PackageError> {
        Self::verify_with_hash(archive).map(|(manifest, _)| manifest)
    }

    /// Returns the manifest and SHA-256 derived from the same in-memory bytes.
    /// Callers that publish or record a digest must use this method rather than
    /// reopening a previously verified path.
    pub fn verify_with_hash(archive: &Path) -> Result<(PackageManifest, String), PackageError> {
        read_verified_archive(archive).map(|verified| (verified.manifest, verified.archive_sha256))
    }

    fn verify_contents(
        contents: &BTreeMap<String, Vec<u8>>,
    ) -> Result<PackageManifest, PackageError> {
        let names = contents.keys().cloned().collect::<BTreeSet<_>>();
        let runtime = runtime_names_from_package(&names)?;
        let expected = expected_package_names_for(&runtime);
        if names != expected {
            return Err(PackageError::UnexpectedArchiveContents);
        }
        let manifest: PackageManifest = serde_json::from_slice(
            contents
                .get(MANIFEST_NAME)
                .ok_or(PackageError::UnexpectedArchiveContents)?,
        )
        .map_err(|error| PackageError::MalformedManifest(error.to_string()))?;
        if manifest.schema_version != PACKAGE_SCHEMA_VERSION {
            return Err(PackageError::MalformedManifest(
                "unsupported package schema".to_owned(),
            ));
        }
        validate_provenance(&manifest.provenance)?;
        if manifest.files.keys().cloned().collect::<BTreeSet<_>>() != runtime {
            return Err(PackageError::MalformedManifest(
                "content manifest must cover the exact runtime payload".to_owned(),
            ));
        }
        for (name, expected_hash) in &manifest.files {
            validate_hash(expected_hash)?;
            let Some(actual) = contents.get(name) else {
                return Err(PackageError::UnexpectedArchiveContents);
            };
            if sha256_bytes(actual) != *expected_hash {
                return Err(PackageError::ChecksumMismatch(name.clone()));
            }
        }
        let sums = std::str::from_utf8(
            contents
                .get(CHECKSUMS_NAME)
                .ok_or(PackageError::UnexpectedArchiveContents)?,
        )
        .map_err(|error| PackageError::MalformedManifest(error.to_string()))?;
        verify_checksum_file(sums, contents)?;
        Ok(manifest)
    }

    pub fn verify_expected(
        archive: &Path,
        expected: &PackageProvenance,
    ) -> Result<PackageManifest, PackageError> {
        let manifest = Self::verify(archive)?;
        if &manifest.provenance != expected {
            return Err(PackageError::ProvenanceMismatch {
                expected: Box::new(expected.clone()),
                actual: Box::new(manifest.provenance),
            });
        }
        Ok(manifest)
    }

    pub fn archive_sha256(archive: &Path) -> Result<String, PackageError> {
        read_bounded_ordinary_file(archive, MAX_PACKAGE_BYTES).map(|bytes| sha256_bytes(&bytes))
    }

    /// Writes only verified runtime members into an explicit, empty sandbox
    /// directory. Metadata remains in the archive and does not become runtime.
    pub fn extract_runtime(
        archive: &Path,
        destination: &Path,
    ) -> Result<PackageManifest, PackageError> {
        let verified = read_verified_archive(archive)?;
        extract_verified_runtime(&verified, destination)
    }

    /// Extracts from the same verified byte stream only when both immutable
    /// package identity fields match the caller's accepted RC authority.
    pub fn extract_runtime_expected(
        archive: &Path,
        destination: &Path,
        expected_provenance: &PackageProvenance,
        expected_archive_sha256: &str,
    ) -> Result<PackageManifest, PackageError> {
        validate_provenance(expected_provenance)?;
        validate_hash(expected_archive_sha256)?;
        let verified = read_verified_archive(archive)?;
        if verified.archive_sha256 != expected_archive_sha256 {
            return Err(PackageError::ArchiveChecksumMismatch {
                expected: expected_archive_sha256.to_owned(),
                actual: verified.archive_sha256,
            });
        }
        if &verified.manifest.provenance != expected_provenance {
            return Err(PackageError::ProvenanceMismatch {
                expected: Box::new(expected_provenance.clone()),
                actual: Box::new(verified.manifest.provenance),
            });
        }
        extract_verified_runtime(&verified, destination)
    }
}

fn extract_verified_runtime(
    verified: &VerifiedArchive,
    destination: &Path,
) -> Result<PackageManifest, PackageError> {
    let destination_guards = guard_existing_directories(destination)
        .map_err(|_| PackageError::ForeignOutput(destination.to_path_buf()))?;
    destination_guards
        .verify()
        .map_err(|_| PackageError::ForeignOutput(destination.to_path_buf()))?;
    validate_explicit_path(destination)
        .map_err(|_| PackageError::ForeignOutput(destination.to_path_buf()))?;
    if destination.exists() {
        return Err(PackageError::ForeignOutput(destination.to_path_buf()));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| PackageError::ForeignOutput(destination.to_path_buf()))?;
    validate_explicit_path(parent)
        .map_err(|_| PackageError::ForeignOutput(parent.to_path_buf()))?;
    if !parent.is_dir()
        || is_reparse_point(parent)
            .map_err(|error| PackageError::MalformedManifest(error.to_string()))?
    {
        return Err(PackageError::ForeignOutput(parent.to_path_buf()));
    }
    let staging = parent.join(format!(
        ".runnermesh-extract-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir(&staging).map_err(PackageError::io)?;
    let result = (|| {
        for name in verified.manifest.files.keys() {
            let path = staging.join(name);
            if path.parent() != Some(staging.as_path()) {
                return Err(PackageError::UnexpectedArchiveContents);
            }
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(PackageError::io)?;
            file.write_all(
                verified
                    .contents
                    .get(name)
                    .ok_or(PackageError::UnexpectedArchiveContents)?,
            )
            .map_err(PackageError::io)?;
            file.sync_all().map_err(PackageError::io)?;
        }
        destination_guards
            .verify()
            .map_err(|_| PackageError::ForeignOutput(destination.to_path_buf()))?;
        fs::rename(&staging, destination).map_err(PackageError::io)
    })();
    if result.is_err() && staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    result?;
    Ok(verified.manifest.clone())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProductizationCheckStatus {
    Pass,
    Fail,
    Unknown,
    NotConfigured,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ProductizationCheck {
    pub id: &'static str,
    pub status: ProductizationCheckStatus,
}

/// Evidence reports only the productization observations this component really
/// performs. It intentionally reports no runner, IPC, probe or scheduler fact.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PackageDoctorReport {
    pub checks: Vec<ProductizationCheck>,
}

pub struct PackageDoctor;

impl PackageDoctor {
    pub fn inspect(
        archive: &Path,
        installation: &Installation,
        updates: &UpdateCoordinator,
        autostart: &impl AutostartBackend,
    ) -> PackageDoctorReport {
        let package = status_from(PackageVerifier::verify(archive));
        let state = installation.state();
        let installed = match &state {
            Ok(_) => ProductizationCheckStatus::Pass,
            Err(_) => ProductizationCheckStatus::Fail,
        };
        let active = match &state {
            Ok(state)
                if state.active_version.is_some() && installation.active_agent_path().is_ok() =>
            {
                ProductizationCheckStatus::Pass
            }
            Ok(_) => ProductizationCheckStatus::Fail,
            Err(_) => ProductizationCheckStatus::Unknown,
        };
        let autostart_status = match (&state, autostart.read()) {
            (Err(_), _) => ProductizationCheckStatus::Unknown,
            (Ok(_), Ok(None)) => ProductizationCheckStatus::NotConfigured,
            (Ok(_), Ok(Some(entry)))
                if entry == installation.expected_autostart_entry()
                    && !crate::installation::is_development_or_worktree_path(
                        &installation.stable_agent_entry(),
                    ) =>
            {
                ProductizationCheckStatus::Pass
            }
            (Ok(_), Ok(Some(_))) | (Ok(_), Err(_)) => ProductizationCheckStatus::Fail,
        };
        let transaction = match updates.transaction() {
            Ok(None) => ProductizationCheckStatus::NotConfigured,
            Ok(Some(value))
                if matches!(
                    value.phase,
                    UpdatePhase::Committed
                        | UpdatePhase::RolledBack
                        | UpdatePhase::RecoveredRollback
                ) =>
            {
                ProductizationCheckStatus::Pass
            }
            Ok(Some(_)) => ProductizationCheckStatus::Unknown,
            Err(_) => ProductizationCheckStatus::Fail,
        };
        PackageDoctorReport {
            checks: vec![
                check("package-validity", package),
                check("installed-state-validity", installed),
                check("active-version-validity", active),
                check("autostart-ownership", autostart_status),
                check("update-transaction-state", transaction),
            ],
        }
    }
}

fn status_from<T>(result: Result<T, PackageError>) -> ProductizationCheckStatus {
    if result.is_ok() {
        ProductizationCheckStatus::Pass
    } else {
        ProductizationCheckStatus::Fail
    }
}

fn check(id: &'static str, status: ProductizationCheckStatus) -> ProductizationCheck {
    ProductizationCheck { id, status }
}

#[derive(Debug, Eq, PartialEq)]
pub enum PackageError {
    Io(String),
    InvalidProvenance(String),
    MalformedManifest(String),
    ChecksumMismatch(String),
    ArchiveChecksumMismatch {
        expected: String,
        actual: String,
    },
    ForeignOutput(PathBuf),
    UnexpectedArchiveContents,
    ProvenanceMismatch {
        expected: Box<PackageProvenance>,
        actual: Box<PackageProvenance>,
    },
}

impl PackageError {
    fn io(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

impl fmt::Display for PackageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "package I/O failed: {error}"),
            Self::InvalidProvenance(error) => {
                write!(formatter, "invalid package provenance: {error}")
            }
            Self::MalformedManifest(error) => {
                write!(formatter, "malformed package manifest: {error}")
            }
            Self::ChecksumMismatch(name) => write!(formatter, "checksum mismatch for {name}"),
            Self::ArchiveChecksumMismatch { .. } => {
                formatter.write_str("archive SHA-256 differs from the accepted immutable identity")
            }
            Self::ForeignOutput(path) => write!(
                formatter,
                "refusing existing or foreign output {}",
                path.display()
            ),
            Self::UnexpectedArchiveContents => {
                formatter.write_str("unexpected, duplicate or unsafe archive contents")
            }
            Self::ProvenanceMismatch { .. } => formatter.write_str("package provenance mismatch"),
        }
    }
}

impl std::error::Error for PackageError {}

fn read_required_file(path: &Path) -> Result<Vec<u8>, PackageError> {
    read_bounded_ordinary_file(path, MAX_MEMBER_BYTES)
}

fn read_bounded_ordinary_file(path: &Path, maximum: u64) -> Result<Vec<u8>, PackageError> {
    validate_explicit_path(path).map_err(|_| PackageError::ForeignOutput(path.to_path_buf()))?;
    let guards = guard_existing_directories(path)
        .map_err(|_| PackageError::ForeignOutput(path.to_path_buf()))?;
    guards
        .verify()
        .map_err(|_| PackageError::ForeignOutput(path.to_path_buf()))?;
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
    let mut file = options.open(path).map_err(PackageError::io)?;
    guards
        .verify()
        .map_err(|_| PackageError::ForeignOutput(path.to_path_buf()))?;
    let metadata = file.metadata().map_err(PackageError::io)?;
    if !metadata.is_file() || metadata.len() > maximum || handle_is_reparse_point(&metadata) {
        return Err(PackageError::ForeignOutput(path.to_path_buf()));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    Read::by_ref(&mut file)
        .take(maximum + 1)
        .read_to_end(&mut bytes)
        .map_err(PackageError::io)?;
    if bytes.len() as u64 > maximum {
        return Err(PackageError::ForeignOutput(path.to_path_buf()));
    }
    Ok(bytes)
}

#[cfg(windows)]
fn handle_is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn handle_is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

fn validate_provenance(provenance: &PackageProvenance) -> Result<(), PackageError> {
    validate_token("version", &provenance.version, 128)?;
    validate_token("channel", &provenance.channel, 64)?;
    if provenance.commit.len() != 40
        || !provenance
            .commit
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(PackageError::InvalidProvenance(
            "commit must be the exact lowercase 40-hex Git identity".to_owned(),
        ));
    }
    if provenance.target != WINDOWS_X64_TARGET {
        return Err(PackageError::InvalidProvenance(
            "target must be x86_64-pc-windows-msvc".to_owned(),
        ));
    }
    Ok(())
}

fn validate_token(name: &str, value: &str, maximum: usize) -> Result<(), PackageError> {
    if value.is_empty()
        || value.len() > maximum
        || value.starts_with('.')
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(PackageError::InvalidProvenance(format!("invalid {name}")));
    }
    Ok(())
}

fn validate_hash(value: &str) -> Result<(), PackageError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(PackageError::MalformedManifest(
            "invalid SHA-256 digest".to_owned(),
        ));
    }
    Ok(())
}

fn core_runtime_names() -> BTreeSet<String> {
    CORE_RUNTIME_NAMES.into_iter().map(str::to_owned).collect()
}

fn paired_runtime_names() -> BTreeSet<String> {
    let mut names = core_runtime_names();
    names.insert(DESKTOP_RUNTIME_NAME.to_owned());
    names
}

fn runtime_names_from_package(
    package_names: &BTreeSet<String>,
) -> Result<BTreeSet<String>, PackageError> {
    let without_meta = package_names
        .iter()
        .filter(|name| *name != MANIFEST_NAME && *name != CHECKSUMS_NAME)
        .cloned()
        .collect::<BTreeSet<_>>();
    if without_meta == core_runtime_names() || without_meta == paired_runtime_names() {
        Ok(without_meta)
    } else {
        Err(PackageError::UnexpectedArchiveContents)
    }
}

fn expected_package_names_for(runtime: &BTreeSet<String>) -> BTreeSet<String> {
    let mut names = runtime.clone();
    names.insert(MANIFEST_NAME.to_owned());
    names.insert(CHECKSUMS_NAME.to_owned());
    names
}

/// Checksums cover every meaningful package member except the checksum file
/// itself, which cannot hash itself without a cycle.
fn checksum_file(contents: &BTreeMap<String, Vec<u8>>) -> String {
    contents
        .iter()
        .map(|(name, bytes)| format!("{}  {name}", sha256_bytes(bytes)))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn verify_checksum_file(
    sums: &str,
    contents: &BTreeMap<String, Vec<u8>>,
) -> Result<(), PackageError> {
    let mut observed = BTreeMap::new();
    for line in sums.lines() {
        let (hash, name) = line
            .split_once("  ")
            .ok_or_else(|| PackageError::MalformedManifest("invalid SHA256SUMS line".to_owned()))?;
        validate_hash(hash)?;
        if observed.insert(name.to_owned(), hash.to_owned()).is_some() {
            return Err(PackageError::MalformedManifest(
                "duplicate SHA256SUMS entry".to_owned(),
            ));
        }
    }
    let observed_names = observed.keys().cloned().collect::<BTreeSet<_>>();
    // SHA256SUMS covers every member except itself.
    let expected_core = {
        let mut names = core_runtime_names();
        names.insert(MANIFEST_NAME.to_owned());
        names
    };
    let expected_paired = {
        let mut names = paired_runtime_names();
        names.insert(MANIFEST_NAME.to_owned());
        names
    };
    if observed_names != expected_core && observed_names != expected_paired {
        return Err(PackageError::MalformedManifest(
            "SHA256SUMS coverage differs from package".to_owned(),
        ));
    }
    for (name, expected) in observed {
        let actual = contents
            .get(&name)
            .ok_or(PackageError::UnexpectedArchiveContents)?;
        if sha256_bytes(actual) != expected {
            return Err(PackageError::ChecksumMismatch(name));
        }
    }
    Ok(())
}

fn write_zip(path: &Path, contents: &BTreeMap<String, Vec<u8>>) -> Result<(), PackageError> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(PackageError::io)?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    for (name, bytes) in contents {
        writer
            .start_file(name, options)
            .map_err(|error| PackageError::MalformedManifest(error.to_string()))?;
        writer.write_all(bytes).map_err(PackageError::io)?;
    }
    writer
        .finish()
        .map_err(|error| PackageError::MalformedManifest(error.to_string()))?;
    Ok(())
}

fn read_verified_archive(archive_path: &Path) -> Result<VerifiedArchive, PackageError> {
    let bytes = read_bounded_ordinary_file(archive_path, MAX_PACKAGE_BYTES)?;
    let archive_sha256 = sha256_bytes(&bytes);
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| PackageError::MalformedManifest(error.to_string()))?;
    let mut contents = BTreeMap::new();
    let mut total_bytes = 0_u64;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| PackageError::MalformedManifest(error.to_string()))?;
        let name = entry.name().to_owned();
        let path = Path::new(&name);
        if name.contains('\\')
            || path.components().count() != 1
            || path
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
            || entry.is_dir()
            || contents.contains_key(&name)
        {
            return Err(PackageError::UnexpectedArchiveContents);
        }
        if entry.size() > MAX_MEMBER_BYTES {
            return Err(PackageError::UnexpectedArchiveContents);
        }
        let mut bytes = Vec::new();
        entry
            .by_ref()
            .take(MAX_MEMBER_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(PackageError::io)?;
        if bytes.len() as u64 > MAX_MEMBER_BYTES {
            return Err(PackageError::UnexpectedArchiveContents);
        }
        total_bytes = total_bytes
            .checked_add(bytes.len() as u64)
            .ok_or(PackageError::UnexpectedArchiveContents)?;
        if total_bytes > MAX_PACKAGE_BYTES {
            return Err(PackageError::UnexpectedArchiveContents);
        }
        contents.insert(name, bytes);
    }
    let manifest = PackageVerifier::verify_contents(&contents)?;
    Ok(VerifiedArchive {
        manifest,
        contents,
        archive_sha256,
    })
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        fs,
        io::{Seek, Write},
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    use zip::{write::SimpleFileOptions, ZipWriter};

    use super::{PackageError, CORE_RUNTIME_NAMES, DESKTOP_RUNTIME_NAME, WINDOWS_X64_TARGET};
    use crate::{
        payload_sha256, AutostartEntry, HealthObservation, Installation, PackageDoctor,
        PackageInput, PackageProvenance, PackageVerifier, ProductizationCheckStatus,
        SafePointObservation, SandboxAutostartBackend, UpdateCoordinator, UpdateOutcome,
        UpdateRequest,
    };

    fn root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "runnermesh-package-{name}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn candidate(root: &Path, version: &str, marker: &str) -> PackageInput {
        let source = root.join(format!("source-{version}-{marker}"));
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("runnermesh.exe"), format!("cli-{marker}")).unwrap();
        fs::write(
            source.join("runnermesh-agent.exe"),
            format!("agent-{marker}"),
        )
        .unwrap();
        fs::write(
            source.join("runnermesh-agent.manifest"),
            format!("manifest-{marker}"),
        )
        .unwrap();
        PackageInput {
            provenance: PackageProvenance {
                version: version.to_owned(),
                commit: "0123456789abcdef0123456789abcdef01234567".to_owned(),
                channel: "sandbox".to_owned(),
                target: WINDOWS_X64_TARGET.to_owned(),
            },
            cli_binary: source.join("runnermesh.exe"),
            agent_binary: source.join("runnermesh-agent.exe"),
            agent_manifest: source.join("runnermesh-agent.manifest"),
            desktop_binary: None,
        }
    }

    fn paired_candidate(root: &Path, version: &str, marker: &str) -> PackageInput {
        let mut input = candidate(root, version, marker);
        let desktop = input
            .cli_binary
            .parent()
            .expect("source dir")
            .join(DESKTOP_RUNTIME_NAME);
        fs::write(&desktop, format!("desktop-{marker}")).unwrap();
        input.desktop_binary = Some(desktop);
        input
    }

    fn archive_entries(archive: &Path) -> BTreeMap<String, Vec<u8>> {
        super::read_verified_archive(archive).unwrap().contents
    }

    #[test]
    fn paired_desktop_member_creates_verifies_and_extracts() {
        let root = root("paired");
        let input = paired_candidate(&root, "0.2.0-rc.3", "desk");
        let receipt = PackageVerifier::create(&input, &root.join("archives")).unwrap();
        assert!(receipt.manifest.files.contains_key(DESKTOP_RUNTIME_NAME));
        assert_eq!(
            PackageVerifier::verify(&receipt.archive).unwrap(),
            receipt.manifest
        );
        let extracted = root.join("paired-extraction");
        PackageVerifier::extract_runtime(&receipt.archive, &extracted).unwrap();
        assert!(extracted.join(DESKTOP_RUNTIME_NAME).is_file());
        assert!(extracted.join("runnermesh-agent.exe").is_file());
    }

    #[test]
    fn paired_desktop_missing_and_corruption_are_refused() {
        let root = root("paired-refusal");
        let legacy = candidate(&root, "0.2.0-rc.2", "legacy");
        let legacy_receipt = PackageVerifier::create(&legacy, &root.join("archives")).unwrap();
        assert!(!legacy_receipt
            .manifest
            .files
            .contains_key(DESKTOP_RUNTIME_NAME));
        assert_eq!(
            PackageVerifier::verify(&legacy_receipt.archive).unwrap(),
            legacy_receipt.manifest
        );

        let paired = paired_candidate(&root, "0.2.0-rc.3", "paired");
        let paired_receipt = PackageVerifier::create(&paired, &root.join("archives")).unwrap();

        let mut missing_desktop = archive_entries(&paired_receipt.archive);
        missing_desktop.remove(DESKTOP_RUNTIME_NAME);
        let missing_path = root.join("missing-desktop.zip");
        super::write_zip(&missing_path, &missing_desktop).unwrap();
        assert!(matches!(
            PackageVerifier::verify(&missing_path),
            Err(PackageError::MalformedManifest(_))
        ));

        let mut corrupt_desktop = archive_entries(&paired_receipt.archive);
        corrupt_desktop.insert(DESKTOP_RUNTIME_NAME.to_owned(), b"corrupt-desktop".to_vec());
        let corrupt_path = root.join("corrupt-desktop.zip");
        super::write_zip(&corrupt_path, &corrupt_desktop).unwrap();
        assert_eq!(
            PackageVerifier::verify(&corrupt_path),
            Err(PackageError::ChecksumMismatch(
                DESKTOP_RUNTIME_NAME.to_owned()
            ))
        );
    }

    #[test]
    fn creates_verifies_and_binds_provenance() {
        let root = root("create");
        let input = candidate(&root, "0.1.0-rc.1", "one");
        let receipt = PackageVerifier::create(&input, &root.join("archives")).unwrap();
        assert_eq!(
            PackageVerifier::verify(&receipt.archive).unwrap(),
            receipt.manifest
        );
        assert_eq!(
            PackageVerifier::archive_sha256(&receipt.archive).unwrap(),
            receipt.archive_sha256
        );
        let (verified_manifest, verified_hash) =
            PackageVerifier::verify_with_hash(&receipt.archive).unwrap();
        assert_eq!(verified_manifest, receipt.manifest);
        assert_eq!(verified_hash, receipt.archive_sha256);
        let extracted = root.join("expected-extraction");
        assert_eq!(
            PackageVerifier::extract_runtime_expected(
                &receipt.archive,
                &extracted,
                &input.provenance,
                &receipt.archive_sha256,
            )
            .unwrap(),
            receipt.manifest
        );
        let wrong_hash = "f".repeat(64);
        let refused = root.join("wrong-hash-extraction");
        assert!(matches!(
            PackageVerifier::extract_runtime_expected(
                &receipt.archive,
                &refused,
                &input.provenance,
                &wrong_hash,
            ),
            Err(PackageError::ArchiveChecksumMismatch { .. })
        ));
        assert!(!refused.exists());
        let mut wrong = input.provenance.clone();
        wrong.channel = "other".to_owned();
        assert!(matches!(
            PackageVerifier::verify_expected(&receipt.archive, &wrong),
            Err(PackageError::ProvenanceMismatch { .. })
        ));

        let mut abbreviated = candidate(&root, "0.1.0", "short-commit");
        abbreviated.provenance.commit = "0123456".to_owned();
        assert!(matches!(
            PackageVerifier::create(&abbreviated, &root.join("short-commit-output")),
            Err(PackageError::InvalidProvenance(_))
        ));
        let mut uppercase = candidate(&root, "0.1.0", "uppercase-commit");
        uppercase.provenance.commit = "0123456789ABCDEF0123456789ABCDEF01234567".to_owned();
        assert!(matches!(
            PackageVerifier::create(&uppercase, &root.join("uppercase-commit-output")),
            Err(PackageError::InvalidProvenance(_))
        ));
    }

    #[test]
    fn rejects_tamper_extra_traversal_and_duplicate_entries() {
        let root = root("bad-archive");
        let receipt =
            PackageVerifier::create(&candidate(&root, "0.1.0", "one"), &root.join("archives"))
                .unwrap();
        let mut tampered = archive_entries(&receipt.archive);
        tampered.insert("runnermesh.exe".to_owned(), b"tampered".to_vec());
        let tampered_path = root.join("tampered.zip");
        super::write_zip(&tampered_path, &tampered).unwrap();
        assert!(matches!(
            PackageVerifier::verify(&tampered_path),
            Err(PackageError::ChecksumMismatch(_))
        ));

        let mut extra = archive_entries(&receipt.archive);
        extra.insert("extra.exe".to_owned(), b"no".to_vec());
        let extra_path = root.join("extra.zip");
        super::write_zip(&extra_path, &extra).unwrap();
        assert_eq!(
            PackageVerifier::verify(&extra_path),
            Err(PackageError::UnexpectedArchiveContents)
        );

        let traversal = root.join("traversal.zip");
        let mut zip = ZipWriter::new(fs::File::create(&traversal).unwrap());
        zip.start_file("../escape.exe", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"bad").unwrap();
        zip.finish().unwrap();
        assert_eq!(
            PackageVerifier::verify(&traversal),
            Err(PackageError::UnexpectedArchiveContents)
        );

        let duplicate = root.join("duplicate.zip");
        write_duplicate_stored_zip(&duplicate, "runnermesh.exe", b"duplicate");
        assert_eq!(
            PackageVerifier::verify(&duplicate),
            Err(PackageError::UnexpectedArchiveContents)
        );

        let existing_empty = root.join("existing-empty");
        fs::create_dir(&existing_empty).unwrap();
        assert!(matches!(
            PackageVerifier::extract_runtime(&receipt.archive, &existing_empty),
            Err(PackageError::ForeignOutput(_))
        ));
        assert!(matches!(
            PackageVerifier::extract_runtime(
                &receipt.archive,
                &root.join("parent").join("..").join("escaped")
            ),
            Err(PackageError::ForeignOutput(_))
        ));
    }

    #[test]
    fn package_to_sandbox_install_update_rollback_doctor_and_uninstall() {
        let root = root("cross");
        let first = PackageVerifier::create(
            &candidate(&root, "0.1.0", "one"),
            &root.join("archives-one"),
        )
        .unwrap();
        let first_payload = root.join("payload-one");
        PackageVerifier::extract_runtime(&first.archive, &first_payload).unwrap();
        let installation = Installation::new(root.join("installed"));
        installation.install("0.1.0", &first_payload).unwrap();
        let autostart = SandboxAutostartBackend::new(root.join("autostart.json"));
        installation.enable_autostart(&autostart).unwrap();

        let second = PackageVerifier::create(
            &candidate(&root, "0.2.0", "two"),
            &root.join("archives-two"),
        )
        .unwrap();
        let second_payload = root.join("payload-two");
        PackageVerifier::extract_runtime(&second.archive, &second_payload).unwrap();
        let updates = UpdateCoordinator::new(installation.clone());
        updates
            .stage(&UpdateRequest::new(
                "0.2.0",
                &second_payload,
                payload_sha256(&second_payload).unwrap(),
                true,
            ))
            .unwrap();
        assert_eq!(
            updates
                .activate(
                    SafePointObservation::ActiveBoundWork,
                    HealthObservation::Healthy
                )
                .unwrap()
                .outcome,
            UpdateOutcome::DeferredForActiveJob
        );
        assert_eq!(
            installation.state().unwrap().active_version.as_deref(),
            Some("0.1.0")
        );
        assert_eq!(
            updates
                .activate(SafePointObservation::Idle, HealthObservation::Healthy)
                .unwrap()
                .outcome,
            UpdateOutcome::Committed
        );

        let third = PackageVerifier::create(
            &candidate(&root, "0.3.0", "three"),
            &root.join("archives-three"),
        )
        .unwrap();
        let third_payload = root.join("payload-three");
        PackageVerifier::extract_runtime(&third.archive, &third_payload).unwrap();
        updates
            .stage(&UpdateRequest::new(
                "0.3.0",
                &third_payload,
                payload_sha256(&third_payload).unwrap(),
                true,
            ))
            .unwrap();
        assert_eq!(
            updates
                .activate(
                    SafePointObservation::Idle,
                    HealthObservation::Unhealthy("fixture".to_owned())
                )
                .unwrap()
                .outcome,
            UpdateOutcome::RolledBack
        );

        let report = PackageDoctor::inspect(&second.archive, &installation, &updates, &autostart);
        assert!(report
            .checks
            .iter()
            .all(|check| check.status == ProductizationCheckStatus::Pass));
        updates.clear_terminal_journal().unwrap();
        let uninstall = installation.uninstall(&autostart).unwrap();
        assert!(uninstall.root_removed);
    }

    #[test]
    fn malformed_manifest_and_missing_file_are_rejected() {
        let root = root("manifest");
        let receipt =
            PackageVerifier::create(&candidate(&root, "0.1.0", "one"), &root.join("archives"))
                .unwrap();
        let mut malformed = archive_entries(&receipt.archive);
        malformed.insert("PACKAGE-MANIFEST.json".to_owned(), b"{}".to_vec());
        let path = root.join("malformed.zip");
        super::write_zip(&path, &malformed).unwrap();
        assert!(matches!(
            PackageVerifier::verify(&path),
            Err(PackageError::MalformedManifest(_))
        ));

        let mut missing = archive_entries(&receipt.archive);
        missing.remove(CORE_RUNTIME_NAMES[0]);
        let path = root.join("missing.zip");
        super::write_zip(&path, &missing).unwrap();
        assert_eq!(
            PackageVerifier::verify(&path),
            Err(PackageError::UnexpectedArchiveContents)
        );
    }

    #[test]
    fn package_doctor_reports_fail_on_autostart_drift_and_tampered_active_version() {
        let root = root("doctor-fail");
        let pkg =
            PackageVerifier::create(&candidate(&root, "0.1.0", "one"), &root.join("archives"))
                .unwrap();
        let payload = root.join("payload");
        PackageVerifier::extract_runtime(&pkg.archive, &payload).unwrap();
        let installation = Installation::new(root.join("installed"));
        installation.install("0.1.0", &payload).unwrap();
        let autostart = SandboxAutostartBackend::new(root.join("autostart.json"));
        installation.enable_autostart(&autostart).unwrap();
        let updates = UpdateCoordinator::new(installation.clone());

        // Baseline: core installation, package, and autostart checks pass
        let baseline = PackageDoctor::inspect(&pkg.archive, &installation, &updates, &autostart);
        for id in [
            "package-validity",
            "installed-state-validity",
            "active-version-validity",
            "autostart-ownership",
        ] {
            let check = baseline.checks.iter().find(|c| c.id == id).unwrap();
            assert_eq!(check.status, ProductizationCheckStatus::Pass);
        }

        // 1. Simulate third-party autostart drift: write foreign command entry
        let foreign_entry = AutostartEntry {
            owner: "foreign-process".to_owned(),
            command: "/third_party/foreign_agent.exe".to_owned(),
        };
        let mut entries = BTreeMap::new();
        entries.insert("RunnerMesh".to_owned(), foreign_entry);
        fs::write(autostart.path(), serde_json::to_vec(&entries).unwrap()).unwrap();

        let drift_report =
            PackageDoctor::inspect(&pkg.archive, &installation, &updates, &autostart);
        let autostart_check = drift_report
            .checks
            .iter()
            .find(|c| c.id == "autostart-ownership")
            .unwrap();
        assert_eq!(autostart_check.status, ProductizationCheckStatus::Fail);

        // Re-enabling autostart over foreign drift is strictly refused
        assert!(matches!(
            installation.enable_autostart(&autostart),
            Err(crate::InstallError::AutostartDrift)
        ));

        // Restore autostart to clean expected entry
        let mut clean_entries = BTreeMap::new();
        clean_entries.insert(
            "RunnerMesh".to_owned(),
            installation.expected_autostart_entry(),
        );
        fs::write(
            autostart.path(),
            serde_json::to_vec(&clean_entries).unwrap(),
        )
        .unwrap();

        // 2. Simulate tampered/missing active agent binary
        let agent_path = installation.active_agent_path().unwrap();
        fs::remove_file(&agent_path).unwrap();
        let binary_report =
            PackageDoctor::inspect(&pkg.archive, &installation, &updates, &autostart);
        let installed_check = binary_report
            .checks
            .iter()
            .find(|c| c.id == "installed-state-validity")
            .unwrap();
        assert_eq!(installed_check.status, ProductizationCheckStatus::Fail);
        let active_check = binary_report
            .checks
            .iter()
            .find(|c| c.id == "active-version-validity")
            .unwrap();
        assert_eq!(active_check.status, ProductizationCheckStatus::Unknown);

        // 3. Corrupt package archive
        let corrupt_archive = root.join("corrupt.zip");
        fs::write(&corrupt_archive, b"corrupted bytes").unwrap();
        let corrupt_report =
            PackageDoctor::inspect(&corrupt_archive, &installation, &updates, &autostart);
        let pkg_check = corrupt_report
            .checks
            .iter()
            .find(|c| c.id == "package-validity")
            .unwrap();
        assert_eq!(pkg_check.status, ProductizationCheckStatus::Fail);
    }

    fn write_duplicate_stored_zip(path: &Path, name: &str, bytes: &[u8]) {
        let mut file = fs::File::create(path).unwrap();
        let mut local_offsets = Vec::new();
        for _ in 0..2 {
            local_offsets.push(file.stream_position().unwrap() as u32);
            write_u32(&mut file, 0x0403_4b50);
            write_u16(&mut file, 20);
            write_u16(&mut file, 0);
            write_u16(&mut file, 0);
            write_u16(&mut file, 0);
            write_u16(&mut file, 0);
            write_u32(&mut file, crc32(bytes));
            write_u32(&mut file, bytes.len() as u32);
            write_u32(&mut file, bytes.len() as u32);
            write_u16(&mut file, name.len() as u16);
            write_u16(&mut file, 0);
            file.write_all(name.as_bytes()).unwrap();
            file.write_all(bytes).unwrap();
        }
        let central_offset = file.stream_position().unwrap() as u32;
        for offset in local_offsets {
            write_u32(&mut file, 0x0201_4b50);
            write_u16(&mut file, 20);
            write_u16(&mut file, 20);
            write_u16(&mut file, 0);
            write_u16(&mut file, 0);
            write_u16(&mut file, 0);
            write_u16(&mut file, 0);
            write_u32(&mut file, crc32(bytes));
            write_u32(&mut file, bytes.len() as u32);
            write_u32(&mut file, bytes.len() as u32);
            write_u16(&mut file, name.len() as u16);
            write_u16(&mut file, 0);
            write_u16(&mut file, 0);
            write_u16(&mut file, 0);
            write_u16(&mut file, 0);
            write_u32(&mut file, 0);
            write_u32(&mut file, offset);
            file.write_all(name.as_bytes()).unwrap();
        }
        let central_end = file.stream_position().unwrap() as u32;
        write_u32(&mut file, 0x0605_4b50);
        write_u16(&mut file, 0);
        write_u16(&mut file, 0);
        write_u16(&mut file, 2);
        write_u16(&mut file, 2);
        write_u32(&mut file, central_end - central_offset);
        write_u32(&mut file, central_offset);
        write_u16(&mut file, 0);
    }

    fn write_u16(file: &mut fs::File, value: u16) {
        file.write_all(&value.to_le_bytes()).unwrap();
    }

    fn write_u32(file: &mut fs::File, value: u32) {
        file.write_all(&value.to_le_bytes()).unwrap();
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut value = 0xffff_ffff_u32;
        for byte in bytes {
            value ^= u32::from(*byte);
            for _ in 0..8 {
                value = if value & 1 != 0 {
                    (value >> 1) ^ 0xedb8_8320
                } else {
                    value >> 1
                };
            }
        }
        !value
    }

    #[test]
    fn package_doctor_fails_autostart_when_pointing_to_development_binary() {
        let root = root("dev-binary-autostart");
        let pkg = PackageVerifier::create(
            &candidate(&root, "0.1.0", "one"),
            &root.join("archives-one"),
        )
        .unwrap();
        let payload = root.join("payload-one");
        PackageVerifier::extract_runtime(&pkg.archive, &payload).unwrap();
        let installation = Installation::new(root.join("installed"));
        installation.install("0.1.0", &payload).unwrap();
        let autostart = SandboxAutostartBackend::new(root.join("autostart.json"));
        installation.enable_autostart(&autostart).unwrap();
        let updates = UpdateCoordinator::new(installation.clone());

        let baseline = PackageDoctor::inspect(&pkg.archive, &installation, &updates, &autostart);
        let check = baseline
            .checks
            .iter()
            .find(|c| c.id == "autostart-ownership")
            .unwrap();
        assert_eq!(check.status, ProductizationCheckStatus::Pass);

        let dev_entry = AutostartEntry {
            owner: "RunnerMesh".to_owned(),
            command: r#""C:\target\debug\runnermesh-agent.exe""#.to_owned(),
        };
        let mut entries = BTreeMap::new();
        entries.insert("RunnerMesh".to_owned(), dev_entry);
        fs::write(autostart.path(), serde_json::to_vec(&entries).unwrap()).unwrap();

        let report = PackageDoctor::inspect(&pkg.archive, &installation, &updates, &autostart);
        let check = report
            .checks
            .iter()
            .find(|c| c.id == "autostart-ownership")
            .unwrap();
        assert_eq!(check.status, ProductizationCheckStatus::Fail);
    }
}
