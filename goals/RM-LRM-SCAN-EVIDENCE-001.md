# RM-LRM-SCAN-EVIDENCE-001 — Agent scan consistency and observation contract

Status: **PREPARED**. Backend source and sandbox only.
`PRODUCTION_MUTATION=false`. Parent [desktop train](RM-LRM-WINDOWS-DESKTOP.md).

## Start and scope

Read the current ledger and record the accepted planning `main` SHA, the
LRM predecessor declared by the Train and the exact desktop behavior baseline
from the Owner handoff. Confirm the ancestry and reproduce on a clean,
single-writer worktree. Prepare a focused candidate against a verified
predecessor. If the desktop changes required to reproduce the defect have no
accepted PR base, report the baseline delta and review route before opening
the source PR.

The allowed production code delta is the Agent inventory, scheduling, cache,
Windows read-only observation and typed IPC adaptation needed for this Goal.
Start with `src/runner_inventory.rs`, `src/agent.rs`, `src/agent_runtime.rs`,
`src/windows_runner_discovery.rs`, `src/service_inventory.rs` and
`src/ipc.rs` in the LRM desktop tree. Add narrow tests and contract fixtures.
Desktop source can be read for compatibility. Defer Svelte/Tauri presentation,
runner lifecycle or admission behavior, device settings, packaging and live
cutover to their own Goals.

## Implementation and acceptance checklist

- [ ] Reproduce a full scan collecting while a single-source retry commits.
  The current generation check can discard the older full scan. Cover the
  ordering and settlement rules explicitly. A fresh full scan must still
  commit or be rescheduled, a completed retry remains visible, and an obsolete
  result cannot overwrite evidence for the changed scope.
- [ ] Cover a retry completing after a full scan, retries from different
  sources, and a change to the inspected candidates while collection is in
  flight. Define what gets retained and what must be recollected. Use
  injected observations or controlled scheduling in tests.
- [ ] Preserve the last full scan and per-source retry status, timestamp and
  counts across a normal restart. Cover loading an older cache with missing
  fields, an unreadable cache and a save error. Keep valid live results and
  expose persistence failure. Keep initial discovery off the startup path
  and preserve the normal 15-minute interval.
- [ ] Align the result for scheduled full scope and single-source retry
  for comparable observations. Distinguish SCM, supplied Runner roots and
  process evidence. Publish scan scope, timestamps, verified/total counts
  and stable reason codes for insufficient permission, an unverified
  association and stale evidence where supported. Count only verifiable
  associations. Preserve partially verified results.
- [ ] Document Agent/IPC response examples for completed, partial,
  unavailable and stale evidence, including a prior retry surviving a
  later full scan. Keep service, Listener, Worker and remote admission
  separate. Preserve resource attribution and missing-sample semantics.
  Verify that existing consumers can read their supported fields. Include
  a mixed-visibility fixture with one verified candidate out of three.
- [ ] Preserve the read-only discovery and explicit enrollment boundary.
  A cached, stale or unknown process observation cannot prove a Runner
  stopped or safe to control. Use sanitized diagnostics and fixtures.
  Runtime agent tests and a real non-mutating observation may supplement
  each other, with the scope stated in the receipt.

## Risk, evidence and stop conditions

Expected risk includes ordinary Rust code, read-only probe/evidence semantics
and persisted evidence cache. Apply the appropriate C, P and S checks from
[QUALITY_GATES.md](../dev_governance_files/QUALITY_GATES.md) for the settled
delta. Classify contract-wide concurrency or privacy effects by their actual
risk and seek independent review where required. Reuse unchanged presentation,
control and install evidence only where the relevant diff is empty.

Run deterministic focused tests, formatting and the selected local gates,
then one hosted candidate gate when the PR base is ready. Report start and
candidate SHAs, PR when available, risk vector, local and hosted results,
reused evidence, unresolved limits and `PRODUCTION_MUTATION=false`.
A diagnostic observation from an ordinary account does not prove visibility
into other accounts. Stop for production or privileged mutation, trust
boundary changes, a changed/ambiguous predecessor, or an exhausted repair
budget under the Train policy.

## Next Goal

After candidate review, prepare the exact per-Runner lifecycle evidence Goal.
The frontend may start on the accepted contract and sanitized fixtures while
an Owner gate for a live lifecycle check is pending.
