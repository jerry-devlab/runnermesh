# LRM-D3 Desktop source reuse

## Retained, already accepted

- AINotify-derived title bar / sidebar interaction (dev.22 lineage attribution in
  `desktop/AINotify-LICENSE` and existing TitleBar geometry).
- Tauri tray ownership and native left/right click paths under
  `desktop/src-tauri/src/tray.rs`.

## D3 adaptations in this train

- Fleet bucketing prefers authoritative `RunnersStatus` presentation
  (`UNKNOWN` / `REFUSED` / `DRAINING` / `BUSY`) over stale inventory Listening.
- Runner labels surface `observation.reason_code` when presentation is Unknown.
- Maintenance page keeps stored login-start and update-check **preferences**
  only; hides Agent actions that currently return `not-implemented`
  (`check-updates`, `open-config`, `open-data`, `open-logs`).
