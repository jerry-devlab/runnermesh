//! Windows <-> WSL2 offline read-only host activity hint schema and atomic writer (v0.6-B G01).
//!
//! Security & privacy invariants:
//! - Contains ONLY sanitized enums, timestamps, TTL, and an optional validated opaque `parent_node_id`.
//! - Strictly ZERO secrets, credentials, file paths, window titles, hostnames, or process names.
//! - Atomic write (unique sibling temp file + sync + rename/replace) prevents torn reads by WSL2.
//! - Refuses symlinks on target and enforces the `4096`-byte maximum serialized size cap.

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use runnermesh_protocol::validate_node_id;
use serde::{Deserialize, Serialize};

use crate::{AgentSnapshot, EffectiveActivityContext, PowerContextSummary, UserMode, ZenOverride};

/// Current schema version for `host-activity-hint.json`.
pub const HOST_ACTIVITY_HINT_SCHEMA_VERSION: u32 = 1;
/// Default freshness TTL in seconds (`30`s per ADR 0010 / RM-V06B G01).
pub const DEFAULT_HOST_HINT_TTL_SECS: u64 = 30;
/// Minimum permitted TTL in seconds.
pub const MIN_HOST_HINT_TTL_SECS: u64 = 5;
/// Maximum permitted TTL in seconds.
pub const MAX_HOST_HINT_TTL_SECS: u64 = 300;
/// Hard serialized byte ceiling enforced by both Windows writer and WSL2 reader (`4 KiB`).
pub const MAX_HOST_HINT_BYTES: usize = 4096;
/// Standard filename written inside the Agent state directory.
pub const HOST_ACTIVITY_HINT_FILENAME: &str = "host-activity-hint.json";

/// Sanitized, non-secret host activity hint shared read-only from Windows host to WSL2 child nodes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostActivityHint {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_node_id: Option<String>,
    pub effective_activity: EffectiveActivityContext,
    pub power_context: PowerContextSummary,
    pub user_mode: UserMode,
    pub zen: ZenOverride,
    pub allow_new_work: bool,
    pub observed_at_unix_ms: u64,
    pub ttl_secs: u64,
}

impl HostActivityHint {
    /// Builds a sanitized hint directly from the authoritative local `AgentSnapshot`.
    pub fn from_agent_snapshot(
        snapshot: &AgentSnapshot,
        parent_node_id: Option<String>,
        observed_at_unix_ms: u64,
        ttl_secs: u64,
    ) -> Self {
        let valid_parent = parent_node_id.filter(|id| validate_node_id(id).is_ok());
        Self {
            schema_version: HOST_ACTIVITY_HINT_SCHEMA_VERSION,
            parent_node_id: valid_parent,
            effective_activity: snapshot.auto_policy_status.effective_activity,
            power_context: snapshot.auto_policy_status.power_context,
            user_mode: snapshot.user_mode,
            zen: snapshot.zen,
            allow_new_work: snapshot.admission.allow_new_work,
            observed_at_unix_ms,
            ttl_secs: ttl_secs.clamp(MIN_HOST_HINT_TTL_SECS, MAX_HOST_HINT_TTL_SECS),
        }
    }

    /// Validates schema bounds and opaque `parent_node_id` hygiene.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != HOST_ACTIVITY_HINT_SCHEMA_VERSION {
            return Err("wsl-host-hint-schema-unsupported");
        }
        if !(MIN_HOST_HINT_TTL_SECS..=MAX_HOST_HINT_TTL_SECS).contains(&self.ttl_secs) {
            return Err("wsl-host-hint-ttl-invalid");
        }
        if self.observed_at_unix_ms == 0 {
            return Err("wsl-host-hint-timestamp-invalid");
        }
        if let Some(pid) = self.parent_node_id.as_deref() {
            validate_node_id(pid).map_err(|_| "wsl-host-hint-parent-id-invalid")?;
        }
        Ok(())
    }
}

/// Atomically writes a validated `HostActivityHint` to `path` via sibling temp-file + replace.
///
/// Refuses symlinks at `path` and enforces the `4096`-byte size cap.
pub fn write_host_activity_hint_atomic(path: &Path, hint: &HostActivityHint) -> io::Result<()> {
    hint.validate()
        .map_err(|code| io::Error::new(io::ErrorKind::InvalidInput, code))?;

    let mut payload = serde_json::to_vec_pretty(hint)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    payload.push(b'\n');
    if payload.len() > MAX_HOST_HINT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "wsl-host-hint-too-large",
        ));
    }

    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "host hint path has no parent directory",
        )
    })?;
    fs::create_dir_all(parent)?;

    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to overwrite symlink or non-regular host hint path",
            ));
        }
    }

    let mut rand_bytes = [0u8; 8];
    if getrandom::fill(&mut rand_bytes).is_err() {
        return Err(io::Error::other("csprng unavailable for atomic temp name"));
    }
    let rand_hex: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let tmp_name = format!(
        ".{}.tmp.{}.{rand_hex}",
        HOST_ACTIVITY_HINT_FILENAME,
        std::process::id()
    );
    let tmp_path = parent.join(tmp_name);

    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o644)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }

    let write_res = (|| -> io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        f.write_all(&payload)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = atomic_replace_file(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(windows)]
fn atomic_replace_file(src: &Path, dst: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let src_w: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let ok = unsafe {
        MoveFileExW(
            src_w.as_ptr(),
            dst_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn atomic_replace_file(src: &Path, dst: &Path) -> io::Result<()> {
    fs::rename(src, dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_activity_hint_validates_and_writes_atomically_within_cap() {
        let dir = std::env::temp_dir().join(format!(
            "runnermesh-host-bridge-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join(HOST_ACTIVITY_HINT_FILENAME);
        let hint = HostActivityHint {
            schema_version: HOST_ACTIVITY_HINT_SCHEMA_VERSION,
            parent_node_id: Some("node-0600000000000001".to_owned()),
            effective_activity: EffectiveActivityContext::Idle,
            power_context: PowerContextSummary::Ac,
            user_mode: UserMode::Auto,
            zen: ZenOverride::Disabled,
            allow_new_work: true,
            observed_at_unix_ms: 1_700_000_000_000,
            ttl_secs: DEFAULT_HOST_HINT_TTL_SECS,
        };
        assert!(hint.validate().is_ok());
        write_host_activity_hint_atomic(&path, &hint).unwrap();

        let bytes = fs::read(&path).unwrap();
        assert!(bytes.len() <= MAX_HOST_HINT_BYTES);
        let decoded: HostActivityHint = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded, hint);

        // Second atomic overwrite replaces cleanly without leaving temp files behind.
        let busy_hint = HostActivityHint {
            effective_activity: EffectiveActivityContext::Gaming,
            allow_new_work: false,
            observed_at_unix_ms: 1_700_000_005_000,
            ..hint.clone()
        };
        write_host_activity_hint_atomic(&path, &busy_hint).unwrap();
        let decoded2: HostActivityHint = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(decoded2, busy_hint);

        let entries: Vec<_> = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).collect();
        assert_eq!(entries.len(), 1, "no stale temp files should remain");

        // Invalid parent_node_id (path-shaped) must be rejected before touching disk.
        let bad = HostActivityHint {
            parent_node_id: Some("../bad/path".to_owned()),
            ..busy_hint
        };
        assert_eq!(bad.validate(), Err("wsl-host-hint-parent-id-invalid"));
        assert!(write_host_activity_hint_atomic(&path, &bad).is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
