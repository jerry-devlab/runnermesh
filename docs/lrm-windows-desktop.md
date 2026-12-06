# RunnerMesh Windows desktop roadmap

This plan advances the Local Runner Manager (LRM) from the published
[LRM pre-release](https://github.com/jerry-devlab/runnermesh/releases/tag/v0.2.0-rc.2)
and the Owner's `.desktop.8` Windows acceptance baseline to an integrated
desktop release candidate. The pre-release and the local desktop acceptance
prove different scopes. The [v0.1 release sequence](../goals/RM-V0_1-ROADMAP.md)
and its [execution ledger](../goals/RM-V0_1-EXECUTION-STATUS.md) continue to
govern the single-Runner release.

The [Windows delivery Goal Train](../goals/RM-LRM-WINDOWS-DELIVERY-TRAIN-001.md)
records the current audit and sequences the remaining source, qualification,
and release work.

The Agent owns discovery, state, resource attribution and lifecycle decisions.
The CLI and desktop receive typed observations and outcomes over local IPC.
Start the desktop from cached state and run discovery on the Agent's schedule
or through an explicit request. Unverified observations remain visible with
their scope and reason.

## Backend first

- [ ] **Establish the source baseline.** Compare the LRM integration tip with the
  Owner's accepted desktop source. Identify the backend, presentation and
  packaging changes and the evidence that applies to each. Settle a focused
  integration path that preserves the accepted desktop behavior.
- [ ] **Make scheduled scans and source retries reliable.** Verify concurrent
  scan and retry ordering, persistence across restarts, prior cache
  compatibility, and cache write failure. Keep the latest full scan and each
  last retry as separately timestamped outcomes.
- [ ] **Publish the observation contract.** Define the inspected scope, observed
  time, verification counts and stable reasons for each discovery source.
  Keep SCM service state, Listener and Worker evidence, remote admission state,
  and sampled resources distinct. Include response fixtures for desktop and
  CLI consumers. Unknown evidence stays unknown and unavailable samples carry
  their freshness or coverage status.
- [ ] **Qualify exact per-Runner lifecycle operations.** Reuse the LRM Agent
  registry and typed commands. Exercise persisted intent, identity drift,
  connectivity loss, admission collisions, idle withdrawal, assignment races
  and busy drain in isolation. Prepare an Owner transaction for one exact test
  Runner. Verify natural job completion, final state readback and independent
  restoration under the applicable gates. [LRM contract](../goals/RM-LOCAL-RUNNER-MANAGER-001.md)

## Frontend after the Agent contract

- [ ] **Connect the desktop views.** Use the same Agent observations for
  the overview, Runner list, detail view and tray. Show scan scope and reason,
  separate full and retry timestamps, and navigate to the affected source or
  stable Runner key. Show resource sampling time and coverage.
- [ ] **Show requested and observed lifecycle states.** Present queued, draining,
  succeeded and refused outcomes from typed Agent results. Keep stale views
  marked through disconnect and reconnect. Present localized text for stable
  reasons without deriving authority from display strings.
- [ ] **Verify native Windows interaction.** Keep the accepted collapsible
  sidebar and Tauri tray behavior. Exercise left and right click, constrained
  work areas and DPI, keyboard focus, and 0, 1, 32 and 64 Runner fixture sets.
  Use one actual registered test Runner for real data and native interaction.
  Record startup from cache, tray opening and list/filter timing on the
  candidate. Use fixtures for fleet-size results.

## Packaging and release

- [ ] **Build a paired Agent and desktop candidate.** Bind both payloads and
  validation evidence to exact source and checksums. Verify clean install,
  upgrade, rollback, interrupted activation recovery and uninstall in
  isolation. Exercise Start Menu, per-user Startup, single Agent, single tray
  and launch without a console window.
- [ ] **Run an Owner-authorized workstation trial.** Install the verified
  candidate and complete at least 24 hours of ordinary use. Verify rollback
  before retiring predecessor installs whose ownership is proven.
- [ ] **Close out the scoped release.** Reconcile accepted evidence and known
  limits, then apply the selected release gate. Publication requires its
  own Owner decision.

## Subsequent versions

Follow the [product roadmap](roadmap.md) after the desktop baseline settles.
v0.2-B starts with measured Windows resource limits for an attributable Worker
tree and recovery tests. v0.3 adds richer evidence and automatic admission
policy. v0.4 starts opt-in multi-host inventory and eligible capacity.
Later backend and placement goals remain in the product roadmap.

The [desktop train](../goals/RM-LRM-WINDOWS-DESKTOP.md) sequences the work.
Its [first backend Goal](../goals/RM-LRM-SCAN-EVIDENCE-001.md) contains
the initial implementation and acceptance checklist.
