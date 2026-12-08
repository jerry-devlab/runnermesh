# RM-FIRST-USABLE-RELEASE-CLOSEOUT-001 — first usable releases (revised)

Status: **PROPOSED / REVISED AFTER PLAN AUDIT — pending delta review and Owner acceptance.** Draft PR [#76](https://github.com/jerry-devlab/runnermesh/pull/76) replaces its audited plan at `134e9cb59d86d6f890ac746576db03f631ccd0d3`. The independent plan review returned REVISE (M1–M4); this revision addresses all four, without claiming independent acceptance. Do not execute product changes or merge this plan before the required approval and docs CI. After acceptance this is the bounded first-use overlay for [v0.1 Roadmap v3](RM-V0_1-ROADMAP.md), [v0.1 ledger](RM-V0_1-EXECUTION-STATUS.md) and [LRM D1–D5](RM-LRM-WINDOWS-DELIVERY-TRAIN-001.md). Supersede their first-use sequencing/scope only where stated; retain safety and human gates. Deferred full LRM qualification is not PASS.

## 1. Product contract and decisions

| Track | First usable capability | Delivery and lineage |
| --- | --- | --- |
| A — v0.1.0 | Windows x64, one already-configured official Runner, Agent/Tray/CLI/Named Pipe, Auto/Work/Zen policy, exact-scope admission label, graceful drain, current-user install/startup, rollback and doctor | Existing immutable v0.1 RC only; H2, ordinary use, G17, H3 before stable release; never add Desktop to this frozen candidate |
| B — v0.2-A | Windows x64 Agent/CLI/Desktop, discovery and explicit enrollment of supported pre-registered local Runners; eligible distinct-scope per-Runner control, truthful SCM/Listener/Worker/admission/control/resource coverage, cache/offline, list/search/filter/details, main window/tray, Auto/Work/Zen, graceful drain, standard-user install/startup/upgrade/rollback/uninstall | Technical-user Desktop pre-release, planned v0.2.0-rc.3 after tag collision check. Integrate exclusively on feat/lrm-productization; tag exact accepted source commit used for delivered bytes. No LRM-to-main merge or history reconciliation in this train. |

GitHub Actions owns scheduling and official Runner executes jobs. Work/Zen withdraw managed admission, not unqualified jobs; active Worker finishes naturally. Auto follows supported evidence/policy. Missing, stale or zero resources are distinct. Incompatible IPC, unknown authority or identity drift refuse unsafe writes. Same-scope dual ownership is forbidden. No CPU/RAM enforcement claim.

B full multi-Runner claim requires one representative live distinct-scope two-Runner test. If no already configured, eligible and authorized second target exists, **immediately select the narrower preview preparation path**: one real Runner plus isolated two-Runner distinct-scope control/refusal proof, explicit limitation in release notes, Owner acceptance of the narrower claim before publication. No new external Runner registration or second machine procurement for this train. Do not mislabel a limited preview as full multi-Runner PASS.

### Scope lock — D1 deferred from the start (M2)

**Do not fix, merge or depend on #72.** Preserve its branch/PR and evidence. Its release/return gates are hard-coded, runtime backend transfer is missing, claimed controller identity/fingerprint is not a demonstrated cross-controller authority mechanism, and the introduced registry state is incompatible with the old runtime. See [D1 commands](https://github.com/jerry-devlab/runnermesh/blob/75ab42957e21bc3bc80feebe238a15791a455a86/src/runner_commands.rs), [handoff](https://github.com/jerry-devlab/runnermesh/blob/75ab42957e21bc3bc80feebe238a15791a455a86/src/runner_handoff.rs), [Agent](https://github.com/jerry-devlab/runnermesh/blob/75ab42957e21bc3bc80feebe238a15791a455a86/src/agent.rs) and [compatibility note](https://github.com/jerry-devlab/runnermesh/blob/75ab42957e21bc3bc80feebe238a15791a455a86/docs/lrm-d1-runner-handoff.md).

Transplant **only** the D2 delta (#73 relative to its D1 base) and D3 delta (#74 relative to D2), then D4 delta (#75 relative to D3) onto the accepted LRM base. Remove D1-specific bridge vocabulary (including released-for-handoff); verify no introduced D1 module, IPC/CLI handoff write paths, sealed ticket fields or persistent enum/schema changes and no D1 ancestry in candidate. Do not carry unsafe code and merely hide UI. Do not use forget/re-enroll as reversible handoff. If ordinary control or safe upgrade cannot operate without D1, HOLD the affected claim, not D1 scope expansion.

Deferred: cross-controller handoff, CPU/RAM limits (v0.2-B), richer automated policy, multi-machine Mesh, automatic updater, NSIS/MSI, offline WebView2 bundling, comprehensive signing program, other OS, full benchmark/UX matrix, generic CI/CD/governance redesign. Start Menu .lnk optional only if already ownership-safe and cheap; no COM shortcut subsystem. No new product feature work beyond minimal installation lifecycle enablement below.

### Required release contents (M1)

A: original checksum-matched ZIP and same-build helper. B: downloadable outer Windows x64 distribution ZIP, paired runtime ZIP (CLI, Agent, manifest, Desktop plus package metadata), same-build helper, SHA256SUMS, provenance JSON, concise English/Chinese installation/usage/rollback instructions, minimal Install.cmd, Uninstall.cmd and owned Desktop entry/launch script. Thin scripts delegate to Rust transactions and verify inputs; do not implement a second installer, force kill, elevate or blindly overwrite. Use system WebView2 with clear missing-prerequisite diagnosis; document unsigned/SmartScreen limitations without bypass guidance. Preserve older assets and names.

## 2. Authority and starting evidence

Refresh exact refs, PR state, release tags, CI and local custody at G00. Snapshot only:

| Object | Fixed audit identity |
| --- | --- |
| main | 921a4c973fa81a45492abf5c49ff7895fc771111 ([CI](https://github.com/jerry-devlab/runnermesh/actions/runs/47675978656)); plan approval may advance main docs only |
| LRM integration | feat/lrm-productization at 8fa0258475b9ef9f38f010edcbc4e887a65f7a10; audited diverged main +218/-10; no wholesale merge |
| [#72](https://github.com/jerry-devlab/runnermesh/pull/72) | 75ab42957e21bc3bc80feebe238a15791a455a86; DEFERRED, not accepted |
| [#73](https://github.com/jerry-devlab/runnermesh/pull/73) | ddfc352ddb9c684dbe5a14486e21b823d62b0411; D2 delta |
| [#74](https://github.com/jerry-devlab/runnermesh/pull/74) | 3b7ba9bf894dbe542953e3674e45691d2df917f1; D3 delta |
| [#75](https://github.com/jerry-devlab/runnermesh/pull/75) | 96bb045aff10078e4a76f2b6980d63f0e8d3f622; D4 delta, [Windows failure](https://github.com/jerry-devlab/runnermesh/actions/runs/47725572334/job/146322982997) |
| v0.1 G15R | fdd9fe6b90a4d1f79e6100c0646eb705c5f264ab; [RC run](https://github.com/jerry-devlab/runnermesh/actions/runs/42452639359); hosted artifact expired, local original reported retained |
| Old LRM | [v0.2.0-rc.2](https://github.com/jerry-devlab/runnermesh/releases/tag/v0.2.0-rc.2), 2593e25c8c9c624eade5a70324d79d0d47f6f1b2; actual published supported predecessor |
| Installed reference | 0.2.0-rc.2.desktop.8 at 20c285ba1ce9e9a875f1289f19074542e12f6e95; not proof of actual current host state |

D1–D3 old stack CI passed; D4 compiled/verified paired archive and 395 library tests passed but C5B failed (three staged files vs four expected). No downloadable D4 artifact. Reuse evidence only for unchanged risk, not as acceptance of new lineage.

A exact original hashes from [H2 plan](RM-V0_1-H2-OWNER-CUTOVER-PLAN.md):
- ZIP: b9e7e3ec19a999f4b62038e1c267e8c90517921c0fcb418c6c54a3c9f12bb571
- helper: 78838d65c7432753ef63fbcda9e1e813b7fe0b739c15ad4423cf061f266958d9

Rehash actual bytes, no substitute rebuild without fresh accepted qualification.

## 3. Goals and hard budget (M3/M4)

Target **15 aggregate active engineering hours, hard cap 18**, across all parent/child effort, independent review, repairs and test handling. Passive CI/Owner/ordinary-use time separate; simultaneous agents count separately. Budget ceilings are allocations, not guaranteed completion. Record actual aggregate at each receipt; reserve time for necessary review/release handling. At 12h remove optional items, assess mandatory gaps and stop doomed work; at 18h stop active work and report holds/minimum next action. No automatic extension.

| Goal / owner | Target h | Cap h | Output |
| --- | ---: | ---: | --- |
| G00 parent | 0.5 | 0.75 | Preflight, exact plan authority, Herdr, worktrees, dispatch |
| A01 custody + independent A review | 1.5 | 2 | First 15 min: find and hash exact original ZIP/helper; if missing/mismatch HOLD A, continue B. Strictly independent H2 trust acceptance tied to SHA and hashes |
| A02 H2 | 1 | 1.5 | Readiness/prestate/rollback; new Owner transaction only after INDEPENDENT_SECURITY_ACCEPTANCE_FOR_H2=PASS |
| A03/A04 use, G17/H3 | 1.5 | 1.5 | >=24h real use outside active budget; separate publication authorization and readback |
| B01 core | 0.75 | 1 | D1-free D2/D3 base, local focused Rust + npm check, exact handoff commit to pack worker |
| B02 pack | 1.25 | 1.25 | Transplant D4 only; unify versions/provenance, C5B repair/legacy/paired refusal coverage |
| B04a pack/install | 3 | 3.75 | Minimal Rust activation, stable Desktop entry, tray ownership/lifecycle, thin scripts and focused tests |
| B review | 1 | 1.5 | One genuinely independent read-only final B risk-delta review after B02/B04a settle and before B03/B05; targeted corrections only |
| B03 hosted | 1 | 1 | One settled candidate Windows build/test/upload and separate download verification; required normal CI |
| B04b isolated | 1.5 | 1.5 | Authentic predecessor to exact new package, activation/rollback/uninstall, install and tray evidence |
| B05 | 1 | 1 | Representative Windows UX/IPC; D5 readiness, narrow or full scope, authorized actual transaction and independent readback |
| B06/B07 | 0.5 | 0.5 | >=24h real use outside active budget; closeout and separate publication authorization/readback |
| G90 parent | 0.5 | 0.75 | Ledger/receipt, aggregate time, scope, holds, next action |
| **TOTAL** | **15** | **18** | A 4/5; B execution 9/10; coordinator and B independent review 2/3 (A reviewer included in A01) |

No premature implementation merely to consume time. Missing independent acceptance, failing safety/ownership/activation test, missing predecessor/rollback bytes or unavailable authorized target yields HOLD/WAITING_FOR_OWNER, never a timebox waiver.

Execution dependency:
- G00 after accepted planning PR -> A01 and B01 in parallel, no overlapping writes.
- B01 creates an exact D1-free working branch from LRM base; finish its tests, freeze commit and stop writer. B-PACK may prepare read-only references before this but must not start B02 writes on old D1 stack. Only after receipt launch B-PACK in separate worktree at frozen B01 commit. This avoids concurrent edits to tests/r4_r6_failure_reproduction.rs and rebase churn.
- B02 -> B04a -> independent B review -> B03 -> B04b -> B05 -> B06/B07. One consolidated source PR targeting feat/lrm-productization, preserving original #72–#75 as history. Verify exact candidate and normal PR policy before integration. Only parent merges authorized source PR; no force-push; supersession notes only after replacement accepted. Preserve tested candidate identity across merge (if accepted tree or build SHA changes, refresh affected evidence and artifact rather than relabel bytes). Tag only exact qualified commit reachable from LRM integration branch. No LRM merge into main.
- A01 -> A02 -> A03/A04; A independent of B source. Separate hosts/scopes only when already authorized and genuinely independent; shared machine/Runner H2/D5 and 24h trial windows serialized with recovery or approved migration. Neither track's trial proves the other.

## 4. B implementation checklist (M1/M3)

### B01 — core, no D1
- [ ] Refresh current LRM base, transplant only #73 and #74 incremental diffs, verify D1 absence in ancestry/code/IPC/CLI/registry. No D1 repair.
- [ ] Retain SCM/Listener/Worker/admission/ownership/resource/reason separation, 15-minute cached scan and retained retry semantics; representative stale/unknown/refusal, mixed-version read-only and unsafe-write refusal.
- [ ] Focused affected Rust tests and frontend check, report exact clean B01 SHA and stop writer; no new broad UI work.

### B02 — package identity and C5B
- [ ] Apply #75 delta only after B01. Fix C5B staging from the verified manifest (no hard-coded three-file copy). Test legacy, paired, missing Desktop/corruption rejection; do not loosen PayloadManifestMismatch. Same-byte slots are not true version migration.
- [ ] Use unique 0.2.0-rc.3 if available; check tags and accepted version convention before use. Synchronize root Cargo.toml/lock, Desktop Cargo.toml/lock, Tauri config, other release-facing version metadata as needed, CI and C5B. Compile helper, Agent, CLI, Desktop from one exact SHA/channel/target; verify operator_provenance() and package manifest full tuple match and AgentSnapshot.build.version matches release identity. Do not bypass provenance equality. Keep IPC compatibility separately explicit. Never overwrite rc.2.

### B04a — minimum Rust changes, not installer rewrite
- [ ] Extend Installation owned stable entry for optional bin/runnermesh-desktop.exe bound to the selected immutable slot. Update state verification, atomic activation/recovery, quarantine/uninstall and ownership checks consistently for legacy/paired; no uncontrolled executable copies or extra bin files. Stable path must track active slot, remove only owned Desktop when rolling back to legacy. Retain existing reparse/drift refusal.
- [ ] Expose narrow helper activate <install-root> <version> (or equivalent) by reusing Installation::select_active / UpdateCoordinator and existing transaction boundaries. **Not a bare unchecked live select_active call:** require verified owned slots and runtime preconditions, active-job-safe deferral/drain, no forced stop, interruption recovery, authenticated provenance and fail-closed state. New helper cannot simply install old ZIP with different operator provenance; roll back to an existing verified immutable slot, or restore with the matching old helper/ZIP and proven migration. Do not weaken existing helper authority checks.
- [ ] Provide narrow desktop-tray <enable|disable> <install-root> (or equivalent owned transaction). Determine actual runtime-state root from installed binding, not guessed path; manage exact desktop-tray.enabled bytes (runnermesh-tauri-tray-v1 followed by LF), owner and no-reparse checks, and cleanup on rollback/uninstall. Coordinate Agent/desktop startup and exit, single instances, restarts and failure fallback so user has exactly one usable tray after logon/normal launch. Marker alone is not evidence. Never allow two controlling Agents. Preserve unrelated files.
- [ ] Thin Install/Uninstall/launch scripts and documented activate/rollback commands call verified helper; standard-user, no elevation, exact hash checks and honest failures. Startup invokes owned installed entries, not source/version-hardcoded shortcut. Start Menu optional; stable entry and usable tray mandatory. No second transaction engine.
- [ ] Focused tests for ownership, active-slot/legacy switch, busy deferral, interruption and restoration, marker ownership, absent Desktop fallback, unrelated content, refusal and mixed-version writes. Reuse unchanged-risk evidence.

### B independent review + B03 — one settled candidate
- [ ] Independent review on frozen B delta covers D1 exclusion, D2 control/observation, package/installation/tray authority and persistence; reviewer is not author, parent or implementation session. Enforce read-only access, do not treat a prompt-only instruction or bypass-permissions session as read-only. Re-review only changed risk after a correction.
- [ ] One final normal hosted Windows build creates Agent/CLI/Desktop/helper and verified paired ZIP; upload same bytes (actions/upload-artifact, trusted scoped event, pinned dependency/action as applicable) plus outer distribution, SHA256SUMS and provenance JSON. Avoid rebuilding just to upload. Keep v0.1 main-only rc-candidate.yml unchanged. Preserve ordinary required CI; no disabled/skipped required tests, no untrusted publication, no generic workflow redesign.
- [ ] Independently download exact artifact; verify ZIP/helper and manifest/member hashes, version/full SHA/channel/target, executable identity; archive verified bytes and receipt before artifact expiry. No claim that compilation equals install PASS.

### B04b — real predecessor, isolated standard-user lifecycle
- [ ] Default authentic predecessor: published v0.2.0-rc.2 ZIP plus same-build helper and SHA256SUMS from its Release, verify before execution. For already installed .desktop.8 upgrade claim require hash-verified matching local package/helper and actual prestate identity; if unavailable, do not assert .desktop.8 migration, prepare narrow claim or HOLD actual migration. Never fabricate predecessor by copying current candidate.
- [ ] In clean isolated roots and endpoints, install predecessor using its own helper; retain previous slot and matching bytes. Install candidate via new helper, explicitly activate through supported transaction, start real installed Agent/Desktop/CLI and verify IPC, login start or safe isolated equivalent, single tray and stable owned launch entry. Test actual different version and different bytes, busy deferral, interruption/recovery, rollback and owned uninstall, preserved config/registry/cache and unrelated files. Verify exact active version and fallback for legacy; no host production mutation.
- [ ] One representative native final-candidate UX session (same record/freshness across UI/CLI/IPC, offline/reconnect, small-window/tray and resource/unknown); reuse existing fixtures without blanket 0/1/32/64 reruns.

### B05–B07 — actual scope, trial, release
- [ ] Record full vs narrow preview scope and exact already-authorized targets. No cross-controller handoff; one controller, known official Runner. Request fresh D5 authorization with candidate hashes, prestate, scope, safe busy drain, recovery/rollback, independent readback. Stop before mutation absent authorization.
- [ ] With authorization, representative actual eligibility/control, idle withdrawal, active Worker natural completion, restart/reconnect, intent restoration and separate QUALIFICATION/RESTORE results; no actual same-scope takeover. After successful cutover at least 24h ordinary use of these exact bytes. Record real start/end.
- [ ] Release notes accurately delimit support and unsigned/WebView2 requirements, exact candidate commit/assets; get separate release authorization; publish only after acceptance and read back tag/assets/checksums. Never overwrite old release.

## 5. Track A checklist (M4)

- [ ] A01 first 15 minutes: find original hosted ZIP/helper, rehash exact known values and retain in controlled custody. Missing/mismatch => HOLD A; no broad filesystem/secret searches or private rebuild. Reuse existing G15R and H1 evidence in scope.
- [ ] Strict read-only independent H2 security acceptance, not author/coordinator self-sign, bound to exact fdd9fe6b90a4d1f79e6100c0646eb705c5f264ab and both hashes. INDEPENDENT_SECURITY_ACCEPTANCE_FOR_H2=PASS is mandatory **before requesting** new AUTHORIZE_MASTER_H2_CUTOVER.
- [ ] A02 follow existing [H2 plan](RM-V0_1-H2-OWNER-CUTOVER-PLAN.md); capture fresh exact prestate/identity/rollback, no old authorization reuse. Stop WAITING_FOR_OWNER if not authorized; with fresh exact authorization execute actual qualification and report independent result/restore.
- [ ] A03/A04 [G16](RM-V0_1-G16-REAL-DOGFOOD-CUTOVER.md), [G17](RM-V0_1-G17-RC-CLOSEOUT.md), [H3/G18](RM-V0_1-G18-V01-RELEASE.md); >=24h actual ordinary use, G17 release closeout and separate H3 authorization; publish v0.1.0 at exact RC SHA only and verify tag/assets. No LRM work in A.

## 6. AGY + Herdr local execution (no new orchestration dependency)

Parent RM-ORCH launched inside a Herdr core-managed terminal using the Owner-confirmed command `agy --dangerously-skip-permissions`. This removes interactive tool approval, **not** Owner transaction authority. Use only for coordinator/authorized implementation roles, not as a read-only isolation mechanism. Do not modify global credentials/security settings or install agent infrastructure without need/authority.

G00: inspect installed `herdr-app ls`, `herdr-app status`, `herdr-app commands`, `herdr-app --skill`, `hc --skill`, `hc run --help`, `hc --help`, AGY help, terminal ID (`HC_TERMINAL_ID`), actual repo path and existing worktrees. Use installed syntax, existing app/core, and local machine only. Parent starts child processes via hc and records returned terminal IDs, labels relevant Herdr space so user can see them, sends bounded task text and checks actual readiness. No app/core restart, arbitrary cleanup, machine-wide config or new plugin. Do not hard-code private paths or terminal IDs in public repo. If hc unsupported or status unreliable, direct process/result readback and dedicated manual tabs are a valid fallback; do not develop Herdr.

| Role | Assignment |
| --- | --- |
| RM-ORCH | Single coordinator, authority/budget, integration decisions, exact Git/CI readback, Owner requests and compact receipt |
| RM-A | A01–A04 custody and preparation; no actual production mutation by child |
| RM-B-CORE | B01 D1-free transplant; frozen clean commit, stop writer |
| RM-B-PACK | Start writing only after B01 receipt, B02/B04a/B03/B04b; no concurrent B01 edits |
| Fresh reviewer | Reuse released seat for strictly read-only independent A or B review, never review own work; if no enforceable read-only/independent mechanism, record HOLD for required gate |

Maximum four AGY instances total (parent plus at most three children, reviewer replaces a freed slot). Initially RM-A + RM-B-CORE only; dispatch RM-B-PACK after B01. Parent cannot substitute its approval for independent acceptance. One writer per worktree/branch, distinct target dir if needed, serialize heavy local Rust/Tauri build and real Windows runtime tests; no simultaneous production transactions. Children cannot recursively create trains, merge, publish, change privileges or expand authority. Report role/goal/exact SHA/tests/paths/PR/links/blockers/active time, PRODUCTION_MUTATION=false. Use actual output and Git evidence, not Working badge alone; use hc wait/event-driven bounded checks, don't duplicate a running task. Keep owned sessions alive while useful; closing the parent may terminate children depending on installed core. Stop only owned completed workers after evidence readback.

## 7. Acceptance and stop

Apply [Quality Gates](../dev_governance_files/QUALITY_GATES.md) and [Autonomous Trains](../dev_governance_files/AUTONOMOUS_TRAINS.md). Reuse unchanged-risk evidence; targeted local iteration and one final normal CI for settled B candidate; up to three materially distinct deterministic repair cycles per failure family within aggregate cap. No generic audits or CI expansion; independent changed-risk and release boundaries remain mandatory.

Plan approval grants agreed source/sandbox/package/PR preparation only, not live authorization. H2/D5, real Runner labels/registration/service/credentials, production autostart/runtime, privilege elevation and public publication each remain separately authorized as required. Do not run production changes while waiting. Keep private host data and artifacts out of public repo; public receipts privacy-safe. Record one compact ledger delta and final receipt, per-track PASS/FAIL/HOLD/REUSED/DEFERRED/WAITING_FOR_OWNER, exact hashes/commits/asset links, actual aggregate time, independent evidence, real trial windows and Owner requests. D1_DEFERRED=true; never call full D1–D5 qualification complete. FIRST_USABLE_RELEASE_COMPLETE=true only when both scoped releases actually accepted and published with verified readback. Otherwise stop truthfully with remaining actions.

### Plan audit delta disposition
M1: version tuple, C5B, stable entry, owned tray marker, safe activate/rollback, authentic predecessor (sections 1, 4).
M2: unconditional D1 exclusion and LRM-only lineage (sections 1–3).
M3: D1-free B01 first, single consolidated B PR, final one-build upload + independent review (sections 3–4, 6).
M4: explicit 15/18 aggregate budget, optional shortcuts/narrow preview, strict H2 independent acceptance before authorization request (sections 3, 5).
Delta review and Owner acceptance still pending. PRODUCTION_MUTATION=false.
