# LRM-D3 UI source reuse

## Retained, already accepted

- AINotify-derived title bar / sidebar interaction (dev.22 lineage attribution in
  `desktop/AINotify-LICENSE` and existing TitleBar geometry).
- Tauri tray ownership and native left/right click paths under
  `desktop/src-tauri/src/tray.rs`.

## D3 adaptations in this train

- Fleet bucketing prefers authoritative `RunnersStatus` presentation
  (`UNKNOWN` / `REFUSED` / `DRAINING` / `BUSY`) over stale inventory Listening.
- Tray `icon_state` mirrors the same authority order before inventory overlay.
- Runner labels surface `observation.reason_code` when presentation is Unknown.
- Maintenance page keeps stored login-start and update-check **preferences**
  only; hides Agent actions that currently return `not-implemented`
  (`check-updates`, `open-config`, `open-data`, `open-logs`).

## Local evidence captured on this branch

- `npx tsx src/fleet.test.ts` — authoritative status cases plus
  `fleetOverview` at 0/1/32/64 rows under a 50ms budget.
- `npm run check` — 0 errors / 0 warnings.
- `npm run build` — Vite production build PASS.
- `cargo build --example desktop_fleet_fixture` — debug binary builds.
- Fixture process smoke: `desktop_fleet_fixture` stays up for counts
  `0`, `1`, `32`, and `64` on distinct same-user scopes (read-only IPC).
- Native sandbox: debug Desktop `--sandbox` against a 32-row fleet fixture
  over CDP. Captured overview / runners / attention-filter / settings
  screenshots plus a four-frame interaction storyboard
  (overview → runners → filter → settings). Maintenance wording keeps
  preference-only controls and does not expose unsupported action buttons.
- Hosted CI on PR head: Change classification / Fast Gate / Format /
  Ubuntu cargo / Windows cargo / CI Gate = PASS.
- `PRODUCTION_MUTATION=false`.

## Remaining optional D3 polish

- Full `desktop/scripts/acceptance.mjs` and `tray-acceptance.mjs` timing
  packs against `desktop_fixture` (needs a PATH-owned `ffmpeg` and longer
  native geometry harness). Screenshot + storyboard evidence above already
  covers the primary presentation risk for this branch.
