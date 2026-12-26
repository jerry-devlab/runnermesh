use std::{
    fmt,
    io::{self, BufRead, BufReader, Read, Write},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{AgentCommand, AgentResponse, ReasonCode};

/// Current wire protocol version for local Agent IPC (carries separated
/// `RunnerObservationEvidence` facets and authorizes full read/write commands).
pub const IPC_PROTOCOL_VERSION: u32 = 2;
/// Legacy v0.1 / v0.2.0-rc.2 wire protocol version accepted strictly for
/// read-only queries with `RunnerRecordView.observation` omitted on the wire.
pub const IPC_LEGACY_READ_ONLY_PROTOCOL_VERSION: u32 = 1;
/// Transport pipe and single-instance mutex namespace version. Remains fixed at
/// `1` so older and newer Agent versions still enforce a single controlling
/// Agent per user profile.
const IPC_TRANSPORT_ENDPOINT_VERSION: u32 = 1;
#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// A user-local request sent by a CLI or Tray frontend.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct IpcRequest {
    pub protocol_version: u32,
    pub request_id: u64,
    pub command: AgentCommand,
}

impl IpcRequest {
    pub fn new(command: AgentCommand) -> Self {
        Self {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: 1,
            command,
        }
    }
}

/// A correlated typed response from the sole Agent authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct IpcResponse {
    pub protocol_version: u32,
    pub request_id: u64,
    pub body: IpcResponseBody,
}

/// Success/failure envelope for the IPC wire contract.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "payload", rename_all = "kebab-case")]
pub enum IpcResponseBody {
    Success(Box<AgentResponse>),
    Failure(IpcError),
}

/// Stable, non-localized IPC failure codes.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IpcErrorCode {
    ProtocolVersionMismatch,
    UnauthorizedClient,
    InvalidFrame,
    AgentUnavailable,
    Timeout,
}

/// Machine-readable details for an IPC failure.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct IpcError {
    pub code: IpcErrorCode,
    pub reason_code: ReasonCode,
    pub supported_protocol_version: Option<u32>,
}

/// Transport-level failure before a typed response can be received.
#[derive(Debug)]
pub enum IpcTransportError {
    Io(io::Error),
    Json(serde_json::Error),
    EmptyFrame,
    FrameTooLarge,
    IncompleteFrame,
    ResponseVersionMismatch { received: u32, expected: u32 },
    UnsupportedPlatform,
    InstanceAlreadyRunning,
    UnauthorizedClient,
    Timeout,
}

impl fmt::Display for IpcTransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "IPC I/O failed: {error}"),
            Self::Json(error) => write!(formatter, "IPC JSON failed: {error}"),
            Self::EmptyFrame => formatter.write_str("IPC frame was empty"),
            Self::FrameTooLarge => formatter.write_str("IPC frame exceeded the size limit"),
            Self::IncompleteFrame => formatter.write_str("IPC frame ended before a delimiter"),
            Self::ResponseVersionMismatch { received, expected } => write!(
                formatter,
                "IPC response protocol version {received} does not match {expected}"
            ),
            Self::UnsupportedPlatform => {
                formatter.write_str("local IPC is unsupported on this platform")
            }
            Self::InstanceAlreadyRunning => {
                formatter.write_str("a controlling Agent is already running")
            }
            Self::UnauthorizedClient => {
                formatter.write_str("IPC client identity is not authorized")
            }
            Self::Timeout => formatter.write_str("IPC operation timed out"),
        }
    }
}

impl std::error::Error for IpcTransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::EmptyFrame
            | Self::FrameTooLarge
            | Self::IncompleteFrame
            | Self::ResponseVersionMismatch { .. }
            | Self::UnsupportedPlatform
            | Self::InstanceAlreadyRunning
            | Self::UnauthorizedClient
            | Self::Timeout => None,
        }
    }
}

impl From<io::Error> for IpcTransportError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for IpcTransportError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

/// A local IPC endpoint scoped to an operating-system user identity
/// (Windows Named Pipe or Unix Domain Socket).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IpcEndpoint {
    scope: String,
    #[cfg(unix)]
    unix_socket_path: Option<std::path::PathBuf>,
}

impl IpcEndpoint {
    /// Resolves an endpoint from the current OS user identity.
    pub fn for_current_user() -> Result<Self, IpcTransportError> {
        #[cfg(windows)]
        {
            Ok(Self {
                scope: current_user_sid()?,
            })
        }

        #[cfg(unix)]
        {
            let euid = unsafe { libc::geteuid() };
            let path = default_unix_socket_path()?;
            Ok(Self {
                scope: format!("uid-{euid}"),
                unix_socket_path: Some(path),
            })
        }

        #[cfg(not(any(windows, unix)))]
        Err(IpcTransportError::UnsupportedPlatform)
    }

    /// Constructs an endpoint targeting an explicit Unix Domain Socket path (e.g. `--socket` or systemd).
    #[cfg(unix)]
    pub fn for_unix_socket_path(path: std::path::PathBuf) -> Self {
        let euid = unsafe { libc::geteuid() };
        Self {
            scope: format!("uid-{euid}"),
            unix_socket_path: Some(path),
        }
    }

    /// Returns the resolved Unix Domain Socket path on Unix targets.
    #[cfg(unix)]
    pub fn unix_socket_path(&self) -> std::path::PathBuf {
        if let Some(ref explicit) = self.unix_socket_path {
            return explicit.clone();
        }
        let euid = unsafe { libc::geteuid() };
        let sanitized: String = self
            .scope
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .take(if cfg!(target_os = "macos") { 24 } else { 48 })
            .collect();
        let base_tmp = if cfg!(target_os = "macos") {
            std::path::PathBuf::from("/private/tmp")
        } else {
            std::env::temp_dir()
        };
        base_tmp
            .join(format!("rm-ipc-{euid}-{sanitized}"))
            .join("agent.sock")
    }

    /// The local Named Pipe path. The scope is intentionally an opaque SID,
    /// not a username or visible presentation string.
    pub fn pipe_name(&self) -> String {
        format!(
            r"\\.\pipe\runnermesh-v{}-{}",
            IPC_TRANSPORT_ENDPOINT_VERSION, self.scope
        )
    }

    /// Named mutex held exclusively by the Desktop process while it actively
    /// owns the current user's system tray icon.
    pub fn desktop_tray_owner_mutex_name(&self) -> String {
        format!(
            r"Local\runnermesh-desktop-tray-v{}-{}",
            IPC_TRANSPORT_ENDPOINT_VERSION, self.scope
        )
    }

    /// Named manual-reset event held open by Desktop while it actively owns the
    /// system tray icon. Probed non-invasively by Agent without touching the mutex.
    pub fn desktop_tray_active_event_name(&self) -> String {
        format!(
            r"Local\runnermesh-desktop-tray-active-v{}-{}",
            IPC_TRANSPORT_ENDPOINT_VERSION, self.scope
        )
    }

    /// Named manual-reset event held non-signaled by Agent while its native tray
    /// icon exists, and signaled right after `NativeTrayBackend` drops so Desktop
    /// creates its tray icon with zero double-tray overlap.
    pub fn agent_native_tray_event_name(&self) -> String {
        format!(
            r"Local\runnermesh-agent-tray-active-v{}-{}",
            IPC_TRANSPORT_ENDPOINT_VERSION, self.scope
        )
    }

    pub fn for_test_scope(scope: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            #[cfg(unix)]
            unix_socket_path: None,
        }
    }
}

/// Client for one request/response exchange with the local Agent.
#[derive(Clone, Debug)]
pub struct IpcClient {
    #[cfg_attr(not(any(windows, unix)), allow(dead_code))]
    endpoint: IpcEndpoint,
    #[cfg_attr(not(any(windows, unix)), allow(dead_code))]
    timeout: Duration,
}

impl IpcClient {
    pub fn new(endpoint: IpcEndpoint, timeout: Duration) -> Self {
        Self { endpoint, timeout }
    }

    pub fn call(&self, request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
        #[cfg(windows)]
        {
            let mut pipe = connect_pipe(&self.endpoint, self.timeout)?;
            write_frame(&mut pipe, &request)?;
            let response: IpcResponse = {
                let mut reader = BufReader::new(&mut pipe);
                read_frame(&mut reader)?
            };
            if response.protocol_version != request.protocol_version
                && !matches!(
                    response.body,
                    IpcResponseBody::Failure(ref error)
                        if error.code == IpcErrorCode::ProtocolVersionMismatch
                )
            {
                return Err(IpcTransportError::ResponseVersionMismatch {
                    received: response.protocol_version,
                    expected: request.protocol_version,
                });
            }
            Ok(response)
        }

        #[cfg(unix)]
        {
            let mut stream = connect_unix_socket(&self.endpoint, self.timeout)?;
            write_frame(&mut stream, &request)?;
            let response: IpcResponse = {
                let mut reader = BufReader::new(&mut stream);
                read_frame(&mut reader)?
            };
            if response.protocol_version != request.protocol_version
                && !matches!(
                    response.body,
                    IpcResponseBody::Failure(ref error)
                        if error.code == IpcErrorCode::ProtocolVersionMismatch
                )
            {
                return Err(IpcTransportError::ResponseVersionMismatch {
                    received: response.protocol_version,
                    expected: request.protocol_version,
                });
            }
            Ok(response)
        }

        #[cfg(not(any(windows, unix)))]
        {
            let _ = request;
            Err(IpcTransportError::UnsupportedPlatform)
        }
    }
    /// Connects to the local Agent pipe and authenticates the server peer on
    /// THAT SAME connection (`GetNamedPipeServerProcessId` + `OpenProcess` +
    /// `process_matches_current_user` + `GetProcessTimes` + exact canonical
    /// image match against `expected_image`).
    ///
    /// Returns `Ok(None)` when no pipe exists OR when the pipe belongs to a
    /// different installation's Agent (never writing to a foreign Agent).
    #[cfg(windows)]
    pub fn connect_verified_installation_agent(
        &self,
        expected_image: &std::path::Path,
    ) -> Result<Option<VerifiedAgentConnection>, IpcTransportError> {
        let canonical_expected = std::fs::canonicalize(expected_image)?;
        let initial_grace = self.timeout.min(Duration::from_millis(250));
        let Some((pipe, peer)) =
            connect_and_identify_peer(&self.endpoint, self.timeout, None, initial_grace)?
        else {
            return Ok(None);
        };
        if peer.canonical_image != canonical_expected {
            return Ok(None);
        }
        Ok(Some(VerifiedAgentConnection {
            initial_pipe: Some(pipe),
            process: peer.process,
            pid: peer.pid,
            creation_time: peer.creation_time,
            expected_image: canonical_expected,
            endpoint: self.endpoint.clone(),
            timeout: self.timeout,
        }))
    }

    /// Performs a single read-only probe of the local Agent pipe to identify
    /// the current-user server executable image without sending any command.
    /// Returns `Ok(None)` immediately when no pipe exists.
    pub fn probe_server_image(&self) -> Result<Option<std::path::PathBuf>, IpcTransportError> {
        #[cfg(windows)]
        {
            use std::{
                ffi::OsString,
                os::windows::{
                    ffi::OsStringExt,
                    io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
                },
                time::Instant,
            };
            use windows_sys::Win32::{
                Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, INVALID_HANDLE_VALUE},
                Storage::FileSystem::{
                    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
                    OPEN_EXISTING,
                },
                System::{
                    Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW},
                    Threading::{
                        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                        PROCESS_QUERY_LIMITED_INFORMATION,
                    },
                },
            };

            let started = Instant::now();
            let name = to_wide(&self.endpoint.pipe_name());
            let handle = loop {
                let remaining = self.timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(IpcTransportError::Timeout);
                }
                let candidate = unsafe {
                    CreateFileW(
                        name.as_ptr(),
                        FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                        0,
                        std::ptr::null(),
                        OPEN_EXISTING,
                        FILE_ATTRIBUTE_NORMAL,
                        std::ptr::null_mut(),
                    )
                };
                if candidate != INVALID_HANDLE_VALUE {
                    break candidate;
                }
                let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                if error == ERROR_FILE_NOT_FOUND {
                    return Ok(None);
                }
                if error == ERROR_PIPE_BUSY {
                    let wait_millis = remaining.as_millis().min(50) as u32;
                    let _ = unsafe { WaitNamedPipeW(name.as_ptr(), wait_millis) };
                    continue;
                }
                return Err(IpcTransportError::Io(io::Error::from_raw_os_error(
                    error as i32,
                )));
            };
            let pipe = unsafe { std::fs::File::from_raw_handle(handle as RawHandle) };
            let mut pid = 0;
            if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle() as _, &mut pid) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if process.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            let process = unsafe { OwnedHandle::from_raw_handle(process as RawHandle) };
            if !process_matches_current_user(process.as_raw_handle() as _)? {
                return Err(IpcTransportError::UnauthorizedClient);
            }
            let mut image_name = vec![0u16; 32_768];
            let mut length = image_name.len() as u32;
            if unsafe {
                QueryFullProcessImageNameW(
                    process.as_raw_handle() as _,
                    PROCESS_NAME_WIN32,
                    image_name.as_mut_ptr(),
                    &mut length,
                )
            } == 0
            {
                return Err(io::Error::last_os_error().into());
            }
            let path =
                std::path::PathBuf::from(OsString::from_wide(&image_name[..length as usize]));
            Ok(Some(std::fs::canonicalize(path)?))
        }
        #[cfg(not(windows))]
        {
            Err(IpcTransportError::UnsupportedPlatform)
        }
    }

    /// Sends one voucher only to the verified Agent, on the same pipe used
    /// to obtain and check its build provenance.
    pub fn submit_owner_authorization(
        &self,
        image: &std::path::Path,
        image_sha256: &str,
        provenance: &crate::PackageProvenance,
        request: crate::TrustedOwnerAuthorizationRequest,
    ) -> Result<IpcResponse, IpcTransportError> {
        #[cfg(windows)]
        {
            let mut pipe = connect_pipe(&self.endpoint, self.timeout)?;
            let _peer = authenticate_owner_peer(&pipe, image, image_sha256)?;
            owner_exchange(&mut pipe, request, |snapshot| {
                snapshot.build.version == provenance.version
                    && snapshot.build.commit == provenance.commit
                    && snapshot.build.channel == provenance.channel
                    && snapshot.build.target == provenance.target
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (image, image_sha256, provenance, request);
            Err(IpcTransportError::UnsupportedPlatform)
        }
    }

    #[cfg(all(windows, test))]
    pub(crate) fn submit_owner_fixture(
        &self,
        request: IpcRequest,
    ) -> Result<IpcResponse, IpcTransportError> {
        let AgentCommand::AuthorizeOwnerMutation { request } = request.command else {
            panic!("expected fixture authorization");
        };
        let mut pipe = connect_pipe(&self.endpoint, self.timeout)?;
        use sha2::{Digest, Sha256};
        let image = std::env::current_exe()?;
        let hash = format!("{:x}", Sha256::digest(std::fs::read(&image)?));
        let _peer = authenticate_owner_peer(&pipe, &image, &hash)?;
        owner_exchange(&mut pipe, request, |_| true)
    }
}

#[cfg(windows)]
struct IdentifiedPipePeer {
    process: std::os::windows::io::OwnedHandle,
    pid: u32,
    creation_time: u64,
    canonical_image: std::path::PathBuf,
}

#[cfg(windows)]
fn connect_and_identify_peer(
    endpoint: &IpcEndpoint,
    timeout: Duration,
    bound_process: Option<&std::os::windows::io::OwnedHandle>,
    initial_not_found_grace: Duration,
) -> Result<Option<(std::fs::File, IdentifiedPipePeer)>, IpcTransportError> {
    use std::{
        ffi::OsString,
        os::windows::{
            ffi::OsStringExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
        },
        time::Instant,
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, FILETIME, INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            OPEN_EXISTING, SYNCHRONIZE,
        },
        System::{
            Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW},
            Threading::{
                GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    };

    let started = Instant::now();
    let name = to_wide(&endpoint.pipe_name());
    let handle = loop {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(IpcTransportError::Timeout);
        }
        let candidate = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if candidate != INVALID_HANDLE_VALUE {
            break candidate;
        }
        let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        if error == ERROR_FILE_NOT_FOUND {
            if let Some(process) = bound_process {
                // Bound Agent process may be between one-shot CreateNamedPipeW
                // instances: retry briefly while that exact process handle is
                // still alive, stopping immediately if it exits.
                let alive =
                    unsafe { WaitForSingleObject(process.as_raw_handle() as _, 0) } == WAIT_TIMEOUT;
                if alive {
                    std::thread::sleep(remaining.min(Duration::from_millis(20)));
                    continue;
                }
            } else if started.elapsed() < initial_not_found_grace
                && remaining > Duration::from_millis(15)
            {
                // Initial probe may land in the sub-10ms gap between one-shot
                // CreateNamedPipeW instances while Desktop/CLI polls are active.
                std::thread::sleep(remaining.min(Duration::from_millis(15)));
                continue;
            }
            return Ok(None);
        }
        if error == ERROR_PIPE_BUSY {
            if let Some(process) = bound_process {
                let alive =
                    unsafe { WaitForSingleObject(process.as_raw_handle() as _, 0) } == WAIT_TIMEOUT;
                if !alive {
                    return Ok(None);
                }
            }
            let wait_millis = remaining.as_millis().min(50) as u32;
            let _ = unsafe { WaitNamedPipeW(name.as_ptr(), wait_millis) };
            continue;
        }
        return Err(IpcTransportError::Io(io::Error::from_raw_os_error(
            error as i32,
        )));
    };
    let pipe = unsafe { std::fs::File::from_raw_handle(handle as RawHandle) };
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle() as _, &mut pid) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process as RawHandle) };
    if !process_matches_current_user(process.as_raw_handle() as _)? {
        return Err(IpcTransportError::UnauthorizedClient);
    }
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    if unsafe {
        GetProcessTimes(
            process.as_raw_handle() as _,
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let creation_time = ((created.dwHighDateTime as u64) << 32) | (created.dwLowDateTime as u64);
    let mut image_name = vec![0u16; 32_768];
    let mut length = image_name.len() as u32;
    if unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle() as _,
            PROCESS_NAME_WIN32,
            image_name.as_mut_ptr(),
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let path = std::path::PathBuf::from(OsString::from_wide(&image_name[..length as usize]));
    let canonical_image = std::fs::canonicalize(path)?;
    Ok(Some((
        pipe,
        IdentifiedPipePeer {
            process,
            pid,
            creation_time,
            canonical_image,
        },
    )))
}

/// An authenticated peer binding to one exact current-user installation Agent
/// process (`pid`, `creation_time`, canonical executable image, and open
/// `SYNCHRONIZE` process handle).
///
/// Each request uses a single-frame connection and closes immediately after the
/// reply so the synchronous Agent IPC server never blocks waiting for another
/// frame. Every subsequent connection re-authenticates the exact same `(pid,
/// creation_time, canonical_image)` BEFORE writing any bytes to the pipe.
#[cfg(windows)]
pub struct VerifiedAgentConnection {
    initial_pipe: Option<std::fs::File>,
    process: std::os::windows::io::OwnedHandle,
    pid: u32,
    creation_time: u64,
    expected_image: std::path::PathBuf,
    endpoint: IpcEndpoint,
    timeout: Duration,
}

#[cfg(windows)]
impl VerifiedAgentConnection {
    /// Sends one request on a peer-authenticated connection bound to the exact
    /// same `(pid, creation_time, canonical_image)` process instance, then
    /// closes the pipe immediately after reading the single reply.
    pub fn call(&mut self, request: IpcRequest) -> Result<IpcResponse, IpcTransportError> {
        let mut pipe = if let Some(initial) = self.initial_pipe.take() {
            initial
        } else {
            let reconnect_timeout = self.timeout.min(Duration::from_millis(1500));
            let Some((pipe, peer)) = connect_and_identify_peer(
                &self.endpoint,
                reconnect_timeout,
                Some(&self.process),
                Duration::ZERO,
            )?
            else {
                return Err(IpcTransportError::EmptyFrame);
            };
            if peer.pid != self.pid
                || peer.creation_time != self.creation_time
                || peer.canonical_image != self.expected_image
            {
                return Err(IpcTransportError::UnauthorizedClient);
            }
            pipe
        };
        write_frame(&mut pipe, &request)?;
        let mut reader = BufReader::new(&mut pipe);
        read_frame(&mut reader)
    }

    /// Closes any unused initial pipe handle and waits strictly on the exact
    /// bound Agent process handle (`WaitForSingleObject`). Never force-kills.
    pub fn wait_for_exit(mut self, timeout: Duration) -> Result<bool, IpcTransportError> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{
            Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::WaitForSingleObject,
        };

        self.initial_pipe = None;
        let millis = timeout.as_millis().min(u32::MAX as u128) as u32;
        let status = unsafe { WaitForSingleObject(self.process.as_raw_handle() as _, millis) };
        if status == WAIT_OBJECT_0 {
            Ok(true)
        } else if status == WAIT_TIMEOUT {
            Ok(false)
        } else {
            Err(io::Error::last_os_error().into())
        }
    }
}

#[cfg(windows)]
fn owner_exchange(
    stream: &mut (impl Read + Write),
    request: crate::TrustedOwnerAuthorizationRequest,
    verify_snapshot: impl FnOnce(&crate::AgentSnapshot) -> bool,
) -> Result<IpcResponse, IpcTransportError> {
    let mut reader = BufReader::new(stream);
    write_frame(
        reader.get_mut(),
        &IpcRequest::new(AgentCommand::GetOwnerAuthorizationSnapshot),
    )?;
    let snapshot: IpcResponse = read_frame(&mut reader)?;
    if snapshot.protocol_version != IPC_PROTOCOL_VERSION
        || snapshot.request_id != 1
        || !matches!(snapshot.body, IpcResponseBody::Success(response)
            if matches!(*response, AgentResponse::Snapshot(ref snapshot) if verify_snapshot(snapshot)))
    {
        return Err(IpcTransportError::UnauthorizedClient);
    }
    write_frame(
        reader.get_mut(),
        &IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: 2,
            command: AgentCommand::AuthorizeOwnerMutation { request },
        },
    )?;
    read_frame(&mut reader)
}

#[cfg(windows)]
fn authenticate_owner_peer(
    pipe: &std::fs::File,
    expected_image: &std::path::Path,
    expected_sha256: &str,
) -> Result<(std::os::windows::io::OwnedHandle, std::fs::File), IpcTransportError> {
    use sha2::{Digest, Sha256};
    use std::{
        ffi::OsString,
        os::windows::{
            ffi::OsStringExt,
            fs::OpenOptionsExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
        },
    };
    use windows_sys::Win32::{
        Storage::FileSystem::FILE_SHARE_READ,
        System::{
            Pipes::GetNamedPipeServerProcessId,
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    };

    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle() as _, &mut pid) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process as RawHandle) };
    if !process_matches_current_user(process.as_raw_handle() as _)? {
        return Err(IpcTransportError::UnauthorizedClient);
    }

    // Hold the exact installed binary open without write/delete sharing.
    let mut image = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(expected_image)?;
    let mut name = vec![0u16; 32768];
    let mut length = name.len() as u32;
    if unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle() as _,
            PROCESS_NAME_WIN32,
            name.as_mut_ptr(),
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let observed_image = OsString::from_wide(&name[..length as usize]);
    if std::fs::canonicalize(observed_image)? != std::fs::canonicalize(expected_image)? {
        return Err(IpcTransportError::UnauthorizedClient);
    }
    let mut digest = Sha256::new();
    io::copy(&mut image, &mut digest)?;
    if format!("{:x}", digest.finalize()) != expected_sha256 {
        return Err(IpcTransportError::UnauthorizedClient);
    }
    Ok((process, image))
}

/// Listener side of the single Agent authority boundary.
pub struct IpcServer {
    endpoint: IpcEndpoint,
    #[cfg(windows)]
    _guard: InstanceGuard,
    #[cfg(unix)]
    unix_listener: std::os::unix::net::UnixListener,
    #[cfg(unix)]
    unix_socket_path: std::path::PathBuf,
    #[cfg(unix)]
    _unix_lock: std::fs::File,
}

#[cfg(unix)]
impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.unix_socket_path);
    }
}

impl IpcServer {
    /// Acquires the user-scoped controller lock before accepting clients.
    pub fn bind(endpoint: IpcEndpoint) -> Result<Self, IpcTransportError> {
        #[cfg(windows)]
        {
            let guard = InstanceGuard::acquire(&endpoint)?;
            Ok(Self {
                endpoint,
                _guard: guard,
            })
        }

        #[cfg(unix)]
        {
            let socket_path = endpoint.unix_socket_path();
            let (unix_listener, _unix_lock) = bind_unix_listener(&socket_path)?;
            Ok(Self {
                endpoint,
                unix_listener,
                unix_socket_path: socket_path,
                _unix_lock,
            })
        }

        #[cfg(not(any(windows, unix)))]
        {
            let _ = endpoint;
            Err(IpcTransportError::UnsupportedPlatform)
        }
    }

    /// Serves one connection. A long-running Agent calls this repeatedly so a
    /// frontend can reconnect after a broken client pipe.
    pub fn serve_once(
        &self,
        handle_command: impl FnMut(AgentCommand) -> Result<AgentResponse, ReasonCode>,
    ) -> Result<(), IpcTransportError> {
        #[cfg(windows)]
        {
            let mut handle_command = handle_command;
            let raw_pipe = create_server_pipe(&self.endpoint)?;
            let connect_result = unsafe {
                windows_sys::Win32::System::Pipes::ConnectNamedPipe(raw_pipe, std::ptr::null_mut())
            };
            if connect_result == 0 {
                let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
                if error != windows_sys::Win32::Foundation::ERROR_PIPE_CONNECTED {
                    unsafe {
                        windows_sys::Win32::Foundation::CloseHandle(raw_pipe);
                    }
                    return Err(IpcTransportError::Io(io::Error::from_raw_os_error(
                        error as i32,
                    )));
                }
            }

            let mut pipe = unsafe {
                use std::os::windows::io::{FromRawHandle, RawHandle};
                std::fs::File::from_raw_handle(raw_pipe as RawHandle)
            };
            let authorized = client_matches_current_user(raw_pipe)?;
            // Dropping the server handle closes this one-shot byte pipe after
            // the response has been flushed. `DisconnectNamedPipe` would
            // discard buffered response bytes before the client can read them.
            if authorized {
                serve_stream(&mut pipe, &mut handle_command)
            } else {
                write_unauthorized_response(&mut pipe)
            }
        }

        #[cfg(unix)]
        {
            let mut handle_command = handle_command;
            let (mut stream, _addr) = self.unix_listener.accept()?;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
            let authorized = unix_peer_matches_current_euid(&stream)?;
            if authorized {
                serve_stream(&mut stream, &mut handle_command)
            } else {
                write_unauthorized_response(&mut stream)
            }
        }

        #[cfg(not(any(windows, unix)))]
        {
            let _ = handle_command;
            Err(IpcTransportError::UnsupportedPlatform)
        }
    }

    pub fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    /// Attempts to wake any server thread blocked waiting for a connection on this endpoint.
    pub fn wake_listener(&self) -> Result<(), IpcTransportError> {
        wake_listener(&self.endpoint)
    }
}

/// Attempts to wake any server thread blocked waiting for a connection on `endpoint`.
#[cfg(windows)]
pub fn wake_listener(endpoint: &IpcEndpoint) -> Result<(), IpcTransportError> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            OPEN_EXISTING,
        },
    };
    let name = to_wide(&endpoint.pipe_name());
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if handle != INVALID_HANDLE_VALUE {
        unsafe {
            CloseHandle(handle);
        }
        Ok(())
    } else {
        let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        Err(IpcTransportError::Io(std::io::Error::from_raw_os_error(
            error as i32,
        )))
    }
}

#[cfg(unix)]
pub fn wake_listener(endpoint: &IpcEndpoint) -> Result<(), IpcTransportError> {
    let path = endpoint.unix_socket_path();
    let _ = std::os::unix::net::UnixStream::connect(&path)?;
    Ok(())
}

#[cfg(not(any(windows, unix)))]
pub fn wake_listener(_endpoint: &IpcEndpoint) -> Result<(), IpcTransportError> {
    let _ = _endpoint;
    Err(IpcTransportError::UnsupportedPlatform)
}

#[cfg(unix)]
fn default_unix_socket_path() -> Result<std::path::PathBuf, IpcTransportError> {
    if let Some(explicit) = std::env::var_os("RUNNERMESH_AGENT_SOCKET") {
        let p = std::path::PathBuf::from(explicit);
        if !p.as_os_str().is_empty() {
            return Ok(p);
        }
    }
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR") {
        let p = std::path::PathBuf::from(runtime_dir);
        if !p.as_os_str().is_empty() {
            return Ok(p.join("runnermesh").join("agent.sock"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = std::path::PathBuf::from(home);
        if !p.as_os_str().is_empty() {
            return Ok(p
                .join(".local")
                .join("state")
                .join("runnermesh")
                .join("agent.sock"));
        }
    }
    Err(IpcTransportError::Io(io::Error::new(
        io::ErrorKind::NotFound,
        "unable to resolve Unix IPC socket directory",
    )))
}

#[cfg(unix)]
fn bind_unix_listener(
    socket_path: &std::path::Path,
) -> Result<(std::os::unix::net::UnixListener, std::fs::File), IpcTransportError> {
    use std::os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
        net::{UnixListener, UnixStream},
    };

    let parent = socket_path.parent().ok_or_else(|| {
        IpcTransportError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "IPC socket path has no parent directory",
        ))
    })?;
    if !parent.exists() {
        if let Some(grand) = parent.parent() {
            std::fs::create_dir_all(grand)?;
        }
        std::fs::DirBuilder::new().mode(0o700).create(parent)?;
    }
    let parent_meta = std::fs::symlink_metadata(parent)?;
    let euid = unsafe { libc::geteuid() };
    if parent_meta.file_type().is_symlink() || !parent_meta.file_type().is_dir() {
        return Err(IpcTransportError::UnauthorizedClient);
    }
    if parent_meta.uid() != euid {
        return Err(IpcTransportError::UnauthorizedClient);
    }
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    let verified_parent = std::fs::symlink_metadata(parent)?;
    if (verified_parent.mode() & 0o077) != 0 {
        return Err(IpcTransportError::UnauthorizedClient);
    }

    // Acquire exclusive non-blocking flock beside the socket.
    let lock_path = parent.join("ipc.lock");
    if let Ok(lm) = std::fs::symlink_metadata(&lock_path) {
        if lm.file_type().is_symlink() {
            return Err(IpcTransportError::UnauthorizedClient);
        }
    }
    let lock_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock_path)?;
    if unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(IpcTransportError::InstanceAlreadyRunning);
    }

    // Safe stale-socket cleanup: refuse symlinks and non-socket regular files, and never unlink an active listener.
    if let Ok(sock_meta) = std::fs::symlink_metadata(socket_path) {
        if sock_meta.file_type().is_symlink() || !sock_meta.file_type().is_socket() {
            return Err(IpcTransportError::UnauthorizedClient);
        }
        if UnixStream::connect(socket_path).is_ok() {
            return Err(IpcTransportError::InstanceAlreadyRunning);
        }
        std::fs::remove_file(socket_path)?;
    }

    let listener = UnixListener::bind(socket_path)?;
    std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600))?;
    Ok((listener, lock_file))
}

#[cfg(unix)]
fn connect_unix_socket(
    endpoint: &IpcEndpoint,
    timeout: Duration,
) -> Result<std::os::unix::net::UnixStream, IpcTransportError> {
    use std::os::unix::net::UnixStream;
    use std::time::Instant;

    let path = endpoint.unix_socket_path();
    let meta = std::fs::symlink_metadata(&path)?;
    if meta.file_type().is_symlink() {
        return Err(IpcTransportError::UnauthorizedClient);
    }

    let started = Instant::now();
    let stream = loop {
        match UnixStream::connect(&path) {
            Ok(s) => break s,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) && started.elapsed() < timeout =>
            {
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(err) => return Err(IpcTransportError::Io(err)),
        }
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    if !unix_peer_matches_current_euid(&stream)? {
        return Err(IpcTransportError::UnauthorizedClient);
    }
    Ok(stream)
}

#[cfg(unix)]
fn unix_peer_matches_current_euid(
    stream: &std::os::unix::net::UnixStream,
) -> Result<bool, IpcTransportError> {
    use std::os::unix::io::AsRawFd;
    let current_euid = unsafe { libc::geteuid() };
    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: u32::MAX,
            gid: u32::MAX,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast::<libc::c_void>(),
                &mut len,
            )
        };
        if rc != 0 || (len as usize) != std::mem::size_of::<libc::ucred>() {
            return Err(IpcTransportError::Io(io::Error::last_os_error()));
        }
        Ok(cred.uid == current_euid)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut euid: libc::uid_t = 0;
        let mut egid: libc::gid_t = 0;
        let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut euid, &mut egid) };
        if rc != 0 {
            return Err(IpcTransportError::Io(io::Error::last_os_error()));
        }
        Ok(euid == current_euid)
    }
}

#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
fn serve_stream<S>(
    stream: &mut S,
    handle_command: &mut impl FnMut(AgentCommand) -> Result<AgentResponse, ReasonCode>,
) -> Result<(), IpcTransportError>
where
    S: Read + Write,
{
    let mut reader = BufReader::new(stream);
    let mut expect_owner_submission = false;
    for index in 0..2 {
        let request: IpcRequest = read_frame(&mut reader)?;
        let owner_handshake =
            index == 0 && matches!(request.command, AgentCommand::GetOwnerAuthorizationSnapshot);
        let response = command_response(request, handle_command, expect_owner_submission);
        let owner_ready = owner_handshake
            && matches!(&response.body, IpcResponseBody::Success(response)
            if matches!(**response, AgentResponse::Snapshot(_)));
        write_frame(reader.get_mut(), &response)?;
        if !owner_ready {
            return Ok(());
        }
        expect_owner_submission = true;
    }
    Ok(())
}

fn is_legacy_v1_read_only(command: &AgentCommand) -> bool {
    matches!(
        command,
        AgentCommand::GetSnapshot
            | AgentCommand::RunDoctor
            | AgentCommand::GetRunnerStatus
            | AgentCommand::GetVersion
            | AgentCommand::RunnersList
            | AgentCommand::RunnersDiscover
            | AgentCommand::RunnersDiscoverAt { .. }
            | AgentCommand::GetRunnerInventory { .. }
            | AgentCommand::GetInventoryStatuses { .. }
            | AgentCommand::GetRegisteredServiceStatuses
            | AgentCommand::RunnersLocations { .. }
            | AgentCommand::RunnersInspect { .. }
            | AgentCommand::RunnersStatus { .. }
    )
}

fn project_legacy_v1_response(mut response: AgentResponse) -> AgentResponse {
    if let AgentResponse::Runners(ref mut report) = response {
        for record in &mut report.records {
            record.observation = None;
        }
    }
    response
}

#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
fn command_response(
    request: IpcRequest,
    handle_command: &mut impl FnMut(AgentCommand) -> Result<AgentResponse, ReasonCode>,
    owner_submission: bool,
) -> IpcResponse {
    let legacy_read_only = request.protocol_version == IPC_LEGACY_READ_ONLY_PROTOCOL_VERSION
        && !owner_submission
        && is_legacy_v1_read_only(&request.command);
    if request.protocol_version != IPC_PROTOCOL_VERSION && !legacy_read_only {
        IpcResponse {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: request.request_id,
            body: IpcResponseBody::Failure(IpcError {
                code: IpcErrorCode::ProtocolVersionMismatch,
                reason_code: static_reason("protocol-version-mismatch"),
                supported_protocol_version: Some(IPC_PROTOCOL_VERSION),
            }),
        }
    } else {
        let result = if owner_submission
            != matches!(request.command, AgentCommand::AuthorizeOwnerMutation { .. })
        {
            Err(static_reason("owner-authorization-exchange-required"))
        } else {
            handle_command(request.command).map(|response| {
                if legacy_read_only {
                    project_legacy_v1_response(response)
                } else {
                    response
                }
            })
        };
        let body = match result {
            Ok(response) => IpcResponseBody::Success(Box::new(response)),
            Err(reason_code) => IpcResponseBody::Failure(IpcError {
                code: IpcErrorCode::AgentUnavailable,
                reason_code,
                supported_protocol_version: None,
            }),
        };
        IpcResponse {
            protocol_version: request.protocol_version,
            request_id: request.request_id,
            body,
        }
    }
}

#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
fn write_unauthorized_response(stream: &mut impl Write) -> Result<(), IpcTransportError> {
    let response = IpcResponse {
        protocol_version: IPC_PROTOCOL_VERSION,
        request_id: 0,
        body: IpcResponseBody::Failure(IpcError {
            code: IpcErrorCode::UnauthorizedClient,
            reason_code: static_reason("client-identity-mismatch"),
            supported_protocol_version: None,
        }),
    };
    write_frame(stream, &response)
}

#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
fn read_frame<T: for<'de> Deserialize<'de>>(
    reader: &mut impl BufRead,
) -> Result<T, IpcTransportError> {
    let mut bytes = Vec::new();
    let bytes_read = reader
        .take((MAX_FRAME_BYTES + 1) as u64)
        .read_until(b'\n', &mut bytes)?;
    if bytes_read == 0 {
        return Err(IpcTransportError::EmptyFrame);
    }
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(IpcTransportError::FrameTooLarge);
    }
    if bytes.last() != Some(&b'\n') {
        return Err(IpcTransportError::IncompleteFrame);
    }
    bytes.pop();
    if bytes.is_empty() {
        return Err(IpcTransportError::EmptyFrame);
    }
    serde_json::from_slice(&bytes).map_err(IpcTransportError::Json)
}

#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
fn write_frame<T: Serialize>(writer: &mut impl Write, value: &T) -> Result<(), IpcTransportError> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(IpcTransportError::FrameTooLarge);
    }
    writer.write_all(&bytes)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
fn static_reason(value: &'static str) -> ReasonCode {
    ReasonCode::new(value).expect("static IPC reason codes must be valid")
}

#[cfg(windows)]
struct InstanceGuard(isize);

#[cfg(windows)]
impl InstanceGuard {
    fn acquire(endpoint: &IpcEndpoint) -> Result<Self, IpcTransportError> {
        use windows_sys::Win32::Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE,
        };
        use windows_sys::Win32::System::Threading::CreateMutexW;

        let name = to_wide(&format!(
            r"Local\runnermesh-agent-v{}-{}",
            IPC_TRANSPORT_ENDPOINT_VERSION, endpoint.scope
        ));
        let handle: HANDLE = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
        if handle.is_null() {
            return Err(IpcTransportError::Io(io::Error::last_os_error()));
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
            }
            return Err(IpcTransportError::InstanceAlreadyRunning);
        }
        Ok(Self(handle as isize))
    }
}

#[cfg(windows)]
impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0 as _);
        }
    }
}

/// Process-lifetime guard held exclusively by RunnerMesh Desktop while it
/// actively owns the user's system tray icon.
///
/// Uses a named Windows mutex for mutual exclusion between Desktop instances
/// (cleanly reclaiming abandoned mutexes after a prior crash) paired with a
/// named manual-reset event (`active_event`) that the Agent probes
/// non-invasively via `OpenEventW` without EVER acquiring or racing on the
/// mutex. The Windows kernel closes both handles immediately on Desktop exit
/// or crash.
#[cfg(windows)]
pub struct DesktopTrayOwnerGuard {
    mutex_handle: isize,
    active_event_handle: isize,
}

#[cfg(windows)]
impl DesktopTrayOwnerGuard {
    /// Acquires exclusive ownership of the current user's Desktop tray mutex
    /// and publishes the non-invasive active event. Returns `Ok(None)` if
    /// another live Desktop process already holds ownership.
    pub fn acquire(endpoint: &IpcEndpoint) -> Result<Option<Self>, IpcTransportError> {
        use windows_sys::Win32::{
            Foundation::{
                CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_ABANDONED,
                WAIT_OBJECT_0, WAIT_TIMEOUT,
            },
            System::Threading::{CreateEventW, CreateMutexW, ReleaseMutex, WaitForSingleObject},
        };

        let mutex_name = to_wide(&endpoint.desktop_tray_owner_mutex_name());
        let mutex_handle: HANDLE =
            unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };
        if mutex_handle.is_null() {
            return Err(IpcTransportError::Io(io::Error::last_os_error()));
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            let wait = unsafe { WaitForSingleObject(mutex_handle, 0) };
            if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
                unsafe {
                    CloseHandle(mutex_handle);
                }
                if wait == WAIT_TIMEOUT {
                    return Ok(None);
                }
                return Err(IpcTransportError::Io(io::Error::last_os_error()));
            }
        }
        let event_name = to_wide(&endpoint.desktop_tray_active_event_name());
        let active_event_handle: HANDLE =
            unsafe { CreateEventW(std::ptr::null(), 1, 1, event_name.as_ptr()) };
        if active_event_handle.is_null() {
            let err = io::Error::last_os_error();
            unsafe {
                ReleaseMutex(mutex_handle);
                CloseHandle(mutex_handle);
            }
            return Err(IpcTransportError::Io(err));
        }
        Ok(Some(Self {
            mutex_handle: mutex_handle as isize,
            active_event_handle: active_event_handle as isize,
        }))
    }
}

#[cfg(windows)]
impl Drop for DesktopTrayOwnerGuard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.active_event_handle as _);
            windows_sys::Win32::System::Threading::ReleaseMutex(self.mutex_handle as _);
            windows_sys::Win32::Foundation::CloseHandle(self.mutex_handle as _);
        }
    }
}

/// Non-invasive check returning `true` when a live Desktop process currently
/// owns the tray icon. Only opens/closes the active event handle and NEVER
/// touches or acquires the Desktop tray mutex.
#[cfg(windows)]
pub fn is_desktop_tray_owner_held(endpoint: &IpcEndpoint) -> bool {
    use windows_sys::Win32::{
        Foundation::CloseHandle, Storage::FileSystem::SYNCHRONIZE, System::Threading::OpenEventW,
    };

    let name = to_wide(&endpoint.desktop_tray_active_event_name());
    let handle = unsafe { OpenEventW(SYNCHRONIZE, 0, name.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    unsafe {
        CloseHandle(handle);
    }
    true
}

#[cfg(not(windows))]
pub fn is_desktop_tray_owner_held(_endpoint: &IpcEndpoint) -> bool {
    false
}

/// Held by the Agent for the exact lifetime of its `NativeTrayBackend`.
/// Dropping it (after `NativeTrayBackend` deletes its tray icon) signals the
/// event so a launching Desktop creates its tray icon with zero overlap.
#[cfg(windows)]
pub struct AgentNativeTrayGuard(isize);

#[cfg(windows)]
impl AgentNativeTrayGuard {
    pub fn acquire(endpoint: &IpcEndpoint) -> Result<Self, IpcTransportError> {
        use windows_sys::Win32::{
            Foundation::HANDLE,
            System::Threading::{CreateEventW, ResetEvent},
        };

        let name = to_wide(&endpoint.agent_native_tray_event_name());
        let handle: HANDLE = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(IpcTransportError::Io(io::Error::last_os_error()));
        }
        unsafe {
            ResetEvent(handle);
        }
        Ok(Self(handle as isize))
    }
}

#[cfg(windows)]
impl Drop for AgentNativeTrayGuard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Threading::SetEvent(self.0 as _);
            windows_sys::Win32::Foundation::CloseHandle(self.0 as _);
        }
    }
}

/// Waits up to `timeout` for the Agent to finish tearing down its native tray
/// icon after Desktop acquires `DesktopTrayOwnerGuard`. Returns `true`
/// immediately if no Agent native tray is active or once it has been torn down.
#[cfg(windows)]
pub fn wait_for_agent_native_tray_release(endpoint: &IpcEndpoint, timeout: Duration) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        Storage::FileSystem::SYNCHRONIZE,
        System::Threading::{OpenEventW, WaitForSingleObject},
    };

    let name = to_wide(&endpoint.agent_native_tray_event_name());
    let handle = unsafe { OpenEventW(SYNCHRONIZE, 0, name.as_ptr()) };
    if handle.is_null() {
        return true;
    }
    let millis = timeout.as_millis().min(u32::MAX as u128) as u32;
    let wait = unsafe { WaitForSingleObject(handle, millis) };
    unsafe {
        CloseHandle(handle);
    }
    wait == WAIT_OBJECT_0
}

#[cfg(not(windows))]
pub fn wait_for_agent_native_tray_release(_endpoint: &IpcEndpoint, _timeout: Duration) -> bool {
    true
}

/// Owns the LocalAlloc-backed descriptor for exactly one CreateNamedPipeW
/// call. The descriptor contains a protected DACL with one allow ACE for the
/// current user SID; the post-connect token comparison remains defense in
/// depth.
#[cfg(windows)]
struct CurrentUserPipeSecurity(windows_sys::Win32::Security::PSECURITY_DESCRIPTOR);

#[cfg(windows)]
impl CurrentUserPipeSecurity {
    fn new() -> Result<Self, IpcTransportError> {
        use windows_sys::Win32::Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            PSECURITY_DESCRIPTOR,
        };

        let sddl = pipe_security_sddl(&current_user_sid()?)?;
        let sddl = to_wide(&sddl);
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(IpcTransportError::Io(io::Error::last_os_error()));
        }
        Ok(Self(descriptor))
    }

    fn attributes(&mut self) -> windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
        windows_sys::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<windows_sys::Win32::Security::SECURITY_ATTRIBUTES>()
                as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }
}

#[cfg(windows)]
impl Drop for CurrentUserPipeSecurity {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::LocalFree(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn pipe_security_sddl(sid: &str) -> Result<String, IpcTransportError> {
    let mut parts = sid.split('-');
    if sid.len() > 256
        || parts.next() != Some("S")
        || parts.clone().count() < 2
        || parts.any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return Err(IpcTransportError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "current user SID is not canonical",
        )));
    }
    Ok(format!("D:P(A;;GA;;;{sid})"))
}

#[cfg(windows)]
fn create_server_pipe(
    endpoint: &IpcEndpoint,
) -> Result<windows_sys::Win32::Foundation::HANDLE, IpcTransportError> {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::PIPE_ACCESS_DUPLEX,
        System::Pipes::{
            CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
            PIPE_WAIT,
        },
    };

    let name = to_wide(&endpoint.pipe_name());
    let mut security = CurrentUserPipeSecurity::new()?;
    let attributes = security.attributes();
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            MAX_FRAME_BYTES as u32,
            MAX_FRAME_BYTES as u32,
            0,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        Err(IpcTransportError::Io(io::Error::last_os_error()))
    } else {
        Ok(handle)
    }
}

#[cfg(windows)]
fn connect_pipe(
    endpoint: &IpcEndpoint,
    timeout: Duration,
) -> Result<std::fs::File, IpcTransportError> {
    use std::{
        os::windows::io::{FromRawHandle, RawHandle},
        thread,
        time::Instant,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            OPEN_EXISTING,
        },
        System::Pipes::WaitNamedPipeW,
    };

    let started = Instant::now();
    let name = to_wide(&endpoint.pipe_name());
    loop {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(IpcTransportError::Timeout);
        }
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if handle != INVALID_HANDLE_VALUE {
            return Ok(unsafe { std::fs::File::from_raw_handle(handle as RawHandle) });
        }
        let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
        if error == ERROR_PIPE_BUSY {
            let wait_millis = remaining.as_millis().min(50) as u32;
            let _ = unsafe { WaitNamedPipeW(name.as_ptr(), wait_millis) };
        } else if error == ERROR_FILE_NOT_FOUND {
            thread::sleep(Duration::from_millis(5));
        } else {
            return Err(IpcTransportError::Io(io::Error::from_raw_os_error(
                error as i32,
            )));
        }
    }
}

#[cfg(windows)]
fn client_matches_current_user(
    pipe: windows_sys::Win32::Foundation::HANDLE,
) -> Result<bool, IpcTransportError> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            Pipes::GetNamedPipeClientProcessId,
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };

    let mut client_pid = 0;
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut client_pid) } == 0 {
        return Err(IpcTransportError::Io(io::Error::last_os_error()));
    }
    let client_process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, client_pid) };
    if client_process.is_null() {
        return Err(IpcTransportError::Io(io::Error::last_os_error()));
    }

    let result = process_matches_current_user(client_process);
    unsafe {
        CloseHandle(client_process);
    }
    result
}

#[cfg(windows)]
fn process_matches_current_user(
    client_process: windows_sys::Win32::Foundation::HANDLE,
) -> Result<bool, IpcTransportError> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::{EqualSid, TOKEN_QUERY},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    let mut client_token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(client_process, TOKEN_QUERY, &mut client_token) } == 0 {
        return Err(IpcTransportError::Io(io::Error::last_os_error()));
    }
    let mut current_token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut current_token) } == 0 {
        unsafe {
            CloseHandle(client_token);
        }
        return Err(IpcTransportError::Io(io::Error::last_os_error()));
    }
    let comparison = with_token_user_sid(client_token, |client_sid| {
        with_token_user_sid(current_token, |current_sid| {
            Ok(unsafe { EqualSid(client_sid, current_sid) } != 0)
        })
    });
    unsafe {
        CloseHandle(current_token);
        CloseHandle(client_token);
    }
    comparison
}

#[cfg(windows)]
fn current_user_sid() -> Result<String, IpcTransportError> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::Authorization::ConvertSidToStringSidW,
        Security::TOKEN_QUERY,
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(IpcTransportError::Io(io::Error::last_os_error()));
    }
    let result = with_token_user_sid(token, |sid| {
        let mut sid_text = std::ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(sid, &mut sid_text) } == 0 {
            return Err(IpcTransportError::Io(io::Error::last_os_error()));
        }
        let value = unsafe { wide_ptr_to_string(sid_text) };
        unsafe {
            LocalFree(sid_text.cast());
        }
        Ok(value)
    });
    unsafe {
        CloseHandle(token);
    }
    result
}

#[cfg(windows)]
fn with_token_user_sid<T>(
    token: windows_sys::Win32::Foundation::HANDLE,
    action: impl FnOnce(windows_sys::Win32::Security::PSID) -> Result<T, IpcTransportError>,
) -> Result<T, IpcTransportError> {
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_USER};

    let mut required_bytes = 0;
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            std::ptr::null_mut(),
            0,
            &mut required_bytes,
        );
    }
    if required_bytes == 0 {
        return Err(IpcTransportError::Io(io::Error::last_os_error()));
    }
    let mut buffer = vec![0_u8; required_bytes as usize];
    if unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            required_bytes,
            &mut required_bytes,
        )
    } == 0
    {
        return Err(IpcTransportError::Io(io::Error::last_os_error()));
    }
    let token_user = unsafe { &*(buffer.as_ptr().cast::<TOKEN_USER>()) };
    action(token_user.User.Sid)
}

#[cfg(windows)]
fn to_wide(value: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    std::ffi::OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(windows)]
unsafe fn wide_ptr_to_string(pointer: *const u16) -> String {
    let mut length = 0;
    while unsafe { *pointer.add(length) } != 0 {
        length += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(pointer, length) })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    #[cfg(windows)]
    use std::sync::atomic::{AtomicU64, Ordering};

    #[cfg(windows)]
    use super::IpcEndpoint;
    use super::{
        read_frame, serve_stream, write_frame, IpcErrorCode, IpcRequest, IpcResponse,
        IpcResponseBody, IpcTransportError, IPC_PROTOCOL_VERSION,
    };
    #[cfg(windows)]
    use crate::AgentResponse;
    use crate::{AgentCommand, ReasonCode};

    #[test]
    fn framing_round_trips_typed_contracts() {
        let request = IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: 41,
            command: AgentCommand::GetSnapshot,
        };
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &request).unwrap();
        let decoded: IpcRequest = read_frame(&mut Cursor::new(bytes)).unwrap();
        assert_eq!(decoded, request);
    }

    #[test]
    fn incomplete_and_oversized_frames_are_rejected() {
        let error = read_frame::<IpcRequest>(&mut Cursor::new(b"{}".to_vec())).unwrap_err();
        assert!(matches!(error, IpcTransportError::IncompleteFrame));

        let oversized = vec![b'x'; super::MAX_FRAME_BYTES + 1];
        let error = read_frame::<IpcRequest>(&mut Cursor::new(oversized)).unwrap_err();
        assert!(matches!(error, IpcTransportError::FrameTooLarge));
    }

    #[test]
    fn protocol_mismatch_receives_a_typed_failure() {
        let request = IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION + 1,
            request_id: 7,
            command: AgentCommand::GetSnapshot,
        };
        let mut stream = Cursor::new(frame_bytes(&request));
        serve_stream(&mut stream, &mut |_| {
            unreachable!("version must be rejected first")
        })
        .unwrap();
        stream.set_position(request_frame_len(&request) as u64);
        let response: IpcResponse = read_frame(&mut stream).unwrap();

        assert_eq!(response.request_id, 7);
        assert!(matches!(
            response.body,
            IpcResponseBody::Failure(ref failure)
                if failure.code == IpcErrorCode::ProtocolVersionMismatch
                    && failure.supported_protocol_version == Some(IPC_PROTOCOL_VERSION)
        ));
    }

    #[test]
    fn protocol_mismatch_refuses_mutating_runner_write_before_handler() {
        let request = IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION + 1,
            request_id: 8,
            command: AgentCommand::RunnersEnable {
                local_runner_key: "key-a".to_owned(),
                prepare_only: false,
            },
        };
        let mut stream = Cursor::new(frame_bytes(&request));
        serve_stream(&mut stream, &mut |_| {
            unreachable!("mixed-version write must be refused before agent mutation")
        })
        .unwrap();
        stream.set_position(request_frame_len(&request) as u64);
        let response: IpcResponse = read_frame(&mut stream).unwrap();

        assert_eq!(response.request_id, 8);
        assert!(matches!(
            response.body,
            IpcResponseBody::Failure(ref failure)
                if failure.code == IpcErrorCode::ProtocolVersionMismatch
                    && failure.supported_protocol_version == Some(IPC_PROTOCOL_VERSION)
        ));
    }

    #[test]
    fn legacy_v1_refuses_configure_admission_before_handler() {
        let request = IpcRequest {
            protocol_version: super::IPC_LEGACY_READ_ONLY_PROTOCOL_VERSION,
            request_id: 88,
            command: AgentCommand::RunnersConfigureAdmission {
                local_runner_key: "key-a".to_owned(),
                managed_admission: true,
                credential_ref: Some(
                    crate::CredentialReference::new(
                        crate::WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                        "fixture-admission",
                    )
                    .unwrap(),
                ),
                prepare_only: false,
            },
        };
        let mut mutated = false;
        let mut stream = Cursor::new(frame_bytes(&request));
        serve_stream(&mut stream, &mut |_| {
            mutated = true;
            unreachable!("legacy v1 configure-admission must be refused before mutation")
        })
        .unwrap();
        stream.set_position(request_frame_len(&request) as u64);
        let response: IpcResponse = read_frame(&mut stream).unwrap();
        assert!(!mutated);
        assert_eq!(response.request_id, 88);
        assert!(matches!(
            response.body,
            IpcResponseBody::Failure(ref failure)
                if failure.code == IpcErrorCode::ProtocolVersionMismatch
                    && failure.supported_protocol_version == Some(IPC_PROTOCOL_VERSION)
        ));
    }

    #[test]
    fn legacy_v1_read_only_omits_observation_and_legacy_writes_are_refused() {
        use crate::{
            DiscoveredLifecycle, EnrollmentState, RunnerCommandReport, RunnerObservationEvidence,
            RunnerPresentationStatus, RunnerRecordView, UserMode, RUNNER_REGISTRY_SCHEMA_VERSION,
        };

        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct LegacyRc2RecordView {
            local_runner_key: String,
            runner_id: u64,
            expected_runner_name: String,
            desired_enabled: bool,
            enrollment_state: EnrollmentState,
            managed_admission: bool,
            backend_kind: String,
            #[serde(default)]
            presentation_status: Option<RunnerPresentationStatus>,
            #[serde(default)]
            memory_samples: Vec<serde_json::Value>,
            #[serde(default)]
            resource_samples: Vec<serde_json::Value>,
            #[serde(default)]
            item_applied: Option<bool>,
            #[serde(default)]
            item_reason_code: Option<ReasonCode>,
        }

        let make_report = || RunnerCommandReport {
            schema_version: RUNNER_REGISTRY_SCHEMA_VERSION,
            read_only: true,
            prepare_only: false,
            applied: false,
            reason_code: None,
            records: vec![RunnerRecordView {
                local_runner_key: "key-a".to_owned(),
                runner_id: 7,
                expected_runner_name: "fixture-7".to_owned(),
                desired_enabled: true,
                enrollment_state: EnrollmentState::Enrolled,
                managed_admission: true,
                backend_kind: "windows-service".to_owned(),
                presentation_status: RunnerPresentationStatus::Enabled,
                memory_samples: Vec::new(),
                resource_samples: Vec::new(),
                item_applied: None,
                item_reason_code: None,
                observation: Some(RunnerObservationEvidence {
                    scm_state: Some(DiscoveredLifecycle::Listening),
                    listener_state: Some(DiscoveredLifecycle::Listening),
                    worker_present: false,
                    ownership_verified: true,
                    selector_present: Some(true),
                    selector_observation_unknown: false,
                    reason_code: None,
                    observed_at_unix_ms: 1_700_000_000_000,
                }),
                credential_ref_key: None,
            }],
            discovered_keys: Vec::new(),
            same_scope_collisions: 0,
            resource_aggregate: None,
            partial_failure: false,
            discovered_candidates: Vec::new(),
        };

        // 1. Legacy rc.2 (v1) read-only request succeeds with observation stripped on wire.
        let v1_read = IpcRequest {
            protocol_version: super::IPC_LEGACY_READ_ONLY_PROTOCOL_VERSION,
            request_id: 21,
            command: AgentCommand::RunnersStatus {
                local_runner_key: None,
            },
        };
        let mut stream = Cursor::new(frame_bytes(&v1_read));
        serve_stream(&mut stream, &mut |_| {
            Ok(crate::AgentResponse::Runners(make_report()))
        })
        .unwrap();
        let response_bytes = &stream.get_ref()[request_frame_len(&v1_read)..];
        let response_text = std::str::from_utf8(response_bytes).unwrap();
        assert!(
            !response_text.contains("\"observation\""),
            "legacy v1 wire response must omit observation: {response_text}"
        );
        let raw_envelope: serde_json::Value = serde_json::from_str(response_text).unwrap();
        assert_eq!(raw_envelope["protocol_version"], 1);
        let record_val = &raw_envelope["body"]["payload"]["payload"]["records"][0];
        let legacy_decoded: LegacyRc2RecordView =
            serde_json::from_value(record_val.clone()).unwrap();
        assert_eq!(legacy_decoded.local_runner_key, "key-a");
        assert_eq!(legacy_decoded.runner_id, 7);
        assert_eq!(legacy_decoded.expected_runner_name, "fixture-7");
        assert!(legacy_decoded.desired_enabled);
        assert_eq!(legacy_decoded.enrollment_state, EnrollmentState::Enrolled);
        assert!(legacy_decoded.managed_admission);
        assert_eq!(legacy_decoded.backend_kind, "windows-service");
        assert_eq!(
            legacy_decoded.presentation_status,
            Some(RunnerPresentationStatus::Enabled)
        );
        assert!(legacy_decoded.memory_samples.is_empty());
        assert!(legacy_decoded.resource_samples.is_empty());
        assert_eq!(legacy_decoded.item_applied, None);
        assert_eq!(legacy_decoded.item_reason_code, None);

        // 1b. Reverse direction: new RunnerRecordView decoder accepts an old rc.2 JSON
        // payload that lacks `observation`, defaulting it to None.
        let new_decoded_from_legacy: RunnerRecordView =
            serde_json::from_value(record_val.clone()).unwrap();
        assert_eq!(new_decoded_from_legacy.local_runner_key, "key-a");
        assert_eq!(new_decoded_from_legacy.observation, None);

        // 2. Current v2 read-only request retains full observation on wire.
        let v2_read = IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: 22,
            command: AgentCommand::RunnersStatus {
                local_runner_key: None,
            },
        };
        let mut stream = Cursor::new(frame_bytes(&v2_read));
        serve_stream(&mut stream, &mut |_| {
            Ok(crate::AgentResponse::Runners(make_report()))
        })
        .unwrap();
        stream.set_position(request_frame_len(&v2_read) as u64);
        let v2_resp: IpcResponse = read_frame(&mut stream).unwrap();
        assert_eq!(v2_resp.protocol_version, IPC_PROTOCOL_VERSION);
        match v2_resp.body {
            IpcResponseBody::Success(resp) => match *resp {
                crate::AgentResponse::Runners(report) => {
                    assert!(report.records[0].observation.is_some());
                }
                _ => panic!("expected Runners response"),
            },
            _ => panic!("expected Success response"),
        }

        // 3. Legacy v1 mutating writes are refused BEFORE handler dispatch.
        for (id, cmd) in [
            (
                31,
                AgentCommand::RunnersEnable {
                    local_runner_key: "key-a".to_owned(),
                    prepare_only: false,
                },
            ),
            (
                32,
                AgentCommand::RunnersDisable {
                    local_runner_key: "key-a".to_owned(),
                    when_idle: true,
                    prepare_only: false,
                },
            ),
            (
                33,
                AgentCommand::SetMode {
                    mode: UserMode::Work,
                },
            ),
            (34, AgentCommand::ExitAfterDrain),
            (
                35,
                AgentCommand::ExitForUpgrade {
                    allow_observe_only_external_services: true,
                },
            ),
        ] {
            let req = IpcRequest {
                protocol_version: super::IPC_LEGACY_READ_ONLY_PROTOCOL_VERSION,
                request_id: id,
                command: cmd,
            };
            let mut stream = Cursor::new(frame_bytes(&req));
            serve_stream(&mut stream, &mut |_| {
                unreachable!("legacy v1 write must be refused before handler dispatch")
            })
            .unwrap();
            stream.set_position(request_frame_len(&req) as u64);
            let resp: IpcResponse = read_frame(&mut stream).unwrap();
            assert_eq!(resp.request_id, id);
            assert!(matches!(
                resp.body,
                IpcResponseBody::Failure(ref failure)
                    if failure.code == IpcErrorCode::ProtocolVersionMismatch
                        && failure.supported_protocol_version == Some(IPC_PROTOCOL_VERSION)
            ));
        }
    }

    #[test]
    fn agent_failure_is_a_typed_response_not_a_transport_string() {
        let request = IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: 9,
            command: AgentCommand::GetSnapshot,
        };
        let mut stream = Cursor::new(frame_bytes(&request));
        serve_stream(&mut stream, &mut |_| {
            Err(ReasonCode::new("agent-starting").unwrap())
        })
        .unwrap();
        stream.set_position(request_frame_len(&request) as u64);
        let response: IpcResponse = read_frame(&mut stream).unwrap();
        assert!(matches!(
            response.body,
            IpcResponseBody::Failure(ref failure)
                if failure.code == IpcErrorCode::AgentUnavailable
                    && failure.reason_code.as_str() == "agent-starting"
        ));
    }

    fn frame_bytes(request: &IpcRequest) -> Vec<u8> {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, request).unwrap();
        bytes
    }

    fn request_frame_len(request: &IpcRequest) -> usize {
        frame_bytes(request).len()
    }

    #[cfg(windows)]
    #[test]
    fn named_pipe_round_trips_reconnects_and_rejects_a_second_controller() {
        use std::{thread, time::Duration};

        use super::{IpcClient, IpcServer};

        let endpoint = test_endpoint();
        let server = IpcServer::bind(endpoint.clone()).unwrap();
        assert!(matches!(
            IpcServer::bind(endpoint.clone()),
            Err(IpcTransportError::InstanceAlreadyRunning)
        ));

        for request_id in [1, 2] {
            thread::scope(|scope| {
                let server_task = scope.spawn(|| {
                    server.serve_once(|command| {
                        assert_eq!(command, AgentCommand::GetVersion);
                        Ok(AgentResponse::Rejected {
                            reason_code: ReasonCode::new("not-implemented").unwrap(),
                        })
                    })
                });
                let client_result =
                    IpcClient::new(endpoint.clone(), Duration::from_secs(10)).call(IpcRequest {
                        protocol_version: IPC_PROTOCOL_VERSION,
                        request_id,
                        command: AgentCommand::GetVersion,
                    });
                if client_result.is_err() {
                    let _ = super::connect_pipe(&endpoint, Duration::from_millis(500));
                }
                let server_result = server_task.join().unwrap();
                assert!(server_result.is_ok(), "server result: {server_result:?}");
                let response = client_result.unwrap();
                assert_eq!(response.request_id, request_id);
                assert!(matches!(response.body, IpcResponseBody::Success(_)));
            });
        }
    }

    #[cfg(windows)]
    #[test]
    fn named_pipe_dacl_is_current_user_only_and_denies_anonymous_open() {
        use std::time::Duration;

        use windows_sys::Win32::{
            Foundation::{CloseHandle, ERROR_ACCESS_DENIED, HANDLE},
            Security::{ImpersonateAnonymousToken, RevertToSelf},
            System::Threading::GetCurrentThread,
        };

        struct PipeHandle(HANDLE);
        impl Drop for PipeHandle {
            fn drop(&mut self) {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }

        struct AnonymousImpersonation(bool);
        impl AnonymousImpersonation {
            fn begin() -> std::io::Result<Self> {
                if unsafe { ImpersonateAnonymousToken(GetCurrentThread()) } == 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(Self(true))
                }
            }

            fn revert(mut self) -> std::io::Result<()> {
                let result = if unsafe { RevertToSelf() } == 0 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                };
                if result.is_ok() {
                    self.0 = false;
                }
                result
            }
        }
        impl Drop for AnonymousImpersonation {
            fn drop(&mut self) {
                if self.0 {
                    unsafe {
                        RevertToSelf();
                    }
                }
            }
        }

        let synthetic = super::pipe_security_sddl("S-1-5-21-1-2-3-1001").unwrap();
        assert_eq!(synthetic, "D:P(A;;GA;;;S-1-5-21-1-2-3-1001)");
        assert!(!synthetic.contains(";;;WD"));
        assert!(!synthetic.contains(";;;AN"));
        assert!(!synthetic.contains(";;;AU"));
        assert!(!synthetic.contains(";;;BU"));

        let endpoint = test_endpoint();
        let _pipe = PipeHandle(super::create_server_pipe(&endpoint).unwrap());
        let endpoint_clone = endpoint.clone();
        std::thread::spawn(move || {
            let impersonation = AnonymousImpersonation::begin().unwrap();
            let result = super::connect_pipe(&endpoint_clone, Duration::from_millis(250));
            impersonation.revert().unwrap();
            assert!(matches!(
                result,
                Err(IpcTransportError::Io(ref error))
                    if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
            ));
        })
        .join()
        .unwrap();
    }

    #[test]
    fn serve_stream_closes_immediately_after_single_ordinary_request() {
        // Two ordinary frames queued back-to-back on one stream: serve_stream
        // must process strictly the first frame and return immediately without
        // attempting to read a second frame (preventing synchronous server starvation).
        let first = IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: 1,
            command: AgentCommand::GetVersion,
        };
        let second = IpcRequest {
            protocol_version: IPC_PROTOCOL_VERSION,
            request_id: 2,
            command: AgentCommand::GetVersion,
        };
        let mut combined = frame_bytes(&first);
        combined.extend_from_slice(&frame_bytes(&second));
        let mut stream = Cursor::new(combined);
        let mut handled = 0usize;
        serve_stream(&mut stream, &mut |_| {
            handled += 1;
            Ok(crate::AgentResponse::InventoryStatuses(Vec::new()))
        })
        .unwrap();
        assert_eq!(
            handled, 1,
            "ordinary IPC connections must strictly serve 1 frame and close immediately"
        );
    }

    #[cfg(windows)]
    #[test]
    fn desktop_tray_owner_mutex_tracks_live_ownership_across_threads() {
        let endpoint = test_endpoint();
        assert!(!super::is_desktop_tray_owner_held(&endpoint));

        let guard = super::DesktopTrayOwnerGuard::acquire(&endpoint)
            .unwrap()
            .expect("first acquire succeeds");

        // Probe from another thread (simulating Agent checking Desktop's mutex).
        let ep_check = endpoint.clone();
        let held_while_owned =
            std::thread::spawn(move || super::is_desktop_tray_owner_held(&ep_check))
                .join()
                .unwrap();
        assert!(held_while_owned, "mutex must report held while owned");

        // Second acquire from another thread must return Ok(None).
        let ep_second = endpoint.clone();
        let second_acquired =
            std::thread::spawn(move || super::DesktopTrayOwnerGuard::acquire(&ep_second).unwrap())
                .join()
                .unwrap();
        assert!(second_acquired.is_none());

        drop(guard);

        let ep_after = endpoint.clone();
        let held_after_drop =
            std::thread::spawn(move || super::is_desktop_tray_owner_held(&ep_after))
                .join()
                .unwrap();
        assert!(
            !held_after_drop,
            "mutex must report released immediately after owner drops"
        );

        // Abandoned mutex crash-recovery test: a thread acquires the raw named
        // mutex and exits without releasing it while another handle keeps the
        // mutex kernel object alive in WAIT_ABANDONED state.
        // 1) Non-invasive probe must return false without acquiring/stealing the mutex.
        // 2) Relaunching Desktop must cleanly reclaim the abandoned mutex.
        use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::CreateMutexW};
        let ep_abandoned = test_endpoint();
        let raw_name = super::to_wide(&ep_abandoned.desktop_tray_owner_mutex_name());
        let keeper_raw = std::thread::spawn(move || {
            let h = unsafe { CreateMutexW(std::ptr::null(), 1, raw_name.as_ptr()) };
            assert!(!h.is_null());
            // Exit thread WITHOUT ReleaseMutex -> Win32 marks mutex WAIT_ABANDONED.
            h as isize
        })
        .join()
        .unwrap();
        assert!(
            !super::is_desktop_tray_owner_held(&ep_abandoned),
            "probe must return false on abandoned mutex without touching it"
        );
        let reclaimed = super::DesktopTrayOwnerGuard::acquire(&ep_abandoned)
            .unwrap()
            .expect("relaunching Desktop must reclaim abandoned mutex");
        assert!(super::is_desktop_tray_owner_held(&ep_abandoned));
        drop(reclaimed);
        unsafe {
            CloseHandle(keeper_raw as _);
        }

        // Overlap-free handoff: wait_for_agent_native_tray_release wakes as soon
        // as AgentNativeTrayGuard drops.
        let ep_handoff = test_endpoint();
        assert!(super::wait_for_agent_native_tray_release(
            &ep_handoff,
            std::time::Duration::from_millis(50)
        ));
        let agent_tray = super::AgentNativeTrayGuard::acquire(&ep_handoff).unwrap();
        let ep_wait = ep_handoff.clone();
        let waiter = std::thread::spawn(move || {
            super::wait_for_agent_native_tray_release(&ep_wait, std::time::Duration::from_secs(2))
        });
        std::thread::sleep(std::time::Duration::from_millis(30));
        drop(agent_tray);
        assert!(
            waiter.join().unwrap(),
            "Desktop must wake immediately once Agent drops its native tray guard"
        );
    }

    #[cfg(windows)]
    #[test]
    fn verified_agent_connection_retries_file_not_found_between_oneshot_pipe_instances() {
        let endpoint = test_endpoint();
        let server_ep = endpoint.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let server_thread = std::thread::spawn(move || {
            let server = super::IpcServer::bind(server_ep).unwrap();
            ready_tx.send(()).unwrap();
            for seq in 0..3 {
                if seq > 0 {
                    // Deliberate 40ms gap between one-shot pipe instances so the
                    // client's reconnect genuinely hits ERROR_FILE_NOT_FOUND while
                    // this bound process handle stays alive.
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
                server
                    .serve_once(|_| Ok(crate::AgentResponse::InventoryStatuses(Vec::new())))
                    .unwrap();
            }
        });
        ready_rx.recv().unwrap();

        let client = super::IpcClient::new(endpoint, std::time::Duration::from_secs(3));
        let exe = std::env::current_exe().unwrap();
        let mut conn = {
            let started = std::time::Instant::now();
            loop {
                if let Some(conn) = client.connect_verified_installation_agent(&exe).unwrap() {
                    break conn;
                }
                assert!(
                    started.elapsed() < std::time::Duration::from_secs(2),
                    "test server failed to create initial pipe instance"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        for id in 1..=3 {
            let resp = conn
                .call(IpcRequest {
                    protocol_version: IPC_PROTOCOL_VERSION,
                    request_id: id,
                    command: AgentCommand::GetVersion,
                })
                .expect("sequential authenticated call across pipe gap must succeed");
            assert_eq!(resp.request_id, id);
        }
        server_thread.join().unwrap();
    }

    #[cfg(windows)]
    fn test_endpoint() -> IpcEndpoint {
        static NEXT_SCOPE: AtomicU64 = AtomicU64::new(0);
        let unique = NEXT_SCOPE.fetch_add(1, Ordering::Relaxed);
        let current = IpcEndpoint::for_current_user().unwrap();
        IpcEndpoint::for_test_scope(format!("{}-test-{unique}", current.scope))
    }
}
