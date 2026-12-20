# RM-V03-INTELLIGENT-LOCAL-POLICY-001

Status: **Source and isolated candidate acceptance complete** (PR #84, `main` `8548ea262a0f495987928ed24a2b149f20c56057`, PR CI 50516475774, main CI 50517446776; hosted artifact 17322046960). P1 pressure/GPU deferred, v0.3 live activation/dogfood unproven. The historical checklist below retains its original execution contract, not a request to rerun it. Next: [bounded live activation and v0.4-A source train](RM-V03-LIVE-AND-V04A-MESH-TRAIN-001.md).

## Start and scope

Repository: `jerry-devlab/runnermesh`, sole product `main`.
Baseline: `0.2.0-rc.7` accepted by PR #82, main
`2b1e3d62d88b09cad70cd717f363df5c5de333d0`, post-merge hosted CI
50498803322 PASS. Use the verified containing roadmap PR merge as starting
main; fetch and verify any subsequent descendant, inspect any intervening
changes and stop for a materially conflicting baseline. No assumption that
historic local PIDs or installed files are still current.

One Implementer, one dedicated owned worktree, branch
`feat/v03-intelligent-local-policy` (or equivalent non-colliding name).
Do not reset/clean foreign work or activate development builds. Follow
[AGENTS](../AGENTS.md), [QUALITY_GATES](../dev_governance_files/QUALITY_GATES.md),
[ledger](RM-V0_1-EXECUTION-STATUS.md), [delivery plan](RM-V03-V05-DELIVERY-PLAN.md)
and [ADR 0007](../docs/adr/0007-windows-native-resource-control.md).
Active-time target 6–10 h, hard cap 12 h, at most three materially distinct
repair cycles per deterministic failure family. Do not consume budget to
make repeated identical test/CI attempts; latch unchanged blockers.

Allowed changes: existing Rust probe/process/session/power/observation,
policy/config/Agent/IPC/CLI/resource policy integration and their focused
tests; Desktop Svelte/TS/Tauri typed bridge and localization, product docs
and ledger; version identity/lockfiles, Windows paired packaging inputs
and active CI version references only as necessary for 0.3.0-rc.1. Small
pure typed local snapshot module if needed. Inspect actual modules; don't
move whole crates or rewrite installers. No v0.4 Hub or remote networking.

## G00 — Baseline (read-only host preflight)

- [ ] Verify repository identity, clean/owned files, exact remote main,
  prior CI Gate, current status and product version. Read running installed
  status conservatively; if IPC unavailable note it, do not restart.
- [ ] Map current ProbeSnapshot/AgentSnapshot/AgentCommand, Auto Lite,
  resource policy, config and tests, current timing and Win32 capabilities.
  Check rc.7 protected defaults and known partial live evidence.
- [ ] Record planned changed-risk vector and applicable risk gate matrix.
  Keep private machine identifiers and raw logs outside the public repository.

## G01 — Windows observability (P0)

- [ ] Normalize user idle/activity and foreground/owned-session app identity;
  handle unavailable image or session, locked session, sleep/resume and
  stale/invalid evidence. Use monotonic lifetime/freshness where possible;
  fresh observations after resume; disabled is distinct from Unknown.
- [ ] Keep Steam support and add configurable non-Steam exact process rules:
  foreground vs any-running, optional high-performance category, explicit
  matching semantics, no guessing from GPU/CPU alone. Avoid launching games
  or inspecting private titles/input; do not enumerate unrelated secrets.
- [ ] AC/Battery state and remaining charge where supported; explicit
  Unknown/Unavailable on errors. Optionally P1 read-only CPU/memory pressure
  with attribution and GPU evidence if cheap/supportable; no mandatory GPU.
- [ ] Deterministic observation fixtures and one bounded Windows read-only
  probe proof using isolated benign processes; simulated lock/resume tests
  rather than requiring real sign-out/reboot.

## G02 — Intelligent automatic policy (P0)

- [ ] Pure stateful/deterministic policy over normalized evidence with fake
  clock. Classify Idle, Productive, Gaming, optional HighPerformance,
  Unknown; independent power, pressure and session context. Preserve user
  mode Auto while reporting effective context and policy.
- [ ] Preserve hard safety, Zen/maintenance, explicit per-Runner disable and
  manual-mode precedence according to existing contracts. ForceCI must not
  override hard safety; explicitly document battery protection and manual
  override semantics. Unknown or stale evidence must not enable admission.
  Preserve honest global Unknown/Drain semantics and external Service
  OBSERVE_ONLY; do not modify A-like mixed-identity targets.
- [ ] Fast protection (initial debounce suggestion 2–5 s), slower verified
  Idle re-admission (initial suggestion 5 min), game-exit cooldown
  (suggestion 30–60 s); bounded settings, fake-clock boundary and no-flap
  tests. Lock alone is not proof of idle; on resume wait for fresh evidence.
  Pressure must not oscillate from CI's self-load; if attribution is not
  reliable use conservative one-way protection or defer P1.
- [ ] Admission desired/achieved and resource desired/effective remain
  independent. Reuse existing constrain/withdraw/natural-drain executors,
  no KILL_ON_JOB_CLOSE, no normal Worker signals, never label false
  ENFORCED/DRAINED. Keep process-evidence identity and ownership refusal.
- [ ] Use backward-compatible validated config, default resource control
  enabled=false on fresh/legacy configs. New enhanced Auto policy must be
  opt-in (legacy Auto Lite retained until explicitly switched) and reversible;
  no silent extra resource writes. Illustrative editable defaults:
  Idle unlimited/normal, Work 50%/below-normal, Gaming 20%/idle/EcoQoS,
  battery 30%/below-normal/EcoQoS, Zen existing preset; high-performance
  if enabled can reuse a stricter existing profile. On entering ordinary
  protection withdraw new admission and let active work finish naturally.
  Do not introduce hard-memory limits or assume GPU cap support.
- [ ] Table tests for precedence, stale, Unknown/Unavailable/suspended,
  transitions, disabled policy, manual modes, mixed identity and old config;
  prove active resource policy doesn't re-add admission. Preserve old
  meaningful presets and restoration semantics.

## G03 — Desktop automatic policy (P0)

- [ ] In existing Svelte/Tauri Desktop add Auto Policy settings separated
  from current Resource Policy. Typed IPC bridge only; never let UI own
  execution state. Edit activity thresholds, app rules, opt-in, battery
  constraints, reasonable validation and preview/dry-run using shared
  semantics; retain drafts on rejection and no false success.
- [ ] Display selected mode, effective activity/profile, evidence freshness,
  reason codes, desired admission vs actual label readback, target resource
  vs effective kernel-state, observed unsupported/degraded/disabled status.
  Existing resource master switch and per-runner controls stay separate.
- [ ] Bounded local redacted decision/transition history (e.g. 100 items),
  not raw keystrokes/window titles/full process histories. CN/EN and no
  localized protocol keys. Screenshots and representative isolated desktop
  proof; no changes to installed runtime/tray.

## G04 — Runtime responsiveness and future boundary (P0)

- [ ] Examine actual IPC timeout failure mechanism. Bound GitHub I/O away
  from local observation/read/decision and resource handling where needed;
  no arbitrary event-loop or transport rewrite. Coalesce duplicate
  desired actions, revision-aware reconcile and independently read back
  actual label state. Stale completion must not restore obsolete admission;
  pending/failed/stale/observed semantics stay honest. Bound queue/retry.
- [ ] Fake delayed/network failure transport tests: observe/IPC/resource
  decisions responsive; newer safety intent wins; no stale or duplicate
  ad/withdraw loop. Preserve per-runner isolation and fail-closed global
  drain. Reuse existing transport and ownership checks.
- [ ] Organize a small, portable local NodeSnapshot DTO boundary for future
  Hub: schema/Agent version, non-sensitive node summary, activity/power,
  selected/effective policy, Runner summaries, desired/observed admission
  and resources, health, observation time. Avoid remote identity/credential
  provisioning, sockets, server routes and speculative protocol crate
  migration. Local IPC backward-compat assessed explicitly; redact private
  host paths, user titles and secrets in export adapters.

## G05 — Candidate, review, PR, handoff

- [ ] Set coherent candidate version `0.3.0-rc.1` across active manifests,
  packaging, lockfiles, active CI and first-use docs. Preserve historical
  version fixtures and frozen historical release workflow unless separately
  authorized. Validate actual active packaging path; no tag or public Release.
- [ ] Focused root Rust tests, fmt, Clippy, Desktop Tauri/Svelte/TS tests/check
  and build, existing resource/ownership regressions, privacy audit and
  relevant quality tooling. Test config migration/round-trip/failed validation
  and sandbox paired install/upgrade/rollback only for changed compatibility
  risk using official tooling; never production. Windows benign isolated
  load or platform read-only proof where necessary; do not replay real
  qualification, historical failure, or force sign-out/reboot. Any actual
  Runner/PAT/label/workflow live proof is deferred to a new Owner transaction.
- [ ] One concentrated independent read-only delta review for changed
  concurrency, persistent config and privacy/runner-control risk according
  to quality policy. Review exact settled source head, correct material
  findings, bounded delta review if needed. If review unavailable, record
  BLOCKED/UNPROVEN for required gate; never claim self-review independent.
- [ ] Push/open one settled implementation PR to main; required hosted
  Windows/Ubuntu code CI and paired RC package evidence PASS. No bypassing
  checks/branch protection. Merge only exact accepted head with all
  applicable required gates, preceding main healthy; read back main SHA,
  verify post-merge main CI before accepting delivery.
- [ ] Retrieve hosted 0.3.0-rc.1 paired artifact from exact accepted main
  build, independent SHA-256, provenance version/commit/channel/target,
  helper identity and verify, dist/inner binary consistency. Do not rebuild
  locally as substitute. Preserve older artifacts and rollback slots.
- [ ] Update decision-relevant public docs, ledger, bilingual README/first
  use guidance and local private evidence/report with actual pass/limits.
  Stop at candidate ready for Owner review; no live activation/test or
  public publication. Compare all scope-gates distinctly; qualification
  remains UNPROVEN where not actually measured.

## Risk vector and selected gates

CODE_CHANGED, PROBE_OR_POLICY_CHANGED, TRAY_PRESENTATION_CHANGED (Desktop
presentation equivalent as applicable), RUNNER_CONTROL_CHANGED,
USER_PERSISTENT_CONFIG_CHANGED, SECURITY_PRIVACY_CHANGED; candidate
INSTALL_ACTIVATION_CHANGED and RELEASE_BOUNDARY only to the extent of
version/package/config compatibility proof, never a production release.
Select C/P/R/S/V/X/I/L/D as applicable per actual delta; record N/A or accepted
reuse only for genuinely unchanged risk surfaces. No generic full-history
audit. A new real-runner or installation claim requires separate authority.

## Hard non-goals / authority

`PRODUCTION_MUTATION=false`. Preserve D1_DEFERRED, no cross-controller
handoff, no legacy bind, no manual metadata edits, no secret access, no
temporarily bypassed safety, no real Runner launch/stop/label/credential
changes, no force-kill, no autostart/installed root changes, no sign-out/
restart, no remote host operation, no Hub crate/network endpoint, no release,
no tags or branch protection changes. Ordinary source commits/PR/normal
protected merge and synthetic sandbox are permitted. Do not follow stale
historical Owner gates or requalify v0.2 on this authority.

Stop on contradictory remote base, unsafe/unowned test boundary, required
gate failure after bounded repair, independent review blocker, evidence
contradiction or hard cap. Preserve safe outputs and truthful disposition.
Skip/defer P1 with reason; do not block P0 on optional natural dogfood elapsed
time. Next safe Goal is Owner review of candidate / separate activation
decision; v0.4-A implementation requires the next explicit source Goal.

## Compact final receipt

Record DISPOSITION, GOAL_ID, START_MAIN, FINAL_MAIN, PR, CANDIDATE_HEAD,
LOCAL_GATE, CI_GATE (PR + main), SECURITY_REVIEW, CANDIDATE_ARTIFACT (exact
identity + checksum/provenance receipt), QUALIFICATION (specific tested and
unproven cases), PRODUCTION_MUTATION=false, ACTIVE_ENGINEERING_TIME,
OWNER_ACTION, NEXT_GOAL. Private paths/host identities remain in private
evidence only. Do not report planned or partial results as complete real
qualification.
