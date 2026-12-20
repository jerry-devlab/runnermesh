# RunnerMesh Hub — external managed lifecycle handoff (v0.4-A)

Status: **Approved deployment design and checklist; target-specific plan,
admission and real qualification pending.** Companion to
[RM-V04A-FIRST-USE-AND-DEPLOYMENT-001](RM-V04A-FIRST-USE-AND-DEPLOYMENT-001.md).
This public contract is intentionally generic; actual inventory, host IDs,
paths, addresses, policy payloads and approval receipts are private.

## 1. Ownership and artifact

The Hub is a small Linux x64 Rust/Axum/SQLite native service, not a Web UI,
not a container stack by default, and not a second deployment platform.
JIT/JIC (or another supported external deployment manager) owns lifecycle,
declared executable/unit/config/resources/health and upgrade. Follow the
**actually installed Core and selected configuration contract**, not
arbitrary repository main. RunnerMesh owns its API and database schema;
no self-update, no implicit JIT/JIC bootstrap. The existing Node paired
installer and Hub artifact remain independently upgradable.

Use the exact accepted hosted package, verified provenance and checksums,
including exact ELF bytes. Portable packaging and generic unit templates
are not authorization to run stock manual `sudo install` or `systemctl`
commands on a managed host. Choose the native-files lifecycle adapter
where supported (or an equivalently qualified provider); handle an archive
as controlled staged input, not an arbitrary install script. Verify target
OS/arch/ABI/dependencies rather than assuming portable GLIBC.

## 2. Read-only host and JIT/JIC preflight

- Confirm intended target and approved access route; inspect `jit release status`,
  `jit config status --host <host>`, `jit service --help`, selected policy
  and matching service-lifecycle skill/guide. Read effective deployment,
  upgrade, native resource policy, service inventory and actual service
  health. Confirm current authorizations, existing management and
  supported install/uninstall/recover/rollback facilities.
- Record installed Core SHA, active/previous JIC digest/trust mode,
  service-specific ownership, source commit, host policy, available
  CPU/memory/disk, listener/route/TLS inventory and health baseline.
  Use read-only status/plan; do not invoke mutation-capable doctor
  against an incumbent database as a preflight read.
- Use `jit service template` / `local-plan` and actual installed
  provider-specific preview for new services, or admitted-profile
  `jit service install <id> --dry-run` when supported. An offline
  template/PROPOSED result is not a host plan. Bind protected artifact,
  source/catalog digest, service account, current host boot/prestate,
  active JIC, operation UUID, plan SHA and applicable admission.
  Never fabricate a grant, key, release, receipt or CLI support.
- Existing personal-administration mode should remain in force; use
  installed Owner no-new-key administration path when admitted. Legacy
  signed paths remain governed by existing trust; do not generate or
  change keys or switch trust mode to bypass a gate. Ordinary permitted
  upgrades use their enrolled policy, not a new signature or JIC PR for
  every version. No Core upgrade, general JIT/JIC work or fleet repair.

## 3. Narrow JIC service profile / lifecycle design

Prepare private narrowly scoped declaration for service ID
`runnermesh-hub` with the current schema, using existing native service
examples as references, not copying other services' data or trust.
Expected locations in the config repository (adapt to current contract):
`services/<id>/definition.yaml`, `services/<id>/install.yaml` with v2
resources/capabilities, generic templates, `hosts/<host>/services/<id>/service.yaml`,
`release.yaml` and only the minimal host inventory/installation selection/
new route declaration actually required. No real host entry in public
RunnerMesh. No change to existing service declarations or host policy
outside the exact new service addition; if shared changes are required,
obtain separate approval or defer.

- Identity: native/systemd, dedicated non-root service account and
  independent managed app root; resolve binary path from current JIT/JIC
  approved path policy (not stock /usr/local/bin). Explicit unit,
  config and durable private data root; runtime/log/backup paths as
  existing policy permits. Declare every resource's owner, disposition,
  health observation and forward/reverse capability; no recursive
  destructive cleanup; preserve state, SQLite DB/WAL, token-verification
  state and config on upgrades/uninstall as specified.
- Network: literal loopback bind (choose free approved port, stock
  example 8787 not a reservation). No anonymous fleet endpoint,
  public plaintext, existing 443 takeover or direct backend exposure.
  Off-loopback Windows clients need valid OS-trusted HTTPS; choose new
  approved API route/endpoint with correct DNS/cert and restrictive
  ingress using already supported infrastructure, or block. No new
  overlay/headscale, firewall weakening, trust bypass, shared route
  replacement, proxy/other service restart. Any new route/TLS change
  must be explicitly admitted and independently shown non-disruptive;
  if not possible defer deployment or real connections. Do not assume
  a web login/OIDC redirect is compatible with bearer-only API.
- Unit: non-root, tight filesystem permissions, no privilege escalation,
  explicitly authorized writable state; reasonable resource bounds and
  clean SIGTERM + restart. No API/secret-bearing request body, bearer
  header or provisioning token in proxy/service logs. Read-only health
  minimal; detailed API uses scoped tokens. Keep Hub credentials apart
  from GitHub Runner PATs.
- Recovery: consistent DB backup and integrity/migration compatibility
  check, previous executable and config policy, rollback/recovery plan
  with exact operation journal+data. First install reversal is distinct
  from routine version rollback; preserve durable data and shared
  resources, no host-wide rollback merely for one failed service.
  No destructive production proof or token export.
- Upgrade ownership: `authority: jif`, `self_update: forbidden`,
  `update_mode: on-demand` or equivalent admitted policy. Bind
  service/component and protected local release policy digest as current
  schema requires, exact version/target/digest from authorized source,
  native-files adapter, SemVer/RC channel/pin, compatibility boundary,
  health, data guards and compensation. No broad auto-enrollment or
  automatic update timer, no tag/Release or third-party publication
  during this Goal. If current RC can be installed but cannot be
  enrolled under supported durable update policy, mark
  `BLOCKED_CONTRACT` rather than claim managed operational acceptance.
  Preserve artifact in authorized immutable private custody before
  hosted CI expiration. Any separate publisher/catalog work must be
  compatible with existing policy and separately admitted.

## 4. Explicit deployment and no-interference gates

| Gate | Required proof |
| --- | --- |
| L0 | Installed Core / selected JIC / current help / host service health / available ownership boundaries; missing = BLOCKED |
| L1 | Verified exact Node/Hub artifacts and isolated native install/health/stop/upgrade/backup/rollback; no broad changes |
| L2 | Private proposed JIC diff + schema/CI, provider plan with exact artifact and scope, route/TLS proof, Op/Plan IDs, recovery and scoped Owner approval; before any target effect |
| L3 | Admitted exact JIC selection and provider dry-run; readback, then only authorized install, no ad hoc manual install or raw port exposure |
| L4 | Hub exact identity, unit/health, TLS Windows readback, auth negative checks, local-report/reconcile if required, declared service visible and `jit service upgrade runnermesh-hub --dry-run` current or qualified plan; no missing policy/adapter |
| L5 | Independent before/after neighboring service/process/workload/listener/route/health observations, unchanged unrelated config/data; Hub-only recovery proven in isolation, private receipts and scoped uninstall/data retention |

Use normal protected repository PR/CI where actual JIC change is admitted;
separate from RunnerMesh product PR. Plan/authorization not interchangeable.
Existing JIT/JIC selection may change only to admit the new service under
exact reviewed scope and preserve other effective declarations. Any change
to unrelated running services, routes, proxy, ingress, auth, DNS, TLS,
host firewall, Docker networks/volumes or control-plane configuration
outside the approved new service is prohibited. No restart of existing
services, no automatic rollback of other workloads, no Headscale work.
Stop if an isolated new service install cannot be proved non-interfering.
Do not count read-only host assessment or docs compatibility as actual
deployment success.

## 5. Evidence, bounded handoff and rollback

Keep private `HUB-DEPLOYMENT-PLAN`, artifact verification, exact installed
Core/JIC provenance, pre/post no-interference evidence, scoped approval,
operation/resume/recovery receipts, effective config, host health, data
backup reference and authorized credential **metadata only**. Keep public
receipt limited to status (PASS/BLOCKED/UNPROVEN), sanitized reasons and
product commit/artifact references; do not leak target details, config
secrets, real tokens, hashes of secret material, or private paths.
On failure, recover only the new service via applicable approved JIT
inverse, preserving last known good host and data, record qualified
restore or stop at Owner; never retry unproven plan repeatedly.
