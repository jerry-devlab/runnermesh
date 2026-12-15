use crate::admission::secure_zero_bytes;
use crate::{AdmissionBackendError, CredentialLease, CredentialProvider, CredentialReference};

pub const WINDOWS_CREDENTIAL_MANAGER_PROVIDER: &str = "windows-credential-manager";

/// Maximum accepted decoded secret length (UTF-8/ASCII bytes / UTF-16 code units).
const MAX_DECODED_SECRET_LEN: usize = 4096;
/// Maximum accepted raw Windows CredentialBlob size (UTF-16LE may be 2× decoded).
const MAX_RAW_CREDENTIAL_BLOB_LEN: usize = 8192;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialStoreError {
    NotFound,
    Unavailable,
    /// Blob was present but could not be decoded into bounded printable ASCII.
    Malformed,
}

/// Opaque decode failure. Never carries raw or decoded secret bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowsCredentialDecodeError {
    Malformed,
}

/// Provider-neutral read-only boundary for an OS-backed credential store.
/// Implementations return owned bytes so the lease can zero them in place.
pub trait CredentialStore {
    fn read_generic(&mut self, key: &str) -> Result<Vec<u8>, CredentialStoreError>;
}

/// Decode a Windows Generic Credential blob into bounded printable ASCII bytes.
///
/// Contract:
/// - Empty or oversized raw buffers (`> 8192`) are malformed.
/// - Because Windows `CREDENTIALW.CredentialBlob` carries no charset tag,
///   buffers containing **no `0x00` bytes** where every byte is printable ASCII
///   (`0x21..=0x7E`, `1..=4096` bytes) are deterministically interpreted as
///   legacy raw ASCII (preserving backwards compatibility with existing
///   `CredWriteW` callers). Note the inherent tagless-blob limit: an all-graphic-
///   ASCII byte sequence cannot be distinguished from non-ASCII UTF-16LE code
///   units whose low and high bytes both happen to lie in `0x21..=0x7E`.
/// - Buffers containing any `0x00` byte enter the strict UTF-16LE decoder
///   (even length `2..=8192`, rejects BOMs `0xFEFF`/`0xFFFE`, UTF-16BE,
///   surrogates, non-ASCII `> 0x7E`, control chars, whitespace, and embedded
///   NULs; strips at most one optional trailing UTF-16 NUL).
/// - Zeroing contract:
///   - Legacy raw ASCII transfers ownership of `raw` directly into
///     `CredentialLease`, which scrubs it on drop; malformed raw buffers are
///     zeroed before returning `Err`.
///   - UTF-16LE scrubs `raw` and intermediate `Vec<u16>` units before returning
///     (both `Ok` and `Err`), and scrubs any partial `decoded` buffer on `Err`.
pub fn decode_windows_generic_credential_blob(
    mut raw: Vec<u8>,
) -> Result<Vec<u8>, WindowsCredentialDecodeError> {
    if raw.is_empty() || raw.len() > MAX_RAW_CREDENTIAL_BLOB_LEN {
        secure_zero_bytes(&mut raw);
        return Err(WindowsCredentialDecodeError::Malformed);
    }

    let has_nul = raw.contains(&0);
    if !has_nul {
        return decode_legacy_raw_ascii(raw);
    }
    decode_utf16le_ascii(raw)
}

fn decode_legacy_raw_ascii(mut raw: Vec<u8>) -> Result<Vec<u8>, WindowsCredentialDecodeError> {
    if raw.len() > MAX_DECODED_SECRET_LEN || raw.iter().any(|byte| !byte.is_ascii_graphic()) {
        secure_zero_bytes(&mut raw);
        return Err(WindowsCredentialDecodeError::Malformed);
    }
    // Transfer ownership; caller / CredentialLease zeros on drop.
    // Input was already validated; no separate copy to scrub.
    Ok(raw)
}

fn secure_zero_u16(units: &mut [u16]) {
    // SAFETY: unique mutable borrow of `units`; length in bytes is exact.
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(
            units.as_mut_ptr().cast::<u8>(),
            units.len().saturating_mul(2),
        )
    };
    secure_zero_bytes(bytes);
}

fn decode_utf16le_ascii(mut raw: Vec<u8>) -> Result<Vec<u8>, WindowsCredentialDecodeError> {
    if raw.len() < 2 || !raw.len().is_multiple_of(2) || raw.len() > MAX_RAW_CREDENTIAL_BLOB_LEN {
        secure_zero_bytes(&mut raw);
        return Err(WindowsCredentialDecodeError::Malformed);
    }

    let unit_count = raw.len() / 2;
    let mut units = Vec::with_capacity(unit_count);
    for pair in raw.as_chunks::<2>().0 {
        units.push(u16::from_le_bytes(*pair));
    }
    // Raw blob no longer needed; scrub before continuing.
    secure_zero_bytes(&mut raw);
    drop(raw);

    // Optional single trailing UTF-16 NUL (not observed from cmdkey, but
    // accepted defensively). Any other NUL is embedded → malformed.
    if units.contains(&0) {
        let trailing_only = units.last() == Some(&0)
            && units[..units.len().saturating_sub(1)]
                .iter()
                .all(|&unit| unit != 0);
        if trailing_only {
            units.pop();
        } else {
            secure_zero_u16(&mut units);
            return Err(WindowsCredentialDecodeError::Malformed);
        }
    }

    if units.is_empty() || units.len() > MAX_DECODED_SECRET_LEN {
        secure_zero_u16(&mut units);
        return Err(WindowsCredentialDecodeError::Malformed);
    }

    // Reject BOM, UTF-16BE-shaped high bytes, surrogates, non-ASCII, controls.
    if units[0] == 0xFEFF || units[0] == 0xFFFE {
        secure_zero_u16(&mut units);
        return Err(WindowsCredentialDecodeError::Malformed);
    }

    let mut decoded = Vec::with_capacity(units.len());
    for unit in units.iter().copied() {
        if unit > 0x7E || !(unit as u8).is_ascii_graphic() {
            secure_zero_bytes(&mut decoded);
            secure_zero_u16(&mut units);
            return Err(WindowsCredentialDecodeError::Malformed);
        }
        decoded.push(unit as u8);
    }
    secure_zero_u16(&mut units);
    Ok(decoded)
}

/// Resolves an opaque normal-configuration reference into a short-lived,
/// redacted credential lease. This type deliberately implements neither
/// `Serialize` nor `Debug`.
pub struct CredentialProviderAdapter<S> {
    provider_name: &'static str,
    store: S,
}

impl<S> CredentialProviderAdapter<S> {
    pub fn new(provider_name: &'static str, store: S) -> Self {
        Self {
            provider_name,
            store,
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }
}

impl<S: CredentialStore> CredentialProvider for CredentialProviderAdapter<S> {
    fn resolve(
        &mut self,
        reference: &CredentialReference,
    ) -> Result<CredentialLease, AdmissionBackendError> {
        if !reference.is_valid() || reference.provider != self.provider_name {
            return Err(AdmissionBackendError::CredentialResolutionFailed);
        }
        let secret = self
            .store
            .read_generic(&reference.key)
            .map_err(|error| match error {
                CredentialStoreError::NotFound => AdmissionBackendError::CredentialUnavailable,
                CredentialStoreError::Unavailable => {
                    AdmissionBackendError::CredentialResolutionFailed
                }
                CredentialStoreError::Malformed => AdmissionBackendError::CredentialMalformed,
            })?;
        let secret = decode_windows_generic_credential_blob(secret)
            .map_err(|_| AdmissionBackendError::CredentialMalformed)?;
        CredentialLease::from_owned_secret(secret)
            .map_err(|_| AdmissionBackendError::CredentialMalformed)
    }
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsCredentialManagerStore;

#[cfg(windows)]
impl CredentialStore for WindowsCredentialManagerStore {
    fn read_generic(&mut self, key: &str) -> Result<Vec<u8>, CredentialStoreError> {
        use std::{ffi::c_void, ptr, slice};

        use windows_sys::Win32::{
            Foundation::{GetLastError, ERROR_NOT_FOUND, ERROR_NO_SUCH_LOGON_SESSION},
            Security::Credentials::{CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC},
        };

        struct CredentialBuffer(*mut CREDENTIALW);

        impl Drop for CredentialBuffer {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: CredReadW owns this single allocation and requires
                    // CredFree exactly once.
                    unsafe { CredFree(self.0.cast::<c_void>()) };
                }
            }
        }

        if CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, key).is_err() {
            return Err(CredentialStoreError::Unavailable);
        }
        let target = wide_nul(key);
        let mut raw = ptr::null_mut::<CREDENTIALW>();
        // SAFETY: target is NUL terminated and raw is a valid out pointer.
        if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
            // SAFETY: GetLastError is read immediately after the failed call.
            return match unsafe { GetLastError() } {
                ERROR_NOT_FOUND => Err(CredentialStoreError::NotFound),
                ERROR_NO_SUCH_LOGON_SESSION => Err(CredentialStoreError::Unavailable),
                _ => Err(CredentialStoreError::Unavailable),
            };
        }
        let buffer = CredentialBuffer(raw);
        if raw.is_null() {
            return Err(CredentialStoreError::Unavailable);
        }
        // SAFETY: a successful CredReadW returns a valid CREDENTIALW allocation
        // held by buffer for this scope.
        let credential = unsafe { &mut *raw };
        let size = credential.CredentialBlobSize as usize;
        if size == 0 || credential.CredentialBlob.is_null() {
            return Err(CredentialStoreError::Malformed);
        }
        // SAFETY: CredentialBlob points to size writable bytes within the
        // CredReadW allocation. Copy first, then clear the transient OS buffer.
        let blob = unsafe { slice::from_raw_parts_mut(credential.CredentialBlob, size) };
        let secret = blob.to_vec();
        secure_zero_bytes(blob);
        drop(buffer);
        decode_windows_generic_credential_blob(secret).map_err(|_| CredentialStoreError::Malformed)
    }
}

#[cfg(windows)]
pub struct WindowsCredentialManagerProvider {
    inner: CredentialProviderAdapter<WindowsCredentialManagerStore>,
}

#[cfg(windows)]
impl WindowsCredentialManagerProvider {
    pub fn new() -> Self {
        Self {
            inner: CredentialProviderAdapter::new(
                WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                WindowsCredentialManagerStore,
            ),
        }
    }
}

#[cfg(windows)]
impl Default for WindowsCredentialManagerProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
impl CredentialProvider for WindowsCredentialManagerProvider {
    fn resolve(
        &mut self,
        reference: &CredentialReference,
    ) -> Result<CredentialLease, AdmissionBackendError> {
        self.inner.resolve(reference)
    }
}

#[cfg(windows)]
fn wide_nul(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeStore(Result<Vec<u8>, CredentialStoreError>);

    impl CredentialStore for FakeStore {
        fn read_generic(&mut self, _key: &str) -> Result<Vec<u8>, CredentialStoreError> {
            self.0.clone()
        }
    }

    fn reference() -> CredentialReference {
        CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "synthetic-h1").unwrap()
    }

    fn synth_ascii_93() -> Vec<u8> {
        let mut bytes = b"synthetic-token-shape-".to_vec();
        while bytes.len() < 93 {
            bytes.push(b'A' + (bytes.len() % 26) as u8);
        }
        bytes.truncate(93);
        bytes
    }

    fn to_utf16le(ascii: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(ascii.len() * 2);
        for &b in ascii {
            out.push(b);
            out.push(0);
        }
        out
    }

    #[test]
    fn missing_and_resolution_failure_are_distinct_and_never_create_a_lease() {
        for (store_error, expected) in [
            (
                CredentialStoreError::NotFound,
                AdmissionBackendError::CredentialUnavailable,
            ),
            (
                CredentialStoreError::Unavailable,
                AdmissionBackendError::CredentialResolutionFailed,
            ),
            (
                CredentialStoreError::Malformed,
                AdmissionBackendError::CredentialMalformed,
            ),
        ] {
            let mut provider = CredentialProviderAdapter::new(
                WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
                FakeStore(Err(store_error)),
            );
            assert_eq!(provider.resolve(&reference()).unwrap_err(), expected);
        }
    }

    #[test]
    fn malformed_material_is_refused_and_valid_lease_debug_is_redacted() {
        let mut malformed = CredentialProviderAdapter::new(
            WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
            FakeStore(Ok(b"not a bearer token".to_vec())),
        );
        assert_eq!(
            malformed.resolve(&reference()).unwrap_err(),
            AdmissionBackendError::CredentialMalformed
        );

        let mut valid = CredentialProviderAdapter::new(
            WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
            FakeStore(Ok(b"synthetic-token-shape".to_vec())),
        );
        let lease = valid.resolve(&reference()).unwrap();
        assert_eq!(format!("{lease:?}"), "CredentialLease([REDACTED])");
    }

    #[test]
    fn provider_mismatch_fails_without_reading_the_store() {
        let mut provider = CredentialProviderAdapter::new(
            WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
            FakeStore(Ok(b"synthetic-token-shape".to_vec())),
        );
        let other = CredentialReference::new("other-provider", "synthetic-h1").unwrap();
        assert_eq!(
            provider.resolve(&other).unwrap_err(),
            AdmissionBackendError::CredentialResolutionFailed
        );
    }

    #[test]
    fn invalid_deserialized_reference_fails_before_store_resolution() {
        let invalid: CredentialReference = serde_json::from_str(
            r#"{"provider":"windows-credential-manager","key":"truncated\u0000target"}"#,
        )
        .unwrap();
        let mut provider = CredentialProviderAdapter::new(
            WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
            FakeStore(Ok(b"synthetic-token-shape".to_vec())),
        );

        assert!(!invalid.is_valid());
        assert_eq!(
            provider.resolve(&invalid).unwrap_err(),
            AdmissionBackendError::CredentialResolutionFailed
        );
    }

    #[test]
    fn normal_json_serializes_only_the_reference() {
        let reference = reference();
        let json = serde_json::to_string(&reference).unwrap();
        assert!(json.contains(WINDOWS_CREDENTIAL_MANAGER_PROVIDER));
        assert!(json.contains("synthetic-h1"));
        assert!(!json.contains("synthetic-token-shape"));
    }

    #[test]
    fn decode_legacy_ascii_93_and_utf16le_186_round_trip_shape() {
        let ascii = synth_ascii_93();
        assert_eq!(ascii.len(), 93);
        let decoded = decode_windows_generic_credential_blob(ascii.clone()).expect("legacy ascii");
        assert_eq!(decoded, ascii);

        let utf16 = to_utf16le(&ascii);
        assert_eq!(utf16.len(), 186);
        let decoded_u16 = decode_windows_generic_credential_blob(utf16).expect("utf16le ascii");
        assert_eq!(decoded_u16, ascii);
    }

    #[test]
    fn decode_strips_optional_single_trailing_utf16_nul() {
        let ascii = b"synthetic-token-shape".to_vec();
        let mut utf16 = to_utf16le(&ascii);
        utf16.extend_from_slice(&[0, 0]);
        let decoded = decode_windows_generic_credential_blob(utf16).expect("trailing nul");
        assert_eq!(decoded, ascii);
    }

    #[test]
    fn decode_rejects_malformed_shapes_without_leaking_bytes_in_errors() {
        let cases: Vec<Vec<u8>> = vec![
            Vec::new(),
            // Odd length with a NUL forces the UTF-16LE path, then fails evenness.
            vec![b'a', 0x00, b'b'],
            vec![0x00],
            vec![0x00, b'a', 0x00, b'b'], // UTF-16BE-shaped
            {
                let mut v = vec![0xFF, 0xFE]; // BOM 0xFEFF as LE bytes
                v.extend(to_utf16le(b"ab"));
                v
            },
            {
                let mut v = to_utf16le(b"ab");
                // non-ASCII CJK U+4E2D
                v.extend_from_slice(&[0x2D, 0x4E]);
                v
            },
            {
                // surrogate half U+D83D
                let mut v = to_utf16le(b"a");
                v.extend_from_slice(&[0x3D, 0xD8]);
                v
            },
            to_utf16le(b"a b"),
            to_utf16le(b"a\tb"),
            to_utf16le(b"a\rb"),
            to_utf16le(b"a\nb"),
            {
                let mut v = to_utf16le(b"a");
                v.extend_from_slice(&[0x01, 0x00]);
                v
            },
            {
                let mut v = to_utf16le(b"a");
                v.extend_from_slice(&[0x1F, 0x00]);
                v
            },
            {
                let mut v = to_utf16le(b"a");
                v.extend_from_slice(&[0x7F, 0x00]);
                v
            },
            {
                // embedded NUL between letters
                let mut v = to_utf16le(b"a");
                v.extend_from_slice(&[0, 0]);
                v.extend(to_utf16le(b"b"));
                v
            },
            vec![0, 0],
            vec![b'a'; 4097],
            vec![0u8; 8194],
            b"has space".to_vec(),
            b"tab\there".to_vec(),
            b"ctrl\x01x".to_vec(),
            vec![0xC2, 0xA9], // non-ASCII UTF-8
        ];
        for (idx, case) in cases.into_iter().enumerate() {
            let err = decode_windows_generic_credential_blob(case).expect_err("expected malformed");
            assert_eq!(err, WindowsCredentialDecodeError::Malformed, "case {idx}");
            assert_eq!(format!("{err:?}"), "Malformed");
        }
    }

    #[test]
    fn adapter_accepts_utf16le_store_blob_as_credential_lease() {
        let ascii = synth_ascii_93();
        let utf16 = to_utf16le(&ascii);
        assert_eq!(utf16.len(), 186);
        let mut provider = CredentialProviderAdapter::new(
            WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
            FakeStore(Ok(utf16)),
        );
        let lease = provider.resolve(&reference()).unwrap();
        assert_eq!(lease.expose_for_transport(), ascii.as_slice());
        assert_eq!(format!("{lease:?}"), "CredentialLease([REDACTED])");
    }

    #[cfg(windows)]
    mod windows_live {
        use super::*;
        use std::ptr;

        use windows_sys::Win32::Security::Credentials::{
            CredDeleteW, CredWriteW, CREDENTIALW, CRED_PERSIST_SESSION, CRED_TYPE_GENERIC,
        };

        struct EphemeralCredential {
            target: Vec<u16>,
        }

        impl EphemeralCredential {
            fn create(target_name: &str, blob: &[u8]) -> Self {
                let target = wide_nul(target_name);
                let user = wide_nul("synth");
                let mut blob_owned = blob.to_vec();
                let credential = CREDENTIALW {
                    Flags: 0,
                    Type: CRED_TYPE_GENERIC,
                    TargetName: target.as_ptr() as *mut u16,
                    Comment: ptr::null_mut(),
                    LastWritten: unsafe { std::mem::zeroed() },
                    CredentialBlobSize: blob_owned.len() as u32,
                    CredentialBlob: blob_owned.as_mut_ptr(),
                    Persist: CRED_PERSIST_SESSION,
                    AttributeCount: 0,
                    Attributes: ptr::null_mut(),
                    TargetAlias: ptr::null_mut(),
                    UserName: user.as_ptr() as *mut u16,
                };
                // SAFETY: target/user/blob pointers remain live for CredWriteW.
                let ok = unsafe { CredWriteW(&credential, 0) };
                secure_zero_bytes(&mut blob_owned);
                assert_ne!(ok, 0, "CredWriteW failed for ephemeral synthetic target");
                let _ = user;
                Self { target }
            }
        }

        impl Drop for EphemeralCredential {
            fn drop(&mut self) {
                // SAFETY: target is the NUL-terminated wide name used at create.
                unsafe {
                    let _ = CredDeleteW(self.target.as_ptr(), CRED_TYPE_GENERIC, 0);
                }
            }
        }

        #[test]
        fn live_credwrite_ascii_and_utf16le_resolve_through_provider() {
            let ascii = synth_ascii_93();
            let id = format!(
                "runnermesh-rc5-f02-synth-live-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            );
            let ascii_target = format!("{id}-ascii");
            let utf16_target = format!("{id}-utf16");

            let _guard_ascii = EphemeralCredential::create(&ascii_target, &ascii);
            let utf16 = to_utf16le(&ascii);
            assert_eq!(utf16.len(), 186);
            let _guard_utf16 = EphemeralCredential::create(&utf16_target, &utf16);

            let mut provider = WindowsCredentialManagerProvider::new();
            let ascii_ref =
                CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, &ascii_target)
                    .unwrap();
            let utf16_ref =
                CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, &utf16_target)
                    .unwrap();

            let lease_ascii = provider.resolve(&ascii_ref).expect("ascii resolve");
            assert_eq!(lease_ascii.expose_for_transport(), ascii.as_slice());
            assert_eq!(format!("{lease_ascii:?}"), "CredentialLease([REDACTED])");

            let lease_utf16 = provider.resolve(&utf16_ref).expect("utf16 resolve");
            assert_eq!(lease_utf16.expose_for_transport(), ascii.as_slice());
            assert_eq!(format!("{lease_utf16:?}"), "CredentialLease([REDACTED])");
        }
    }
}
