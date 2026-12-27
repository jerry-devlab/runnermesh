//! Standard-user Runner directory preflight & reversible setup scaffold (v1.3).
//!
//! Strictly standard-user, offline-first, and non-destructive:
//! - NEVER requests UAC/sudo or modifies Windows Services, systemd units, or LaunchAgents.
//! - NEVER touches or deletes existing GitHub Runner registrations (refuses any target
//!   directory that already contains `.runner` or `.credentials`).
//! - NEVER accepts, stores, or prints raw GitHub PATs or registration tokens.
//! - Dry-run by default (`apply = false`).
//! - Optional local archive extraction requires an explicit 64-hex `--expected-sha256`,
//!   verifies streaming SHA-256 before opening, and refuses zip-slip traversal or symlinks.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf, Prefix},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::installation::is_reparse_or_symlink_meta;

pub const RUNNER_SETUP_SCHEMA_VERSION: u32 = 1;
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB bound for official runner archives
const MAX_ARCHIVE_ENTRIES: usize = 8_192;
const MAX_EXTRACTED_TOTAL_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB decompressed bound

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RunnerSetupMode {
    DryRun,
    Applied,
}

impl RunnerSetupMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DryRun => "DRY_RUN",
            Self::Applied => "APPLIED",
        }
    }
}

/// Request parameters for standard-user runner directory preflight or scaffolding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RunnerSetupRequest {
    pub target_dir: PathBuf,
    pub runner_archive: Option<PathBuf>,
    pub expected_sha256: Option<String>,
    pub apply: bool,
}

/// Structured, privacy-conscious report returned by `prepare_or_apply_user_session_setup`.
/// Contains zero secrets or tokens.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerSetupReport {
    pub schema_version: u32,
    pub mode: RunnerSetupMode,
    pub host_os: String,
    pub target_dir_valid: bool,
    pub existing_registration_detected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_verified: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_sha256: Option<String>,
    pub planned_actions: Vec<String>,
    pub created_items: Vec<String>,
    pub warnings: Vec<String>,
    pub next_steps: Vec<String>,
}

/// Performs strict preflight validation and, only when `request.apply == true`,
/// creates a dedicated standard-user runner directory scaffold (`_work/`, reversible
/// instructions, non-elevated launcher script, and optional SHA-256-verified archive
/// extraction).
pub fn prepare_or_apply_user_session_setup(
    request: &RunnerSetupRequest,
) -> Result<RunnerSetupReport, String> {
    validate_target_dir_safety(&request.target_dir)?;

    let existing_runner = request.target_dir.join(".runner");
    let existing_creds = request.target_dir.join(".credentials");
    if path_exists_no_follow(&existing_runner)? || path_exists_no_follow(&existing_creds)? {
        return Err(
            "refusing to scaffold over an existing GitHub Runner registration (.runner/.credentials present); pick a fresh dedicated folder"
                .to_owned(),
        );
    }

    let work_dir = request.target_dir.join("_work");
    if let Ok(meta) = fs::symlink_metadata(&work_dir) {
        if is_reparse_or_symlink_meta(&work_dir, &meta) {
            return Err("refusing to reuse symlink or junction `_work` directory".to_owned());
        }
        if !meta.file_type().is_dir() {
            return Err("refusing target where _work is not a directory".to_owned());
        }
    }

    // Optional archive validation (strictly requires expected SHA-256).
    // Returns the already-opened, rewound verified `File` handle so extraction never
    // reopens the archive by path (eliminating verify-to-extract TOCTOU).
    let (archive_verified, archive_sha256, verified_archive_file, archive_is_zip) = match (
        &request.runner_archive,
        &request.expected_sha256,
    ) {
        (None, None) => (None, None, None, false),
        (None, Some(_)) => {
            return Err("--expected-sha256 requires --runner-archive".to_owned());
        }
        (Some(_), None) => {
            return Err(
                "--runner-archive requires --expected-sha256 (64-char hex) for fail-closed verification"
                    .to_owned(),
            );
        }
        (Some(archive_path), Some(expected_hex)) => {
            let expected_norm = expected_hex.trim().to_ascii_lowercase();
            if !crate::is_valid_sha256_hex(&expected_norm) {
                return Err(
                    "--expected-sha256 must be a valid 64-character hexadecimal SHA-256 digest"
                        .to_owned(),
                );
            }
            let is_zip = archive_path
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("zip"))
                .unwrap_or(false);
            let (actual_hex, file) = verify_regular_archive_sha256(archive_path, &expected_norm)?;
            (Some(true), Some(actual_hex), Some(file), is_zip)
        }
    };

    let host_os = std::env::consts::OS.to_owned();
    let is_windows = cfg!(windows);
    let launcher_name = if is_windows {
        "start-user-session-runner.cmd"
    } else {
        "start-user-session-runner.sh"
    };
    let instructions_name = "SETUP-INSTRUCTIONS.txt";

    let mut planned_actions = vec![
        "ensure dedicated non-symlink target directory exists".to_owned(),
        "ensure isolated `_work` directory exists (never shared across runners)".to_owned(),
        format!("write reversible `{instructions_name}` guide (zero secrets)"),
        format!("write non-elevated `{launcher_name}` user-session launcher wrapper"),
    ];
    if request.runner_archive.is_some() {
        planned_actions.push(
            "extract SHA-256-verified runner .zip archive into target directory (zip-slip/symlink protected)"
                .to_owned(),
        );
    }

    let mut warnings = Vec::new();
    if request.target_dir.exists() {
        let count = fs::read_dir(&request.target_dir)
            .map_err(|e| format!("failed to inspect target directory: {e}"))?
            .count();
        if count > 0 {
            warnings.push(
                "target directory already contains files; RunnerMesh will never overwrite existing files"
                    .to_owned(),
            );
        }
    }

    let mut created_items = Vec::new();
    let mode = if request.apply {
        create_dir_all_no_symlinks(&request.target_dir)?;
        created_items.push("target_dir".to_owned());

        create_dir_no_symlink(&work_dir)?;
        restrict_dir_permissions_if_unix(&work_dir)?;
        created_items.push("_work".to_owned());

        if let Some(verified_file) = verified_archive_file {
            let extracted =
                extract_verified_zip_safely(verified_file, archive_is_zip, &request.target_dir)?;
            created_items.push(format!("archive_extracted:{extracted}_entries"));
        }

        let instructions_path = request.target_dir.join(instructions_name);
        let instructions_body = render_setup_instructions_text(&host_os);
        if write_new_file_no_overwrite(&instructions_path, instructions_body.as_bytes(), false)? {
            created_items.push(instructions_name.to_owned());
        } else {
            warnings.push(format!(
                "preserved existing `{instructions_name}` without overwriting"
            ));
        }

        let launcher_path = request.target_dir.join(launcher_name);
        let launcher_body = render_launcher_script(is_windows);
        if write_new_file_no_overwrite(&launcher_path, launcher_body.as_bytes(), !is_windows)? {
            created_items.push(launcher_name.to_owned());
        } else {
            warnings.push(format!(
                "preserved existing `{launcher_name}` without overwriting"
            ));
        }

        RunnerSetupMode::Applied
    } else {
        RunnerSetupMode::DryRun
    };

    let next_steps = build_next_steps(&host_os, request.runner_archive.is_some());

    Ok(RunnerSetupReport {
        schema_version: RUNNER_SETUP_SCHEMA_VERSION,
        mode,
        host_os,
        target_dir_valid: true,
        existing_registration_detected: false,
        archive_verified,
        archive_sha256,
        planned_actions,
        created_items,
        warnings,
        next_steps,
    })
}

fn validate_target_dir_safety(target: &Path) -> Result<(), String> {
    let raw = target.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("target directory path must not be empty".to_owned());
    }
    if crate::looks_like_secret_token(trimmed) || runnermesh_protocol::looks_like_secret(trimmed) {
        return Err("target directory path looks like a secret token".to_owned());
    }
    if target
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err("target directory path must not contain `.` or `..` components".to_owned());
    }
    if !target.is_absolute() {
        return Err("target directory path must be an absolute path".to_owned());
    }

    // On Windows, refuse verbatim (`\\?\`), device (`\\.\`), and UNC (`\\server\share`) prefixes.
    for comp in target.components() {
        if let Component::Prefix(prefix) = comp {
            if !matches!(prefix.kind(), Prefix::Disk(_)) {
                return Err(
                    "refusing non-disk path prefix (verbatim/device/UNC paths are forbidden)"
                        .to_owned(),
                );
            }
        }
    }

    // Refuse filesystem roots (e.g. `C:\`, `/`).
    if target.parent().is_none() {
        return Err("refusing filesystem root as runner target directory".to_owned());
    }

    // Reconstruct normalized lowercase path from parsed components (eliminates repeated separators).
    let norm_trimmed = normalize_components_lower(target);
    let mut forbidden_prefixes: Vec<String> = vec![
        "c:/windows".to_owned(),
        "c:/program files".to_owned(),
        "c:/program files (x86)".to_owned(),
        "c:/programdata".to_owned(),
        "/etc".to_owned(),
        "/private/etc".to_owned(),
        "/usr".to_owned(),
        "/bin".to_owned(),
        "/sbin".to_owned(),
        "/lib".to_owned(),
        "/system".to_owned(),
        "/library".to_owned(),
        "/proc".to_owned(),
        "/sys".to_owned(),
        "/dev".to_owned(),
    ];
    if let Ok(sys_root) = std::env::var("SystemRoot") {
        let sr = normalize_components_lower(Path::new(&sys_root));
        if !sr.is_empty() && !forbidden_prefixes.contains(&sr) {
            forbidden_prefixes.push(sr);
        }
    }
    for prefix in &forbidden_prefixes {
        if norm_trimmed == *prefix || norm_trimmed.starts_with(&format!("{prefix}/")) {
            return Err(format!(
                "refusing protected OS system directory as runner target: {prefix}"
            ));
        }
    }

    // Refuse any symlink or NTFS junction along existing ancestors or target itself.
    ensure_no_symlink_ancestors(target)?;
    if let Ok(meta) = fs::symlink_metadata(target) {
        if is_reparse_or_symlink_meta(target, &meta) {
            return Err("refusing symlink or junction target directory".to_owned());
        }
        if !meta.file_type().is_dir() {
            return Err("target path already exists and is not a directory".to_owned());
        }
    }

    Ok(())
}

fn normalize_components_lower(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut has_root_only = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => {
                parts.push(p.as_os_str().to_string_lossy().to_ascii_lowercase());
            }
            Component::RootDir => {
                if parts.is_empty() {
                    has_root_only = true;
                }
            }
            Component::Normal(seg) => {
                parts.push(seg.to_string_lossy().to_ascii_lowercase());
            }
            Component::CurDir | Component::ParentDir => {}
        }
    }
    if has_root_only {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

fn ensure_no_symlink_ancestors(path: &Path) -> Result<(), String> {
    let mut cur = PathBuf::new();
    for comp in path.components() {
        cur.push(comp);
        if matches!(comp, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_reparse_or_symlink_meta(&cur, &meta) {
                    return Err(
                        "refusing path containing a symlink or junction component".to_owned()
                    );
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => break,
            Err(err) => return Err(format!("failed to inspect ancestor path: {err}")),
        }
    }
    Ok(())
}

fn path_exists_no_follow(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(format!("failed to inspect path {}: {err}", path.display())),
    }
}

fn create_dir_all_no_symlinks(path: &Path) -> Result<(), String> {
    ensure_no_symlink_ancestors(path)?;
    fs::create_dir_all(path).map_err(|e| format!("failed to create target directory: {e}"))?;
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("failed to verify created target directory: {e}"))?;
    if is_reparse_or_symlink_meta(path, &meta) || !meta.file_type().is_dir() {
        return Err("target directory became a symlink, junction, or non-directory".to_owned());
    }
    Ok(())
}

fn create_dir_no_symlink(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_reparse_or_symlink_meta(path, &meta) || !meta.file_type().is_dir() {
                return Err("refusing symlink, junction, or non-directory at `_work`".to_owned());
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(path).map_err(|e| format!("failed to create `_work` directory: {e}"))
        }
        Err(err) => Err(format!("failed to inspect `_work` directory: {err}")),
    }
}

fn restrict_dir_permissions_if_unix(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("failed to restrict directory permissions: {e}"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn write_new_file_no_overwrite(
    path: &Path,
    bytes: &[u8],
    executable_on_unix: bool,
) -> Result<bool, String> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if is_reparse_or_symlink_meta(path, &meta) {
            return Err(format!(
                "refusing symlink or reparse point at destination file `{}`",
                path.file_name().and_then(|s| s.to_str()).unwrap_or("file")
            ));
        }
        return Ok(false);
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("failed to create scaffold file: {e}"))?;
    file.write_all(bytes)
        .map_err(|e| format!("failed to write scaffold file: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("failed to flush scaffold file: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if executable_on_unix { 0o700 } else { 0o600 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("failed to set permissions on scaffold file: {e}"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = executable_on_unix;
    }
    Ok(true)
}

fn verify_regular_archive_sha256(
    archive_path: &Path,
    expected_hex: &str,
) -> Result<(String, File), String> {
    ensure_no_symlink_ancestors(archive_path)?;
    let meta = fs::symlink_metadata(archive_path)
        .map_err(|e| format!("runner archive cannot be inspected: {e}"))?;
    if is_reparse_or_symlink_meta(archive_path, &meta) || !meta.file_type().is_file() {
        return Err("refusing symlink, reparse point, or non-regular runner archive".to_owned());
    }
    if meta.len() > MAX_ARCHIVE_BYTES {
        return Err("runner archive exceeds 512 MiB safety bound".to_owned());
    }
    let mut file = File::open(archive_path)
        .map_err(|e| format!("failed to open runner archive for SHA-256 verification: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total_read = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("failed to read runner archive: {e}"))?;
        if n == 0 {
            break;
        }
        total_read = total_read.saturating_add(n as u64);
        if total_read > MAX_ARCHIVE_BYTES {
            return Err("runner archive grew past 512 MiB safety bound".to_owned());
        }
        hasher.update(&buf[..n]);
    }
    let actual_hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if !bool::from(subtle::ConstantTimeEq::ct_eq(
        actual_hex.as_bytes(),
        expected_hex.as_bytes(),
    )) {
        return Err(format!(
            "runner archive SHA-256 mismatch: expected {expected_hex}, got {actual_hex}"
        ));
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|e| format!("failed to rewind verified archive handle: {e}"))?;
    Ok((actual_hex, file))
}

fn extract_verified_zip_safely(
    verified_file: File,
    is_zip_extension: bool,
    target_dir: &Path,
) -> Result<usize, String> {
    if !is_zip_extension {
        return Err(
            "automated extraction supports `.zip` archives only; for `.tar.gz` verify SHA-256 and extract with `tar -xzf`"
                .to_owned(),
        );
    }

    let mut archive = zip::ZipArchive::new(verified_file)
        .map_err(|e| format!("failed to parse verified zip archive: {e}"))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err("zip archive exceeds maximum entry count safety bound".to_owned());
    }

    let mut total_written = 0u64;
    let mut extracted_count = 0usize;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| format!("failed to read zip entry {idx}: {e}"))?;

        // Refuse symlinks stored inside zip archives (Unix mode S_IFLNK = 0o120000).
        if let Some(mode) = entry.unix_mode() {
            if (mode & 0o170000) == 0o120000 {
                return Err("refusing symlink entry inside zip archive".to_owned());
            }
        }

        let rel_path = entry
            .enclosed_name()
            .ok_or_else(|| "refusing unsafe zip-slip entry path in archive".to_owned())?
            .to_path_buf();
        if rel_path.as_os_str().is_empty() {
            continue;
        }
        if rel_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        }) {
            return Err("refusing non-relative entry path in zip archive".to_owned());
        }

        // Never overwrite an existing `.runner` or `.credentials` file.
        if let Some(first) = rel_path.components().next() {
            let first_s = first.as_os_str().to_string_lossy();
            if first_s.eq_ignore_ascii_case(".runner")
                || first_s.eq_ignore_ascii_case(".credentials")
            {
                return Err(
                    "refusing zip archive containing `.runner` or `.credentials` state".to_owned(),
                );
            }
        }

        let dest = target_dir.join(&rel_path);
        ensure_no_symlink_ancestors(&dest)?;

        if entry.is_dir() {
            create_dir_all_no_symlinks(&dest)?;
        } else {
            if let Some(parent) = dest.parent() {
                create_dir_all_no_symlinks(parent)?;
            }
            if let Ok(meta) = fs::symlink_metadata(&dest) {
                if is_reparse_or_symlink_meta(&dest, &meta) {
                    return Err(
                        "refusing to overwrite symlink or reparse point during archive extraction"
                            .to_owned(),
                    );
                }
                continue;
            }
            let mut out = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)
                .map_err(|e| format!("failed to create extracted file: {e}"))?;
            let mut buf = [0u8; 32 * 1024];
            loop {
                let n = entry
                    .read(&mut buf)
                    .map_err(|e| format!("failed to read zip entry bytes: {e}"))?;
                if n == 0 {
                    break;
                }
                total_written = total_written.saturating_add(n as u64);
                if total_written > MAX_EXTRACTED_TOTAL_BYTES {
                    return Err("decompressed archive exceeds 1 GiB safety bound".to_owned());
                }
                out.write_all(&buf[..n])
                    .map_err(|e| format!("failed to write extracted file bytes: {e}"))?;
            }
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                // Keep owner permissions only (strip group/other/setuid/setgid/sticky bits).
                let safe_mode = (mode & 0o700) | 0o600;
                let _ = out.set_permissions(fs::Permissions::from_mode(safe_mode));
            }
            extracted_count += 1;
        }
    }

    Ok(extracted_count)
}

fn render_setup_instructions_text(host_os: &str) -> String {
    if host_os.eq_ignore_ascii_case("windows") {
        r#"RunnerMesh Standard-User Runner Setup Guide (Zero UAC, Reversible)
==================================================================

1. Extract official GitHub actions/runner Windows x64 zip into this folder
   (if you did not already pass --runner-archive to `runnermesh runners setup`).

2. Register in a NON-ELEVATED PowerShell window (DO NOT pass --runasservice):
   .\config.cmd --url https://github.com/<OWNER>/<REPO> --token <REG_TOKEN> --labels self-hosted,Windows,X64,runnermesh-admit --work _work

3. Start the runner in your normal user session:
   .\start-user-session-runner.cmd

4. Discover, enroll, and bind managed admission in RunnerMesh:
   runnermesh runners discover
   runnermesh runners enroll <DISCOVERY_KEY>
   cmdkey /generic:runnermesh-github-admission /user:github-pat /pass
   runnermesh runners configure-admission <RUNNER_KEY> --managed-admission on --credential-key runnermesh-github-admission

Reversible Cleanup:
   .\config.cmd remove --token <REMOVE_TOKEN>
   runnermesh runners forget <RUNNER_KEY>
   (Then delete this folder when no longer needed.)
"#
        .to_owned()
    } else {
        r#"RunnerMesh Standard-User Runner Setup Guide (Zero Root, Reversible)
===================================================================

1. Extract official GitHub actions/runner tarball for your OS/arch into this folder.

2. Register under the same non-root user account that runs `runnermesh-agent`:
   ./config.sh --url https://github.com/<OWNER>/<REPO> --token <REG_TOKEN> --labels self-hosted,runnermesh-admit --work _work

3. Start the runner in your user session:
   ./start-user-session-runner.sh

4. Point `runnermesh-agent --runner-home <THIS_DIR>` at this directory.

Reversible Cleanup:
   ./config.sh remove --token <REMOVE_TOKEN>
   (Then remove this directory when no longer needed.)
"#
        .to_owned()
    }
}

fn render_launcher_script(is_windows: bool) -> String {
    if is_windows {
        "@echo off\r\nsetlocal\r\ncd /d \"%~dp0\"\r\nif not exist \".runner\" (\r\n  echo [RunnerMesh] .runner not found. Run config.cmd first - see SETUP-INSTRUCTIONS.txt.\r\n  exit /b 1\r\n)\r\nif not exist \"run.cmd\" (\r\n  echo [RunnerMesh] Official GitHub actions/runner run.cmd not found in this folder.\r\n  exit /b 1\r\n)\r\ncall run.cmd\r\n"
            .to_owned()
    } else {
        "#!/usr/bin/env sh\nset -eu\ncd \"$(dirname \"$0\")\"\nif [ ! -f .runner ]; then\n  echo \"[RunnerMesh] .runner not found. Run ./config.sh first - see SETUP-INSTRUCTIONS.txt.\" >&2\n  exit 1\nfi\nif [ ! -x ./run.sh ]; then\n  echo \"[RunnerMesh] Official GitHub actions/runner ./run.sh not found in this folder.\" >&2\n  exit 1\nfi\nexec ./run.sh\n"
            .to_owned()
    }
}

fn build_next_steps(host_os: &str, archive_extracted: bool) -> Vec<String> {
    let mut steps = Vec::new();
    if !archive_extracted {
        steps.push(
            "Download & verify the official GitHub actions/runner release archive and extract it into the target directory."
                .to_owned(),
        );
    }
    if host_os.eq_ignore_ascii_case("windows") {
        steps.push(
            r"Run `.\config.cmd --url https://github.com/<OWNER>/<REPO> --token <REG_TOKEN> --labels self-hosted,Windows,X64,runnermesh-admit --work _work` in a normal (non-elevated) terminal."
                .to_owned(),
        );
        steps.push(r"Launch with `.\start-user-session-runner.cmd`, then run `runnermesh runners discover` and enroll.".to_owned());
    } else {
        steps.push(
            "Run `./config.sh --url https://github.com/<OWNER>/<REPO> --token <REG_TOKEN> --labels self-hosted,runnermesh-admit --work _work` under the same non-root user."
                .to_owned(),
        );
        steps.push(
            "Launch with `./start-user-session-runner.sh` and point `runnermesh-agent --runner-home <DIR>` at this folder."
                .to_owned(),
        );
    }
    steps
}

pub fn render_runner_setup_text(report: &RunnerSetupReport) -> String {
    let mut lines = vec![format!(
        "runners setup mode={} host_os={} target_valid={} existing_registration={}",
        report.mode.as_str(),
        report.host_os,
        report.target_dir_valid,
        report.existing_registration_detected
    )];
    if let (Some(verified), Some(ref sha)) = (report.archive_verified, &report.archive_sha256) {
        lines.push(format!("archive_verified={verified} sha256={sha}"));
    }
    if !report.created_items.is_empty() {
        lines.push(format!("created={}", report.created_items.join(",")));
    } else {
        lines.push("created=none (dry-run; re-run with --apply to materialize)".to_owned());
    }
    for action in &report.planned_actions {
        lines.push(format!("  plan: {action}"));
    }
    for warn in &report.warnings {
        lines.push(format!("  warn: {warn}"));
    }
    for step in &report.next_steps {
        lines.push(format!("  next: {step}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "rm-runner-setup-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn dry_run_does_not_mutate_and_apply_creates_isolated_scaffold() {
        let dir = temp_dir("apply");
        let dry = prepare_or_apply_user_session_setup(&RunnerSetupRequest {
            target_dir: dir.clone(),
            runner_archive: None,
            expected_sha256: None,
            apply: false,
        })
        .expect("dry run must succeed");
        assert_eq!(dry.mode, RunnerSetupMode::DryRun);
        assert!(!dir.exists());

        let applied = prepare_or_apply_user_session_setup(&RunnerSetupRequest {
            target_dir: dir.clone(),
            runner_archive: None,
            expected_sha256: None,
            apply: true,
        })
        .expect("apply must succeed");
        assert_eq!(applied.mode, RunnerSetupMode::Applied);
        assert!(dir.join("_work").is_dir());
        assert!(dir.join("SETUP-INSTRUCTIONS.txt").is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_existing_registration_system_paths_and_traversal() {
        let dir = temp_dir("existing");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".runner"), b"{}").unwrap();

        let err = prepare_or_apply_user_session_setup(&RunnerSetupRequest {
            target_dir: dir.clone(),
            runner_archive: None,
            expected_sha256: None,
            apply: true,
        })
        .expect_err("must refuse existing .runner");
        assert!(err.contains(".runner"));

        assert!(prepare_or_apply_user_session_setup(&RunnerSetupRequest {
            target_dir: PathBuf::from("relative/path"),
            runner_archive: None,
            expected_sha256: None,
            apply: false,
        })
        .is_err());

        #[cfg(windows)]
        let bad_paths = [
            PathBuf::from(r"C:\Windows\Temp\runnermesh-bad"),
            PathBuf::from(r"\\?\C:\Windows\Temp\runnermesh-bad"),
            PathBuf::from(r"\\.\C:\Windows\Temp\runnermesh-bad"),
            PathBuf::from(r"\\server\share\runnermesh-bad"),
            PathBuf::from(r"C:\.\Windows\Temp\runnermesh-bad"),
            PathBuf::from(r"C:\\Windows\Temp\runnermesh-bad"),
        ];
        #[cfg(not(windows))]
        let bad_paths = [
            PathBuf::from("/etc/runnermesh-bad"),
            PathBuf::from("/private/etc/runnermesh-bad"),
            PathBuf::from("/./etc/runnermesh-bad"),
            PathBuf::from("//etc/runnermesh-bad"),
        ];
        for bad in bad_paths {
            assert!(
                prepare_or_apply_user_session_setup(&RunnerSetupRequest {
                    target_dir: bad.clone(),
                    runner_archive: None,
                    expected_sha256: None,
                    apply: false,
                })
                .is_err(),
                "must refuse protected/bypass path: {}",
                bad.display()
            );
        }

        #[cfg(windows)]
        {
            // Verify NTFS directory junction (`mklink /J`) is refused fail-closed!
            let j_root = temp_dir("junction");
            let j_real = j_root.join("real");
            let j_link = j_root.join("junc");
            fs::create_dir_all(&j_real).unwrap();
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&j_link)
                .arg(&j_real)
                .status()
                .expect("spawn mklink /J");
            if status.success() {
                assert!(
                    prepare_or_apply_user_session_setup(&RunnerSetupRequest {
                        target_dir: j_link.clone(),
                        runner_archive: None,
                        expected_sha256: None,
                        apply: false,
                    })
                    .is_err(),
                    "must refuse Windows NTFS junction target_dir"
                );
                assert!(
                    prepare_or_apply_user_session_setup(&RunnerSetupRequest {
                        target_dir: j_link.join("nested"),
                        runner_archive: None,
                        expected_sha256: None,
                        apply: false,
                    })
                    .is_err(),
                    "must refuse Windows NTFS junction ancestor"
                );
                let _ = std::process::Command::new("cmd")
                    .args(["/C", "rmdir"])
                    .arg(&j_link)
                    .status();
            }
            let _ = fs::remove_dir_all(&j_root);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verifies_zip_sha256_extracts_safely_and_rejects_mismatch_and_zip_slip() {
        let root = temp_dir("zip");
        fs::create_dir_all(&root).unwrap();
        let good_zip = root.join("runner-good.zip");
        {
            let f = File::create(&good_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            zw.start_file(
                "bin/Runner.Listener.txt",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zw.write_all(b"synthetic-runner-payload").unwrap();
            zw.finish().unwrap();
        }
        let good_bytes = fs::read(&good_zip).unwrap();
        let good_sha: String = Sha256::digest(&good_bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        // Missing expected sha256 fails closed.
        let target = root.join("dest");
        assert!(prepare_or_apply_user_session_setup(&RunnerSetupRequest {
            target_dir: target.clone(),
            runner_archive: Some(good_zip.clone()),
            expected_sha256: None,
            apply: true,
        })
        .is_err());

        // Mismatched sha256 fails closed.
        assert!(prepare_or_apply_user_session_setup(&RunnerSetupRequest {
            target_dir: target.clone(),
            runner_archive: Some(good_zip.clone()),
            expected_sha256: Some("0".repeat(64)),
            apply: true,
        })
        .is_err());

        // Matching sha256 extracts cleanly.
        let report = prepare_or_apply_user_session_setup(&RunnerSetupRequest {
            target_dir: target.clone(),
            runner_archive: Some(good_zip.clone()),
            expected_sha256: Some(good_sha),
            apply: true,
        })
        .expect("verified zip must extract");
        assert_eq!(report.archive_verified, Some(true));
        assert!(target.join("bin").join("Runner.Listener.txt").is_file());

        // Zip-slip archive fails closed even when SHA-256 matches.
        let slip_zip = root.join("slip.zip");
        {
            let f = File::create(&slip_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            zw.start_file("../escape.txt", zip::write::SimpleFileOptions::default())
                .unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }
        let slip_sha: String = Sha256::digest(fs::read(&slip_zip).unwrap())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let slip_target = root.join("slip-dest");
        assert!(prepare_or_apply_user_session_setup(&RunnerSetupRequest {
            target_dir: slip_target,
            runner_archive: Some(slip_zip),
            expected_sha256: Some(slip_sha),
            apply: true,
        })
        .is_err());

        let _ = fs::remove_dir_all(&root);
    }
}
