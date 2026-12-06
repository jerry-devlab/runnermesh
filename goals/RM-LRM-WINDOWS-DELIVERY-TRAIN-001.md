# RM-LRM-WINDOWS-DELIVERY-TRAIN-001 — Windows desktop delivery

This **PREPARED** train starts at the December 2026 audit of the
Local Runner Manager (LRM) desktop. The first four Goals cover source, isolated
verification, and candidate packaging. The fifth records the Owner acceptance
needed for formal use and release.

## Baselines and authority

| Item | Authority |
| --- | --- |
| Repository | `jerry-devlab/runnermesh` |
| Plan | This file on `origin/main`. Record the commit containing it as `PLAN_MAIN`. |
| Initial implementation base | `origin/feat/lrm-productization` at `8fa0258475b9ef9f38f010edcbc4e887a65f7a10`. This includes [#68](https://github.com/jerry-devlab/runnermesh/pull/68), [#69](https://github.com/jerry-devlab/runnermesh/pull/69), and [#70](https://github.com/jerry-devlab/runnermesh/pull/70). |
| Installed compatibility reference | Desktop and Agent `0.2.0-rc.2.desktop.8` at `20c285ba1ce9e9a875f1289f19074542e12f6e95`. Treat the installed runtime as read-only during this train. |
| Release scope | Windows x64, one workstation, local inventory and resource observations, and per-Runner control wherever ownership and routing qualify. |
| Separate release track | The [v0.1 roadmap](RM-V0_1-ROADMAP.md) and [execution ledger](RM-V0_1-EXECUTION-STATUS.md) govern the frozen single-Runner release. |

Refresh remote refs, read the execution ledger, and reconcile later changes
to the LRM base before implementation. Use a clean, dedicated worktree. Each
Goal starts from the accepted LRM predecessor. The Implementer owns source
edits, settles candidates, and opens focused PRs against the applicable LRM
base. Codex supervises settled diffs, risk gates, and source merges. Work that
depends on an unmerged predecessor may continue in a stack that declares its
exact base. Recheck the diff and candidate evidence after changing the base.

Use [Quality Gates](../dev_governance_files/QUALITY_GATES.md) and
[Autonomous Trains](../dev_governance_files/AUTONOMOUS_TRAINS.md). Work through
the source Goals in order across normal 6–12 hour sessions, with up to 24 hours
per unattended session where useful. Resume from the last verified
checkpoint. Group reviewable, independently revertible changes into focused
PRs. Run focused checks locally during iteration, then bind hosted CI to the
settled candidate for each PR. A material blocker stops the affected path.
Continue independent in-scope work, then record the concrete prerequisite.
For an unchanged blocker, record `BLOCKER_LATCHED=true` and avoid retry loops.

## Audit findings carried into the train

- **Desktop and scan baseline.** The installed desktop and Agent matched their
  package receipts. Native sidebar and tray behavior, fleet fixtures, and the
  15-minute full scan preserving the last per-source retry already have
  evidence. On the audited workstation the process source reported partial
  evidence in both the full scan and the last retry. Retain the accepted scope
  and reason codes, and reverify only the affected behavior on later builds.
- **Open observation issue.** With the installed Agent, an exact registered
  service's Desktop observation showed a running service, a listening Runner,
  and a Listener resource sample. The per-Runner status IPC for that same
  record returned `UNKNOWN` with no reason or sample. Reproduce on the LRM
  candidate before changing behavior. Record service, Runner-process, resource
  and control-readiness evidence separately.
- **Open control issue.** The installed build's `forget` leaves an inactive
  record. A subsequent enrollment with the same key returns `DuplicateKey`
  and cannot restore the original enrollment. Isolated rehearsal reproduced
  the failure. The real handoff stopped before mutation and the original
  state was verified in place.
- **Evidence limits.** The [#70 PR CI](https://github.com/jerry-devlab/runnermesh/actions/runs/47666373202)
  passed on candidate `5742de0ad4d19822033a98648046e66f09597a35`, and the
  merged tree matched it. Svelte check, frontend build and Tauri Windows
  compilation passed locally on the merge head. The local Agent library suite
  passed 386 tests and failed
  `regression_c3_authoritative_backend_session_coordinator_dispatch` and
  `windows_readonly_query_eventlog_returns_identity`. Hosted Windows passed
  both. Explain and resolve the workstation delta with focused evidence.
- **Open delivery issue.** The [published LRM pre-release](https://github.com/jerry-devlab/runnermesh/releases/tag/v0.2.0-rc.2)
  has its own controlled SCM and ordinary-use evidence. The current desktop
  lineage still needs a hosted, checksum-bound Desktop and Agent package,
  paired upgrade and rollback proof, live qualification, and ordinary-use
  evidence for the scoped desktop release.

## Sequence and effort

| Goal | Lead | Prior work | Output |
| --- | --- | --- | --- |
| `LRM-D1` | Backend | Initial LRM base | Reversible per-Runner handoff, ownership and recovery evidence |
| `LRM-D2` | Backend | D1 interfaces where shared | Consistent read-only status, resources, and scan evidence |
| `LRM-D3` | Frontend | D1/D2 typed contracts | Windows desktop and tray with verified actions and diagnostics |
| `LRM-D4` | Build and release engineering | Integrated D1–D3 candidate | Hosted paired RC, isolated install, rollback and Owner readiness pack |
| `LRM-D5` | Owner and Supervisor | All readiness fields pass | Live lifecycle and restoration, ordinary use, release decision |

The audit estimate is roughly 65–110 active engineering hours, plus Owner
availability and at least 24 hours of real-world use. It covers the release
scope above. D1 and D2 take priority. D3 may build against agreed response
fixtures, and D4 may develop its package workflow in parallel with D2/D3.

## LRM-D1 — Reversible per-Runner handoff

This Goal covers the Runner registry, Agent reconciliation, exact control authority,
related CLI/IPC contracts, and focused fixtures. Files are limited to the
corresponding `src/` modules, tests, relevant examples and contract docs.
Record `CODE_CHANGED`, `RUNNER_CONTROL_CHANGED`,
`USER_PERSISTENT_CONFIG_CHANGED`, `SECURITY_PRIVACY_CHANGED`.
Apply gates C, R, S and X.

- [ ] Reproduce the installed-build `forget`/`DuplicateKey` result in
  isolation and keep `forget` as an explicit removal operation. Design a
  separate, reversible handoff for one exact enrolled Runner.
- [ ] Bind release and return to the original local record, stable key,
  registration scope and server identity, Windows service or session binding,
  executable, execution identity, work root, original intent, and admission
  ownership. Keep credentials in their existing authorized provider.
- [ ] Persist handoff phases atomically and make repeated requests idempotent.
  Prove the current controller can release that record, the candidate can
  acquire it exclusively, and the original controller can resume the original
  record. Verify each change through durable state and active Agent readback.
  Exercise two isolated controllers and prove that stale authority is rejected
  after transfer. Respect the ordinary per-user Agent endpoint.
- [ ] Prove safe behavior for lock contention, interruption after release and
  before acquire, restart during drain or return, persistence failure, stale
  requests, identity drift, and authorization expiry. Preserve active jobs.
  Expiry or a lost acknowledgement requires readback before a controller can
  act again. Keep unrelated records, routing and work roots untouched.
- [ ] Document how a workstation on the installed reference version qualifies
  for the new handoff. The old Agent lacks the new protocol. Prepare a
  separately authorized paired upgrade and rollback or an already qualified
  isolated setup. Keep the installed Agent, its live registry, and its
  autostart untouched during source work.
- [ ] Run focused Rust tests, format, strict Clippy, public privacy audit and
  exact PR CI. Obtain an independent review of the changed authority,
  concurrency and persistent-write surfaces. Exit with an isolated
  release/acquire/return proof and the precise remaining live prerequisites.

## LRM-D2 — Observation and resource consistency

This Goal covers inventory, Windows discovery and SCM readback, per-Runner observation,
resource sampling, typed IPC reason codes, and compatibility fixtures. Keep
control authority in the D1 lifecycle contract. Record `CODE_CHANGED`,
`PROBE_OR_POLICY_CHANGED`, `USER_PERSISTENT_CONFIG_CHANGED`. Select C, P and
S for the changed surfaces. Select R or X if control or trust rules change.

- [ ] Reproduce the audit comparison for the same exact record and freshness
  window. Use one normalized read-only observation model for CLI, overview,
  list, details and tray. Keep SCM service state, Listener, Worker,
  GitHub admission, control readiness and resource coverage independent.
- [ ] Reuse the precise Windows service binding, SCM fallback and supported
  process lineage. Attribute resources only after ownership and PID plus
  creation time checks. Report insufficient permissions, stale or incomplete
  observations, and missing resource samples with stable reasons and
  timestamps. Keep a missing sample distinct from zero and a running service
  distinct from a verified Listener. Retain stricter evidence for control.
- [ ] Preserve cached startup and the Agent-owned 15-minute scan. Desktop
  startup, tray open and status polling read cached or known-Runner state.
  Keep full and last retry timestamps, outcome and reason counts independent.
  Preserve the previous retry through a later scan or restart. Protect
  against obsolete in-flight scan results after retries and membership
  changes. Cover directory-only inspection, stale data, SCM fallback, and
  cache-write failure.
- [ ] Reproduce the two local Windows failures from the audit and split
  deterministic contract tests from actual environmental probes where
  appropriate. Record the exact prerequisite for a host-dependent probe.
  Preserve assertions for real ownership and fail-closed behavior. Record
  focused local Windows and exact PR CI results, including the disposition of
  both failures.
- [ ] Publish representative response fixtures for partial and unavailable
  observations, cached/offline state, and resource coverage. Prove old
  `.desktop.8` compatibility and mismatched-version write protection.
  Exercise read-only Windows evidence with representative service and session
  cases when available.

## LRM-D3 — Desktop actions and native Windows UX

This Goal covers `desktop/`, existing presentation fixtures, and typed bridge
wiring. Record `TRAY_PRESENTATION_CHANGED` and `CODE_CHANGED`. Select V and C,
plus R or S for a changed control or persistence surface. Desktop and tray
consume Agent observations and typed commands.

- [ ] Keep the AINotify dev.22 title bar and Tauri tray reuse with its existing
  attribution and maintain the source reuse and adaptation list. Verify the
  logo-free title bar, fixed arrow and navigation icon centers, constant
  window bounds, smooth reversal, reduced motion and preserved page state
  in regular and narrow windows.
- [ ] Verify left-click summary, native right-click menu, adaptive tray
  height, small work areas, DPI, keyboard navigation and single tray
  ownership. Preserve clear summary and navigation access when row space is
  limited.
- [ ] Wire overview, list, detail and tray to consistent evidence. Clicking
  status, resource or scan information opens the relevant view and focuses
  the exact Runner or source. Cover list/search/filter, observed paths,
  resource coverage, time and reason, source-specific retry, and retained
  offline state.
- [ ] Present requested, waiting, draining, achieved and refused outcomes
  independently from observed Runner phases. Keep stale labels and reasons
  visible, and protect writes when IPC versions are incompatible or control
  evidence is missing. Retain localization at the presentation boundary.
- [ ] Complete or remove unsupported maintenance actions from the release UI.
  Login startup controls must distinguish a stored preference from verified
  startup registration. Update-check UI needs a supported result, and log,
  data and config actions need verified local destinations if exposed.
- [ ] Run `npm ci`, Svelte checks, frontend build, Tauri Windows build checks,
  and representative Windows fixture tests at 0, 1,
  32 and 64 rows. Include constrained geometry, offline/reconnect, and
  cold cached-start, tray-open and filter timing. Retain two screenshots and
  a short native interaction recording as part of the final candidate
  evidence. Reuse evidence when the applicable presentation risk diff is empty.

## LRM-D4 — Paired RC and installation recovery

This Goal covers the package format and helper, installation/activation and
autostart, Windows-hosted build and acceptance workflows, and release docs. Record
`CODE_CHANGED`, `INSTALL_ACTIVATION_CHANGED`,
`USER_PERSISTENT_CONFIG_CHANGED`, `SECURITY_PRIVACY_CHANGED`,
`RELEASE_BOUNDARY`. Select C, I, S, X and L as applicable, plus V for native
installation behavior affected by the change.

- [ ] Extend the existing packaging path with a dedicated LRM candidate
  entry point. Keep the trusted v0.1 main-only build contract. Build Agent,
  Desktop and the same-build packaging helper from one accepted commit on
  GitHub-hosted Windows. Record commit, channel, version, target, artifact and
  member checksums. Produce downloadable CI artifacts with verification
  metadata. Keep the payload immutable.
- [ ] Run backend and desktop gates on the candidate, including locked
  toolchains, Svelte, Tauri, Windows packaging verification and an installed
  smoke test. Verify the package and its provenance from a separate download,
  alongside local public privacy checks and the required independent review
  of changed installation and trust surfaces. Use trusted, scoped events
  for qualification packaging.
- [ ] In clean Windows isolation, verify standard-user install, upgrade from
  the accepted installed reference, compatible mixed-version observation,
  rejection of unsafe mixed-version writes, interrupted activation recovery,
  rollback, and owned uninstall. Defer activation during an active job.
  Preserve configuration, registry, cache, and unrelated files.
- [ ] Verify Start Menu and login startup point to owned installed entries.
  Verify logon or its isolated acceptance equivalent, console-free launch,
  single Agent, single Desktop/tray, correct Agent connection and known
  fallback behavior. Keep an exact verified rollback package and restoration
  instructions. Retire older entries or payloads only after approved
  compatibility and rollback evidence and exact ownership.
- [ ] Record the release/source lineage, current limits, update and rollback
  procedure, hosted artifacts and public-safe evidence. Prepare the private
  Owner packet and dormant qualification workflow draft for D5. The output
  of source development is a candidate package available for review.

## LRM-D5 — Owner qualification, ordinary use and release

This Goal covers individually authorized live test, trial activation and publication
transactions. The Implementer prepares evidence, acceptance commands,
workflow and recovery steps. The Owner and Supervisor execute or witness the
authorized windows. Set the final receipt states after actual readback.

### Before any live action

- [ ] Bind an immutable package, exact GitHub workflow identity, single test
  Runner, local service/execution identity, current controller and test
  controller, original enrollment, working directory, SCM run/start state,
  remote labels and authorization scope. Confirm an exclusive control
  transfer with a proven route back to the original controller. Refresh
  process identity inside the transaction just before any control action.
- [ ] Arrange trusted dispatch-only jobs routed by the managed admission
  selector and a unique test-runner selector. Prove no competing route can
  admit jobs during withdrawal. Plan a brief idle witness and a bounded busy
  hold long enough for observation and restart. Validate GitHub's assigned
  Runner identity and the Worker PID plus creation time. Verify the fixed
  workflow source and keep the real workflow and identifiers private.
- [ ] Record original state and a durable recovery plan with time reserved for
  recovery. Bind the Windows Service entitlement to the exact target and
  Start/Stop rights through the existing Owner flow. Keep service start mode
  and unrelated configuration unchanged. Verify every readiness item before
  seeking authorization for the specific prepared transaction.

### Live acceptance and restoration

- [ ] Prove idle selector withdrawal with independent label readback and a
  bounded no-new-admission witness. Recheck the Worker before authorized
  Stop. Verify separate SCM and Listener results, then Start and reconnect
  with an exact-route job.
- [ ] Start the bounded job on the exact Runner and observe Busy. Request
  withdrawal, read back selector absence and preserve the running Worker
  until it exits naturally. Handle a racing assignment as Busy. Restart only
  the test Agent during drain, then verify persisted intent, current job and
  routing state, and scope of any fresh entitlement. Verify final drain and
  Stop after a fresh idle observation.
- [ ] Reacquire exact ownership before restoration and stop new test dispatch.
  Preserve an active Worker. Restore the original controller and record,
  intent, service state and target labels using the prepared order. Verify
  start mode, identity, process state and unrelated state using independent
  local and remote readback. Emit separate `QUALIFICATION` and `RESTORE`.
  If identity or restoration is ambiguous, preserve receipts and enter the
  separately authorized recovery path.
- [ ] If release claims real multi-Runner control, qualify representative
  simultaneous Runner control in distinct registration scopes and check
  sibling isolation. Same-scope dual managed admission remains refused under
  the [deferred selector ADR](https://github.com/jerry-devlab/runnermesh/blob/8fa0258475b9ef9f38f010edcbc4e887a65f7a10/docs/adr/0006-scoped-admission-selector-draft.md).
  Keep larger fleet-size claims confined to the fixture evidence.

### Trial and release

- [ ] Approve and install the exact paired candidate separately for at least
  24 hours of normal workstation use. Record startup, scan/retry persistence,
  disconnect/reconnect, resources, UI responsiveness and controlled Runner
  behavior. Observe an actual scheduled full scan retaining the last
  source-specific retry. Keep rollback available and verify the ordinary-use
  closeout on the same bytes.
- [ ] Reconcile final source, artifacts, receipts and known limitations.
  Prepare approved release notes, checksums, a rollback guide and an
  ownership-verified retirement plan. Stable publication and retirement of
  predecessor installs have their own authorization and final readback.

## Boundaries and completion

- Source work, isolated tests, hosted CI, candidate artifacts and docs use
  `PRODUCTION_MUTATION=false`. The train grants source authority. Real
  services, runners, labels, trust material, installed runtime, real
  autostart, production activation and publication are separate Owner
  transactions. Keep real manifests, credentials and workstation records
  outside the public repository.
- Scope ends at the Windows LRM desktop release above. Same-scope selector
  redesign, resource enforcement, multi-host placement and the v0.1 release
  have their own plans.
- Each Goal records plan/base/candidate SHAs, PR, active risks and gates, any
  independent review required, remaining Owner action and next safe Goal.
  Bind fresh evidence to `EXPECTED_HEAD == checked_out_head == evidence_head`.
  Use `REUSED` only with the accepted SHA and an empty relevant risk diff.
  Keep diagnostics and readiness evidence separate from qualified outcomes.
- Autonomous source delivery completes when D1–D4 have accepted source and
  candidate evidence and D5 has an executable readiness packet or a precisely
  recorded external blocker. The formal release remains open until the
  required real qualification, restoration, daily use and release decisions
  are recorded.
