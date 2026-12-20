# RM-V03-LIVE-AND-V04A-MESH-TRAIN-001

Status: **Executed and closed (PR #86).** v0.3 live activation DEFERRED_SAFE_PRECONDITION, no mutation; v0.4-A source PASS at `a3037dc364d44651aebceeb23c3acf13cbc81c30`, main CI 50602570061, Node 17356552497 and Hub 17356386531. Production deployment and multi-device enrollment UNPROVEN. Historical execution contract below; do not rerun. Next [v0.4-A first-use closeout](RM-V04A-FIRST-USE-AND-DEPLOYMENT-001.md).

## Order and baseline

1. `RM-V03-LIVE-ACTIVATION-001`: one narrowly authorized workstation
   activation/first-use attempt of the exact already accepted rc.1 artifact,
   only after real preconditions PASS. [Transaction contract](RM-V03-LIVE-ACTIVATION-001.md).
2. `RM-V04A-MESH-OBSERVATION-001`: source-only first headless Hub and
   Desktop read-only Mesh. [Executable Goal](RM-V04A-MESH-OBSERVATION-001.md).
3. Stop with exact main `0.4.0-rc.1` Node+Hub candidate and receipts.
   Future server deployment, user device enrollment, v0.4-B remote commands
   and v0.5 coordination require separate authority.

Accepted starting source: `8548ea262a0f495987928ed24a2b149f20c56057`
(rc.1, #84, CI 50517446776); use containing planning merge as source start
and check any descendants. No repeat of previous PR #84 implementation or
historical qualification. One active Implementer on designated Windows
workstation. Read AGENTS and actual execution ledger; keep private host
paths/details in local artifacts only. Source budgets 6–10 h, hard 12 h;
activation 15–30 min separately; no delay for natural dogfood or re-run of
the same blocked precondition. Work with exact artifacts.

## Control flow

- If initially preflight blocks (including active Agent global UNKNOWN
  preventing supported stop), leave current install/startup/Runner state
  untouched, write DEFERRED_SAFE_PRECONDITION and continue source lane.
- If live activation succeeds, preserve healthy rc.1 and unchanged
  prior settings, allow natural daily use while isolated source develops.
- If a scoped mutation fails but official restore/reconciliation is fully
  proved, record FAIL/RESTORE PASS, do not retry; continue source lane only
  on healthy baseline. If restore or actual production state is ambiguous,
  stop all work for Owner; do not hide mutation or proceed.
- No forced exit, reboot, sign-out, real workflow launch, real credential
  access or registry/label/service changes. No operation against other
  devices/servers, no production Hub, no tag/release.
- Total train receipt separately reports live result/restoration and whether
  any actual production mutation occurred; source acceptance only on its
  own tests/CI/review. Source PASS and deferred live qualification can
  coexist. Distinguish RC acceptance from full live readiness.

See [ADR 0008](../docs/adr/0008-headless-mesh-monorepo.md) and
[the approved product roadmap](RM-V03-V05-DELIVERY-PLAN.md).
