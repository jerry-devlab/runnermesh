# RM-LRM-WINDOWS-DESKTOP — Windows desktop delivery

Status: **PREPARED**. The first implementation Goal is scoped to source and
sandbox work. Later stages need their own focused Goals and selected quality
gates. Product scope is in the [desktop roadmap](../docs/lrm-windows-desktop.md).

## Start and authority

- Repository: `jerry-devlab/runnermesh`. Record the exact `origin/main` that
  contains this plan and read the current [execution ledger](RM-V0_1-EXECUTION-STATUS.md).
- LRM integration predecessor: `b636998d665fce2f4e848c4c2b1f286c4a21f2ff`
  on `feat/lrm-productization`. The Owner's `.desktop.8` source and evidence
  are supplied to the Implementer through the workstation handoff.
- Confirm ancestry, a clean dedicated worktree and one Implementer writer.
  Use the accepted desktop tree for reproducing behavior. Review any base
  changes before opening a focused LRM PR. Treat imported desktop source as
  a separate reviewable delta when it is absent from the remote PR base.
  Follow the existing LRM integration and v0.1 compatibility gates.
- The Implementer owns source changes, focused tests, self-review and the
  candidate PR. The Supervisor reviews the scope and settled head and
  intervenes on a material blocker. Use a separate read-only reviewer when
  the selected gate requires independent evidence.

## Sequence

| Stage | Responsibility | Gate to advance |
| --- | --- | --- |
| Baseline and scan evidence | Backend | Source ancestry and ownership recorded. Concurrent scan and retry, persisted evidence, safe attribution and typed IPC proved in the [first Goal](RM-LRM-SCAN-EVIDENCE-001.md). |
| Exact lifecycle | Backend | Synthetic lifecycle matrix passes. Separately authorized test-Runner transaction proves idle withdrawal, preservation of an active job, final readback and restoration. |
| Desktop views | Frontend | Agent contract accepted. Overview, detail and tray agree on typed evidence and lifecycle. Windows native and fleet fixture checks pass. |
| Package and normal use | Engineering delivery | Immutable matched package passes isolated installation and rollback, followed by an authorized installation and at least 24 hours of normal use. |
| Release closeout | Owner and Supervisor | Candidate and evidence reconciled. Owner chooses release scope and authorizes publication under the applicable gate. |

The frontend can develop response fixtures after the Agent contract settles.
Real lifecycle qualification may wait on an Owner window while source-only
frontend work continues. Release acceptance depends on both.

## Checkpoints and stop conditions

- Use the [Train rules](../dev_governance_files/AUTONOMOUS_TRAINS.md) and
  [risk-based gates](../dev_governance_files/QUALITY_GATES.md). Run focused
  local checks during iteration and a hosted gate after the candidate settles.
  Reuse evidence only for an unchanged risk surface with recorded provenance.
- Report at scope confirmation, settled candidate review, or a material
  blocker. A compact receipt carries the Goal, start SHA, candidate SHA,
  changed risks, local/hosted gates, remaining evidence gap and next Goal.
  Ordinary deterministic failures follow the Train's bounded self-repair.
- Implementation defaults to `PRODUCTION_MUTATION=false`. Stop at privilege,
  live Service/registration/selector changes, installed runtime and autostart
  changes, or publication. Prepare exact scope, routing, host prestate and
  rollback before seeking any Owner transaction. Keep workstation records,
  private paths, identities, runner identifiers and credentials out of public
  code and receipts.
- After an authorized merge, verify the remote base and its health before
  advancing the merge sequence. The v0.1 release remains on the existing
  [execution ledger](RM-V0_1-EXECUTION-STATUS.md).
