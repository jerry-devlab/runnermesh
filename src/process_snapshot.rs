//! Read-only executable-name and exact-image enumeration for local process
//! observation. Neither path ever launches a child process or invokes a shell.

use std::path::PathBuf;

/// Deliberately small failure surface for consumers that must not expose OS
/// error details through stable RunnerMesh contracts.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProcessSnapshotError {
    Unavailable,
    Failed,
}

/// One image observed in a point-in-time local process snapshot. Missing path
/// evidence never grants exact-runner authority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessImage {
    pub process_id: u32,
    pub executable_name: String,
    pub executable_path: Option<PathBuf>,
    /// Collected from the same stable process handle as `executable_path` so
    /// PID reuse cannot splice path and identity evidence.
    pub user_matches_current: Option<bool>,
    /// Process user SID string (e.g. "S-1-5-18") when accessible.
    pub user_sid: Option<String>,
    /// ToolHelp parent PID. Available without `OpenProcess`, including for
    /// inaccessible service-account children, so sibling service trees can be
    /// attributed without granting path-based authority.
    pub parent_process_id: Option<u32>,
    /// Process creation timestamp in UTC microseconds since Unix epoch, when
    /// available (from `GetProcessTimes` on accessible handles or WMI
    /// `Win32_Process.CreationDate` for inaccessible runner images). Required
    /// to validate parent-child lifetime ordering against PID reuse.
    pub creation_time_us: Option<u64>,
}

/// Returns executable names from one local process snapshot without launching
/// any child process or invoking a shell.
#[cfg(windows)]
pub(crate) fn executable_names() -> Result<Vec<String>, ProcessSnapshotError> {
    Ok(executable_images()?
        .into_iter()
        .map(|image| image.executable_name)
        .collect())
}

#[cfg(windows)]
pub(crate) fn executable_images() -> Result<Vec<ProcessImage>, ProcessSnapshotError> {
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    };

    struct SnapshotHandle(HANDLE);

    impl Drop for SnapshotHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    let raw_handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw_handle == INVALID_HANDLE_VALUE {
        return Err(ProcessSnapshotError::Unavailable);
    }
    let snapshot = SnapshotHandle(raw_handle);
    let mut entry = unsafe { std::mem::zeroed::<PROCESSENTRY32W>() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut images = Vec::new();

    if unsafe { Process32FirstW(snapshot.0, &mut entry) } == 0 {
        return if unsafe { GetLastError() } == ERROR_NO_MORE_FILES {
            Ok(images)
        } else {
            Err(ProcessSnapshotError::Failed)
        };
    }

    loop {
        let name_end = entry
            .szExeFile
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(entry.szExeFile.len());
        if name_end != 0 {
            let executable_name = String::from_utf16_lossy(&entry.szExeFile[..name_end]);
            let raw_process =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID) };
            let (executable_path, user_matches_current, user_sid, creation_time_us) =
                if raw_process.is_null() {
                    (None, None, None, None)
                } else {
                    let process = SnapshotHandle(raw_process);
                    let mut buffer = vec![0u16; 32_768];
                    let mut length = buffer.len() as u32;
                    let executable_path = if unsafe {
                        QueryFullProcessImageNameW(
                            process.0,
                            PROCESS_NAME_WIN32,
                            buffer.as_mut_ptr(),
                            &mut length,
                        )
                    } == 0
                    {
                        None
                    } else {
                        Some(PathBuf::from(String::from_utf16_lossy(
                            &buffer[..length as usize],
                        )))
                    };
                    let (user_matches_current, user_sid) = process_handle_user_info(process.0);
                    let creation_time_us = process_handle_creation_time_us(process.0);
                    (
                        executable_path,
                        user_matches_current,
                        user_sid,
                        creation_time_us,
                    )
                };
            images.push(ProcessImage {
                process_id: entry.th32ProcessID,
                executable_name,
                executable_path,
                user_matches_current,
                user_sid,
                parent_process_id: Some(entry.th32ParentProcessID),
                creation_time_us,
            });
        }

        if unsafe { Process32NextW(snapshot.0, &mut entry) } == 0 {
            return if unsafe { GetLastError() } == ERROR_NO_MORE_FILES {
                fill_inaccessible_runner_creation_times(&mut images);
                Ok(images)
            } else {
                Err(ProcessSnapshotError::Failed)
            };
        }
    }
}

#[cfg(windows)]
fn process_handle_creation_time_us(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<u64> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    let ticks_100ns = ((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64);
    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    ticks_100ns.checked_sub(EPOCH_DIFF_100NS).map(|v| v / 10)
}

#[cfg(windows)]
fn fill_inaccessible_runner_creation_times(images: &mut [ProcessImage]) {
    let needs_wmi = images.iter().any(|image| {
        image.creation_time_us.is_none()
            && (image
                .executable_name
                .eq_ignore_ascii_case("RunnerService.exe")
                || image
                    .executable_name
                    .eq_ignore_ascii_case("Runner.Listener.exe")
                || image
                    .executable_name
                    .eq_ignore_ascii_case("Runner.Worker.exe"))
    });
    if !needs_wmi {
        return;
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct WmiProcTime {
        process_id: u32,
        parent_process_id: u32,
        name: String,
        creation_date: Option<String>,
    }
    const QUERY: &str = "SELECT ProcessId,ParentProcessId,Name,CreationDate FROM Win32_Process WHERE Name='RunnerService.exe' OR Name='Runner.Listener.exe' OR Name='Runner.Worker.exe'";
    let Ok(conn) = wmi::WMIConnection::new() else {
        return;
    };
    let Ok(rows): Result<Vec<WmiProcTime>, _> = conn.raw_query(QUERY) else {
        return;
    };
    for image in images.iter_mut() {
        if image.creation_time_us.is_some() {
            continue;
        }
        let Some(parent_pid) = image.parent_process_id else {
            continue;
        };
        if let Some(row) = rows.iter().find(|row| {
            row.process_id == image.process_id
                && row.parent_process_id == parent_pid
                && row.name.eq_ignore_ascii_case(&image.executable_name)
        }) {
            image.creation_time_us = row
                .creation_date
                .as_deref()
                .and_then(parse_cim_datetime_utc_us);
        }
    }
}

/// Parses a 25-char Windows CIM datetime (`YYYYMMDDHHMMSS.mmmmmm±ZZZ`) into
/// UTC microseconds since Unix epoch. Returns `None` on malformed inputs.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn parse_cim_datetime_utc_us(cim: &str) -> Option<u64> {
    let bytes = cim.as_bytes();
    if bytes.len() != 25 || bytes[14] != b'.' {
        return None;
    }
    let year: i64 = cim.get(0..4)?.parse().ok()?;
    let month: i64 = cim.get(4..6)?.parse().ok()?;
    let day: i64 = cim.get(6..8)?.parse().ok()?;
    let hour: i64 = cim.get(8..10)?.parse().ok()?;
    let minute: i64 = cim.get(10..12)?.parse().ok()?;
    let second: i64 = cim.get(12..14)?.parse().ok()?;
    let micros: i64 = cim.get(15..21)?.parse().ok()?;
    let sign: i64 = match bytes[21] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let offset_minutes: i64 = cim.get(22..25)?.parse().ok()?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
        || !(0..=999_999).contains(&micros)
        || offset_minutes > 14 * 60
    {
        return None;
    }
    // Howard Hinnant's days-from-civil algorithm (days since 1970-01-01).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m_adj = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let local_secs = days
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    // CIM offset is local - UTC, so UTC = local - sign * offset_minutes * 60.
    let utc_secs = local_secs.checked_sub(sign * offset_minutes * 60)?;
    if utc_secs < 0 {
        return None;
    }
    u64::try_from(utc_secs)
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(u64::try_from(micros).ok()?)
}

/// Compares the user SID of one already-observed process with the current
/// Agent process. This is used only for the exact configured runner images;
/// it does not enumerate identities or disclose SID text.
#[cfg(all(windows, test))]
pub(crate) fn process_user_matches_current(process_id: u32) -> Result<bool, ProcessSnapshotError> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return Err(ProcessSnapshotError::Unavailable);
    }
    let process = OwnedHandle(process);
    process_handle_user_matches_current(process.0)
}

#[cfg(windows)]
pub(crate) fn process_handle_user_info(
    process: windows_sys::Win32::Foundation::HANDLE,
) -> (Option<bool>, Option<String>) {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree, HANDLE},
        Security::{
            Authorization::ConvertSidToStringSidW, EqualSid, GetTokenInformation, TokenUser,
            TOKEN_QUERY, TOKEN_USER,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    fn token_user_buffer(token: HANDLE) -> Result<Vec<usize>, ProcessSnapshotError> {
        let mut required = 0_u32;
        unsafe {
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut required);
        }
        if required == 0 {
            return Err(ProcessSnapshotError::Failed);
        }
        let unit = std::mem::size_of::<usize>();
        let mut buffer = vec![0_usize; (required as usize).div_ceil(unit)];
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                required,
                &mut required,
            )
        } == 0
        {
            return Err(ProcessSnapshotError::Failed);
        }
        Ok(buffer)
    }

    let mut process_token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut process_token) } == 0 {
        return (None, None);
    }
    let process_token = OwnedHandle(process_token);
    let Ok(process_user) = token_user_buffer(process_token.0) else {
        return (None, None);
    };
    let process_sid = unsafe { (*(process_user.as_ptr().cast::<TOKEN_USER>())).User.Sid };

    let mut sid_text = std::ptr::null_mut();
    let user_sid = if unsafe { ConvertSidToStringSidW(process_sid, &mut sid_text) } != 0 {
        let text = unsafe {
            let mut len = 0;
            while *sid_text.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(sid_text, len))
        };
        unsafe { LocalFree(sid_text.cast()) };
        Some(text)
    } else {
        None
    };

    let mut current_token = std::ptr::null_mut();
    let user_matches_current =
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut current_token) } != 0 {
            let current_token = OwnedHandle(current_token);
            if let Ok(current_user) = token_user_buffer(current_token.0) {
                let current_sid =
                    unsafe { (*(current_user.as_ptr().cast::<TOKEN_USER>())).User.Sid };
                Some(unsafe { EqualSid(process_sid, current_sid) } != 0)
            } else {
                None
            }
        } else {
            None
        };

    (user_matches_current, user_sid)
}

#[cfg(all(windows, test))]
fn process_handle_user_matches_current(
    process: windows_sys::Win32::Foundation::HANDLE,
) -> Result<bool, ProcessSnapshotError> {
    let (matches, _) = process_handle_user_info(process);
    matches.ok_or(ProcessSnapshotError::Unavailable)
}

/// Resolves the installed binding's opaque execution-identity reference
/// against the current Windows user without persisting or returning SID text.
#[cfg(windows)]
pub(crate) fn current_user_matches_identity_reference(
    reference: &crate::OpaqueIdentityReference,
) -> Result<bool, ProcessSnapshotError> {
    if reference.provider != crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER {
        return Ok(false);
    }
    Ok(current_user_identity_sha256()? == reference.key)
}

#[cfg(windows)]
pub(crate) fn current_user_identity_sha256() -> Result<String, ProcessSnapshotError> {
    use sha2::{Digest, Sha256};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{GetLengthSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(ProcessSnapshotError::Failed);
    }
    let token = OwnedHandle(token);
    let mut required = 0_u32;
    unsafe {
        GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &mut required);
    }
    if required == 0 {
        return Err(ProcessSnapshotError::Failed);
    }
    let unit = std::mem::size_of::<usize>();
    let mut buffer = vec![0_usize; (required as usize).div_ceil(unit)];
    if unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    } == 0
    {
        return Err(ProcessSnapshotError::Failed);
    }
    let sid = unsafe { (*(buffer.as_ptr().cast::<TOKEN_USER>())).User.Sid };
    let sid_length = unsafe { GetLengthSid(sid) } as usize;
    if sid_length == 0 {
        return Err(ProcessSnapshotError::Failed);
    }
    let sid_bytes = unsafe { std::slice::from_raw_parts(sid.cast::<u8>(), sid_length) };
    Ok(format!("{:x}", Sha256::digest(sid_bytes)))
}

/// Tri-state result of checking whether a specific executable image path is
/// currently running. Never collapses unqueryable matching-name processes into
/// `Absent`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessImagePresence {
    Present,
    Absent,
    Unknown { unresolved_count: usize },
}

/// Pure classifier over a point-in-time process snapshot. Unrelated processes
/// whose executable filename differs from `target_canonical` are ignored; any
/// matching-filename process whose full path cannot be verified yields
/// `Unknown` unless an exact canonical match is positively found.
pub fn classify_process_image_presence(
    target_canonical: &std::path::Path,
    processes: &[ProcessImage],
) -> ProcessImagePresence {
    let Some(target_name) = target_canonical.file_name().and_then(|n| n.to_str()) else {
        return ProcessImagePresence::Unknown {
            unresolved_count: 1,
        };
    };
    let mut unresolved_count = 0_usize;
    for process in processes {
        if !process.executable_name.eq_ignore_ascii_case(target_name) {
            continue;
        }
        match &process.executable_path {
            Some(path) => match std::fs::canonicalize(path) {
                Ok(canonical) if canonical == target_canonical => {
                    return ProcessImagePresence::Present;
                }
                Ok(_) => {}
                Err(_) => unresolved_count += 1,
            },
            None => unresolved_count += 1,
        }
    }
    if unresolved_count > 0 {
        ProcessImagePresence::Unknown { unresolved_count }
    } else {
        ProcessImagePresence::Absent
    }
}

/// Checks whether any currently running process matches the exact canonicalized
/// executable path on disk. Read-only; never spawns a child process; fails
/// closed (`Unknown`) if any matching-name process path could not be queried.
#[cfg(windows)]
pub fn is_exact_process_image_running(
    image: &std::path::Path,
) -> std::io::Result<ProcessImagePresence> {
    let target = std::fs::canonicalize(image)?;
    let images = executable_images()
        .map_err(|_| std::io::Error::other("local process snapshot unavailable"))?;
    Ok(classify_process_image_presence(&target, &images))
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::{
        current_user_identity_sha256, current_user_matches_identity_reference, executable_names,
        process_user_matches_current,
    };

    #[test]
    fn native_snapshot_contains_the_current_test_process() {
        let current_exe = std::env::current_exe().expect("test executable path must be available");
        let current_name = current_exe
            .file_name()
            .and_then(|name| name.to_str())
            .expect("test executable name must be valid Unicode");
        let names = executable_names().expect("native process snapshot must succeed");

        assert!(
            names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(current_name)),
            "native snapshot must include the current test process"
        );
    }

    #[test]
    fn current_process_identity_matches_without_serializing_a_sid() {
        assert!(process_user_matches_current(std::process::id()).unwrap());
        let reference = crate::OpaqueIdentityReference::new(
            crate::WINDOWS_SID_SHA256_IDENTITY_PROVIDER,
            current_user_identity_sha256().unwrap(),
        )
        .unwrap();
        assert!(current_user_matches_identity_reference(&reference).unwrap());
    }

    #[test]
    fn process_image_presence_fails_closed_on_unresolved_matching_name() {
        let current = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let name = current.file_name().unwrap().to_string_lossy().into_owned();

        let unresolved = vec![crate::ProcessImage {
            process_id: 99999,
            executable_name: name.clone(),
            executable_path: None,
            user_matches_current: None,
            user_sid: None,
            parent_process_id: None,
            creation_time_us: None,
        }];
        assert_eq!(
            super::classify_process_image_presence(&current, &unresolved),
            super::ProcessImagePresence::Unknown {
                unresolved_count: 1
            }
        );

        let unrelated = vec![crate::ProcessImage {
            process_id: 4,
            executable_name: "System".to_owned(),
            executable_path: None,
            user_matches_current: Some(false),
            user_sid: None,
            parent_process_id: None,
            creation_time_us: None,
        }];
        assert_eq!(
            super::classify_process_image_presence(&current, &unrelated),
            super::ProcessImagePresence::Absent
        );

        let present = vec![crate::ProcessImage {
            process_id: std::process::id(),
            executable_name: name,
            executable_path: Some(current.clone()),
            user_matches_current: Some(true),
            user_sid: None,
            parent_process_id: None,
            creation_time_us: None,
        }];
        assert_eq!(
            super::classify_process_image_presence(&current, &present),
            super::ProcessImagePresence::Present
        );
    }
}

#[cfg(test)]
mod source_guard_tests {
    #[test]
    fn normal_process_observation_sources_do_not_spawn_commands_or_legacy_utility() {
        let forbidden_command = ["std::process::", "Command"].concat();
        let forbidden_utility = ["task", "list"].concat();
        for source in [
            include_str!("process_snapshot.rs"),
            include_str!("probe.rs"),
            include_str!("runner_observer.rs"),
        ] {
            assert!(
                !source.contains(&forbidden_command),
                "normal process observation must not spawn a command"
            );
            assert!(
                !source.to_ascii_lowercase().contains(&forbidden_utility),
                "normal process observation must not invoke the legacy child-process utility"
            );
        }
    }
}
