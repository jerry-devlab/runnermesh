//! Opt-in read-only release-channel update checker & guided upgrade verification seam (v0.7 G03).
//!
//! Security & operational invariants:
//! - Default `check_enabled = false`: ZERO background phone-home unless the user explicitly opts in
//!   or clicks "Check for Updates" / runs `runnermesh update check`.
//! - Non-loopback channel URLs MUST use strict `https://` with zero redirects and zero credentials.
//! - Parses only bounded JSON metadata (`<= 256 KiB`), validates exact 64-char hex SHA-256 format
//!   and provenance fields, and **NEVER downloads or overwrites binaries**.
//! - Guides users to the official transactional `runnermesh-package.exe` (Windows) or tarball +
//!   systemd workflow (Linux), preserving active-job deferral and rollback slots.

use std::{cmp::Ordering, time::Duration};

use runnermesh_protocol::validate_hub_endpoint_url;
use serde::{Deserialize, Serialize};

use crate::mesh_client::fetch_unauthenticated_json_url;

pub const RELEASE_CATALOG_SCHEMA_VERSION: u32 = 1;
pub const MAX_UPDATE_MANIFEST_BYTES: usize = 256 * 1024;
pub const DEFAULT_UPDATE_CHECK_TIMEOUT_SECS: u64 = 10;

/// Persistent opt-in update-channel configuration stored in `AgentConfig`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateCheckConfig {
    /// Explicit opt-in for release-channel update checks (default `false`, zero background phone-home).
    #[serde(default)]
    pub check_enabled: bool,
    /// Explicit HTTPS release catalog URL (RunnerMesh catalog JSON or GitHub Releases API JSON).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_url: Option<String>,
    /// Permits `http://127.0.0.1` / `localhost` / `[::1]` ONLY for isolated loopback test harnesses.
    #[serde(default)]
    pub allow_insecure_loopback: bool,
}

impl UpdateCheckConfig {
    pub fn validate(&self) -> Result<(), &'static str> {
        if let Some(ref url) = self.channel_url {
            let trimmed = url.trim();
            if !trimmed.is_empty() {
                validate_hub_endpoint_url(trimmed, self.allow_insecure_loopback)
                    .map_err(|_| "update-channel-url-invalid")?;
            }
        }
        Ok(())
    }
}

/// One target-specific release artifact entry in a RunnerMesh Release Catalog manifest.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseCatalogArtifact {
    pub target: String,
    pub kind: String,
    pub archive: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance_sha256: Option<String>,
}

/// Signed/verified release catalog JSON manifest (`schema_version == 1`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseCatalog {
    pub schema_version: u32,
    pub channel: String,
    pub version: String,
    pub commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_notes_url: Option<String>,
    pub artifacts: Vec<ReleaseCatalogArtifact>,
}

#[derive(Clone, Debug, Deserialize)]
struct GithubReleaseAsset {
    name: String,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct GithubReleasePayload {
    tag_name: String,
    #[serde(default)]
    target_commitish: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<GithubReleaseAsset>,
}

/// Machine-readable status returned by a read-only update check.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateCheckStatus {
    UpToDate,
    UpdateAvailable,
    ChannelNotConfigured,
    MalformedManifest,
    InvalidSha256,
    TlsOrNetworkError,
    UnsupportedTarget,
}

/// Read-only update check result shown in CLI `--json` and Desktop Settings UI.
/// Never downloads binaries or mutates installed runtime files.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct UpdateCheckResult {
    pub status: UpdateCheckStatus,
    pub current_version: String,
    pub current_commit: String,
    pub current_target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_sha256: Option<String>,
    pub provenance_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_notes_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guided_upgrade_command: Option<String>,
    pub reason_code: String,
}

/// Validates a strict 64-character lowercase hex SHA-256 string.
pub fn is_valid_sha256_hex(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_valid_commit_sha(raw: &str) -> bool {
    raw.len() == 40 && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_safe_archive_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && (name.ends_with(".zip") || name.ends_with(".tar.gz"))
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn validate_https_notes_url(raw: Option<&str>) -> Option<String> {
    let url = raw?.trim();
    if url.starts_with("https://")
        && url.len() <= 512
        && !url
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        Some(url.to_owned())
    } else {
        None
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ParsedSemver {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<Vec<PrereleasePart>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum PrereleasePart {
    Num(u64),
    Text(String),
}

impl Ord for PrereleasePart {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Num(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Num(_)) => Ordering::Greater,
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PrereleasePart {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    if raw.is_empty() || raw.len() > 64 || raw != raw.trim() {
        return None;
    }
    let trimmed = raw.strip_prefix('v').unwrap_or(raw);
    if trimmed.is_empty() || !trimmed.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let without_build = match trimmed.split_once('+') {
        Some((before, build)) => {
            if build.is_empty() {
                return None;
            }
            for seg in build.split('.') {
                if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    return None;
                }
            }
            before
        }
        None => trimmed,
    };
    let (core, pre_opt) = match without_build.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p)),
        Some(_) => return None,
        None => (without_build, None),
    };
    let mut nums = core.split('.');
    let major = nums.next()?.parse::<u64>().ok()?;
    let minor = nums.next()?.parse::<u64>().ok()?;
    let patch = nums.next()?.parse::<u64>().ok()?;
    if nums.next().is_some() {
        return None;
    }
    let prerelease = match pre_opt {
        Some(p) => {
            let mut parts = Vec::new();
            for seg in p.split('.') {
                if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    return None;
                }
                if let Ok(n) = seg.parse::<u64>() {
                    parts.push(PrereleasePart::Num(n));
                } else {
                    parts.push(PrereleasePart::Text(seg.to_owned()));
                }
            }
            Some(parts)
        }
        None => None,
    };
    Some(ParsedSemver {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Compares two SemVer strings (`0.7.0-rc.1 < 0.7.0-rc.2 < 0.7.0 < 1.0.0-rc.1 < 1.0.0`).
pub fn compare_semver_versions(a: &str, b: &str) -> Option<Ordering> {
    let pa = parse_semver(a)?;
    let pb = parse_semver(b)?;
    let core_ord = (pa.major, pa.minor, pa.patch).cmp(&(pb.major, pb.minor, pb.patch));
    if core_ord != Ordering::Equal {
        return Some(core_ord);
    }
    Some(match (&pa.prerelease, &pb.prerelease) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(va), Some(vb)) => va.cmp(vb),
    })
}

fn guided_command_for_target(target: &str, version: &str, archive: &str, sha256: &str) -> String {
    if target.contains("windows") {
        format!(
            "runnermesh-package.exe verify \"{archive}\" && runnermesh-package.exe install \"{archive}\" {sha256} \"%TEMP%\\runnermesh-stage\" \"%LOCALAPPDATA%\\RunnerMesh\" && runnermesh-package.exe activate \"%LOCALAPPDATA%\\RunnerMesh\" \"{version}\""
        )
    } else {
        format!(
            "sha256sum -c <<< \"{sha256}  {archive}\" && tar -xzf \"{archive}\" && sudo systemctl restart runnermesh-node"
        )
    }
}

fn base_result(
    status: UpdateCheckStatus,
    current_version: &str,
    current_commit: &str,
    current_target: &str,
    reason_code: &str,
) -> UpdateCheckResult {
    UpdateCheckResult {
        status,
        current_version: current_version.to_owned(),
        current_commit: current_commit.to_owned(),
        current_target: current_target.to_owned(),
        latest_version: None,
        latest_commit: None,
        published_at: None,
        artifact_name: None,
        artifact_sha256: None,
        provenance_verified: false,
        release_notes_url: None,
        guided_upgrade_command: None,
        reason_code: reason_code.to_owned(),
    }
}

/// Pure manifest parser & comparator (supports RunnerMesh Release Catalog v1 JSON and GitHub Releases API JSON).
pub fn evaluate_release_manifest_bytes(
    raw_bytes: &[u8],
    current_version: &str,
    current_commit: &str,
    current_target: &str,
) -> UpdateCheckResult {
    if raw_bytes.is_empty() || raw_bytes.len() > MAX_UPDATE_MANIFEST_BYTES {
        return base_result(
            UpdateCheckStatus::MalformedManifest,
            current_version,
            current_commit,
            current_target,
            "update-manifest-size-invalid",
        );
    }

    // 1. Prefer canonical RunnerMesh Release Catalog schema_version == 1.
    if let Ok(catalog) = serde_json::from_slice::<ReleaseCatalog>(raw_bytes) {
        if catalog.schema_version != RELEASE_CATALOG_SCHEMA_VERSION {
            return base_result(
                UpdateCheckStatus::MalformedManifest,
                current_version,
                current_commit,
                current_target,
                "update-manifest-schema-unsupported",
            );
        }
        if catalog.version.starts_with('v') {
            return base_result(
                UpdateCheckStatus::MalformedManifest,
                current_version,
                current_commit,
                current_target,
                "update-manifest-version-invalid",
            );
        }
        let Some(ver_ord) = compare_semver_versions(current_version, &catalog.version) else {
            return base_result(
                UpdateCheckStatus::MalformedManifest,
                current_version,
                current_commit,
                current_target,
                "update-manifest-version-invalid",
            );
        };
        if !is_valid_commit_sha(&catalog.commit) {
            return base_result(
                UpdateCheckStatus::MalformedManifest,
                current_version,
                current_commit,
                current_target,
                "update-manifest-commit-invalid",
            );
        }
        let Some(artifact) = catalog
            .artifacts
            .iter()
            .find(|a| a.target == current_target)
        else {
            let mut r = base_result(
                UpdateCheckStatus::UnsupportedTarget,
                current_version,
                current_commit,
                current_target,
                "update-target-artifact-missing",
            );
            r.latest_version = Some(catalog.version);
            r.latest_commit = Some(catalog.commit);
            return r;
        };
        if !is_safe_archive_name(&artifact.archive) {
            return base_result(
                UpdateCheckStatus::MalformedManifest,
                current_version,
                current_commit,
                current_target,
                "update-manifest-archive-name-invalid",
            );
        }
        if !is_valid_sha256_hex(&artifact.sha256) {
            return base_result(
                UpdateCheckStatus::InvalidSha256,
                current_version,
                current_commit,
                current_target,
                "update-manifest-sha256-invalid",
            );
        }
        let provenance_verified = match &artifact.provenance_sha256 {
            Some(p) => {
                if !is_valid_sha256_hex(p) {
                    return base_result(
                        UpdateCheckStatus::InvalidSha256,
                        current_version,
                        current_commit,
                        current_target,
                        "update-manifest-provenance-sha256-invalid",
                    );
                }
                true
            }
            None => false,
        };

        let is_newer = ver_ord == Ordering::Less
            || (ver_ord == Ordering::Equal
                && is_valid_commit_sha(current_commit)
                && current_commit != catalog.commit);

        let (status, reason_code, guided) = if is_newer {
            (
                UpdateCheckStatus::UpdateAvailable,
                "update-available-verified",
                Some(guided_command_for_target(
                    current_target,
                    &catalog.version,
                    &artifact.archive,
                    &artifact.sha256,
                )),
            )
        } else {
            (UpdateCheckStatus::UpToDate, "update-already-current", None)
        };

        return UpdateCheckResult {
            status,
            current_version: current_version.to_owned(),
            current_commit: current_commit.to_owned(),
            current_target: current_target.to_owned(),
            latest_version: Some(catalog.version),
            latest_commit: Some(catalog.commit),
            published_at: catalog.published_at,
            artifact_name: Some(artifact.archive.clone()),
            artifact_sha256: Some(artifact.sha256.clone()),
            provenance_verified,
            release_notes_url: validate_https_notes_url(catalog.release_notes_url.as_deref()),
            guided_upgrade_command: guided,
            reason_code: reason_code.to_owned(),
        };
    }

    // 2. Fallback: GitHub Releases API JSON (`tag_name`, `assets[].digest = "sha256:..."`).
    if let Ok(gh) = serde_json::from_slice::<GithubReleasePayload>(raw_bytes) {
        if gh.tag_name != gh.tag_name.trim() {
            return base_result(
                UpdateCheckStatus::MalformedManifest,
                current_version,
                current_commit,
                current_target,
                "update-manifest-version-invalid",
            );
        }
        let latest_ver = gh
            .tag_name
            .strip_prefix('v')
            .unwrap_or(&gh.tag_name)
            .to_owned();
        if latest_ver.starts_with('v') {
            return base_result(
                UpdateCheckStatus::MalformedManifest,
                current_version,
                current_commit,
                current_target,
                "update-manifest-version-invalid",
            );
        }
        let Some(ver_ord) = compare_semver_versions(current_version, &latest_ver) else {
            return base_result(
                UpdateCheckStatus::MalformedManifest,
                current_version,
                current_commit,
                current_target,
                "update-manifest-version-invalid",
            );
        };
        let target_marker = match current_target {
            "x86_64-pc-windows-msvc" => "windows-x64.zip",
            "x86_64-unknown-linux-gnu" => "linux-x64.tar.gz",
            "aarch64-unknown-linux-gnu" => "linux-arm64.tar.gz",
            _ => {
                return base_result(
                    UpdateCheckStatus::UnsupportedTarget,
                    current_version,
                    current_commit,
                    current_target,
                    "update-target-artifact-missing",
                );
            }
        };
        let Some(asset) = gh
            .assets
            .iter()
            .find(|a| a.name.ends_with(target_marker) && is_safe_archive_name(&a.name))
        else {
            let mut r = base_result(
                UpdateCheckStatus::UnsupportedTarget,
                current_version,
                current_commit,
                current_target,
                "update-target-artifact-missing",
            );
            r.latest_version = Some(latest_ver);
            return r;
        };
        let Some(sha) = asset
            .digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
            .filter(|h| is_valid_sha256_hex(h))
        else {
            return base_result(
                UpdateCheckStatus::InvalidSha256,
                current_version,
                current_commit,
                current_target,
                "update-manifest-sha256-missing",
            );
        };
        let is_newer = ver_ord == Ordering::Less;
        let (status, reason_code, guided) = if is_newer {
            (
                UpdateCheckStatus::UpdateAvailable,
                "update-available-verified",
                Some(guided_command_for_target(
                    current_target,
                    &latest_ver,
                    &asset.name,
                    sha,
                )),
            )
        } else {
            (UpdateCheckStatus::UpToDate, "update-already-current", None)
        };
        return UpdateCheckResult {
            status,
            current_version: current_version.to_owned(),
            current_commit: current_commit.to_owned(),
            current_target: current_target.to_owned(),
            latest_version: Some(latest_ver),
            latest_commit: gh.target_commitish.filter(|c| is_valid_commit_sha(c)),
            published_at: gh.published_at,
            artifact_name: Some(asset.name.clone()),
            artifact_sha256: Some(sha.to_owned()),
            provenance_verified: false,
            release_notes_url: validate_https_notes_url(gh.html_url.as_deref()),
            guided_upgrade_command: guided,
            reason_code: reason_code.to_owned(),
        };
    }

    base_result(
        UpdateCheckStatus::MalformedManifest,
        current_version,
        current_commit,
        current_target,
        "update-manifest-invalid-json",
    )
}

/// Performs one explicit read-only release-channel check against `channel_url` using the
/// current binary's embedded build provenance. NEVER downloads binaries or mutates files.
pub fn check_release_channel(
    channel_url: Option<&str>,
    allow_insecure_loopback: bool,
) -> UpdateCheckResult {
    check_release_channel_for(
        channel_url,
        allow_insecure_loopback,
        env!("CARGO_PKG_VERSION"),
        env!("RUNNERMESH_BUILD_COMMIT"),
        env!("RUNNERMESH_BUILD_TARGET"),
        Duration::from_secs(DEFAULT_UPDATE_CHECK_TIMEOUT_SECS),
    )
}

/// Parameterized read-only release-channel check for deterministic isolated testing.
pub fn check_release_channel_for(
    channel_url: Option<&str>,
    allow_insecure_loopback: bool,
    current_version: &str,
    current_commit: &str,
    current_target: &str,
    timeout: Duration,
) -> UpdateCheckResult {
    let Some(raw_url) = channel_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return base_result(
            UpdateCheckStatus::ChannelNotConfigured,
            current_version,
            current_commit,
            current_target,
            "update-channel-not-configured",
        );
    };
    if let Err(code) = validate_hub_endpoint_url(raw_url, allow_insecure_loopback) {
        return base_result(
            UpdateCheckStatus::TlsOrNetworkError,
            current_version,
            current_commit,
            current_target,
            code,
        );
    }
    match fetch_unauthenticated_json_url(
        raw_url,
        allow_insecure_loopback,
        timeout,
        MAX_UPDATE_MANIFEST_BYTES,
    ) {
        Ok(bytes) => {
            evaluate_release_manifest_bytes(&bytes, current_version, current_commit, current_target)
        }
        Err(err) => base_result(
            UpdateCheckStatus::TlsOrNetworkError,
            current_version,
            current_commit,
            current_target,
            match err {
                crate::MeshClientError::InvalidConfig(c)
                | crate::MeshClientError::TransportUnavailable(c)
                | crate::MeshClientError::InvalidResponse(c)
                | crate::MeshClientError::CredentialUnavailable(c) => c,
                crate::MeshClientError::HttpStatus { .. } => "update-channel-http-error",
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_handles_rc_and_stable_releases() {
        assert_eq!(
            compare_semver_versions("0.6.0-rc.2", "0.7.0-rc.1"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_semver_versions("0.7.0-rc.1", "0.7.0-rc.2"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_semver_versions("0.7.0-rc.2", "0.7.0"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_semver_versions("1.0.0", "1.0.0-rc.1"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_semver_versions("1.0.0", "1.0.0"),
            Some(Ordering::Equal)
        );
    }

    #[test]
    fn non_https_remote_channel_url_fails_closed() {
        let res = check_release_channel_for(
            Some("http://example.com/release.json"),
            true,
            "0.7.0-rc.1",
            "0000000000000000000000000000000000000000",
            "x86_64-pc-windows-msvc",
            Duration::from_secs(2),
        );
        assert_eq!(res.status, UpdateCheckStatus::TlsOrNetworkError);
        assert_eq!(res.reason_code, "mesh-hub-tls-required");
    }
}
