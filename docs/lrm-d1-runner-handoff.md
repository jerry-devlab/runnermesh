# LRM-D1 reversible per-Runner handoff

## Why not `forget`

`forget` retains the local key as `Forgotten`, clears `desired_enabled` and
`managed_admission`, and refuses re-enrollment of the same key with
`DuplicateKey`. It is an explicit removal boundary, not a reversible control
transfer.

## New protocol

Typed commands:

- `RunnersHandoffRelease`
- `RunnersHandoffAcquire`
- `RunnersHandoffReturn`
- `RunnersHandoffReacquire`

Release seals the exact enrollment (key, scope, server identity, backend
binding, work root, execution identity, intent, admission ownership, opaque
credential reference) into a `SealedRunnerHandoff` ticket. The releasing
controller marks the local record `ReleasedForHandoff` without clearing intent.
The acquiring controller inserts the sealed enrollment exclusively. Return and
reacquire restore the original controller.

Busy Workers and unverified identity refuse release/return. Expired or consumed
tickets fail closed. Unrelated registry records are not written.

## Installed `.desktop.8` qualification

The installed Agent at `0.2.0-rc.2.desktop.8` lacks this protocol. Source work
keeps `PRODUCTION_MUTATION=false` and must not mutate the installed Agent,
live registry, or autostart.

Qualification options for a later Owner window:

1. Paired upgrade of Agent (and Desktop when required) to a candidate that
   includes D1, with a proven rollback package; or
2. An already-qualified isolated dual-Agent sandbox that never shares the
   production registry path or Named Pipe endpoint.

Old Agents reading a registry that contains `released-for-handoff` must fail
closed on unknown enum values or refuse mixed-version writes. Do not attempt
handoff against the installed reference Agent.