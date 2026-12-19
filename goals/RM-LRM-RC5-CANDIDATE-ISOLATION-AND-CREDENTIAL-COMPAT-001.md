# RM-LRM-RC5-CANDIDATE-ISOLATION-AND-CREDENTIAL-COMPAT-001

## Intent

Final bounded surgical source fix for the `v0.2.0-rc.5` candidate on
`feat/lrm-productization` only, addressing two real defects surfaced during
qualification:

- **F01 — Per-Runner Observation & Enrollment Isolation**: An inaccessible
  sibling Windows Service runner (e.g. `NT AUTHORITY\NETWORK SERVICE` causing
  `OpenProcess` `ACCESS_DENIED`) must not poison observation, enrollment,
  `configure-admission`, or per-Runner reconciliation of a separately verifiable
  same-user `UserSession` runner, while keeping global discovery
  `process_observation=Incomplete` honest and keeping global drain fail-closed
  when any enrolled managed runner remains `UNKNOWN`.
- **F02 — Windows Credential Manager Encoding Compatibility**: Support both
  legacy raw ASCII/UTF-8 bytes and Windows GUI / `cmdkey` UTF-16LE
  `CredentialBlob` payloads at the Windows Credential Manager read boundary,
  with strict malformed-input refusal and volatile zeroing of all raw and
  decoded buffers on both success and failure paths.

`D1_DEFERRED=true`. `TRACK_A_HOLD=HOLD`. No LRM-to-main merge in this Goal.

## Authoritative start

- Integration base: `feat/lrm-productization` @
  `6df2e8c185c08c1dbf715417b01d91adf829a3db`
- Prior RC candidate: `0.2.0-rc.4` @ `f755af8b9bfddf1762ff73ddf6969022ddf22869`
- Working branch: `feat/lrm-first-usable-v02a-rc5` (isolated worktree)

## Allowed subsystems

- **F01**: `src/process_snapshot.rs`, `src/windows_runner_discovery.rs`,
  `src/runner_discovery.rs`, `src/runner_inventory.rs`,
  `src/runner_commands.rs`, `src/agent.rs`, `src/windows_scm_executor.rs`,
  `src/lib.rs`, focused coexistence tests (`tests/rc5_coexistence_isolation.rs`)
- **F02**: `src/credential.rs`, focused credential compatibility tests
  (`tests/rc5_credential_compat.rs`)
- **Candidate identity & docs**: `Cargo.toml`, `Cargo.lock`,
  `desktop/src-tauri/Cargo.toml`, `desktop/src-tauri/Cargo.lock`,
  `desktop/src-tauri/tauri.conf.json`, `packaging/windows/Install.cmd`,
  `packaging/windows/README-FIRST-USE.md`, `.github/workflows/ci.yml` (version
  identity only if applicable; never `.github/workflows/rc-candidate.yml`),
  `tests/r4_r6_failure_reproduction.rs` (if slot version strings require
  alignment), `goals/`

## Acceptance criteria

1. **F00 Live Upgrade Audit**: Document whether active `rc.4` global `UNKNOWN`
   blocks hot `stop-after-drain` / `activate`, without force-killing, bypassing
   the package helper, or mutating any existing service runner.
2. **F01 Mixed-Identity Isolation**:
   - Sibling Windows Service `ACCESS_DENIED` Listener/Worker processes
     positively attributed via SCM service PID + parent-child process tree to a
     distinct runner home do not poison a verifiable same-user `UserSession`
     runner's discovery, `enroll`, `configure-admission`, or per-Runner
     reconciliation.
   - Global discovery `process_observation` honestly remains `Incomplete` when
     any sibling runner is unverified.
   - Global `admission_control` never falsely reports `Drained` while an
     enrolled managed runner remains `UNKNOWN`.
   - Any unattributable inaccessible `Runner.Listener.exe` or
     `Runner.Worker.exe` that could belong to the target runner continues to
     fail closed (refuse control / treat Worker as potentially active).
   - Duplicate registration, ownership, same-scope collision, and active-Worker
     preservation invariants remain intact.
   - End-to-end mixed-identity dual-Runner fixture proves discover -> enroll ->
     configure-admission -> advertise -> busy preserve -> withdraw -> natural
     drain for Runner B while Runner A stays `UNKNOWN` and untouched.
3. **F02 Windows Credential Compatibility**:
   - Legacy raw ASCII blobs remain accepted (note: because Windows
     `CREDENTIALW.CredentialBlob` carries no encoding tag, any NUL-free
     printable ASCII `0x21..=0x7E` byte sequence deterministically takes the
     legacy raw ASCII branch and transfers ownership to `CredentialLease`).
   - Windows GUI / `cmdkey` UTF-16LE ASCII-graphic blobs (containing `0x00`
     high bytes) are decoded and accepted.
   - Malformed UTF-16LE, odd lengths, BOMs, UTF-16BE, non-ASCII Unicode with
     non-graphic bytes, surrogates, control chars, whitespace, embedded NULs,
     empty blobs, and overlength inputs are rejected with typed
     `AdmissionBackendError::CredentialMalformed`.
   - Raw and intermediate UTF-16LE buffers are securely zeroed before returning;
     legacy ASCII transfers ownership to `CredentialLease` (scrubbed on drop);
     all error paths zero every allocated secret buffer; zero secret plaintext
     in logs/IPC/errors.
4. **F03–F05 Verification & Delivery**:
   - Local targeted tests, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
     and `public_audit.py` PASS.
   - One concentrated independent read-only Codex risk review returns `PASS`.
   - One PR targeting `feat/lrm-productization`, one settled hosted CI run PASS,
     hosted `0.2.0-rc.5` artifact downloaded and SHA-256 verified, and isolated
     authentic `rc.4 -> rc.5 -> rollback rc.4 -> re-activate rc.5` PASS.

## Risk vector

```text
CODE_CHANGED
PROBE_OR_POLICY_CHANGED
RUNNER_CONTROL_CHANGED
USER_PERSISTENT_CONFIG_CHANGED
SECURITY_PRIVACY_CHANGED
RELEASE_BOUNDARY
```

## Non-goals

- New product features beyond F01/F02
- Live host upgrade, service mutation, or real GitHub admission writes
- Rewriting or reading real Windows Credential Manager secrets
- Editing `.github/workflows/rc-candidate.yml`
- Merging `feat/lrm-productization` into `main`
- Git tagging or public GitHub Release publication

## Production mutation

`PRODUCTION_MUTATION=false`

## Stop conditions

- Any path silently bypasses fail-closed process observation by dropping safety
  gates
- Any path leaks or fails to zero secret buffers
- Private host identifiers enter public repository files
- Active engineering time hits 4h stage cap with unresolved substantive blocker

## Receipt / next

`NEXT_GOAL` = Owner review of `v0.2.0-rc.5` candidate, F00 maintenance-window
upgrade plan, and fresh Tx-2 authorization.
