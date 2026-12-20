# RunnerMesh v0.3–v0.5 delivery roadmap and development checklist

Status: **Owner-approved roadmap; v0.3 and v0.4-A source accepted; v0.4-A first-use & managed deployment closeout next; v0.4-B/v0.5 deferred pending real experience.**
Baseline: authoritative product `main` at `a3037dc364d44651aebceeb23c3acf13cbc81c30` (0.4.0-rc.1, PR #86; main CI 50602570061 PASS). Start the [next closeout train](RM-V04A-FIRST-USE-AND-DEPLOYMENT-001.md) from its containing protected planning merge; verify current main rather than assuming a historical SHA.

This plan supersedes the v0.3–v0.5 scheduling and estimate portions of the
[historical portfolio plan](RM-END-TO-END-DELIVERY-PLAN.md). v0.1 safety
contracts and D1 deferred work remain unchanged. See [public roadmap](../docs/roadmap.md),
[execution ledger](RM-V0_1-EXECUTION-STATUS.md), [ADR 0007](../docs/adr/0007-windows-native-resource-control.md),
and [ADR 0008](../docs/adr/0008-headless-mesh-monorepo.md).

## Delivery sequence

| Goal | Target | Source scope / exit | Active estimate |
|---|---|---|---:|
| RM-V03-INTELLIGENT-LOCAL-POLICY-001 | 0.3.0-rc.1 | Source accepted, P1 deferred; exact candidate verified | completed |
| [RM-V03-LIVE-ACTIVATION-001](RM-V03-LIVE-ACTIVATION-001.md) | 0.3.0-rc.1 | Safely deferred without mutation; do not repeat the same blocked precondition | complete (deferred) |
| [RM-V04A-MESH-OBSERVATION-001](RM-V04A-MESH-OBSERVATION-001.md) | 0.4.0-rc.1 | Source accepted; exact dual hosted candidates and isolated evidence | complete |
| [RM-V04A-FIRST-USE-AND-DEPLOYMENT-001](RM-V04A-FIRST-USE-AND-DEPLOYMENT-001.md) | 0.4.0-rc.2 | Secure first use, managed Hub lifecycle and guarded real deployment / enrollment | 6–10 h active; 14 h cap |
| RM-V04B-MESH-REMOTE-MANAGEMENT-001 | later 0.4.0 candidate | Typed authorized remote intents, receipts, Hub package and deployment readiness | 4–8 h |
| RM-V05-MESH-CAPACITY-ORCHESTRATION-001 | v0.5 | Design and tests for bounded capacity coordination after real v0.4 use | re-estimate later |

The 16–28 h estimate for v0.3–v0.4 is indicative active engineering time,
not elapsed dogfood, Owner wait time or production qualification guarantees.
Re-estimate at each boundary rather than forcing a version to meet a budget.
v0.6–v1.0 retain the long-range public roadmap; they are not in this train.

## Product and deployment boundaries

One monorepo: retain current `src/`, `desktop/`, `packaging/`, `tests/`,
`docs/` and `goals/`; future `hub/` is a separate Rust executable and
`crates/protocol/` may hold portable DTOs. No second source repo or Web
Console. Desktop presents Local and Mesh views, including management-only
mode. Node-only, headless Node, Hub-only and optional co-located roles may
be built/deployed independently. The Hub is a pure headless service + API,
with SQLite and CLI diagnostics. Node runtime does not depend on Hub.
Use one product version per candidate and a distinct wire schema/version;
compatible components may be upgraded independently. No dependency of Hub
on Windows resource control or Tauri. No remote arbitrary Shell or PAT
collection. GitHub remains scheduler.

## v0.3: intelligent local policy (source acceptance complete)

The executable Goal is [RM-V03-INTELLIGENT-LOCAL-POLICY-001](RM-V03-INTELLIGENT-LOCAL-POLICY-001.md).
P0 source/CI/isolated acceptance: PR #84 and exact main hosted CI 50517446776; P1 pressure/GPU deferred. The historical checklist is closed for source scope, not a claim of live qualification.

- [x] G00: refresh main, prior CI, read-only host safety, rc.7 and current strategy/config/probe/IPC map, risk vector and isolated worktree.
- [x] G01: typed normalized user activity, foreground app, Steam and user-defined non-Steam rules, AC/battery, session lock/unlock and resume/freshness.
- [x] G02: pure deterministic activity classifier, precedence, hysteresis, cooldown, goal admission vs resource profile separated; conservative unknown and pressure semantics; enhanced-policy opt-in/migration.
- [x] G03: Desktop automatic policy settings, custom rules, mode/decision/effective outcomes/reasons, bounded redacted event history, local dry-run simulation, CN/EN.
- [x] G04: local decision and resource response not stalled by GitHub I/O; bounded reconcile/coalescing, revision-aware stale response, typed local node snapshot boundary.
- [x] G05: focused tests, independent changed-risk review, public privacy audit, protected-main PR, hosted full code CI and verified immutable paired candidate; update ledger/notes, stop before real activation.

P0: reliable activity, foreground/game, power, session freshness, deterministic
Auto, config/UI and IPC reliability. P1 only when low-cost and defensible:
read-only GPU observation, attribution-aware CPU/memory pressure, extra
high-performance app categorization. GPU cap, ordinary hard-memory cap,
privilege escalation, machine-learning classifier and server work excluded.
Defaults are recommendations, not measurements or mandatory new restrictions.
Existing user configuration shall not silently opt in to enhanced policy or
resource writes.

## v0.4-A: Mesh observation (source acceptance complete)

Source/CI/isolated acceptance: PR #86, main CI 50602570061, Node artifact 17356552497 and Hub artifact 17356386531. Checklist closed for source scope only; no real Hub deployment or multi-device qualification. The historical checklist is not a request to rerun it.

Historical source contract: [RM-V04A-MESH-OBSERVATION-001](RM-V04A-MESH-OBSERVATION-001.md). It adds exact scoped Runner identity association and stable opaque node/Runner identity, same numeric ID across scopes regression, versioned schema, explicit auth/retention bounds and independent artifacts. The [optional live transaction](RM-V03-LIVE-ACTIVATION-001.md) may safely defer without blocking source if the prestate is healthy; unresolved post-mutation drift stops the train.

- [x] G00: freeze ADR 0008 scope; define portable versioned schema, size/scope limits, identity/capability/health, session epoch/sequence and received-at freshness; compatibility fixtures; avoid moving existing source.
- [x] G01: standalone Rust/Axum Hub and SQLite schema/migrations, explicit service/data directories, bounded storage and retention, health/version/doctor, restart recovery.
- [x] G02: credential provisioning/register/revoke, independent node identity, per-node revocable authentication and separate management client read permission; approved trust boundary, deny cross-node writes and unauthenticated data access.
- [x] G03: Agent opt-in Hub connector over outbound HTTPS; local policy remains functional offline; heartbeat, retry/backoff, coalesced sanitized snapshot, stale/offline/reconnect/restart and clock-skew tests. No real network or credential configuration by default.
- [x] G04: aggregate live/stale/unknown per-node Runner availability, activity, CPU/memory, desired/effective profiles and capabilities; bounded history. Do not equate online with eligible. REST first; authenticated SSE optional.
- [x] G05: single Desktop Local/Mesh views; Hub connection settings, node list/detail, aggregate resource/Runner state and finite history; read-only management-only client with no local Agent, typed local-vs-remote scope; Chinese/English; CLI hub health/nodes/details.
- [x] G06: build/test Node + Hub independently; Windows synthetic Agent, Linux Hub, protocol compatibility, simulated multi-node fixture, reconnect, rejected auth, malformed/versioned payload, privacy, data recovery. No Web Console.
- [x] G07: verifiable Linux headless package with checksum, provenance, service/config/data/backup/restore guidance and deployment-manager-compatible contract, one protected-main PR/hosted CI. Phase ends with candidate readiness; real deployment and actual nodes require fresh Owner authorization.

Initial API contract (see actual implementation in [Mesh protocol](../docs/mesh-v0.4a.md); optional features are not assumed implemented): GET /api/v1/health;
POST /api/v1/nodes/register (authorized provisioning, not open enrollment);
POST /api/v1/nodes/{id}/snapshot; GET /api/v1/nodes;
GET /api/v1/nodes/{id}; GET /api/v1/nodes/{id}/history; optional
authenticated GET /api/v1/events. Validate bound identity and supported
schema. Hostname is a display alias, not identity. Use receive time for
presence with session/sequence checks; never infer fresh state from a
client clock or stale cached packet. Versioned sanitized DTOs must not leak
real paths, raw app titles, full process lists, secrets or workflow content.
Reference defaults (adjust at design): 10–15 s heartbeat, stale after three
missed intervals, bounded rate/size/retention. Distinguish collector online
from Runner reachability and eligible capacity.

## v0.4-A: first-use and managed deployment (approved next train)

- [ ] A00–A04: close concrete secure registration, viewer setup, bounded retention and native lifecycle gaps; exact next dual candidate, targeted independent review and CI.
- [ ] B00–B02: inspect installed JIT/JIC policy, prepare private isolated native Hub deployment plan and separately admit exact target changes; no impact on existing services, no overlay/Headscale work.
- [ ] C00–C01: one safe activation and secure enrollment per individually authorized device; direct current-to-candidate upgrade, safe deferral permitted.
- [ ] D: Owner first-use of the single Desktop Mesh; report actual evidence and holds before any v0.4-B work.

See [full checklist](RM-V04A-FIRST-USE-AND-DEPLOYMENT-001.md) and [lifecycle handoff](RM-V04A-HUB-LIFECYCLE-HANDOFF.md). Source-only acceptance and deployment readiness do not imply production acceptance. Keep existing infrastructure unaffected and no public release.

## v0.4-B: remote management (planned, independent future Goal)

- [ ] G00: define explicit local authorization/opt-out, separate node vs read-only vs manage credentials; trust threat review; no public browser UI.
- [ ] G01: versioned typed allowlist for mode, resource opt-in/profile, suspend admission and natural drain request. Target node, unique command ID, TTL, expected policy revision; routing scope and idempotency. Never transport GitHub PAT.
- [ ] G02: authenticated Hub command storage/polling, durable pending/accepted/rejected/expired/result state, retry/expiry and bounded audit, no arbitrary execution. Proposed routes POST /api/v1/nodes/{id}/commands, GET /api/v1/nodes/{id}/commands/pending, POST /api/v1/nodes/{id}/receipts.
- [ ] G03: Agent verifies target, authorization, local consent, freshness, policy revision and safety. Deduplicate commands; reject stale/expired/unauthorized intent; local authority prevails; remote intent is not achieved state. Do not replay expired commands after reconnect or weaken exact Runner eligibility.
- [ ] G04: Desktop and CLI manage authorized nodes; clearly distinguish requested/pending/applied/failed/observed/stale, local and remote controls; default no remote control. No browser GUI.
- [ ] G05: record redacted receipts, command ID/scope/result/reason, reconcile actual observed results, disconnect/recovery and concurrent user changes. Test negative cases, out-of-order responses, loss/retry/replay and non-interference; independent scoped security review.
- [ ] G06: immutable Node/Hub packages, compatibility/rollback/migration, exact-head CI, protected merge; deployment readiness for a private network/headless Linux service conforming to external deployment lifecycle.
- [ ] G07: separately authorized single maintenance transaction using verified artifacts and preserved configuration/data; first test on isolated host, then server, then each authorized node; private network first, no unrelated proxy/listener changes. Verify health/reconnect, authentication, read/command receipt, actual local safety, restoration. Record owner-gated follow-up if not authorized.

Remote operations: mode, resource settings, pause admission, request natural
drain; no forced Worker termination, arbitrary Shell, PAT read/write,
unrestricted install, open public registration or automatic expansion of
Runner permissions. A node being online or registered is not consent to
remote control. Local Zen/manual/safety/disabled-Runner constraints cannot be
bypassed by a stale or unauthorized remote instruction.

## v0.5: capacity coordination (design-only placeholder)

- [ ] G00: review actual v0.4 daily-use evidence and separately approve coordination semantics.
- [ ] G01: node static capability and current available capacity, versioned supply and contribution budgets, hard requirements vs soft preferences.
- [ ] G02: pure simulation of conservative eligibility/capacity, user preference and resource pressure with hysteresis and rate limits, stale/offline excluded.
- [ ] G03: reconcile bounded coordination intents and expiry under partition/concurrent local changes; local constraints/consent still authoritative; no scheduler replacement.
- [ ] G04: demonstrate equivalent safety via simulated nodes and one authorized normal trusted two-node workflow as appropriate; preserve active work and compare desired vs achieved.
- [ ] G05: independent review, documented limits and candidate packaging after qualification scope approved.

Do not migrate running jobs between nodes, implement GitHub's demand/queue
protocol or scope D1 back in implicitly. Decide implementation budget and
release criteria only after v0.4 use.

## Delivery governance

One active writer on a dedicated clean worktree; read current AGENTS,
execution ledger and QUALITY_GATES. One focused candidate PR per accepted
stage; settle local tests before hosted code CI; use risk-selected independent
review when trust or concurrency changes. No bypass of protected main, no
repeated historical qualification or release inflation. Bind artifact
provenance to exact accepted main; retain the current installed/runtime
boundary until new Owner transaction. Shared protocol changes test both
components; isolated client/Hub changes do not automatically redeploy the
other. CI paths may be optimized only when required gate coverage is
preserved. Public release/tag authority is separate from source merge.

Status: v0.3 live activation safely deferred; v0.4-A source accepted; first-use and managed deployment closeout NEXT; v0.4-B/v0.5 remain deferred. No production mutation or runtime code change in this planning PR.
