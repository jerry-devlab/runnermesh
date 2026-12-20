# RM-V04A-MESH-OBSERVATION-001 — first headless Hub and read-only Mesh

Status: **Source, CI and isolated candidate accepted** (PR #86, `main` `a3037dc364d44651aebceeb23c3acf13cbc81c30`, CI 50602570061; Node artifact 17356552497 and Hub artifact 17356386531). Real activation/deployment/enrollment unproven. Historical implementation contract below; next [first-use and managed deployment](RM-V04A-FIRST-USE-AND-DEPLOYMENT-001.md).

## Authoritative start and scope

Repository `jerry-devlab/runnermesh`, protected sole `main`.
Accepted rc.1 source baseline `8548ea262a0f495987928ed24a2b149f20c56057`
(PR #84; main CI 50517446776 PASS). Start at the containing planning PR merge
or verified compatible descendant; preceding main CI must be healthy before
merging. The optional [v0.3 live transaction](RM-V03-LIVE-ACTIVATION-001.md)
may be DEFERRED if preflight blocks and original runtime is healthy/untouched;
do not depend on real activation or elapsed trial. See [train](RM-V03-LIVE-AND-V04A-MESH-TRAIN-001.md),
[portfolio plan](RM-V03-V05-DELIVERY-PLAN.md), [ADR 0008](../docs/adr/0008-headless-mesh-monorepo.md),
[governance](../AGENTS.md), and [risk gates](../dev_governance_files/QUALITY_GATES.md).

One Implementer, clean separate owned worktree, feature branch
`feat/v04a-mesh-observation` or unique equivalent. Target `0.4.0-rc.1`.
6–10 h active target, 12 h hard cap; ordinary deterministic failure family
at most three materially distinct repairs. CI/Owner waits separately.
One settled focused implementation PR; no competing writers.

Allowed: root Agent/CLI/config/IPC/snapshot and narrowly associated identity
mapping tests; standalone Rust `hub/` crate and portable `crates/protocol/`
where warranted; existing Desktop Svelte/TS/Tauri; shared tests, docs/ledger,
active build/test/packaging workflows and version metadata; Linux Hub
packaging/service templates. Maintain existing root layout. No new source
repo, browser Web Console, major installer/workspace rewrite, new command
execution, actual infrastructure configuration or real node enrollment.
`PRODUCTION_MUTATION=false` throughout this source lane.

## G00 — protocol, identity, scope and privacy (P0)

- [ ] Inspect rc.1 `src/node_snapshot.rs`, `src/async_admission.rs`,
  registry and Desktop presentation. The internal coordinator key is
  (RegistrationScope, runner_id), whereas current snapshot/presentation
  associations can use runner_id alone. Treat this as a potential ambiguity,
  not a proven live failure. Prove same numeric ID in two registration
  scopes cannot cross-associate sync/readback or resource states, including
  Desktop mapping and exported rows; preserve runtime ownership gates.
- [ ] Define stable random node ID independent of hostname/session and local
  Runner identity. Use node-scoped stable opaque Runner key mapped using
  exact local registration identity (scope + runner ID or owned local key);
  persist/derive privately without exporting raw scope, repo/org names, raw
  paths, credential names or secrets. Test same numeric IDs across scopes,
  several nodes, session reconnect, aliases and identity restart.
- [ ] Define small portable typed wire schema/version and explicit adapter
  from authoritative local AgentSnapshot. Do not import Windows/Tauri
  into shared protocol or Hub. Retain existing rc.1 local IPC behavior
  where feasible; version and test compatibility/refusal for changed shape.
  Node identity/session epoch/sequence and Hub receipt time, Agent/version,
  host capability/power/activity, user mode, desired/actual admission,
  managed Runner reachability/busy/Worker evidence, resource capabilities,
  target/effective state and CPU/memory snapshot as supported. Unknown,
  unavailable, stale and zero are distinct. Do not implement P1 pressure
  inference/GPU as prerequisite; use existing observations or explicit
  unavailable fields. No claim of physical CI capacity from host online alone.
- [ ] Contract size/enum/version bounds, sanitized fields and max Runner
  counts; no hostnames by default (explicit non-sensitive display alias),
  raw scope/repo/paths/credential refs/window titles/input/process history,
  PAT, exact workflow data, or unbounded diagnostic strings. Local-only
  identity maps stay local; remote opaque IDs do not authorize control.
- [ ] Document threat model, auth/data retention, API compatibility and
  acceptance matrix. No speculative protocol repo or management/control API.

## G01 — pure headless Hub (P0)

- [ ] Standalone Rust/Axum HTTP JSON service, SQLite, dedicated config/data
  root with explicit ownership, migrations/versioning and durable restart
  recovery. Separate device registry/current snapshots/history; bounded
  request size, query limits, record count/storage and rate; finite retention
  (e.g. 24h–7d, document tested defaults), sample/coalesce history (e.g.
  60 sec) instead of persisting every heartbeat forever.
- [ ] Health/version/doctor, clear machine-readable CLI and ordinary service
  logs. No HTML routes, web assets, GUI, Node.js frontend, Windows APIs,
  actual remote control or public data endpoint. Health response minimal
  and non-identifying; any detailed data authenticated. Config validation
  and database permission/backup/restore guidance; temporary roots only.
- [ ] Proposed v1 API: health/version; authorized register; POST
  /api/v1/nodes/{id}/snapshot; GET /api/v1/nodes, /api/v1/nodes/{id},
  /api/v1/nodes/{id}/history. Bounded paging/history. Polling adequate;
  authenticated SSE is P1 only and not a delivery gate. Request freshness
  and received-at state never depend solely on client wall clock.

## G02 — authentication provisioning (P0)

- [ ] Node registration authorized by explicit administrator-local
  provisioning (e.g. one node-bound enrollment/bootstrap credential with
  one-use/expiry and revocation); no open self-registration or caller-chosen
  identity takeover. Separate per-node revocable write credential and
  management read-only credential; bind token-to-node identity/path, reject
  cross-node writes/read escalation, unknown/revoked/expired credentials.
  No global shared password or query-string credentials. Server stores
  credential verification material, not raw secrets in logs/DB/export.
  Generate high-entropy random secrets; protected OS storage on clients
  (or documented owner-only secret file on matching platform), no PAT reuse,
  no secrets in plaintext config, args, URLs, errors, telemetry or public fixtures.
- [ ] HTTPS/TLS validation required for non-loopback; no skip-cert-validation,
  no production insecure defaults. Bound loopback-only sandbox HTTP exception
  may be explicit, tested and unavailable for off-loopback endpoints; do not
  alter proxy, firewall, TLS or global trust. Service listens loopback by
  default or explicitly configured private interface; document TLS termination
  responsibilities at trusted boundary. Only synthetic credentials and
  localhost test endpoints this Goal. Do not create real credentials or
  contact private server/device.
- [ ] Authentication/authorization negative matrix: no auth, bad token,
  viewer cannot publish, node cannot read fleet or write another node,
  revoked token, replay/enrollment conflict, oversized/invalid payload,
  unsupported schema, no sensitive error/log output.

## G03 — opt-in Agent connector (P0)

- [ ] Bounded independent outbound connector; default disabled on fresh or
  legacy config. No change to existing local admission/resource decisions
  and no new node listener. Background sanitized snapshot publication with
  heartbeat (suggest 10–15s), bounded coalescing/retry with jitter/backoff,
  cancellation, timeouts and no IPC blocking; do not queue unbounded data.
- [ ] Authenticated session epoch/monotone sequence, reject stale/out-of-order
  replay; Hub-issued/verified session transition supersedes older sessions
  safely, handle restart/reconnect and clock skew. Receipt time drives
  freshness; e.g. mark stale after three missed heartbeats and offline after
  a documented threshold. Last-known data clearly stale, not fresh or
  available; disconnected local Agent continues safe local policy.
- [ ] Typed config/IPC settings, explicit enable/disable; no automatic
  registration or network writes from legacy upgrade. Local config
  preservation and credential ownership; synthetic opt-in/out, network loss,
  reconnect, Hub restart, no local Agent IPC coupling tests.

## G04 — aggregation and history (P0)

- [ ] UI/API distinguishes online/stale/offline/unknown, last receipt, actual
  Runner reachability/busy vs unknown, observed admission label and desired
  policy vs actual resource enforcement. Summaries of CPU/memory and
  active/available Runner counts only from credible fresh fields; excluded
  stale/unknown from positive eligibility, report unknown counts rather
  than false green. No scheduling or resource decisions on Hub.
- [ ] SQLite bounded history, pruning, update ordering, restart/restore and
  duplicate/session recovery. API validation and deterministic tests for
  lost/out-of-order snapshots, clock skew, stale/unknown and mixed identity.

## G05 — one Desktop and CLI (P0)

- [ ] Existing Desktop Local/Mesh navigation with unchanged local pages.
  Hub connection/read authorization configured independently of local node
  publish configuration. Mesh overview, devices list/filter, per-node detail,
  Runner summaries, resource/actual-vs-desired views, bounded history and
  health/status reason. Meaningful offline/stale/unsupported/error states,
  refresh/backoff, no fake zero/success. CN/EN, existing theme and reusable
  components. Management-only mode can read Mesh without local Agent;
  local mode/IPC remains separate. Store viewer credential securely; never
  expose to GUI renderer/logs and no actual remote command controls.
- [ ] CLI typed explicit local/Hub scope: hub health/version, nodes list and
  detail/history, setup/provisioning administration through authorized local
  Hub CLI. JSON and human-readable; no generic shell, remote mode/command/
  drain/upgrade, no separate TUI requirement. Local Agent/CLI still works
  without Hub and no Hub startup on Windows node by default.

## G06 — integration and evidence (P0)

- [ ] Test at least two isolated synthetic nodes plus viewer and headless
  Hub, distinct IDs and duplicate numeric Runner IDs across scopes; one
  offline/stale node, restart/reconnect, auth and replay rejection, retention,
  config migration and local IPC/Runner safety regression. Use owned temp DB,
  synthetic identities, test-local loopback only, no real Runner/labels,
  production credential, installed runtime or remote host mutation.
- [ ] Linux headless Hub compile/test/clippy and protocol tests; Windows
  Node, Desktop Svelte/TS/Tauri, fmt/clippy, existing workload regressions,
  package smoke and public privacy audit. Use existing local WSL only if
  already available and safe; otherwise hosted Ubuntu. Do not install WSL,
  alter host firewall, proxy or privileged config.
- [ ] Independent focused exact-head read-only review of new network trust,
  token handling, scope and persistence/concurrency. Necessary review and
  negative matrix must PASS; if reviewer unavailable report BLOCKED, not
  self-certified. No unnecessary historical re-audits or real workflow tests.

## G07 — independent artifacts and delivery

- [ ] Align active version/lockfiles/packaging to `0.4.0-rc.1`. Keep
  frozen historical RC workflow and existing paired Node safety contract.
  Add Linux x64 headless Hub artifact (independent executable, service
  template, config/doctor/README, data migration/backup/restore instructions,
  checksums/provenance; no frontend dependency). Linux ARM64 optional only
  when straightforward. Verify exact-target runtime smoke and package
  re-open/identity/health with sandbox data. Preserve rc.1 prior artifacts.
- [ ] Keep stable required CI Gate; code gates for Windows/Ubuntu, Hub
  Linux, shared protocol and synthetic integration. Test changed shared
  contracts on both. Avoid building Windows/Tauri for Hub-only Linux
  service; path optimization only when safe, no required check bypass.
- [ ] Document external lifecycle/deployment-manager compatibility,
  read-only inspect available supported contract if accessible; clearly
  distinguish packaging readiness from proven deployment compatibility.
  No actual service install/restart, public ingress or server deployment.
- [ ] Settle one candidate branch; local focused gates and independent
  review; open PR -> main, exact-head hosted CI passes; normal protected
  merge and read back main/healthy post-merge CI. Download exact main
  Node and Hub hosted artifacts; verify SHA-256, provenance and actual
  members; retain distinct paths, no local rebuild substitute. Update
  bilingual README, roadmap, ledger, protocol and operational docs with
  actual PASS/DEFERRED/UNPROVEN. No tag or release.
- [ ] Stop at source-tested/isolated Hub candidate ready; real deployment,
  multi-device enrollment and v0.4-B commands are separate Owner decisions.

## Risk vector and stop/receipt

CODE_CHANGED, TRAY_PRESENTATION_CHANGED where applicable,
USER_PERSISTENT_CONFIG_CHANGED, SECURITY_PRIVACY_CHANGED,
INSTALL_ACTIVATION_CHANGED / RELEASE_BOUNDARY for candidate packaging only,
PROBE_OR_POLICY_CHANGED and RUNNER_CONTROL_CHANGED only if scoped identity
adapter affects those contracts. Select C/V/P/R/S/I/X/L/D as actual diff
requires. No safety relaxation, no repeated v0.3 real qualification,
D1 and P1 pressure/GPU remain deferred unless separately approved.

Stop on conflicting main, unsafe boundary, trust/privacy regression,
unresolved review or required gate, hard cap, uncertain sandbox ownership,
or ineffective repeated repairs. Preserve valid output and latch blockers.
A safe v0.3 upgrade deferral is not a source failure. An unresolved actual
production drift is a whole-train stop.

Receipt: DISPOSITION; GOAL_ID; START_MAIN/FINAL_MAIN; PR/head; LOCAL_GATE;
SECURITY_REVIEW; CI_GATE (PR+main); NODE_ARTIFACT/HUB_ARTIFACT with version,
commit, channel, target, ID, checksums/provenance; QUALIFICATION
(synthetic vs real UNPROVEN); PRODUCTION_MUTATION=false (source lane);
ACTIVE_ENGINEERING_TIME; OWNER_ACTION/NEXT_GOAL. No private identifiers.
