# Windows tray

RunnerMesh Desktop owns the Tauri tray. A left click shows a compact Agent and Runner summary, and a right click opens a native menu with the same entries at every fleet size. Summary counts filter the main list. A priority row navigates by the Runner's local key and focuses it on its page.

The status window measures its rendered content. Its screen position stays anchored on the side of the notification icon with space available. When necessary, it reduces the priority list to one row and then omits it to preserve the summary and actions. The overview reads the same Agent observations and last scan as the tray. Host CPU and memory come from read-only Windows counters. Runner working sets and sampling coverage come from attributed Agent observations.

The discovery page shows the latest full-scan state and the last single-source retry as separate records. The process source also shows the current failure reasons. A later scheduled scan refreshes the full-scan record and retains the retry time, result and evidence counts in the Agent cache.

The desktop reads the Agent's snapshots, registry status, service observations and cached inventory through the existing local IPC. Opening either tray surface does not start discovery. The status panel marks retained observations when the Agent disconnects, and hides expired resource measurements.

Closing the main window hides it. The tray menu's desktop exit closes the desktop and leaves the Agent running. Use the Start Menu entry to reopen it.

## Reused source

- AINotify dev.22 `desktop/src-tauri/src/main.rs` at `dff06497da41fc7d8671fc542b6bd790c10fa57e`. RunnerMesh reuses the Tauri tray builder, left release dispatch through `spawn_blocking`, status popup lifetime, work-area and DPI placement, and window show and navigation flow. The menu actions, icon, popup dimensions, persistence and Agent data are specific to RunnerMesh. [Reference source](https://github.com/JerrySkywalker/ai-notify-agent/blob/dff06497da41fc7d8671fc542b6bd790c10fa57e/desktop/src-tauri/src/main.rs)
- AINotify dev.22 `desktop/src/App.svelte` and `desktop/src/app.css` remain the source for the sidebar and title bar layout. The status popup uses RunnerMesh's fleet summary, row limit and resource rules. [Svelte source](https://github.com/JerrySkywalker/ai-notify-agent/blob/dff06497da41fc7d8671fc542b6bd790c10fa57e/desktop/src/App.svelte) · [CSS source](https://github.com/JerrySkywalker/ai-notify-agent/blob/dff06497da41fc7d8671fc542b6bd790c10fa57e/desktop/src/app.css)

## Local installation

Set up the desktop Start Menu shortcut and a per-user Startup shortcut with `--start-in-tray`. Once both tray buttons and the Agent connection are verified, create `state/agent/desktop-tray.enabled` in the installed Agent root with the literal line `runnermesh-tauri-tray-v1` and an LF terminator. Gracefully restart the installed Agent. Its diagnostics report `external-desktop-tray`, and the Agent no longer registers an icon in this configuration. Sites without the desktop can run the Agent's existing tray by leaving this opt-in file absent.

## Windows acceptance

`scripts/tray-acceptance.mjs` connects to an isolated WebView2 debugging port on the running candidate. It compares the native tray client rectangle with rendered content, verifies native menu labels, and checks the deep links. `examples/desktop_fleet_fixture.rs` serves 0, 1, 32, or 64 deterministic records on a distinct same-user IPC endpoint. It accepts read-only calls and requires a new fixture root. The fixture can disconnect independently while the desktop retains its last observation.
