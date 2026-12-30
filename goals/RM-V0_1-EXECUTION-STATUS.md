# RunnerMesh v0.1 Execution Status

Status: **Authoritative privacy-safe execution ledger**

This file is the first status source for future RunnerMesh v0.1 agents. It
records public repository state only. Do not place private host paths,
usernames, runner IDs, private workflow IDs, credentials, or private topology
here.

Last roadmap reset: 2026-12-26 (`v1.0.0` stable GA release promoted from verified `1.0.0-rc.1` after Owner-authorized live Windows Workstation + Managed Linux x64 Hub qualification; Cloud Linux Node & WSL2 live rollout deferred). The historical v0.1 sequence is retired. Use [active v0.6–v1.0 delivery plan](RM-V06-V10-DELIVERY-PLAN.md) for historical delivery context; this ledger remains the durable privacy-safe status layer.

## State vocabulary

- `ACCEPTED` — merged into authoritative `main` with required evidence.
- `SUPERSEDED` — historical work is retained as evidence but is no longer the
  active path.
- `SALVAGE` — useful draft implementation exists but is not accepted as-is.
- `PREPARING` — bounded source/preflight/readiness work is in progress.
- `PREPARED` — all non-Owner prerequisites are complete and freshly verifiable.
- `WAITING_FOR_OWNER` — a prepared/resumable lane awaits fresh Owner presence or
  authorization; this is not a defect or terminal blocker.
- `OWNER_CANCELED` — one Owner authorization attempt ended; this is not an
  implementation failure and does not authorize reuse of its transaction data.
- `BLOCKED_PRECONDITION` — a required verified precondition is false or unknown.
- `BLOCKED_EXTERNAL` — an external trust/service/platform dependency prevents
  progress.
- `FAIL_PRE_MUTATION` — execution failed before external mutation began.
- `FAIL_POST_MUTATION` — execution failed after mutation began; restoration
  remains an independent mandatory outcome.
- `PASS` — the bounded result and required verification passed.
- `TODO` — not yet implemented or qualified.

Evidence-scope flags are not top-level result dispositions:

- `AUDIT_ADMISSION_FAILED` — the independent review process could not execute
  its harmless read-only child; this is infrastructure evidence, not an
  artifact failure.
- `DIAGNOSTIC_ONLY` — useful evidence from a normal read-only diagnostic
  process that is not independent acceptance.
- `INDEPENDENT_ACCEPTANCE_PENDING` — the active risk policy still requires a
  fresh independent result before the affected external authority can be used.

## Current ledger

| Goal / phase | State | Accepted head / candidate | PR | Durable evidence / note | Next prerequisite |
|---|---|---|---|---|---|
| Standalone v0.1 release track (F3–F5 / H2–H3) | SUPERSEDED | historical `fdd9fe6b90a4d1f79e6100c0646eb705c5f264ab` / `ba2b961f55d676d5b948cd3541e1038579512fa0` | #33, #37-#50, #60, #76 | Standalone v0.1 publication retired by consolidation onto LRM `main`; all v0.1 safety contracts and H1/G12-G15 evidence remain preserved | none |
| Main-line LRM consolidation (`0.2.0-rc.5` baseline) | ACCEPTED | `361300a48d31f95c086d4c667096f03b312ad13d` (PR #80 merged to `main`; post-merge CI `50486339283` PASS) | #77-#80 | Zero-conflict merge preserving all v0.1 docs/evidence and full `0.2.0-rc.5` runtime/Desktop/packaging capabilities; historical superseded/deferred PRs closed without deleting branches | none |
| D1 cross-controller Runner handoff | SUPERSEDED | preserved branch `feat/lrm-d1-runner-handoff` (`75ab429`) | #72 (closed/deferred) | Deferred independent work (`src/runner_handoff.rs`); intentionally excluded from `0.2.0-rc.5` / `0.2.0-rc.6` / `0.2.0-rc.7` and main consolidation | Future explicit re-scoping against `main` |
| v0.2-B Windows native resource control (`0.2.0-rc.6`) | ACCEPTED | `d43c2234678ce77abc8dfe06a224645b6895cdb2` (PR #81 merged to `main`; post-merge CI `50491384292` PASS) | #81 | ADR 0007 + `WindowsResourceController`, Desktop Resource Policy UI, isolated CPU workload measurements PASS, verified `0.2.0-rc.6` RC bundle preserved untouched | Superseded as live candidate by `0.2.0-rc.7` hardening |
| v0.2-B Resource control closeout hardening (`0.2.0-rc.7`) | ACCEPTED | `2b1e3d62d88b09cad70cd717f363df5c5de333d0` (post-merge CI 50498803322 PASS) | #82 | Observe-only default, selective restoration, truthful descendant failures; hosted candidate accepted | v0.3 source work |
| rc.7 scoped live closeout | ACCEPTED | rc.7 exact candidate; Owner-supplied private receipt, not re-executed by planning PR | #82 source | Owner reports live activation/autostart/IPC, managed per-Runner route/withdraw/natural completion, Work 50% Job readback and restore; live Gaming kernel and active-disable restoration capture UNPROVEN, global drain fail-closed | Document limits; no repeated historic live test required for source Goal |
| RM-V03-INTELLIGENT-LOCAL-POLICY-001 (`0.3.0-rc.1`) | ACCEPTED | `8548ea262a0f495987928ed24a2b149f20c56057` | #84 | PR CI 50516475774 and main CI 50517446776 PASS; artifact 17322046960 exact main; Owner reports independent scoped review and sandbox activation/rollback PASS. P0 enhanced observation/policy, Desktop, async admission and local NodeSnapshot v1; P1 pressure/GPU deferred; real activation/dogfood UNPROVEN | Bounded activation decision, followed by v0.4-A source |
| RM-V03-LIVE-ACTIVATION-001 | BLOCKED_PRECONDITION | exact rc.1 artifact `17322046960` (`8548ea262a0f495987928ed24a2b149f20c56057`) | containing train closeout | Read-only T00 verified artifact integrity and active `0.2.0-rc.7` runtime, but an enrolled cross-identity external service keeps global drain `UNKNOWN` so `ExitAfterDrain` cannot cleanly exit; deferred as `DEFERRED_SAFE_PRECONDITION` with `V03_PRODUCTION_MUTATION=false` and zero live changes | Fresh Owner-authorized cold-window activation or `0.4.0-rc.1` upgrade decision |
| RM-V04A-MESH-OBSERVATION-001 (`0.4.0-rc.1`) | ACCEPTED | `a3037dc364d44651aebceeb23c3acf13cbc81c30` | #86 (PR CI 50600923831; main CI 50602570061 PASS) | Source-only headless Mesh observation (`crates/protocol`, standalone Linux `hub/`, scoped runner keys, hashed `rmb_`/`rmn_`/`rmv_` auth, non-blocking opt-in Agent connector, read-only Desktop Mesh & CLI, dual Windows Node + Linux Hub `0.4.0-rc.1` packages); CI + synthetic loopback sandbox + independent exact-head review PASS; `V04A_PRODUCTION_MUTATION=false`; real Hub deployment & multi-device enrollment UNPROVEN; P1 pressure/GPU & D1 DEFERRED | Node artifact 17356552497 / Hub artifact 17356386531; first-use & managed deployment closeout |
| RM-V04A-FIRST-USE-AND-DEPLOYMENT-001 (`0.4.0-rc.2` Phase A source) | ACCEPTED | `01b88a6ba8793c0cc849ddc934aff42beac8b902` | #88 (main CI 50616094312 PASS) | Phase A (`A00`-`A04`) source/CI/sandbox verified: native Windows OS secure onboarding (`CredUIPromptForWindowsCredentialsW` + owned `runnermesh-mesh-*` Generic Credential Store write/delete + CLI no-echo/stdin onboarding + fail-closed cleanup), 30/90/300 & 7d/12000-row retention with offline-node expiration, Hub `SIGTERM` graceful stop + WAL checkpoint + online `backup` + strictly read-only `status`; hosted Node artifact 17362278684 / Hub artifact 17361818473 | v0.4-B remote management (`0.4.0-rc.3`) and authorized live Hub/node rollout |
| RM-V04B-MESH-REMOTE-MANAGEMENT-001 (`0.4.0-rc.3`) | ACCEPTED | `181becb12878104fc054b0d7f6e091d19204863d` | #89 (PR CI `51154492982`; main CI `51157675863` PASS) | Bounded opt-in Mesh remote management (`rmm_` scope, local consent default `false`, outbound polling & receipts, allowlisted commands, TTL/idempotency/optimistic revision, `HardSafety > Zen > manual` precedence, SQLite `v1 -> v2`, Desktop/CLI controls, independent exact-head review PASS); hosted Node artifact `17589109361` / Hub artifact `17590346143`. Owner-reported managed Linux Hub upgrade (`0.4.0-rc.2 -> 0.4.0-rc.3`), single Windows workstation activation & Hub enrollment, and 6/6 live v0.4-B safety loop PASS; multi-device fleet enrollment remains pending | `0.4.0-rc.4` GA hardening and v0.5 capacity coordination |
| RM-V04-GA-HARDENING-001 (`0.4.0-rc.4`) | ACCEPTED | `7ec1ef820f2c05fd7e64acc1a6be7b46e2588ed6` | #90 (PR CI `51478923027` PASS; main CI `51481733415` PASS; independent exact-head review PASS) | Bounded transient IPC connect retry & 5s CLI timeout, opt-in `--allow-observe-only-external-services` graceful upgrade safe-point (preserving strict default fail-closed invariants), read-only host CPU/memory telemetry (`HostMetricsSampler`), Desktop viewer/manager role badge, and privacy-safe public ledger sync; exact `main` Node artifact `17726586779` / Hub artifact `17725966055`; `SOURCE_PRODUCTION_MUTATION=false` | Superseded by `0.5.0-rc.1` |
| RM-V05-MESH-CAPACITY-ORCHESTRATION-001 (`0.5.0-rc.1`) | ACCEPTED | `0a20cc6d5ce023906b9f59177cdac7803b1822fd` | #91 (PR CI `51488842874` PASS; main CI `51491547289` PASS; independent exact-head review PASS on `26db6ecd3b8976d061134895eaa47c1d88c14501`) | [ADR 0009](../docs/adr/0009-v05-dynamic-capacity-coordination.md) + [v0.5 Protocol](../docs/mesh-v0.5.md): opt-in `MeshNodeSupplyProfile`, pure deterministic `hub/src/coordinator.rs` evaluator, SQLite `v2 -> v3` migration, Hub `/api/v1/coordination/{status,policy,evaluate}` API, bounded `CoordinationHint` TTL lease with local precedence (incl. Auto Lite `WithdrawSelector`), Desktop & CLI coordination controls, exact `main` Node artifact `17731260221` / Hub artifact `17730180853`. Owner-reported single-workstation + managed Linux Hub live `0.5.0-rc.1` upgrade & HTTPS readback PASS; multi-device live coordination remains UNPROVEN | [v0.6–v1.0 delivery plan](RM-V06-V10-DELIVERY-PLAN.md) audit & `RM-V06A` kickoff |
| RM-V06A-LINUX-HEADLESS-NODE-001 (`0.6.0-rc.1`) | ACCEPTED | `ecb57b82a7404db76ff3a50595b93daf760c80a9` | #93 (PR CI `51637008511` PASS; main CI `51639541926` PASS; independent exact-head review PASS on `d91e802316fdff199340e01a6149c0dda2b825bd`) | [ADR 0010](../docs/adr/0010-linux-headless-node-and-wsl2-architecture.md) + [Goal checklist](RM-V06A-LINUX-HEADLESS-NODE-001.md): `SOURCE_CI_PASS` (`rustls` Unix TLS, `0700`/`0600` + `LoadCredential` vault, UDS + `SO_PEERCRED` IPC, headless Linux `runnermesh-agent` + `/proc` observer + `cgroup v2`/`nice` without `memory.max`, `linux-server` co-location guard, Desktop `supply_profile` editor UI, exact `main` hosted Desktop `17791345887` / Hub `17789683323` / Node `17790122229`); `PRODUCTION_MUTATION=false`; real cloud Linux & live WSL2 deployment remain `LIVE_UNPROVEN` | `RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001` (`0.6.0-rc.2`) |
| RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001 (`0.6.0-rc.2`) | ACCEPTED | `dc76ccdff4d67d8cd7ad13bbe023dace50c2dfbf` | #94 (PR CI `51645875993` PASS; main CI `51648161357` PASS; independent exact-head review PASS on `187847c6056aef48d927e3e17d971f3afb73f765`) | [Goal checklist](RM-V06B-WSL2-BRIDGE-AND-DEEP-PERCEPTION-001.md): `SOURCE_CI_PASS` (additive `parent_node_id`/`gpu_utilization_percent`/`non_runner_cpu_percent` protocol extensions, Windows ↔ WSL2 atomic zero-secret TTL `host-activity-hint.json` bridge with fail-closed staleness, Hub `parent_node_id` shared-physical-host coordination & Desktop parent-child WSL2 grouping, P1 attribution-aware CPU/memory pressure preventing self-CI oscillation, read-only Windows PDH / Linux DRM GPU observation with zero GPU hard caps, optional Linux sysfs power/session probes; exact `main` hosted Desktop `17793698579` / Hub `17793527237` / Node `17792948525`); `PRODUCTION_MUTATION=false`; live WSL2/GPU deployment remains `LIVE_UNPROVEN` | `RM-V07-DEMAND-ELASTICITY-AND-OPS-001` (`0.7.0-rc.1`) |
| RM-V07-DEMAND-ELASTICITY-AND-OPS-001 (`0.7.0-rc.1`) | ACCEPTED | `6f192829fe493448dad1889d7be558f04c74ec9a` | #95 (PR CI `51654073558` PASS; main CI `51656519168` PASS; independent exact-head review PASS on `eb4efd324cb5fbeecc0de76472de5fcc9c5a2d5b`) | [Goal checklist](RM-V07-DEMAND-ELASTICITY-AND-OPS-001.md): `SOURCE_CI_PASS` (opt-in bounded demand-aware warm-target elasticity with SQLite `v3 -> v4` migration & redacted `POST /api/v1/coordination/demand-signal`, Quiet Hours overnight/offset schedule weights in local Auto Policy & Hub coordination + Desktop editor/dry-run, authenticated redacted Prometheus `GET /api/v1/metrics`, opt-in read-only release-channel update checker & guided upgrade CLI/Desktop card, Linux `aarch64` ARM64 cross-built Hub & Node bundles with ELF/zero-OpenSSL checks; exact `main` hosted Desktop `17797172643` / Hub x64 `17795449725` / Node x64 `17796303238` / Hub ARM64 `17797465841` / Node ARM64 `17796467777`); `PRODUCTION_MUTATION=false`; real ARM64/Prometheus/elasticity deployment remains `LIVE_UNPROVEN` | `RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001` (`1.0.0-rc.1`) |
| RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001 (`1.0.0-rc.1`) | ACCEPTED | `99286e82181eb0139133747bad7587e5146b7a6d` | #96 (PR CI `51661280357` PASS; main CI `51663366119` PASS; independent exact-head audit PASS on `02dcee6ca4cf5c523aa3624f350aab8b6adb4d13`) | [Goal checklist](RM-V10-GA-READINESS-AND-CONTRACT-FREEZE-001.md): `SOURCE_CI_PASS` ([v1.0 Contracts](../docs/v1.0-contracts.md), golden `0.2.0-rc.7 -> 1.0` config & SQLite `v1 -> v4` migration/online-backup matrices, actionable Windows/Linux/Hub `doctor` hints, bilingual [v1.0 Operator Guide](../docs/v1.0-operator-guide.md) & [CHANGELOG](../CHANGELOG.md), [v1.0 Benchmarks](../docs/v1.0-benchmarks.md), exact `main` hosted Desktop `17800481505` / Hub x64 `17800645233` / Node x64 `17799179174` / Hub ARM64 `17800670199` / Node ARM64 `17799883774`) + Owner-authorized live qualification (`PASS`): live managed Linux x64 Hub upgrade (`0.5.0-rc.1 -> 1.0.0-rc.1`, online SQLite backup, lossless `v3 -> v4` migration, `401` unauth `/metrics`, live HTTPS `200` redacted `/metrics`) and live Windows x64 workstation upgrade (`Install.cmd` activation, preserved `0.5.0-rc.1` rollback slot, live `doctor` hints, live zero-secret `host-activity-hint.json`, untouched Runner Listener); Cloud Linux Node & WSL2 live deployments deferred (`LIVE_UNPROVEN`) | `v1.0.0` stable release cut & public Tag/Release |
| RM-V10-RELEASE (`v1.0.0` stable GA) | ACCEPTED | `9a984353b3addaf9b56429cd198492ab808f2997` (Tag `v1.0.0`, Release published) | #97 (PR CI `51967749864` PASS; main CI `51969437761` PASS; docs PR #98 `f3351d40` PASS) | Official `v1.0.0` (`channel=stable`) published with 14 verified hosted assets; Owner-authorized live Hub & Windows x64 workstation upgraded to stable `1.0.0` (`PASS`); Cloud Linux Node & WSL2 remain `LIVE_UNPROVEN` | `v1.1.0` Supply Budget, `workflow audit`, templates & monitoring pack |
| RM-V11-BUDGET-AUDIT-OPS (`1.1.0`) | ACCEPTED | `f4e423a5d3628ad515194a6112e9b5598787b580` | #99 (PR CI `51988031590` PASS; main CI `51990142121` PASS; independent exact-head review PASS on `cc319a6a2c4b6299204f07bed04aef604399cc71`) | `SOURCE_CI_PASS`: Opt-in Supply Budget & Thermal Cooldown (`src/budget_guard.rs`, Desktop UI, `runnermesh budget`), offline `runnermesh workflow audit` static security/flood scanner (`src/workflow_audit.rs`), official `templates/workflows/` (dual-track OSS CI + demand-signal bridge), `monitoring/` Grafana/Prometheus pack, and `packaging/channel/stable.json`; live activation bundled with `v1.2.0` rollout | `v1.2.0` User-Session onboarding, macOS ARM64 Node & `winget`/`scoop` manifests |
| RM-V12-ONBOARDING-MACOS-PACKAGING (`1.2.0`) | ACCEPTED | `ae9a670a3799b967b451f66872ce0a3f88f37976` | #100 (PR CI `52001541509` PASS; main CI `52003127682` PASS; independent exact-head review PASS on `3b2d68b27797248c99b273e71ef3a5f3ae7976ec`) | `SOURCE_CI_PASS` + Owner-authorized live Managed Linux x64 Hub & Windows x64 workstation upgrade (`PASS`, preserved `1.0.0` rollback slot, live `budget status`, `runners onboarding`, `workflow audit`, HTTPS Mesh `CONNECTED`); macOS live field activation remains `LIVE_UNPROVEN` | `v1.2.1` `macos-workstation` protocol allowlist & 6-platform Release |
| RM-V121-MACOS-PROTOCOL-RELEASE (`v1.2.1` official 6-platform Release) | ACCEPTED | `2c5b791b48edf892c236aef515b610b5b45500f4` (Tag `v1.2.1`, Release published) | #101 (PR CI `52029142961` 6/6 + macOS `52029142916` PASS; main CI `52030957141` 6/6 + macOS `52030957034` PASS; independent exact-head review PASS on `9508d37873700cd8ac0736a2d5a8e699c310f77a`) | Official 6-platform `v1.2.1` (`channel=stable`) published with 16 verified hosted assets (Windows x64 Desktop `17945046910`, Linux x64 Hub `17944945580` / Node `17945040527`, Linux ARM64 Hub `17944233042` / Node `17944931065`, macOS ARM64 Node `17943748832`), `"macos-workstation"` protocol/Hub allowlist, and 2s macOS `vm_stat` cache; macOS live field activation remains `LIVE_UNPROVEN` | `v1.3.0` (`workflow init`, `runners setup`, local & Hub `insights`) |
| RM-V13-SETUP-WORKFLOW-INSIGHTS (`1.3.0`) | ACCEPTED | `7fb6d7c69da027a83480ece100dcc9b711a75f10` | #102 (PR CI `52035648271` 6/6 + macOS `52035648384` PASS; main CI `52037246556` 6/6 + macOS `52037246571` PASS; independent exact-head review PASS on `0d30e4119694a696a5bde89848078ac452d6753c`) | `SOURCE_CI_PASS` + Owner-authorized live Managed Linux x64 Hub & Windows x64 workstation upgrade (`PASS`, preserved `1.2.0`/`1.0.0` rollback slots, live HTTPS `mesh insights`, `insights`, `workflow init`/`audit --fix-hint`, `runners setup`); 6-platform hosted artifacts verified (`Desktop 17947646137`, `Hub x64 17947132976`, `Node x64 17946877619`, `Hub ARM64 17947138027`, `Node ARM64 17947456456`, `macOS ARM64 17945934121`) | `v1.4.0` persistent 7d ledger, Desktop Workflow Studio, Hub redacted Webhooks & release automation |
| RM-V14-LEDGER-STUDIO-WEBHOOKS-RELEASE (`1.4.0`) | ACCEPTED | `ebae643562ea7f89a491cf229ab54bae0c9a308b` | #103 (PR CI `52142544673` 6/6 PASS; main CI `52146718668` 6/6 + macOS `52146718718` PASS; independent exact-head review PASS on `7069acf311bb48411382d1e0f90fff7dc9270178`) | `SOURCE_CI_PASS` + Owner-authorized live Managed Linux x64 Hub & Windows x64 workstation upgrade (`PASS`, preserved `1.3.0`/`1.2.0`/`1.0.0` rollback slots, live persisted `budget-ledger.json`, live HTTPS `mesh alerts status` & `mesh insights`); 6-platform hosted artifacts verified (`Windows x64 17991682290`, `Hub x64 17991097175`, `Node x64 17991585913`, `Hub ARM64 17991730329`, `Node ARM64 17991446455`, `macOS ARM64 17991756698`) | `v1.5.0` Cuff-Link Volumetric Hologram UI overhaul |
| RM-V15-CUFFLINK-HOLOGRAM-UI (`1.5.0`) | ACCEPTED | `ea04680a66b87c11bb87c828aad9f149d9afe986` | #104 (PR CI `52356748554` 6/6 PASS; main CI `52362418718` 6/6 + macOS `52362418721` PASS; independent exact-head review PASS on `b45e58e92e1791720fdcba5f23b67c619d2cb3ed`) | `SOURCE_CI_PASS` + Owner-authorized live Managed Linux x64 Hub & Windows x64 workstation upgrade (`PASS`, preserved `1.4.0`..`1.0.0` rollback slots; 6-platform hosted artifacts verified `Windows x64 18078747531`, `Hub x64 18077983820`, `Node x64 18077958913`, `Hub ARM64 18078142646`, `Node ARM64 18079385460`, `macOS ARM64 18077314916`) | `v1.5.1` plain domain terminology restoration keeping all animations |
| RM-V151-CLEAR-COPY-KEEP-MOTION (`1.5.1`) | ACCEPTED | containing protected-main merge | containing implementation PR | `SOURCE_CI_PASS`: Restores plain, self-explanatory RunnerMesh domain labels across Desktop & Tray while preserving 100% of `v1.5.0` animations (`ChiralField.svelte`, `gsap` timelines, inverted sweep bars, `HoldButton`, Web Audio SFX, radial gauges, 4×4 supersampled tray icon, and strict `style-src 'self'` CSP cleanliness) | Owner-authorized live Windows Desktop upgrade to `1.5.1` |
| Overview topology | ACCEPTED | `d7efeabc3c009dedc19976f0ee3644b8a42cea46` | #106 | Local and read-only Hub topology, scoped evidence and background suspension. Windows, Linux and macOS checks passed. | none |
| G01-G10 + G06R + G10R | ACCEPTED | historical accepted main | #1-#13 | frozen domain/runtime/product foundation | none |
| Windows no-tasklist hotfix | ACCEPTED | `b6dfdf92dae4e9ba20a2a4abc4e6ee26a356ab1b` | #18 | native ToolHelp process snapshot; console-flash regression closed | none |
| Roadmap v2 | SUPERSEDED | `2621548d685fde4a9910b675192de39ee791649f` | #19 | retained historical reset; Roadmap v3 governs remaining execution | Roadmap v3 |
| Roadmap v3 governance truth | ACCEPTED | `af0c14e63f070409c7c31f92c986aca5214ac379` | #29 | accepted health-audit conclusions; parallel source lane plus H1 merge gate | follow the eight execution blocks |
| Historical G11 qualification | SUPERSEDED | N/A | N/A | V3/V4/V4R/V4S remain private evidence; their v0.1 qualification authority was retired by the Owner | none |
| PR #17 bounded executor | SUPERSEDED | `a8a028e472ff1271003ee161b7307c3e70818b40` | #17 closed | exact-scope/no-signal evidence preserved by ADR 0004 and accepted G11R; run-once path obsolete | none |
| P0 supervised baseline restore | SUPERSEDED | `9501376ad1cddd3f0a29c9350f603bb5e9b8a60f` | N/A | its one fresh retry remains exhausted; no live target observation or mutation started; the Owner retired this historical target from v0.1 authority | none |
| Independent Auditor admission | PREPARED | containing protected-main merge | containing implementation PR | read-only/never profile plus one-child admission preflight; packaged-shell resolution is scoped to the child environment; admission is not audit acceptance | reuse for bounded independent reviews; grant only the exact evidence scope each audit requires |
| GOV1 governance reset | ACCEPTED | PR #20 accepted | #20 | public ledger and PR-only governance foundation | none |
| Fast Lane v2 CI/audit automation | ACCEPTED | `03d2a1c64ccbe0c113d5cd6acd4127cd208dda2f` | #26 | conservative classification, deterministic audit, stable `CI Gate`, hosted Windows/Ubuntu coverage | keep full post-merge code main CI |
| DVP1 developer velocity pack | ACCEPTED | containing protected-main merge | containing implementation PR | anti-sleep train wrapper; docs-main fast path; exact-head candidate, wait, merge, and main-health helpers; compact ledger/receipt policy | productization salvage preparation |
| G11R-A admission architecture | ACCEPTED | `91cf656fde0b365fb97197c1bef93991a4f44c6e` | #21 | ADR 0004 selects exact-runner `runnermesh-admit` and two-phase withdrawal | none |
| G11R-B lifecycle implementation | ACCEPTED | `0c76e10f67d563f2dadc4914b5eefaa29a73d858` | #24 | exact-scope REST seam, desired/achieved state, drift refusal, no normal Worker signal | H1 live adapter source |
| G11R-C qualification contracts | ACCEPTED_SOURCE | accepted label-specific package | #25 | eleven-gate fail-closed verifier, inert workflow template, one H1 transaction family, synthetic restore proof | live adapters and Owner prerequisites |
| H1 live adapters/readiness source | ACCEPTED_SOURCE | containing protected-main merge | #30 + containing H1 preparation correction PR | fixed-authority transport, strict read-only private-artifact binding verification, frozen candidate/transaction workflow identities, step-scoped server-valid runner-context assertion, workflow/routing/readiness collectors, and privacy-safe ACL reset round-trip proof; exact-head CI Gate, focused trust review, and post-merge full main CI required; tests remain synthetic-only | Owner configuration and fresh live readiness |
| H1 one-shot qualification | PASS | authoritative `5a7205ed8fc2e20b64fb3157792800c113e7e502`; private evidence retained outside the public repository | #41 | fresh official target authority accepted; live readiness passed 11/11; the bounded advertise/route/preserve/withdraw/absence/drain/re-advertise/reconnect transaction passed; independent baseline restoration passed; no Worker was signaled and the historical P0 target remained untouched | G12-G15 productization acceptance |
| G12 autostart | ACCEPTED | `4ec66407486c78e0278c470ee6808850a7e01d78` | #33 | current-user Startup backend targets the stable installed entry with create-new and exact-handle conditional removal; sandbox ownership and unrelated-content preservation coverage | integrated G15R sandbox proof |
| G13 versioned install | ACCEPTED | `4ec66407486c78e0278c470ee6808850a7e01d78` | #33 | immutable explicit-root versioned install, fail-closed path/reparse validation, and durable interruption reconciliation for slot and activation changes | integrated G15R sandbox proof |
| G14 update + rollback | ACCEPTED | `4ec66407486c78e0278c470ee6808850a7e01d78` | #33 | staged update, active-job deferral, second payload-digest binding, activation rollback, and recovered provenance source accepted | integrated G15R sandbox proof |
| G15 packaging + doctor | ACCEPTED | `4ec66407486c78e0278c470ee6808850a7e01d78` | #33 | explicit-input package uses one verified byte stream for contents and SHA-256, exact full commit provenance, bounded archive safety, and isolated doctor source | integrated G15R sandbox proof |
| G15R integrated pre-H2 RC | PASS | authoritative `fdd9fe6b90a4d1f79e6100c0646eb705c5f264ab` | #49 BOM fix on main; hosted Immutable RC `42452639359`; ledger PR for this row | hosted archive/operator SHA-256 verified; package verify/extract PASS; g15r-rc-smoke PASS on hosted extract; package/update/rollback/uninstall lib evidence PASS; BOM ancestor + `.runner` BOM fixture PASS; Cursor self-review only — not an independent security acceptance | H2 Owner Gate with new authorization token |
| H2/G16-A real cutover | SUPERSEDED | historical G15R RC `fdd9fe6b90a4d1f79e6100c0646eb705c5f264ab` | N/A | prior attempt FAIL_POST_MUTATION with RESTORE PASS; standalone v0.1 release superseded by LRM main consolidation | none |
| H2/G16-B sustained dogfood | SUPERSEDED | N/A | N/A | superseded by LRM `0.2.0` live qualification & dogfood | LRM RC live activation & Tx-2 |
| G17 RC closeout | SUPERSEDED | N/A | N/A | superseded by LRM `0.2.0` release closeout | LRM RC live qualification |
| H3/G18 v0.1.0 release | SUPERSEDED | N/A | N/A | standalone `v0.1.0` publication retired; next public release target is `v0.2.0` line | Owner release authorization |

## Current public repository baseline

Roadmap v3 began from authoritative `main`:

```text
490852e219c74a0312e955e3eabeae02737bfc08
```

Future agents must refresh remote state rather than assuming this SHA remains
current.

## Governance status

Verified against the active repository ruleset on 2026-08-31:

```text
ROADMAP_V3=ACCEPTED
MAIN_PROTECTION=ENFORCED
MAIN_RULESET=protect-main
REQUIRED_CHECK=CI Gate
MAIN_BYPASS=NONE
DIRECT_PUSH_TO_MAIN=BLOCKED_BY_PULL_REQUEST_RULE
FORCE_PUSH_TO_MAIN=BLOCKED
MAIN_DELETION=BLOCKED
STRICT_REQUIRED_STATUS_CHECKS_POLICY=false
POST_MERGE_MAIN_CODE_CI=FULL_WINDOWS_UBUNTU
POST_MERGE_MAIN_DOCS_CI=LIGHTWEIGHT
```

Full Windows and Ubuntu CI remains enabled for code changes on `main` because
the required check does not require an up-to-date base. Docs-only main pushes
use the lightweight Fast Gate plus stable `CI Gate`. Do not merge a next PR
until the prior risk-appropriate post-merge `main` run is healthy.

## Source lane and Owner lane

```text
EXECUTION_MODEL=PARALLEL_SOURCE_PREP_WITH_H1_MERGE_GATE
P0_PRODUCT_BLOCKER=false
H1_TARGET_AUTHORITY_BLOCKER=false
H1_TARGET_AUTHORITY_WAITING_FOR_OWNER=false
P0_SOURCE_DEVELOPMENT_BLOCKER=false
H1_SHOULD_BLOCK_SOURCE_PREPARATION=false
G12_G15_SOURCE_PREPARATION_ALLOWED=true
H1_ENTRY_AUTHORITY=P0_PASS_OR_OWNER_RETIRED_HISTORICAL_P0_PLUS_FRESH_TARGET_SELECTED
G12_G15_ACCEPTANCE_REQUIRES_H1_QUALIFICATION_PASS=true
G12_G15_ACCEPTANCE_REQUIRES_H1_RESTORE_PASS=true
G12_G15_ACCEPTANCE_REQUIRES_H1_TARGET_AUTHORITY_ACCEPTED=true
```

P0/H1 waiting does not automatically block safe source-only work. G12-G15 may
be selectively extracted, corrected, tested, and prepared as focused drafts.
They remain unaccepted and unmergeable as product milestones until H1
qualification, restoration, and target authority all pass.

## Current admission decision

```text
G11R_A=ACCEPTED
ADMISSION_ARCHITECTURE=GITHUB_NATIVE_DYNAMIC_ADMISSION_LABEL
RESERVED_ADMISSION_LABEL=runnermesh-admit
WITHDRAWAL_PROTOCOL=TWO_PHASE
SCHEDULER_LINEARIZABILITY=NOT_CLAIMED_WITHOUT_UPSTREAM_GUARANTEE
SEMANTIC_WEAKENING=false
G11R_B=ACCEPTED
G11R_C=ACCEPTED_SOURCE
H1_READINESS_VERIFIER=PASS_SYNTHETIC
H1_LIVE_ADAPTER_SOURCE_READY=true
H1_NON_MUTATING_READINESS=PASS_11_OF_11
H1_OWNER_BUNDLE_SOURCE_PREPARED=true
MASTER_GOAL_PHASE=F4_H2_WAITING_FOR_OWNER
MASTER_GOAL_STATE=PREPARING
P0_HISTORICAL_TARGET_RETRY_EXHAUSTED=true
HISTORICAL_P0_V0_1_AUTHORITY=RETIRED_BY_OWNER
FRESH_OFFICIAL_H1_TARGET_SELECTED=true
H1_TARGET_AUTHORITY=ACCEPTED
H1_MUTATION_ALLOWED=false
LIVE_READINESS_EXECUTED=true
H1_LIVE_READINESS=PASS_11_OF_11
H1_EXECUTED=true
H1_QUALIFICATION=PASS
H1_RESTORE=PASS
G15R=PASS
G15R_EVIDENCE_CLASS=CURSOR_SELF_REVIEW_PLUS_HOSTED_RC_SANDBOX
INDEPENDENT_SECURITY_ACCEPTANCE_FOR_H2=PENDING
H2_RC_READY=true
SUPERSEDED_RC_COMMIT=cdacba62d47dd281968fb4cb365687218a10d7e5
SUPERSEDED_RC_ARCHIVE_SHA256=1c96607e067f97ccb0a174ee6602f7306067b86b016b60640dd93e75226ca6af
RC_COMMIT=fdd9fe6b90a4d1f79e6100c0646eb705c5f264ab
RC_ARCHIVE_SHA256=b9e7e3ec19a999f4b62038e1c267e8c90517921c0fcb418c6c54a3c9f12bb571
RC_OPERATOR_HELPER_SHA256=78838d65c7432753ef63fbcda9e1e813b7fe0b739c15ad4423cf061f266958d9
RC_HOSTED_WORKFLOW_RUN=42452639359
RC_IDENTITY=FRESH_AFTER_BOM_FIX_REQUALIFICATION
NAMED_PIPE_EXPLICIT_DACL=PASS
RELEASE_SECURITY_DEBT_BLOCKING=0
H2_CUTOVER=WAITING_FOR_OWNER
H2_RESTORE=PASS_PRIOR_ATTEMPT
H2_RUNTIME_METADATA_BOM_DEFECT=FIXED_ON_MAIN_PR49
H2_CUTOVER_AUTHORIZATION=SUPERSEDED_BY_LRM_CONSOLIDATION
H2_CUTOVER_AUTHORIZED=false
MAIN_CONSOLIDATION_LINE=LRM_0_2_0_RC5
LRM_RC4_QUALIFICATION_SCOPE=LIVE_TESTED_DEFECTS_FIXED_IN_RC5
LRM_RC5_SOURCE_COMMIT=8b26eb077acff680f899686fd46aa0d3bfdb5ba5
LRM_RC5_MERGE_COMMIT=6c12b1eb577a3f14c50bdeed4e4d22b903a7fb1f
LRM_RC5_CI_GATE=PASS
LRM_RC5_ISOLATED_UPGRADE_ROLLBACK=PASS
LRM_RC5_LIVE_ACTIVATION=SUPERSEDED_BY_RC7
LRM_RC5_LIVE_TX2=SUPERSEDED_BY_RC7
RC7_SOURCE=ACCEPTED
RC7_MAIN=2b1e3d62d88b09cad70cd717f363df5c5de333d0
RC7_MAIN_CI=PASS_50498803322
RC7_LIVE_SCOPE=OWNER_REPORTED_PARTIAL_PASS
RC7_LIVE_GAMING_READBACK=UNPROVEN
RC7_LIVE_ACTIVE_DISABLE_RESTORE=UNPROVEN
GLOBAL_DRAIN_EXIT=NOT_MET_FAIL_CLOSED
NEXT_TRAIN=RM-V06-V10-DELIVERY-PLAN
NEXT_SOURCE_GOAL=RM-V07-DEMAND-ELASTICITY-AND-OPS-001
V03_TARGET_CANDIDATE=0.3.0-rc.1
V03_P0_SOURCE_STATE=ACCEPTED_PR84
V03_MAIN=8548ea262a0f495987928ed24a2b149f20c56057
V03_MAIN_CI=PASS_50517446776
V03_HOSTED_ARTIFACT=17322046960
V03_P1_PRESSURE_GPU=DEFERRED
V03_LIVE_ACTIVATION=DEFERRED_SAFE_PRECONDITION
V03_LIVE_DOGFOOD=UNPROVEN
V04A_SOURCE=ACCEPTED_PR86
V04A_MAIN=a3037dc364d44651aebceeb23c3acf13cbc81c30
V04A_MAIN_CI=PASS_50602570061
V04A_NODE_ARTIFACT=17356552497
V04A_HUB_ARTIFACT=17356386531
V04A_FIRST_USE_CLOSEOUT=ACCEPTED_PR88
V04A_REAL_HUB_DEPLOYMENT=OWNER_REPORTED_PASS
V04A_REAL_MULTI_DEVICE_ENROLLMENT=SINGLE_WORKSTATION_PASS_MULTI_PENDING
V04A_PRODUCTION_ADMISSION=OWNER_GATED_PER_HOST
V04B_REMOTE_MANAGEMENT=ACCEPTED_PR89_SINGLE_WORKSTATION_LIVE_PASS
V04B_MAIN=181becb12878104fc054b0d7f6e091d19204863d
V04B_MAIN_CI=PASS_51157675863
V04B_NODE_ARTIFACT=17589109361
V04B_HUB_ARTIFACT=17590346143
V04_GA_HARDENING_MAIN=7ec1ef820f2c05fd7e64acc1a6be7b46e2588ed6
V04_GA_HARDENING_PR=90
V04_GA_HARDENING_MAIN_CI=PASS_51481733415
V04_GA_HARDENING_NODE_ARTIFACT=17726586779
V04_GA_HARDENING_HUB_ARTIFACT=17725966055
V05_CAPACITY_COORDINATION_TARGET=0.5.0-rc.1
V05_MAIN=0a20cc6d5ce023906b9f59177cdac7803b1822fd
V05_PR=91
V05_MAIN_CI=PASS_51491547289
V05_NODE_ARTIFACT=17731260221
V05_HUB_ARTIFACT=17730180853
V05_SINGLE_HOST_HUB_LIVE_UPGRADE=OWNER_REPORTED_PASS
V05_LIVE_MULTI_NODE_PILOT=UNPROVEN
V06_V10_DELIVERY_PLAN=ACCEPTED_PR92
V06A_LINUX_HEADLESS_NODE_TARGET=0.6.0-rc.1
V06A_MAIN=ecb57b82a7404db76ff3a50595b93daf760c80a9
V06A_PR=93
V06A_MAIN_CI=PASS_51639541926
V06A_DESKTOP_ARTIFACT=17791345887
V06A_HUB_ARTIFACT=17789683323
V06A_NODE_ARTIFACT=17790122229
V06A_SOURCE_STATUS=SOURCE_CI_PASS
V06A_LIVE_LINUX_DEPLOYMENT=LIVE_UNPROVEN
V06B_WSL2_BRIDGE_PERCEPTION_TARGET=0.6.0-rc.2
V06B_SOURCE_STATUS=SOURCE_CI_PASS
V06B_LIVE_WSL2_GPU_DEPLOYMENT=LIVE_UNPROVEN
HEADSCALE=DEFERRED
HUB_ARCHITECTURE=HEADLESS_MONOREPO_IMPLEMENTED
D1_CROSS_CONTROLLER_HANDOFF=DEFERRED
PUBLIC_PRE_RELEASE=v0.2.0-rc.2
```

Unknown identity, selector ownership, routing, workflow, credential, local
binding, rollback, recovery, or Owner evidence fails closed.

## Remaining security debt

```text
PRIVATE_EVIDENCE_ACL_HARDENING=PASS
ACTIONS_CHECKOUT_IMMUTABLE_PINNING=RESOLVED_AT_H1_SOURCE
ACTIONS_CHECKOUT_PIN=3d3c42e5aac5ba805825da76410c181273ba90b1
NAMED_PIPE_EXPLICIT_DACL=PASS
```

The authorized private evidence ACL and fresh-target bindings are established;
their identities remain outside this public repository. Public docs and
fixtures contain no private identities.

## Update rule

After every accepted Goal/PR merge or material blocker change, update only
decision-relevant rows. `WAITING_FOR_OWNER` is resumable control state, not a
failure. Never reuse an old nonce, transaction, handoff, preflight, or Owner
authorization. After mutation, report qualification and restoration
independently.
