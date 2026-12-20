# RM-V03-LIVE-ACTIVATION-001 — bounded optional workstation transaction

Status: **Owner-approved single narrow transaction; not yet executed.**
Use [the combined train](RM-V03-LIVE-AND-V04A-MESH-TRAIN-001.md). This is not
a new real-runner qualification or release. Scope is the Owner-designated
existing Windows workstation only.

## Exact candidate and authority

- Accepted source: `0.3.0-rc.1`, main
  `8548ea262a0f495987928ed24a2b149f20c56057`, PR #84,
  hosted main CI 50517446776, artifact 17322046960.
- Use the already downloaded hosted pair; independently recheck provenance,
  SHA256SUMS, outer/inner archive hashes, helper identity and verify. Runtime
  SHA-256 `d7b5f3f20f7e4cb054c3da9c965bceafed74c3d5377fc671c6d595881d873325`;
  helper `9aac1110c35fb5ef0093af5357db275de54ea78b3d2125d94c1aca8037f8cdf0`;
  dist `8b18c876ccb15a219ab945f4e2b063f61f5ee0049b4b6cd02105c325ddaecd0d`.
- Permission is limited to one official activation of this exact candidate,
  necessary owned config backup, supported rollback/reconciliation, current
  user startup restoration if needed, starting the paired binaries, and
  lightweight local acceptance. No changed Runner registration, service,
  processes, credentials, labels, real workflow dispatch or resource writes.
  Normal Runner processes remain untouched. No reboot/sign-out, force-kill,
  manual metadata repair, elevation, new credentials, release or other host.
- Budget 15–30 min active; one attempt only. A genuine unmet safe precondition
  is a valid DEFERRED result, not authorization to expand scope.

## T00 — readiness, no mutation

Confirm host and current Agent/Desktop identity, installation ownership,
startup, exact installed version, config/registry hashes and rollback slots.
Preserve a private non-secret backup and recovery instructions. Establish
fresh proof that no Worker or active run exists, managed targets are not
enabled/advertised, and existing label state is clean via existing authorized
read-only observation; do not seek or display credentials. If authentication
or observation is incomplete, fail closed. External mixed-identity service
Runner must stay untouched; its global UNKNOWN is not equivalent to drained.

Read the actual current package-helper CLI and [official first-use guide](../packaging/windows/README-FIRST-USE.md).
Preflight the supported stop/activate path. With an active Agent, require its
own achieved drain/safe activation conditions including independent readback;
an external service's UNKNOWN or incomplete process evidence blocks a normal
stop-after-drain. No stop attempt merely to see whether it succeeds when the
precondition is known false. If already idle with no Agent, verify clean
process/IPC/lock state and existing supported cold activation prerequisites.
No forced shutdown, disabling a foreign Runner, hand-editing registry or
pretending an UNKNOWN is safe; do not stage or alter startup if the preflight
is blocked. If not ready, keep current runtime and record
LIVE_ACTIVATION=DEFERRED_SAFE_PRECONDITION; proceed to v0.4-A source only
when the existing runtime baseline is stable.

## T01 — one supported activation, only if T00 PASS

Use official package helper with exact hosted candidate and preserved rc.7
rollback slot; stage/activate using supported documented commands, close only
owned UI normally if needed, stop existing Agent only via supported graceful
drain/exit and verify it stopped. Refresh volatile safety proof before any
mutation. Check transactional receipt, current version/provenance, helper
verify-desktop, config compatibility, startup, one Agent/one Desktop/one tray
and local IPC/doctor. Explicitly preserve non-mutated config/registry and
unrelated startup entries. If an unexpected issue arises, stop mutation,
reconcile via supported helper and attempt safe rollback to the verified
prestate, using same safety conditions (never bypass). Any unresolved
post-mutation drift/rollback ambiguity stops the entire train, not just T01.

## T02 — lightweight first use and handoff

- [ ] Inspect Desktop Auto Policy with read-only status and local Dry-Run for
  Work/Idle/Gaming/Battery/Unknown; validate actual evidence versus simulated
  policy and report honest unsupported cases.
- [ ] Verify old-config defaults/resources preserved and visible user opt-in
  controls, manual/Auto Lite compatibility, bounded event history and IPC
  responsiveness. Observe actual ordinary desktop input/power state only as
  naturally available; do not force sleep, reboot, sign-out or play a game.
- [ ] Optional temporary Enhanced Auto preference check only if safe
  independently proven no enabled/advertised managed target and resource
  control disabled; use supported UI/IPC, do not enable resource writes,
  restore exact original preference after check. If that evidence is missing,
  dry-run only. Do not change Runner settings, labels or trigger workflow.
- [ ] Leave a healthy rc.1 install if activation succeeds, otherwise original
  runtime safely restored or untouched. Natural daily-use window is not a
  blocking timer; do not claim unmeasured live resource/admission qualification.
  Prior rc.7 partial live capture stays UNPROVEN.

Receipt: version/commit/source artifact, preflight and mutation decision,
activation/IPC/tray/config/startup, smoke evidence, remaining UNPROVEN,
restore status, active time, exact private backup/artifact/report references.
Public docs only sanitized outcomes. One Owner authorization consumed;
do not retry the identical blocker. `PRODUCTION_MUTATION` reflects actual
host mutation. v0.4-A separately remains source-only.
