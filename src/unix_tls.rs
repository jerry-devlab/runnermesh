//! Pure-Rust `rustls` HTTPS/1.1 transport for Unix/Linux targets (ADR 0010 / v0.6-A G01).
//!
//! Security & transport invariants:
//! - Zero OpenSSL ABI dependency: uses `rustls` with the `ring` crypto provider and
//!   OS native root certificates (`rustls-native-certs`).
//! - Enforces TLS 1.2 / 1.3 and strict hostname / certificate chain verification
//!   (ZERO certificate bypass off-loopback).
//! - Refuses HTTP redirects automatically to prevent Bearer token forwarding.
//! - Scrubs outgoing HTTP request header buffers containing Bearer tokens via
//!   `secure_zero_bytes` immediately after transmission.
//! - Powers BOTH `MeshHttpClient` (Hub API) and `GithubRestAdmissionBackend`
//!   (GitHub REST `runnermesh-admit` exact-runner label management).

use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{Arc, OnceLock},
    time::Duration,
};

use rustls::{pki_types::ServerName, ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use crate::{
    admission::secure_zero_bytes,
    github_transport::{
        GithubApiTransport, GithubWireClient, GithubWireError, GithubWireRequest,
        GithubWireResponse, GITHUB_API_HOST, GITHUB_API_PORT, GITHUB_API_USER_AGENT,
    },
    linux_credential::LinuxProtectedFileCredentialProvider,
    AdmissionBackendError, AdmissionBinding, AdmissionControlBackend, CredentialLease,
    GithubRestAdmissionBackend, HttpMethod, MeshClientError, RemoteAdmissionObservation,
};

static UNIX_TLS_CONFIG: OnceLock<Result<Arc<ClientConfig>, &'static str>> = OnceLock::new();

fn shared_tls_client_config() -> Result<Arc<ClientConfig>, &'static str> {
    let cached = UNIX_TLS_CONFIG.get_or_init(|| {
        let mut root_store = RootCertStore::empty();
        let cert_result = rustls_native_certs::load_native_certs();
        let mut added = 0usize;
        for cert in cert_result.certs {
            if root_store.add(cert).is_ok() {
                added += 1;
            }
        }
        if added == 0 {
            return Err("unix-tls-no-native-roots");
        }
        // `ring` is intentionally retained for zero-OpenSSL / zero-cmake Linux x64+ARM64 portability.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| "unix-tls-config-failed")?
            .with_root_certificates(root_store)
            .with_no_client_auth();
        Ok(Arc::new(config))
    });
    cached.clone()
}

/// Raw HTTP/1.1 response returned by the Unix `rustls` transport.
#[derive(Debug)]
pub struct UnixHttpsResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// Executes one strict-TLS HTTPS/1.1 request on Unix targets without OpenSSL.
#[allow(clippy::too_many_arguments)]
pub fn execute_unix_https_raw(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    user_agent: &str,
    bearer: Option<&CredentialLease>,
    body: Option<&[u8]>,
    timeout: Duration,
    max_response_bytes: usize,
) -> Result<UnixHttpsResponse, &'static str> {
    let tls_config = shared_tls_client_config()?;
    let server_name =
        ServerName::try_from(host.to_owned()).map_err(|_| "unix-tls-invalid-server-name")?;
    let host_for_addr = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let addrs: Vec<_> = host_for_addr
        .to_socket_addrs()
        .map_err(|_| "unix-tls-dns-resolve-failed")?
        .collect();
    if addrs.is_empty() {
        return Err("unix-tls-dns-resolve-failed");
    }

    let mut tcp_opt = None;
    for addr in addrs {
        if let Ok(stream) = TcpStream::connect_timeout(&addr, timeout) {
            tcp_opt = Some(stream);
            break;
        }
    }
    let tcp = tcp_opt.ok_or("unix-tls-connect-failed")?;
    let _ = tcp.set_read_timeout(Some(timeout));
    let _ = tcp.set_write_timeout(Some(timeout));

    let conn = ClientConnection::new(tls_config, server_name)
        .map_err(|_| "unix-tls-handshake-init-failed")?;
    let mut tls = StreamOwned::new(conn, tcp);

    let host_header = if port == 443 {
        if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_owned()
        }
    } else {
        host_for_addr
    };
    let payload = body.unwrap_or(&[]);

    let mut header = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: {user_agent}\r\nConnection: close\r\n"
    );
    for (name, val) in extra_headers {
        header.push_str(name);
        header.push_str(": ");
        header.push_str(val);
        header.push_str("\r\n");
    }
    if !payload.is_empty() {
        header.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    if let Some(lease) = bearer {
        let token_str = std::str::from_utf8(lease.expose_for_transport())
            .map_err(|_| "unix-tls-credential-invalid")?;
        // Pre-reserve exact final length so appending Bearer token + CRLF never reallocates
        // and leaves an unzeroed heap copy behind.
        header.reserve("Authorization: Bearer ".len() + token_str.len() + 4);
        header.push_str("Authorization: Bearer ");
        header.push_str(token_str);
        header.push_str("\r\n");
    }
    header.push_str("\r\n");

    let mut header_bytes = header.into_bytes();
    let write_res = tls.write_all(&header_bytes);
    secure_zero_bytes(&mut header_bytes);
    write_res.map_err(|_| "unix-tls-write-failed")?;
    if !payload.is_empty() {
        tls.write_all(payload)
            .map_err(|_| "unix-tls-write-failed")?;
    }
    let _ = tls.flush();

    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let max_wire = max_response_bytes.saturating_add(32_768);
    loop {
        match tls.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len().saturating_add(n) > max_wire {
                    return Err("unix-tls-response-too-large");
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                ) && !raw.is_empty() =>
            {
                // Some TLS servers close TCP cleanly without sending TLS close_notify.
                break;
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                return Err("unix-tls-timeout");
            }
            Err(_) => {
                return Err("unix-tls-read-failed");
            }
        }
    }

    parse_unix_http1_response(&raw, max_response_bytes)
}

fn parse_unix_http1_response(
    raw: &[u8],
    max_response_bytes: usize,
) -> Result<UnixHttpsResponse, &'static str> {
    let header_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("unix-tls-malformed-http")?;
    let head_str =
        std::str::from_utf8(&raw[..header_end]).map_err(|_| "unix-tls-malformed-http")?;
    let mut lines = head_str.lines();
    let status_line = lines.next().ok_or("unix-tls-malformed-http")?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or("unix-tls-malformed-status")?;

    let mut is_chunked = false;
    let mut content_length: Option<usize> = None;
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key_lower = k.trim().to_ascii_lowercase();
            let val_trimmed = v.trim();
            if key_lower == "transfer-encoding"
                && val_trimmed.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            } else if key_lower == "content-length" {
                let parsed = val_trimmed
                    .parse::<usize>()
                    .map_err(|_| "unix-tls-invalid-content-length")?;
                if content_length.is_some() {
                    return Err("unix-tls-invalid-content-length");
                }
                content_length = Some(parsed);
            }
            headers
                .entry(key_lower)
                .and_modify(|existing: &mut String| {
                    existing.push_str(", ");
                    existing.push_str(val_trimmed);
                })
                .or_insert_with(|| val_trimmed.to_owned());
        }
    }

    let body_slice = &raw[header_end + 4..];
    let body = if is_chunked {
        decode_unix_chunked(body_slice, max_response_bytes)?
    } else if let Some(expected) = content_length {
        if body_slice.len() < expected {
            return Err("unix-tls-truncated-body");
        }
        body_slice[..expected].to_vec()
    } else {
        body_slice.to_vec()
    };
    if body.len() > max_response_bytes {
        return Err("unix-tls-response-too-large");
    }
    Ok(UnixHttpsResponse {
        status,
        headers,
        body,
    })
}

fn decode_unix_chunked(
    mut data: &[u8],
    max_response_bytes: usize,
) -> Result<Vec<u8>, &'static str> {
    let mut out = Vec::new();
    let mut saw_zero_chunk = false;
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let len_str = std::str::from_utf8(&data[..pos])
            .map_err(|_| "unix-tls-malformed-chunk")?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let len = usize::from_str_radix(len_str, 16).map_err(|_| "unix-tls-malformed-chunk")?;
        data = &data[pos + 2..];
        if len == 0 {
            saw_zero_chunk = true;
            break;
        }
        if len > max_response_bytes || out.len().saturating_add(len) > max_response_bytes {
            return Err("unix-tls-response-too-large");
        }
        let Some(chunk_end) = len.checked_add(2) else {
            return Err("unix-tls-malformed-chunk");
        };
        if data.len() < chunk_end || &data[len..chunk_end] != b"\r\n" {
            return Err("unix-tls-truncated-chunk");
        }
        out.extend_from_slice(&data[..len]);
        data = &data[chunk_end..];
    }
    if !saw_zero_chunk {
        return Err("unix-tls-truncated-chunk");
    }
    Ok(out)
}

/// Outbound Hub HTTPS/1.1 adapter for `MeshHttpClient` on Unix targets.
#[allow(clippy::too_many_arguments)]
pub fn execute_mesh_unix_https(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    bearer: Option<&CredentialLease>,
    body: Option<&[u8]>,
    timeout: Duration,
    max_response_bytes: usize,
) -> Result<(u16, Vec<u8>), MeshClientError> {
    let mut extra = vec![("Accept", "application/json")];
    if body.is_some() {
        extra.push(("Content-Type", "application/json"));
    }
    let resp = execute_unix_https_raw(
        host,
        port,
        method,
        path,
        &extra,
        "RunnerMesh/0.6",
        bearer,
        body,
        timeout,
        max_response_bytes,
    )
    .map_err(|code| match code {
        "unix-tls-credential-invalid" => MeshClientError::CredentialUnavailable(code),
        "unix-tls-malformed-http"
        | "unix-tls-malformed-status"
        | "unix-tls-invalid-content-length"
        | "unix-tls-truncated-body"
        | "unix-tls-malformed-chunk"
        | "unix-tls-truncated-chunk"
        | "unix-tls-response-too-large" => MeshClientError::InvalidResponse(code),
        _ => MeshClientError::TransportUnavailable(code),
    })?;
    Ok((resp.status, resp.body))
}

/// Fixed-authority `api.github.com:443` `rustls` wire client for Unix/Linux.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnixRustlsGithubClient;

impl GithubWireClient for UnixRustlsGithubClient {
    fn execute(
        &mut self,
        request: &GithubWireRequest,
        credential: &CredentialLease,
    ) -> Result<GithubWireResponse, GithubWireError> {
        if request.host != GITHUB_API_HOST || request.port != GITHUB_API_PORT {
            return Err(GithubWireError::InvalidResponse);
        }
        let method = match request.method {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Delete => "DELETE",
        };
        let extra_headers: Vec<(&str, &str)> = request
            .headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let body = (!request.body.is_empty()).then_some(request.body.as_slice());
        let timeout = Duration::from_millis(u64::from(request.timeout_milliseconds.max(1)));

        let resp = execute_unix_https_raw(
            &request.host,
            request.port,
            method,
            &request.path,
            &extra_headers,
            GITHUB_API_USER_AGENT,
            Some(credential),
            body,
            timeout,
            request.max_response_bytes,
        )
        .map_err(|code| match code {
            "unix-tls-timeout" => GithubWireError::Timeout,
            "unix-tls-malformed-http"
            | "unix-tls-malformed-status"
            | "unix-tls-invalid-content-length"
            | "unix-tls-truncated-body"
            | "unix-tls-malformed-chunk"
            | "unix-tls-truncated-chunk"
            | "unix-tls-response-too-large" => GithubWireError::InvalidResponse,
            _ => GithubWireError::Unavailable,
        })?;

        Ok(GithubWireResponse {
            status: resp.status,
            body: resp.body,
            retry_after: resp.headers.get("retry-after").cloned(),
            rate_limit_remaining: resp.headers.get("x-ratelimit-remaining").cloned(),
            rate_limit_reset_epoch_seconds: resp.headers.get("x-ratelimit-reset").cloned(),
            link: resp.headers.get("link").cloned(),
        })
    }
}

type UnixGithubAdmissionInner = GithubRestAdmissionBackend<
    GithubApiTransport<UnixRustlsGithubClient>,
    LinuxProtectedFileCredentialProvider,
>;

/// Typed Unix/Linux GitHub admission backend pinned to `api.github.com:443` via `rustls`.
pub struct UnixGithubAdmissionBackend {
    inner: UnixGithubAdmissionInner,
}

impl UnixGithubAdmissionBackend {
    pub fn binding(&self) -> &AdmissionBinding {
        self.inner.binding()
    }
}

impl AdmissionControlBackend for UnixGithubAdmissionBackend {
    fn observe_admission_selector(
        &mut self,
    ) -> Result<RemoteAdmissionObservation, AdmissionBackendError> {
        self.inner.observe_admission_selector()
    }

    fn advertise_capacity(&mut self) -> Result<RemoteAdmissionObservation, AdmissionBackendError> {
        self.inner.advertise_capacity()
    }

    fn withdraw_capacity(&mut self) -> Result<RemoteAdmissionObservation, AdmissionBackendError> {
        self.inner.withdraw_capacity()
    }
}

/// Constructs the Unix/Linux `rustls` GitHub REST admission backend backed by protected file credentials.
pub fn unix_github_admission_backend(
    binding: AdmissionBinding,
) -> Result<UnixGithubAdmissionBackend, AdmissionBackendError> {
    let inner = GithubRestAdmissionBackend::new(
        binding,
        GithubApiTransport::new(UnixRustlsGithubClient),
        LinuxProtectedFileCredentialProvider::default(),
    )?;
    Ok(UnixGithubAdmissionBackend { inner })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_http1_response_parser_decodes_content_length_chunked_and_headers() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-RateLimit-Remaining: 59\r\nLink: <https://api.github.com/x?page=2>; rel=\"next\"\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}";
        let resp = parse_unix_http1_response(raw, 4096).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, br#"{"status":"ok"}"#);
        assert_eq!(
            resp.headers
                .get("x-ratelimit-remaining")
                .map(String::as_str),
            Some("59")
        );
        assert!(resp
            .headers
            .get("link")
            .is_some_and(|v| v.contains("rel=\"next\"")));

        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n";
        let c_resp = parse_unix_http1_response(chunked, 4096).unwrap();
        assert_eq!(c_resp.body, br#"{"a":1}"#);

        // Oversized body must fail closed.
        assert_eq!(
            parse_unix_http1_response(raw, 4).unwrap_err(),
            "unix-tls-response-too-large"
        );

        // Crafted u64::MAX / usize::MAX chunk header must fail closed without integer overflow.
        let crafted_overflow =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\nab\r\n0\r\n\r\n";
        assert!(parse_unix_http1_response(crafted_overflow, 4096).is_err());
    }

    #[test]
    fn unix_github_wire_client_refuses_non_github_host_or_port() {
        let mut client = UnixRustlsGithubClient;
        let lease = CredentialLease::from_secret(b"synthetic-token-shape").unwrap();
        let bad_host = GithubWireRequest {
            method: HttpMethod::Get,
            host: "evil.invalid".to_owned(),
            port: 443,
            path: "/orgs/example/actions/runners".to_owned(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout_milliseconds: 1000,
            max_response_bytes: 1024,
        };
        assert_eq!(
            client.execute(&bad_host, &lease).unwrap_err(),
            GithubWireError::InvalidResponse
        );
    }
}
