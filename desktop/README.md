# RunnerMesh Windows Desktop

The native Tauri/WebView2 client reads the current user's RunnerMesh Agent over the existing named pipe. It uses the Agent's typed runner status and discovery reports, explicit path inspection, and per-runner control intents. It reports request acceptance separately from observed process status. It cannot submit Owner authorizations or stop a process directly. Use a matching Agent build for the new discovery-directory and path-inspection commands.

## Build on Windows

Prerequisites are Windows WebView2, MSVC/MSBuild tools for Rust, Rust 1.98.1 and Node.js 24. From this directory:

```powershell
npm ci
npm run check
npm run build
rustup run 1.98.1 cargo build --locked --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-msvc
```

Launch `src-tauri/target/x86_64-pc-windows-msvc/debug/runnermesh-desktop.exe`. The default endpoint is the same current-user Agent used by Tray and CLI. The build is a development candidate and requires no change to tray autostart or to the active installed Agent. Keep the current Agent's qualification rules for real Windows Services, registered runners and GitHub admission routing.

## Startup, discovery, and tray

- Debug and release Desktop builds use the Windows GUI subsystem. The installed client supplies the Tauri tray after the opt-in handoff. The Agent provides a fallback tray on installations without that handoff. See [tray behavior and installation](TRAY.md). A second Desktop launch restores the existing window.
- Agent startup reads the last inventory from `state/agent/runner-inventory.json` and does not discover the host. The discovery timer runs in the Agent, with its first scheduled pass 15 minutes after Agent startup. Manual host discovery updates the same cache. Desktop reads the cache even if the Agent is offline.
- Status and resource reads target known Runner installations. They do not refresh discovery membership. The discovery page shows the last scan time, separate Service, session and process results, and the independently observed status of each candidate. An observed Windows Service state is shown separately from Runner process evidence. User-session status is scoped to the current Windows session. Incomplete sources keep their prior unmatched rows marked as stale.
- **Check only this directory** scopes candidate results to one ordinary local installation. It leaves the host cache intact. Enrollment requires fresh host evidence so directory inspection cannot bypass host-wide registration conflict checks. Cached details are for presentation, with a full native recheck before control remains applicable.
- Retry buttons only refresh the selected source. A process retry keeps candidate membership and the last full scan timestamp. A service or session retry retains untouched source results and requires a fresh host scan before enrollment.
- For a registered service, the inventory reconciles the configured service identity, executable path, service PID and process creation times against local Windows data. The resulting Listener and Worker paths, session and lineage are used for display and working-set attribution. CPU is calculated from consecutive counter samples of the same process identity. When Windows denies token reads, the UI gets lineage-based evidence from SCM and WMI. Start and stop checks continue to use their separate trusted executor.

## AINotify v0.4.1-dev.22 source reuse

Upstream code is pinned to `JerrySkywalker/ai-notify-agent@dff06497da41fc7d8671fc542b6bd790c10fa57e`. The [upstream MIT license](AINotify-LICENSE) covers the reused code.

| Source | Reused in RunnerMesh | Adaptation |
| --- | --- | --- |
| [TitleBar.svelte](https://github.com/JerrySkywalker/ai-notify-agent/blob/dff06497da41fc7d8671fc542b6bd790c10fa57e/desktop/src/TitleBar.svelte) | [TitleBar.svelte](src/TitleBar.svelte) | Optional Svelte snippet, drag regions, native minimize/maximize/restore/close, same caption paths and resize readback. RunnerMesh labels and branding replace the fallback. AINotify's custom caption-hover event is omitted. |
| [App.svelte](https://github.com/JerrySkywalker/ai-notify-agent/blob/dff06497da41fc7d8671fc542b6bd790c10fa57e/desktop/src/App.svelte#L297-L350) | [App.svelte](src/App.svelte) | The collapsed state, `localStorage` effect, arrow snippet, named navigation and fixed icon slot. RunnerMesh uses its own storage key, icons, routes and Agent-backed content. |
| [app.css](https://github.com/JerrySkywalker/ai-notify-agent/blob/dff06497da41fc7d8671fc542b6bd790c10fa57e/desktop/src/app.css#L44-L146) | [dev22-sidebar.css](src/dev22-sidebar.css) | The grid tracks, `6px` inset, `40px` slot, `53px` collapsed width, `220ms` easing, label fade, caption controls, and reduced-motion rules. [app.css](src/app.css) supplies the RunnerMesh palette, content layout and narrower desktop breakpoints. |

## Isolated acceptance

Build the `desktop_fixture` example at the repository root. It launches owned placeholder Listener/Worker processes and runs the installed Agent loop with a unique named pipe, a temporary registry, and in-memory GitHub admission readback. This proof covers real IPC, Agent reconciliation, and fixture process lifecycles. Official runner/GitHub admission and Windows Service qualification use the existing Owner transaction flow.

1. Start `desktop_fixture.exe <new-absolute-fixture-directory> <32-hex-id>` and wait for its `ready` file.
2. Start the debug desktop candidate with `--sandbox <same-32-hex-id>`. For capture, use a disposable `WEBVIEW2_USER_DATA_FOLDER` and a unique loopback WebView2 DevTools port via `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`.
3. Run `node scripts/acceptance.mjs <loopback-cdp-url> <desktop-pid> <absolute-output-directory> <ffmpeg-exe>`. The test samples the actual Win32 outer rectangle and WebView coordinates, checks regular and narrow layouts, keyboard/reduced-motion behavior, and verifies that the fixture Listener can stop and restart while the other fixture's busy Worker keeps the same PID.
4. Close the candidate and write an empty `shutdown` file in the fixture directory so the isolated Agent joins its threads and the test processes exit.
