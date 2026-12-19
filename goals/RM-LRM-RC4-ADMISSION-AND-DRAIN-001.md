# RM-LRM-RC4-ADMISSION-AND-DRAIN-001

## Intent

Ship surgical `0.2.0-rc.4` productization on `feat/lrm-productization` only:

- R01 honest multi-runner aggregate drain / `stop-after-drain`
- R02/R03 normal managed-admission configuration (CLI + Desktop) without legacy
  `runtime-binding.json` migration
- R04/R05 acceptance and packaging remain Owner-gated

`D1_DEFERRED=true`. No LRM-to-main merge in this Goal.

## Authoritative start

- Worktree branch: `feat/lrm-first-usable-v02a-rc4`
- Predecessor: R01 frozen commit on the same branch

## Allowed subsystems

- `src/agent.rs` / `src/agent_runtime.rs` (R01 drain honesty; R02 configure arm)
- `src/runtime.rs`, `src/runner_registry.rs`, `src/runner_commands.rs`,
  `src/runners_admission_config.rs`, `src/cli.rs`, `src/ipc.rs`,
  `src/admission.rs` / `src/credential.rs` helpers
- `desktop/` minimal Runner detail config entry
- `goals/`, focused tests/fixtures, packaging/README identity strings,
  CI package identity (not `rc-candidate.yml`)

## Acceptance

1. Plain `runners enroll` / Desktop Enroll stay `managed_admission=false` and
   never auto-advertise.
2. `runners configure-admission` enable/disable with typed refusal reasons for
   missing/invalid credential, incomplete evidence, ownership, scope mismatch,
   probe unavailable, and unfinished withdrawal.
3. Disable unregisters the admission coordinator while keeping local observation
   (two-runner isolation).
4. Desktop shows opaque credential key name only and compact enable/disable UI.
5. IPC protocol v1 refuses configure-admission writes.
6. Registry schema unchanged; no secret plaintext in IPC/logs/UI.
7. R01 drain / `stop-after-drain` tests remain PASS.

## Risk vector

```text
CODE_CHANGED
RUNNER_CONTROL_CHANGED
USER_PERSISTENT_CONFIG_CHANGED
SECURITY_PRIVACY_CHANGED
RELEASE_BOUNDARY
```

## Non-goals

- Legacy bind migration UX
- PAT paste / secret display
- Production mutation / live Owner H* transactions
- TUI / Web UI
- Editing `.github/workflows/rc-candidate.yml`
- Merging LRM productization into protected `main`

## Production mutation

`PRODUCTION_MUTATION=false`

## Stop conditions

- R01 not frozen or drain honesty regresses
- Any path logs or returns secret plaintext
- Plain enroll starts advertising
- Private host identifiers enter the public tree

## Receipt / next

`NEXT_GOAL` = ORCH-directed RC packaging / paired evidence after source PASS
