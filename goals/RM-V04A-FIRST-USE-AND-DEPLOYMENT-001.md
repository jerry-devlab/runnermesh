# RM-V04A-FIRST-USE-AND-DEPLOYMENT-001 — first-use and operational closeout

Status: **Owner approved; plan only, not executed.** v0.4-A remains
observation-only. The implementation and isolated qualification of
`0.4.0-rc.1` are accepted; actual workstation activation and real Hub
deployment/enrollment are not.

## Baseline, authority and deliverables

- Product repository: `jerry-devlab/runnermesh`, protected `main`.
  Accepted source baseline `a3037dc364d44651aebceeb23c3acf13cbc81c30`,
  PR #86 exact head `28a728eeeba308134edf6f2927e284dcf6c7d026`,
  PR CI 50600923831, main CI 50602570061, both PASS. Start from the
  containing planning merge or verified compatible descendant.
- rc.1 exact-main hosted artifacts: Windows Node 17356552497, Linux x64
  Hub 17356386531. Preserve both and previous rollback assets. Use
  `0.4.0-rc.2` as the next candidate for source changes; download/verify
  exact post-merge main hosted Node and Hub artifacts, do not rebuild
  them locally for production. If no source changes prove necessary
  use the already accepted rc.1 explicitly, never invent a new version.
- Read [AGENTS](../AGENTS.md), [quality gates](../dev_governance_files/QUALITY_GATES.md),
  [execution ledger](RM-V0_1-EXECUTION-STATUS.md), [portfolio](RM-V03-V05-DELIVERY-PLAN.md),
  [ADR 0008](../docs/adr/0008-headless-mesh-monorepo.md),
  [Mesh protocol](../docs/mesh-v0.4a.md), [Hub operator guide](../packaging/linux-hub/README-HUB.md),
  and [JIT/JIC lifecycle handoff](RM-V04A-HUB-LIFECYCLE-HANDOFF.md).
- One active source Implementer in a clean separate owned worktree, one
  focused implementation PR and independently bound security review;
  existing history retained. Source lane 3–5 h target / 8 h cap.
  Deployment plan and isolated lifecycle rehearsal 1–2 h target.
  Approved live Hub and workstation transactions 2–3 h target.
  Aggregate active target 6–10 h, hard cap 14 h; record Owner/CI waits
  separately. Do not make calendar dogfood or blocked hosts hold
  accepted source. One substantive safe activation attempt per device.
- Phase A/B preparation authorized; Phase B real infrastructure
  effects require the exact JIT/JIC plan, independent host observations
  and separately recorded Owner admission. Phase C requires a concrete
  per-device plan/Owner admission; no implied authority over other
  hosts or Runner registrations. Phase D is Owner hands-on acceptance.
  Carry forward the rc.1 safe deferral; do NOT revisit the same unsafe
  stop precondition. No mandatory logout/reboot, forced quit, or broad
  real workflow qualification. Any unresolved production drift stops
  all effect lanes; do not mask it with a source PASS.

## A — first-use product closure (source and sandbox only)

### A00 — baseline audit and narrow delta

- [ ] Refresh remote main and prior CI; inspect current worktrees,
  exact local artifacts and installed state, without touching live
  Agent, Desktop, Runner registry, labels, credentials or startup.
- [ ] Audit actual registration/export paths in root CLI, Agent IPC,
  Desktop Rust backend, MeshPanel, mesh client/connector, and Hub API/DB.
  rc.1 has a register endpoint and a client method, but user-facing CLI
  offers observation and Desktop expects node-write credential reference
  plus session epoch. Prove or close the missing end-user enrollment
  path; don't reimplement the existing API.
- [ ] Inspect history pruning/caps, local CLI help, viewer refresh and
  Hub service/backup behavior; scope changes to concrete first-use,
  security, operability or state-contract gaps. Record baseline evidence
  and risk vector. No blanket refactor or reopening v0.3/v0.2.

### A01 — secure supported enrollment and viewer setup (P0)

- [ ] Provide documented product-supported onboarding via a native
  secure prompt / CLI and an understandable Desktop guided flow.
  Generate or reuse stable opaque node identity before minting its
  single-node, bounded-lifetime bootstrap on Hub. Explicit local admin
  provisioning remains required: no public open registration, shared
  credential or automatic enrollment. Node identity is not hostname.
- [ ] Consume bootstrap using existing verified TLS client; obtain
  node-bound write credential + epoch, save the credential via supported
  Windows Generic Credential API (compatible with existing ASCII/UTF-16LE
  decoding), save only reference and non-secret node config via supported
  interface. No manual bearer POST, manual epoch editing, or raw
  credential JSON in ordinary first use. Native secure entry / OS
  protected prompt and clipboard guidance if unavoidable; no token in
  WebView renderer, command args, environment, shell history, URLs,
  telemetry, logs, screenshots, transcripts or public test data.
  Agent remains disabled until explicit enable. Registration succeeds
  only after authenticated readback/receipt and local persistence; if
  vault/config failure follows server consumption, fail closed, clean up
  only owned partial local state, explain secure administrator
  revocation/reprovision recovery. Never silently retry a consumed token.
- [ ] Viewer setup independent of node publish, with native secure
  one-time import and protected reference, connection/auth/version
  check, management-only mode without local Agent, clear Chinese and
  English prompts, local disconnect, reauth/re-enroll and revoked/
  expired credential reasons. Viewer cannot register nodes or publish.
  Local disable/disconnect does not revoke shared remote state implicitly;
  authorized Hub admin can revoke exact node/token and reissue; make
  offline vs revocation vs local credential deletion clear.
- [ ] Test fake/synthetic secrets: first-time success, wrong ID/scope,
  expired/consumed bootstrap, failed vault/config write, re-register
  epoch and old token revocation, reconnect/clock skew, view-only
  access without Agent, old-config compatibility, no default network
  on upgrade. No real Hub secret or token material in source lane.

### A02 — operational UX and bounded data

- [ ] Keep existing Local/Mesh Desktop and CLI. Show connection status,
  actual receipt time/staleness and reason, node count vs available
  Runner capacity, per-node local mode/resource/Runner state, readable
  bounded history; disconnected and missing values must not be shown
  as zero or fresh. Clear non-secret credential reference and role.
  Minimal guided actions rather than a new settings system or Web UI.
- [ ] Keep configurable 30s heartbeat, 90s stale and 300s offline
  defaults unless measured reason to change. Current example 60s
  history sample, 168h age cap, 2000 rows/node is only ~33.3h at
  steady 1/min; material changes may sample more frequently. For the
  small-fleet first-use profile propose 7-day retention, 60s nominal
  sampling and a bounded cap with at least 10080 nominal points
  (e.g. 12000), bounded fleet size, documented earlier cap truncation
  and disk budget. Choose/validate effective config; show actual
  retention vs promise. Do not copy another product's policy wholesale.
- [ ] Audit and fix retention for idle/offline nodes: current insertion
  path prunes only the publishing node after recording history; verify
  expiration is enforced for non-publishing nodes using bounded
  maintenance/read policy including restart. Preserve latest last-known
  snapshot as explicitly stale/offline; history must obey age/row
  policy independently. Avoid unbounded scans, lock/IPC stall or
  claiming physical SQLite file shrink from logical pruning. Test
  retention, changed samples, max limits, DB/WAL growth, restart.

### A03 — Hub service and lifecycle readiness

- [ ] Default bind remains loopback, TLS validation mandatory
  off-loopback. Review server direct bind safety and documented proxy
  trust boundary; no direct plaintext public bearer endpoint,
  redirects, disable-certificate-validation or automatic trust changes.
- [ ] Standalone Linux x64 native service, external lifecycle manager
  authoritative, no self-updater. Inspect systemd stop behavior:
  `run_serve` currently waits on ctrl-c; implement/verify normal
  SIGTERM graceful stop and DB integrity. Safe consistent SQLite
  backup/restore through supported backup/checkpoint or proven clean
  stop; test WAL and retained credentials/metadata without exporting
  secrets. Status/health must distinguish a read-only probe from
  doctor/schema migration: no hidden mutation in external preflight.
- [ ] Create/adjust portable artifact layout, configuration template,
  unit and service lifecycle documentation to support versioned
  native binary ownership, explicit data/config root and health,
  compatibility, retention and recovery. Preserve independent Node
  paired package, historical frozen RC workflow and prior artifacts.
  No production host IDs, paths, routes, operational tokens or private
  policy payloads in public repo; generic example templates only.
- [ ] Qualify native systemd lifecycle and package in owned disposable
  Linux env or hosted CI if no safe local WSL; do not install WSL or
  mutate installed host. Isolated verification must demonstrate
  forward, stop/restart, compatible update/rollback and clean
  backup/restore. Refer to separate lifecycle handoff checklist.

### A04 — one exact candidate and review

- [ ] Focused regression, Windows + Ubuntu gates, protocol and Hub
  tests, desktop Rust/Svelte/TS, formatter/clippy, quality/public audit
  and synthetic two-node E2E through the actual supported onboarding
  entry point. Test native credential-write path with synthetic
  protected entries scoped to sandbox and cleaned up; no shared
  production credential touch. Reuse #86 evidence only for empty
  risk diffs, do not repeat historical real Runner tests.
- [ ] Independent non-author exact-head read-only review of enrollment,
  vault/persistence, TLS/authorization, retention and lifecycle deltas.
  Review negative cases and regressions; unavailable review is BLOCKED
  (not self-certified). Repair at most three materially distinct
  attempts per failure family. Align active version metadata to rc.2
  if source changed; settled branch -> PR -> protected merge after
  exact CI PASS; verify post-merge main CI and source tree.
- [ ] Download/check identity/provenance/SHA-256/contents and isolated
  smoke of exact main paired Windows Node and Linux x64 Hub, retain
  artifacts separately. Record actual test/qualification boundaries;
  update bilingual README/roadmap/ledger/status. No tags or Releases.
  Deliver source candidate even if production gates block.

## B — approved infrastructure onboarding and guarded Hub deployment

### B00 — read-only target and contract inspection

- [ ] Use only Owner-approved access route for intended Linux server.
  Read matching installed JIT Core, active JIC selection and service
  help, not assumptions based on source main. Inventory existing
  service health and listener/ingress/route/port ownership, OS/arch,
  resource headroom, deployment-policy paths, backup capabilities
  and whether a new native service lifecycle is supported.
- [ ] Follow [lifecycle handoff](RM-V04A-HUB-LIFECYCLE-HANDOFF.md):
  choose independent native systemd service under managed policy;
  use protected artifact admission, service-specific inventory and
  lifecycle declarations, explicit TLS route and no-key Owner mode
  only if supported by active policy. Prepare exact proposal &
  rollback; no production install, DNS, proxy, firewall, credential
  provisioning, JIT/JIC config mutation or cross-repo PR until
  concrete Owner admission. Do not change Core to make it work.
- [ ] If JIT/JIC cannot accept the service without broad platform changes,
  report BLOCKED_CONTRACT and retain isolated candidate. Separate
  deployment prep from functional service acceptance. Headscale
  remains deferred; no Tailscale dependency or overlay setup.

### B01 — one concrete Owner gate

- [ ] Submit a single private admission packet with target, installed
  Core and active JIC digest, source version/artifact/sha, binding to
  service-specific definition/instance/install/release policy and
  prepared JIC changes, exact native install/dry-run plan, plan
  digests, route/TLS ownership and health, existing services baseline,
  operator identity/validity, data/backup/restore/recover and no-impact
  proof. Identify new ingress/DNS/cert change separately if needed.
  No existing listener or shared service restart. If no safe
  alternative to modifying/restarting a shared service, block.
- [ ] Owner approves exact new service and any explicitly scoped
  JIC/ingress effects under installed policy. This planning PR is
  NOT actual production admission and does not grant arbitrary remote
  access. Record approval privately. Any changed plan/prestate needs
  refreshed approval. No other JIT/JIC policy, Core, fleet, routes,
  services, infrastructure, key/signing or trust changes.
- [ ] Complete only authorized narrowly scoped JIC proposal/PR,
  CI+normal protected merge and exact admitted snapshot selection
  using supported current JIT mechanism. Re-preview provider plan.
  Execute single Hub-only managed install; preserve existing services.
  If source can prepare multiple routes, select only approved one,
  never widen reachability. No direct manual package/systemd/DB/ingress
  writes bypassing JIT/JIC.

### B02 — prove actual operational closure

- [ ] Verify installed executable exact commit/version/hash,
  unprivileged runtime, unit and health at approved route, correct
  loopback listener, authenticated read-only API and denied negative
  cases, TLS trust through actual Windows client. Independent readback
  of existing service health, process/workload identities, listeners,
  route/TLS behavior and unrelated persistent objects. Unexplained
  drift -> stop/recover the owned Hub-only effect; do not attempt
  to repair or restart neighbors. Preserve state and receipts.
- [ ] Validate supported local-report/reconcile when applicable,
  JIT visible service, `service upgrade <id> --dry-run` current /
  allowed initial candidate with complete policy and no missing
  upgrade adapter. Managed native-file artifact, normal version update
  policy default on-demand, no auto-updates or actual upgrade loop.
  Prove Hub backup/restore and rollback in isolated copy or approved
  Hub-only window; no destructive production test required. Record
  exact operation IDs, active JIC/source/provenance, report classification
  and independent no-interference evidence privately.
- [ ] If B02 fails, use only applicable admitted recovery/uninstall/
  rollback and respect data custody, show restore proof. No forced
  global rollback or shared service changes. Ambiguous recovery
  blocks subsequent effects.

## C — Node activation and sequential live enrollment

### C00 — per-device safe preflight and Owner approval

- [ ] Start with the designated development workstation; later other
  Owner-selected workstations individually. Read actual Agent/IPC,
  installed slot/version/hash, Startup, registry/config, Worker,
  independent authorized Runner status and admitted labels/active
  runs; protect non-secret backup and existing rollback slots.
  v0.3 activation was deferred due global drain UNKNOWN; old version
  may be running. Do NOT infer Drained from zero local Worker,
  disable/alter external service Runner, force-stop, edit metadata,
  or bypass product activation. No actual Runner enrollment/label
  writes, workflow dispatch or new GitHub credentials.
- [ ] Direct upgrade from actual installed baseline (rc.7 if still
  active) to exact rc.2; no traversal through intervening candidates.
  If already idle, verify locks/IPC/official helper prerequisites.
  If active, use only supported drain/exit when achieved condition
  proven. When known blocked, record DEFERRED_SAFE_PRECONDITION;
  do not stage/startup-change/stop merely to test. An optional
  separately approved future normal cold maintenance window can
  preserve and restore autostart with verified official commands;
  Owner controls any planned sign-out/restart. No demand to reboot.
  If activation blocked, a management-only Desktop in owned sandbox/
  distinct install root can prove read access without disrupting
  existing Agent/tray; never launch duplicate incompatible tray or
  service against live runtime. Block if isolation is not supported.
- [ ] Owner authorizes one exact candidate per-device activation and
  Mesh enrollment with only new Hub credentials and scoped settings.
  Other workstations use separately authorized local execution and
  local preflight; no inferred cross-host permissions or remote shell.
  Prepare handoff prompts/receipts for those not reachable; only
  actual observed enrollment counts.

### C01 — one safe activation and secure first-use per admitted device

- [ ] Use verified paired Node helper/official activation, preserve
  prestate and rollback, restore only intended user autostart, single
  Agent/Desktop/tray, IPC/doctor, old configuration semantics and
  local policy/resource opt-in default unchanged. Check actual
  version/provenance and integrity. A blocked node does not invalidate
  successful other nodes or source.
- [ ] Via B02 healthy Hub, admin provisions one bounded one-use
  bootstrap bound to opaque device ID, approved display alias and
  separate least-privilege viewer where needed; local Owner-only
  secure import/onboarding, no PAT reuse. Verify secure persistence,
  explicit Mesh enable, actual initial snapshot/sequence/heartbeat
  via independent Hub read, connected Desktop/CLI with separate
  viewer role. No GitHub label/control operations or sending
  hostnames/raw scope/paths/credentials. Test graceful reconnect
  through product disconnect/reconnect on this node if safe,
  not global outage; no task dispatch, resource enforcement change
  or active Worker interference. Natural offline/stale can be
  observed when available; isolated proof for disruptive cases.
- [ ] Verify local policy/IPC unaffected, actual fresh/unknown/
  observed values and existing Runner/Startup/config preservation
  except intended version and Mesh settings. Leave healthy actual
  node enrolled for ordinary use if Owner approves. If fail, disable
  own publisher, revoke only new token/node as indicated and
  recover supported installation if safe; show restore status.
  No repeated unsafe attempts. Record authorized persistent changes
  separately per node (source lane remains non-production).

## D — Owner first-use acceptance and stop

- [ ] On existing Desktop Mesh, Owner inspects actual node list,
  overview/detail, CPU/memory, Runner reachability/busy, observed
  admission and resource state, last receipt and bounded history.
  Read-only view works with no local Agent (isolated evidence or
  observed usage), role UX CN/EN, connection and reconnect.
  Hub remains headless. Do not claim remote actions supported.
- [ ] Owner hands-on acceptance, report exact real nodes verified
  vs pending, display/UX issues vs blocked safe prerequisite.
  No waiting 24h, no artificial workload or forced reboot.
  Successful live Hub/one-node proof does not imply full fleet PASS.
  Distinguish source PASS, managed lifecycle PASS, TLS PASS,
  per-node live activation/enrollment PASS and final Owner acceptance.
- [ ] Record remaining real v0.3/v0.2 qualifications honestly.
  `P1_PRESSURE_GPU`, `D1_CROSS_CONTROLLER_HANDOFF`,
  Headscale, v0.4-B and v0.5 remain deferred/not started.
  No public tag/Release; next Goal is Owner decision after experience,
  never automatically start remote control.

## Acceptance and receipt

Fixed denominator: A00–A04, B00–B02, C00–C01, D. Each gate
PASS/FAIL/BLOCKED/UNPROVEN/N/A with evidence; record Owner waiting
separately. No skipping or changing denominator to claim full PASS.
Per-device and production effects are independent. Suggested result:
`SOURCE_CANDIDATE_READY` if A passes but live gates await approval;
`CLOSED_WITH_DOCUMENTED_HOLDS` if safe blockers remain;
`CLOSED_OPERATIONAL` only with actual managed Hub, intended node
acceptance, no-interference and Owner experience proof.

Risk vector: CODE_CHANGED, SECURITY_PRIVACY_CHANGED,
USER_PERSISTENT_CONFIG_CHANGED, TRAY_PRESENTATION_CHANGED as applicable,
INSTALL_ACTIVATION_CHANGED/RELEASE_BOUNDARY for artifacts and authorized
activation only. PROBE_OR_POLICY_CHANGED and RUNNER_CONTROL_CHANGED stay
false unless proven scoped fix demands risk review (no real mutations).
Select actual C/V/P/R/S/I/X/L/D gates via QUALITY_GATES. Record PR/head,
PR and main CI, Node/Hub version/artifact/checksum, local and independent
review results, JIT/JIC contract/preview/admission/operation receipts,
Hub health/data/TLS/upgrade plan, non-interference, each node activation/
enrollment/restore, Owner acceptance, production mutation per lane,
engineering time, blocker/next safe action. Private reports never
include secrets; public ledger only sanitized outcomes.
