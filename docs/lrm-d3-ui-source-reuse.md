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
- `cargo build --example desktop_fleet_fixture` — debug binary builds.
- Fixture process smoke: `desktop_fleet_fixture` stays up for counts
  `0`, `1`, `32`, and `64` on distinct same-user scopes (read-only IPC).
- `PRODUCTION_MUTATION=false`.

## Still open for D3 closeout

- Two screenshots and a short native interaction recording against a
  Windows Desktop candidate (title bar / tray / filter).
- Constrained-geometry and offline/reconnect cold-cache timing via
  `desktop/scripts/acceptance.mjs` and `tray-acceptance.mjs`.
