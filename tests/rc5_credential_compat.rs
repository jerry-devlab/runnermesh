//! RC5 F02: Windows Credential Manager UTF-16LE / legacy ASCII compatibility.
//! Uses synthetic non-secret material only. Never touches real `runnermesh-*` credentials.

use runnermesh::{
    AdmissionBackendError, CredentialProvider, CredentialProviderAdapter, CredentialReference,
    CredentialStore, CredentialStoreError, WINDOWS_CREDENTIAL_MANAGER_PROVIDER,
};

struct FakeStore(Result<Vec<u8>, CredentialStoreError>);

impl CredentialStore for FakeStore {
    fn read_generic(&mut self, _key: &str) -> Result<Vec<u8>, CredentialStoreError> {
        self.0.clone()
    }
}

fn reference() -> CredentialReference {
    CredentialReference::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, "synthetic-rc5-f02-key").unwrap()
}

fn provider(store: FakeStore) -> CredentialProviderAdapter<FakeStore> {
    CredentialProviderAdapter::new(WINDOWS_CREDENTIAL_MANAGER_PROVIDER, store)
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
fn legacy_raw_ascii_93_resolves_to_redacted_lease() {
    let ascii = synth_ascii_93();
    assert_eq!(ascii.len(), 93);
    let mut p = provider(FakeStore(Ok(ascii.clone())));
    let lease = p.resolve(&reference()).expect("legacy ascii");
    assert_eq!(lease.expose_for_transport(), ascii.as_slice());
    assert_eq!(format!("{lease:?}"), "CredentialLease([REDACTED])");
}

#[test]
fn windows_utf16le_186_resolves_to_same_ascii_lease() {
    let ascii = synth_ascii_93();
    let utf16 = to_utf16le(&ascii);
    assert_eq!(utf16.len(), 186);
    let mut p = provider(FakeStore(Ok(utf16)));
    let lease = p.resolve(&reference()).expect("utf16le");
    assert_eq!(lease.expose_for_transport(), ascii.as_slice());
    assert_eq!(format!("{lease:?}"), "CredentialLease([REDACTED])");
}

#[test]
fn utf16le_with_optional_trailing_nul_still_resolves() {
    let ascii = b"synthetic-token-shape-1234".to_vec();
    let mut utf16 = to_utf16le(&ascii);
    utf16.extend_from_slice(&[0, 0]);
    let mut p = provider(FakeStore(Ok(utf16)));
    let lease = p.resolve(&reference()).unwrap();
    assert_eq!(lease.expose_for_transport(), ascii.as_slice());
}

#[test]
fn malformed_blobs_map_to_credential_malformed_not_unavailable() {
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![b'a', 0x00, b'b'], // odd-length UTF-16LE truncated
        vec![0x00],
        vec![0x00, b'a', 0x00, b'b'],
        {
            let mut v = vec![0xFF, 0xFE];
            v.extend(to_utf16le(b"ab"));
            v
        },
        {
            let mut v = to_utf16le(b"ab");
            v.extend_from_slice(&[0x2D, 0x4E]); // U+4E2D
            v
        },
        {
            let mut v = to_utf16le(b"a");
            v.extend_from_slice(&[0x3D, 0xD8]); // surrogate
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
        vec![0xC2, 0xA9],
        // Standalone non-ASCII UTF-16LE with non-graphic bytes (no ASCII prefix):
        vec![0xE9, 0x00],             // U+00E9 ('é')
        vec![0x00, 0x01],             // U+0100
        vec![0x3D, 0xD8, 0x00, 0xDE], // surrogate pair U+1F600
    ];

    for (idx, case) in cases.into_iter().enumerate() {
        let mut p = provider(FakeStore(Ok(case)));
        assert_eq!(
            p.resolve(&reference()).unwrap_err(),
            AdmissionBackendError::CredentialMalformed,
            "case {idx} must be CredentialMalformed"
        );
    }
}

#[test]
fn documented_tagless_boundary_nul_free_graphic_ascii_takes_legacy_branch() {
    // Windows CREDENTIALW has no charset tag: a NUL-free graphic ASCII byte
    // sequence is deterministically interpreted as legacy raw ASCII.
    let bytes = vec![0x2D, 0x4E]; // "-N" in ASCII (also happens to be U+4E2D bytes)
    let mut p = provider(FakeStore(Ok(bytes.clone())));
    let lease = p.resolve(&reference()).unwrap();
    assert_eq!(lease.expose_for_transport(), bytes.as_slice());
}

#[test]
fn store_malformed_error_maps_to_credential_malformed() {
    let mut p = provider(FakeStore(Err(CredentialStoreError::Malformed)));
    assert_eq!(
        p.resolve(&reference()).unwrap_err(),
        AdmissionBackendError::CredentialMalformed
    );
}

#[test]
fn store_not_found_still_maps_to_unavailable() {
    let mut p = provider(FakeStore(Err(CredentialStoreError::NotFound)));
    assert_eq!(
        p.resolve(&reference()).unwrap_err(),
        AdmissionBackendError::CredentialUnavailable
    );
}
