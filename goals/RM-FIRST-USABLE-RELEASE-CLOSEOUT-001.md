# RM-FIRST-USABLE-RELEASE-CLOSEOUT-001 — first usable releases

Status: **PROPOSED — pending plan audit and Owner acceptance.** No execution,
source merge, production transaction or publication is authorized by opening
this planning PR. Once accepted, this is the bounded release-scope and execution
overlay for the existing [v0.1 roadmap](RM-V0_1-ROADMAP.md),
[execution ledger](RM-V0_1-EXECUTION-STATUS.md) and
[LRM D1–D5 delivery train](RM-LRM-WINDOWS-DELIVERY-TRAIN-001.md).
Retain their accepted evidence and safety requirements. Where the LRM plan
requires deferred functionality or exhaustive presentation coverage, the
first-use release scope below takes precedence; the original full qualification
remains a later milestone. This does not override a human gate or claim a
deferred acceptance passed.

## 1. Product contract and outputs

Deliver two separate product identities, not two new architectures.

| Track | First-use contract | Disposition |
| --- | --- | --- |
| A — v0.1.0 | Frozen Windows x64 single-workstation, single already-configured official GitHub Actions Runner; Agent, Tray, CLI, Named Pipe, human-first Auto/Work/Zen policy, exact-runner admission label, graceful drain, current-user install/startup, version slots, rollback, doctor | Stable release only after existing H2, ordinary-use, G17 and H3 |
| B — v0.2-A Windows Desktop | Agent/CLI/Desktop paired package; local discovery and explicit enrollment of supported already-registered runners, independent control of eligible Runners across distinct registration scopes, Auto/Work/Zen, graceful drain, cached/offline state, truthful SCM/Listener/Worker/admission/control/resource coverage, resource observations (not enforcement), list/search/filter/details, tray/main window, standard-user install/startup/upgrade/rollback/uninstall | First usable Desktop pre-release for technical users; proposed new candidate version v0.2.0-rc.3 after checking version rules; no overwrite of rc.2; no stable v0.2 claim |

The official Runner remains the executor and GitHub Actions remains scheduler.
A managed job uses the reserved admission selector. Work/Zen withdraw new
managed admission; existing jobs finish naturally; Auto follows supported
policy and evidence, not a guarantee that every idle machine admits work.
Unknown ownership, stale status, incompatible IPC or unverified control refuse
mutating requests. Same-scope double management remains refused. Resource
coverage distinguishes missing/stale from zero. Do not claim unsupported CPU
or other measurements as available.

Track B must support a real representative two-Runner case in distinct
registration scopes for an unrestricted first-use multi-Runner claim. If no
eligible second target exists or a control feature is not qualified, record
the exact limitation and request Owner approval of a narrower explicitly
labeled preview; do not claim full scope PASS. The narrower preview may still
be useful but is not the full contracted deliverable.

### Deferred, not deleted from roadmap

Cross-controller reversible handoff as a first-release user feature, hard
CPU/RAM limits (v0.2-B), richer automatic policy, cross-machine Mesh, automatic
updater service, NSIS/MSI, bundled offline WebView2, broad code-signing program,
other OS targets, exhaustive benchmark/UX matrix, generic CI/CD or governance
redesign. Ordinary current-user local control and safe migration remain
mandatory. Do not introduce unrelated new product features.

D1 handoff may remain only if genuine independent review and focused tests
qualify its exposed paths within the budget. Otherwise isolate/disable or
exclude the unsafe mutation paths at the actual Agent/CLI/IPC authority
boundary; hiding UI is insufficient. Preserve the original D1 PR/evidence
and mark D1 handoff deferred, not accepted. Do not allow unsafe cross-controller
takeover or same-scope dual ownership; do not use forget/re-enroll as reversible
handoff. If safe local enrollment/upgrade relies on D1, qualify that required
portion or HOLD the affected release claim. Reuse/selectively transplant
D2–D4 changes on a safe baseline if needed; review dependency and compatibility
diffs. Never waive trust/control gates for a timebox.

### Windows deliverables

A uses the existing immutable ZIP and same-build package helper. B ships a
downloadable Windows x64 distribution ZIP containing the paired runtime ZIP,
the same-build package helper, checksum/manifest information, concise
README (English and Chinese entry instructions as appropriate), and minimal
Install.cmd and Uninstall.cmd entry points. A short PowerShell wrapper may
implement invocation/verification; scripts delegate actual transactions to
the existing Rust helper. Provide documented upgrade/rollback commands and
an exact retained prior package. No second installer transaction engine,
elevation, blind overwrite, or forced process termination. Open installed
Desktop/Tray via a supported owned entry; include a Start Menu entry if the
existing transaction supports ownership-safe creation/removal, otherwise add
a minimal owned shortcut and verify it. Detect missing WebView2 and provide
clear prerequisite instructions; do not silently download/install runtimes.
Document unsigned-candidate/SmartScreen limitations; no bypass instructions.
Check exact version, IPC compatibility, source SHA, channel, target, archive,
helper and runtime member hashes. Preserve rc.2 bytes and names.

## 2. Refreshed starting evidence (2026-12-08)

Refresh all refs/CI before executing; these are audit snapshots, not future
authorization. Do not recreate work already completed.

| Object | Snapshot |
| --- | --- |
| main | 921a4c973fa81a45492abf5c49ff7895fc771111; [CI](https://github.com/jerry-devlab/runnermesh/actions/runs/47675978656) |
| LRM integration | feat/lrm-productization at 8fa0258475b9ef9f38f010edcbc4e887a65f7a10 |
| [#72 D1](https://github.com/jerry-devlab/runnermesh/pull/72) | 75ab42957e21bc3bc80feebe238a15791a455a86; [CI PASS](https://github.com/jerry-devlab/runnermesh/actions/runs/47723740045) |
| [#73 D2](https://github.com/jerry-devlab/runnermesh/pull/73) | ddfc352ddb9c684dbe5a14486e21b823d62b0411; [CI PASS](https://github.com/jerry-devlab/runnermesh/actions/runs/47724132439) |
| [#74 D3](https://github.com/jerry-devlab/runnermesh/pull/74) | 3b7ba9bf894dbe542953e3674e45691d2df917f1; [CI PASS](https://github.com/jerry-devlab/runnermesh/actions/runs/47725296382) |
| [#75 D4](https://github.com/jerry-devlab/runnermesh/pull/75) | 96bb045aff10078e4a76f2b6980d63f0e8d3f622; [Windows CI FAIL](https://github.com/jerry-devlab/runnermesh/actions/runs/47725572334/job/146322982997) |
| v0.1 G15R | fdd9fe6b90a4d1f79e6100c0646eb705c5f264ab; [immutable RC run](https://github.com/jerry-devlab/runnermesh/actions/runs/42452639359); hosted artifact expired, reported original local download remains to be rehashed |
| Old LRM release | [v0.2.0-rc.2](https://github.com/jerry-devlab/runnermesh/releases/tag/v0.2.0-rc.2), 2593e25c8c9c624eade5a70324d79d0d47f6f1b2, separate pre-release evidence |
| Installed compatibility reference | 0.2.0-rc.2.desktop.8, 20c285ba1ce9e9a875f1289f19074542e12f6e95, reference only; refresh actual installed identity read-only |

All four stack PRs were open and unmerged. D1/D2/D3 hosted CI passed; D4 built
and verified the paired ZIP, 395 library tests passed, then C5B failed with
PayloadManifestMismatch. No D4 downloadable artifact was present. The cause
is the test staging only three members while the verified manifest has four.
Fix the fixture, not the integrity guard. Existing same-byte version-slot
tests do not prove actual different-version migration.

D1 source review finding: release and return pass fixed worker_busy=false
and identity_verified=true in src/runner_commands.rs. Verify fresh, exact
upstream authority, busy and identity evidence all the way through Agent/IPC
and persistent mutation. If not established, treat as release blocker for
handoff; use the defer/exclude path above or fix and independently review.

A uses the exact [H2 plan](RM-V0_1-H2-OWNER-CUTOVER-PLAN.md) hashes:
ZIP b9e7e3ec19a999f4b62038e1c267e8c90517921c0fcb418c6c54a3c9f12bb571;
helper 78838d65c7432753ef63fbcda9e1e813b7fe0b739c15ad4423cf061f266958d9.
Do not substitute a same-named rebuild or silently rebind evidence.

## 3. Budget and sequencing

Target **15 active engineering hours; hard cap 18** across both tracks,
including coordinator, review, repair and local/hosted-test handling; A
4–6h, B 8–12h. These are planning budgets, not promised completion times.
Count active agent/engineer effort across workers (not just wall time);
separately record passive CI and Owner/ordinary-use elapsed time. No task
creation merely to spend the budget. No auto-extension. At 12h aggregate
review remaining critical path, eliminate optional work, and promptly decide
the D1 path. At 18h stop additional active implementation, preserve evidence,
report what is ready, what is held and minimum next actions. Pending CI,
Owner transactions and actual ordinary-use windows are not compressed or
fabricated. Plan for at least 24h ordinary use of EACH exact installed
candidate. Use different already-authorized independent hosts/scopes if
available; if shared host/Runner, execute sequentially with restoration or
approved migration and separate fresh authorization. No extra host assumed.

| Goal | Active budget | Minimal output / stop |
| --- | --- | --- |
| G00 coordinator preflight | Within A/B budgets | Refresh refs, clean worktrees, exact authority, existing artifacts, available tools and test isolation. Dispatch parallel work. |
| A01 candidate custody and independent review | 1–2h | Rehash original ZIP/helper, retain bounded evidence, independent H2 trust review, no rebuild unless a new candidate is explicitly accepted. |
| A02 H2 preparation and authorized cutover | 1–2h | Prepare existing H2 plan, exact prestate, rollback, independent acceptance. Stop WAITING_FOR_OWNER before mutation. With fresh authorization, run bounded H2 and independently verify result/restore as applicable. |
| A03 ordinary use / A04 G17 and H3 | 2h active, >=24h elapsed | Record actual daily use on exact bytes, then G17; stop for distinct H3 publication authorization. Verify release assets and tag after authorized publication. |
| B01 D1–D3 closeout | 2–3h | One focused D1 trust/concurrency review, repair or exclude; reconcile D2/D3 status/UX on safe base. Retain unaffected evidence. |
| B02 D4 regression/identity | 1.5–2h | Fix C5B, check legacy/paired, missing member refusal, unique candidate identity and trusted entry. |
| B03 hosted package | 1h active | One final normal hosted candidate CI, upload and separately download/checksum. Protect v0.1 build path. |
| B04 install / recovery | 1.5–2.5h | Thin scripts, isolated standard-user lifecycle and true version migration, startup/shortcut/one Agent and one Tray/IPC. |
| B05 representative live preparation and transaction | 1–2h | Focused Windows UX and readback, readiness and rollback; D5 fresh Owner gate before any live mutation. |
| B06 ordinary use / B07 release | 1–1.5h active, >=24h elapsed | Separate real trial evidence, narrow release notes, exact publication authorization and asset/tag readback. |

Subranges are flexible within each track cap; prioritize mandatory safety
and actual deliverables rather than requiring every estimate to fit. A01 and
B01/B02 may begin concurrently. B02 source work may use the current D4 stack
while B01 settles predecessor decisions. B03 final candidate requires the
safe integrated lineage. No dependent merge on a stale or unhealthy base;
refresh exact-head evidence as required. B04 isolated preparation can proceed
against a verified candidate while A waits. Owner-gated steps are resumable,
not product failure. The final desktop source candidate must be reviewable
against LRM base, with explicit release source lineage; use normal protected
PR flow for any main integration, do not merge unqualified features into
main or conflate frozen v0.1 release SHA with newer Desktop.

## 4. Minimal acceptance (no blanket requalification)

| Gate | Required evidence |
| --- | --- |
| A | Existing G15R plus original byte rehash, genuine independent H2 trust acceptance, fresh H2 authorization, actual cutover and readback, >=24h ordinary use, G17 and separate H3 |
| B core/control | Existing accepted evidence + exact changed-risk checks; independent focused review of changed trust/control/persistence/installation surfaces; supported discovery/enrollment, representative scoped independent control, busy Worker preservation, drift/unknown refusal, restart intent recovery, no same-scope dual ownership |
| B observation/UX | One representative Windows native final-candidate scenario: status/IPC/CLI/overview/list/tray agree on same Runner and freshness; cached startup/offline/reconnect; small-window/tray and relevant resource/unknown semantics; reuse unchanged fixtures and presentation evidence |
| B package | Actual hosted Windows build and exact SHA, archive+helper checksums, verified legacy/paired member lists, missing/corrupt member refusal; downloadable immutable candidate plus separate downloaded readback |
| B install | One isolated standard-user lifecycle on authentic bytes, from supported previous version to new version; active-slot selection, busy-job deferral, interruption/recovery, rollback to retained prior package, uninstall, config/registry/cache preservation, owned startup/shortcut, correct Agent/Desktop IPC and one tray owner |
| B D5 | One approved representative live transaction family for the actual released scope, baseline capture, recovery route and independent result/restore as appropriate; no handoff live test if feature excluded; actual >=24h use, exact release authorization |
| Release | Exact version/commit/asset identity and notes, privacy, clean candidate lineage, post-publication readback; public publication separately authorized |

Apply [Quality Gates](../dev_governance_files/QUALITY_GATES.md) and
[Autonomous Trains](../dev_governance_files/AUTONOMOUS_TRAINS.md). Focused
iteration tests, one final normal risk-appropriate CI per settled candidate,
reuse unchanged risk evidence. Retain all required changed-risk independent
reviews and main health rules; group compatible evidence, do not rerun
entire history. Three materially distinct deterministic repair cycles maximum
per failure family, and no infinite polling/repair loops. Preserve previous
PRs and evidence; do not force-push shared branches or delete foreign work.

## 5. AGY / Herdr execution topology

This is an execution suggestion, not a new repository tooling dependency.
Run on an Owner-designated Windows development machine in Herdr desktop
(herdr-app plus herdr-core/hc). Use a parent AGY coordinator launched inside
a core-managed terminal, not separate unrelated interactive sessions.
Read installed hc --skill, herdr-app --skill and AGY help first; use version-
supported commands; no new orchestration framework. Up to four concurrent
AGY sessions (one parent plus three children); lower concurrency if memory,
CPU, I/O or build contention warrants. Local heavy Rust/Tauri builds and
Windows runtime tests serialized; hosted CI handles settled candidates.

| Role | Ownership and responsibilities |
| --- | --- |
| RM-ORCH (parent) | sole integration decision-maker; budget, dependency graph, CI, PR merges after required evidence, Owner handoff and final receipt; coordinator worktree read-oriented except explicit integration/docs ownership |
| RM-A (child) | A01–A04; read-only original artifact custody/verification and readiness; no live cutover or publication; distinct v0.1 worktree/receipt |
| RM-B-CORE (child) | B01, D1–D3 changes; one current writer per assigned branch/worktree; decides proposed repair/defer with parent; no review self-certification |
| RM-B-PACK (child) | B02–B04, packaging and script changes; separate D4 worktree; rebase/reconcile only under parent coordination; no concurrent writing to D1–D3 |

For an independent review, reuse a freed child slot as a **fresh, read-only**
reviewer with no authorship of the reviewed change and exact candidate input,
or use a genuinely independent authorized reviewer. A separate process/role
alone does not prove independence; honor actual risk-policy requirements.
Parent supervises rather than delegating the whole train recursively. Only
parent may authorize internal work assignments and integration decisions;
children cannot expand permissions, spawn a new train, perform production
mutations, merge another branch or publish.

One clean worktree per writing lane; no simultaneous writers on the same
branch; no user worktree cleanup. Confirm actual local paths rather than
assuming a particular machine's layout. Set a distinct target/build directory
where necessary; avoid simultaneous heavy builds. Never embed private host
paths, IDs, credentials, topology or logs in the public repo. Keep private
receipts in a local controlled directory; public receipts are privacy-safe.

Parent uses hc run/send/read/wait and actual terminal addresses per installed
help; use herdr-app only for visible spaces/tabs/panes. Check child task
delivery, actual foreground/session state, Git/CI and durable result; a stale
Working badge is not completion or a reason to kill/restart an agent.
Wait event-driven with bounded checks, not busy polling. Children return
compact receipts (role, goal, HEAD, tests, changed paths, PR/evidence links,
remaining blockers, active effort, PRODUCTION_MUTATION=false); confirm
receipts against remote refs and actual process output. Close only finished
owned children after evidence is saved; never restart Herdr core or disturb
other projects. If process/status reporting is broken, verify direct output,
record the discrepancy and fall back to independent manual tabs/worktree
coordination without developing Herdr itself.

## 6. Human transactions and completion

Plan PR approval authorizes the agreed scope only. An accepted plan can be
run unattended for source, sandbox, package, ordinary PR work and preparation
under repository policy. It does not grant H2/D5/live mutation, real
registration/labels/service changes, credentials, production autostart,
privilege elevation or public release authority. For each actual transaction
present the exact candidate/host/Runner scope, preconditions, rollback, and
minimum fresh authorization; obtain separate publication authorization after
use/closeout. Never reuse the consumed H2 token. No actual user-level
production cutover or real Runner takeover occurs while waiting.

Maintain one compact execution ledger delta and final receipt (not per-step
document proliferation). Report exact release claims separately for A and B,
accepted/reused/deferred/failed/held evidence, actual time vs budget, immutable
asset references and retained rollback, plus Owner prerequisites. Stop as
soon as actionable remaining work is exhausted, budget exhausted, or a genuine
gate is reached. Use WAITING_FOR_OWNER, HOLD or CLOSED_WITH_DOCUMENTED_HOLDS
truthfully; FIRST_USABLE_RELEASE_COMPLETE=true only if both scoped release
contracts have actually been satisfied and authorized releases read back.
No claim of complete if only source or sandbox passes.
