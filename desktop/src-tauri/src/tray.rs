//! Tauri tray. Adapted from AINotify dev.22, commit dff06497da41fc7d8671fc542b6bd790c10fa57e,
//! desktop/src-tauri/src/main.rs. See desktop/AINotify-LICENSE.

use std::{sync::Mutex, time::Duration};

use runnermesh::{
    AgentCommand, AgentResponse, AgentSnapshot, EnrollmentState, InventoryStatus, IpcEndpoint,
    RunnerInventory, RunnerPresentationStatus, RunnerRecordView, UserMode, ZenOverride,
};
use serde::{Deserialize, Serialize};
use tauri::{
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Rect, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use crate::{request_agent, DesktopConnection};

const TRAY_ID: &str = "runnermesh-desktop";
const POPUP_WIDTH: f64 = 364.0;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Page {
    Overview,
    Runners,
    Discover,
    Connection,
    Settings,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Bucket {
    All,
    Listening,
    Busy,
    Draining,
    Attention,
    Stopped,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    page: Page,
    bucket: Option<Bucket>,
    runner_key: Option<String>,
}

impl Destination {
    fn page(page: Page) -> Self {
        Self {
            page,
            bucket: None,
            runner_key: None,
        }
    }
}

#[derive(Clone, Default, Serialize)]
pub struct TraySnapshot {
    connected: bool,
    observed_at_ms: Option<u64>,
    snapshot: Option<AgentSnapshot>,
    records: Vec<RunnerRecordView>,
    services: Vec<InventoryStatus>,
    inventory: Option<RunnerInventory>,
}

#[derive(Default)]
pub struct TrayState {
    navigation: Mutex<Option<Destination>>,
    view: Mutex<TraySnapshot>,
    anchor: Mutex<Option<Rect>>,
}

#[tauri::command]
pub fn tray_snapshot(state: tauri::State<'_, TrayState>) -> Result<TraySnapshot, String> {
    state
        .view
        .lock()
        .map(|view| view.clone())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn take_navigation(state: tauri::State<'_, TrayState>) -> Result<Option<Destination>, String> {
    state
        .navigation
        .lock()
        .map(|mut nav| nav.take())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn close_tray(app: AppHandle) -> Result<(), String> {
    if let Some(popup) = app.get_webview_window("tray") {
        popup.destroy().map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn open_tray_destination(
    app: AppHandle,
    destination: Option<Destination>,
) -> Result<(), String> {
    // This command can only navigate. All runner actions still use the Agent.
    show_main(&app, destination).map_err(|error| error.to_string())
}

pub fn show_main(app: &AppHandle, destination: Option<Destination>) -> tauri::Result<()> {
    if let Some(tray) = app.get_webview_window("tray") {
        let _ = tray.destroy();
    }
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    if let Some(destination) = destination {
        if let Ok(mut navigation) = app.state::<TrayState>().navigation.lock() {
            *navigation = Some(destination);
        }
        window.emit("runnermesh:navigate", ())?;
    }
    window.show()?;
    window.unminimize()?;
    window.set_focus()
}

fn show_tray(app: &AppHandle, rect: tauri::Rect) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("tray") {
        return window.destroy();
    }
    *app.state::<TrayState>()
        .anchor
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(rect);
    WebviewWindowBuilder::new(app, "tray", WebviewUrl::App("index.html".into()))
        .title("RunnerMesh 状态")
        .inner_size(POPUP_WIDTH, 1.0)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .build()
        .map(|_| ())
}

struct PopupPlacement {
    scale: f64,
    x: i32,
    edge: i32,
    above: bool,
    width: u32,
    max_height: u32,
}

impl PopupPlacement {
    fn from_rects(
        work_position: PhysicalPosition<i32>,
        work_size: PhysicalSize<u32>,
        rect: Rect,
        scale: f64,
    ) -> Self {
        let anchor = rect.position.to_physical::<i32>(scale);
        let icon = rect.size.to_physical::<u32>(scale);
        let gap = (8.0 * scale).round() as i32;
        let right = work_position.x + work_size.width as i32;
        let bottom = work_position.y + work_size.height as i32;
        let width = ((POPUP_WIDTH * scale).round() as u32)
            .min(work_size.width)
            .max(1);
        let x = (anchor.x + icon.width as i32 / 2 - width as i32 / 2)
            .clamp(work_position.x, (right - width as i32).max(work_position.x));
        let top_edge = (anchor.y - gap).clamp(work_position.y, bottom);
        let bottom_edge = (anchor.y + icon.height as i32 + gap).clamp(work_position.y, bottom);
        let above_space = top_edge - work_position.y;
        let below_space = bottom - bottom_edge;
        let above = above_space >= below_space;
        let edge = if above { top_edge } else { bottom_edge };
        Self {
            scale,
            x,
            edge,
            above,
            width,
            max_height: above_space.max(below_space).max(1) as u32,
        }
    }

    fn geometry(&self, logical_height: f64) -> (PhysicalPosition<i32>, PhysicalSize<u32>) {
        let height = ((logical_height * self.scale).ceil() as u32).clamp(1, self.max_height);
        let y = if self.above {
            self.edge - height as i32
        } else {
            self.edge
        };
        (
            PhysicalPosition::new(self.x, y),
            PhysicalSize::new(self.width, height),
        )
    }
}

fn popup_placement(window: &WebviewWindow) -> Result<PopupPlacement, String> {
    if window.label() != "tray" {
        return Err("tray layout requires the status window".into());
    }
    let app = window.app_handle();
    let anchor = app
        .state::<TrayState>()
        .anchor
        .lock()
        .map_err(|error| error.to_string())?
        .ok_or("tray anchor unavailable")?;
    let point = anchor.position.to_physical::<f64>(1.0);
    let monitor = window
        .monitor_from_point(point.x, point.y)
        .and_then(|monitor| match monitor {
            Some(monitor) => Ok(Some(monitor)),
            None => window.primary_monitor(),
        })
        .map_err(|error| error.to_string())?
        .ok_or("tray monitor unavailable")?;
    let work = monitor.work_area();
    let mut placement =
        PopupPlacement::from_rects(work.position, work.size, anchor, monitor.scale_factor());
    if app.state::<DesktopConnection>().sandbox {
        if let Some(limit) = std::env::var("RUNNERMESH_TEST_TRAY_MAX_HEIGHT")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
        {
            placement.max_height = placement
                .max_height
                .min((f64::from(limit.max(1)) * placement.scale) as u32);
        }
    }
    Ok(placement)
}

#[derive(Serialize)]
pub struct TrayBounds {
    width: f64,
    max_height: f64,
}

#[tauri::command]
pub async fn tray_bounds(window: WebviewWindow) -> Result<TrayBounds, String> {
    let placement = popup_placement(&window)?;
    Ok(TrayBounds {
        width: f64::from(placement.width) / placement.scale,
        max_height: f64::from(placement.max_height) / placement.scale,
    })
}

#[tauri::command]
pub async fn fit_tray(window: WebviewWindow, height: f64) -> Result<(), String> {
    if !height.is_finite() || height < 1.0 {
        return Err("invalid tray content height".into());
    }
    let placement = popup_placement(&window)?;
    let (position, size) = placement.geometry(height);
    if window.inner_size().map_err(|error| error.to_string())? != size {
        window.set_size(size).map_err(|error| error.to_string())?;
    }
    if window.outer_position().map_err(|error| error.to_string())? != position {
        window
            .set_position(position)
            .map_err(|error| error.to_string())?;
    }
    if !window.is_visible().map_err(|error| error.to_string())? {
        window.show().map_err(|error| error.to_string())?;
        window.set_focus().map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub fn create_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let status = MenuItem::with_id(app, "status", "RunnerMesh · 正在连接", false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "打开 RunnerMesh", true, None::<&str>)?;
    let runners = MenuItem::with_id(app, "runners", "本机 Runner", true, None::<&str>)?;
    let attention = MenuItem::with_id(app, "attention", "需处理的 Runner", true, None::<&str>)?;
    let discovery = MenuItem::with_id(app, "discovery", "发现与接管", true, None::<&str>)?;
    let diagnostics = MenuItem::with_id(app, "diagnostics", "连接与诊断", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "设置与外观", true, None::<&str>)?;
    let zen = MenuItem::with_id(app, "zen", "开启 Zen", false, None::<&str>)?;
    let exit = MenuItem::with_id(app, "exit", "退出 RunnerMesh 桌面端", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let modes = Submenu::new(app, "工作模式", false)?;
    for (id, label) in [
        ("auto", "自动"),
        ("work", "工作"),
        ("gaming", "游戏"),
        ("idle", "空闲"),
        ("maintenance", "维护"),
        ("force-ci", "强制 CI"),
    ] {
        modes.append(&MenuItem::with_id(app, id, label, true, None::<&str>)?)?;
    }
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &open,
            &runners,
            &attention,
            &discovery,
            &separator,
            &modes,
            &zen,
            &diagnostics,
            &settings,
            &PredefinedMenuItem::separator(app)?,
            &exit,
        ],
    )?;

    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon(mesh_icon(IconState::Offline))
        .tooltip("RunnerMesh · 正在连接")
        .menu(&menu)
        .on_menu_event(|app, event| {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let destination = match event.id().as_ref() {
                    "open" => Some(Destination::page(Page::Overview)),
                    "runners" => Some(Destination {
                        page: Page::Runners,
                        bucket: Some(Bucket::All),
                        runner_key: None,
                    }),
                    "attention" => Some(Destination {
                        page: Page::Runners,
                        bucket: Some(Bucket::Attention),
                        runner_key: None,
                    }),
                    "discovery" => Some(Destination::page(Page::Discover)),
                    "diagnostics" => Some(Destination::page(Page::Connection)),
                    "settings" => Some(Destination::page(Page::Settings)),
                    "exit" => {
                        app.exit(0);
                        return;
                    }
                    "zen" => {
                        let _ = menu_command(&app, None);
                        return;
                    }
                    id => {
                        if let Ok(mode) = id.parse::<UserMode>() {
                            let _ = menu_command(&app, Some(mode));
                        }
                        return;
                    }
                };
                let _ = show_main(&app, destination);
            });
        })
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                rect,
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle().clone();
                // WebView2 creation must run outside the synchronous tray callback.
                tauri::async_runtime::spawn_blocking(move || {
                    if let Err(error) = show_tray(&app, rect) {
                        eprintln!("RunnerMesh tray popup: {error}");
                    }
                });
            }
        })
        .build(app)?;

    let endpoint = app.state::<DesktopConnection>().resolve_endpoint()?;
    let app = app.clone();
    std::thread::spawn(move || {
        let mut previous = None;
        loop {
            let next = refresh(&app, &endpoint);
            if previous.as_ref() != Some(&next) {
                let (label, icon, online, is_zen) = &next;
                let _ = status.set_text(label);
                let _ = modes.set_enabled(*online);
                let _ = zen.set_enabled(*online);
                let _ = zen.set_text(if *is_zen { "退出 Zen" } else { "开启 Zen" });
                let _ = tray.set_tooltip(Some(label));
                let _ = tray.set_icon(Some(mesh_icon(*icon)));
                previous = Some(next);
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
    Ok(())
}

fn query(endpoint: &IpcEndpoint, command: AgentCommand) -> Result<AgentResponse, String> {
    request_agent(endpoint, command, Duration::from_secs(5))
}

fn menu_command(app: &AppHandle, mode: Option<UserMode>) -> Result<(), String> {
    let endpoint = app.state::<DesktopConnection>().resolve_endpoint()?;
    let command = if let Some(mode) = mode {
        AgentCommand::SetMode { mode }
    } else {
        let AgentResponse::Snapshot(snapshot) = query(&endpoint, AgentCommand::GetSnapshot)? else {
            return Err("Agent status unavailable".into());
        };
        AgentCommand::SetZen {
            zen: if snapshot.zen == ZenOverride::Enabled {
                ZenOverride::Disabled
            } else {
                ZenOverride::Enabled
            },
        }
    };
    match query(&endpoint, command)? {
        AgentResponse::Accepted { .. } => Ok(()),
        _ => Err("Agent did not accept the request".into()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum IconState {
    Stopped,
    Listening,
    Busy,
    Draining,
    Attention,
    Offline,
}

fn refresh(app: &AppHandle, endpoint: &IpcEndpoint) -> (String, IconState, bool, bool) {
    let state = app.state::<TrayState>();
    let read = || {
        let AgentResponse::Snapshot(snapshot) = query(endpoint, AgentCommand::GetSnapshot)? else {
            return Err("unexpected Agent snapshot".to_owned());
        };
        let AgentResponse::Runners(report) = query(
            endpoint,
            AgentCommand::RunnersStatus {
                local_runner_key: None,
            },
        )?
        else {
            return Err("unexpected Agent Runner report".to_owned());
        };
        let records: Vec<_> = report
            .records
            .into_iter()
            .filter(|row| row.enrollment_state == EnrollmentState::Enrolled)
            .collect();
        let services = if records
            .iter()
            .any(|row| row.backend_kind == "windows-service")
        {
            match query(endpoint, AgentCommand::GetRegisteredServiceStatuses) {
                Ok(AgentResponse::InventoryStatuses(statuses)) => statuses,
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let inventory = match query(
            endpoint,
            AgentCommand::GetRunnerInventory { directory: false },
        ) {
            Ok(AgentResponse::RunnerInventory(inventory)) => Some(inventory),
            _ => None,
        };
        Ok(TraySnapshot {
            connected: true,
            observed_at_ms: Some(epoch_ms()),
            snapshot: Some(snapshot),
            records,
            services,
            inventory,
        })
    };
    let next = read();
    let mut view = state.view.lock().unwrap_or_else(|error| error.into_inner());
    if let Ok(mut next) = next {
        if next.inventory.is_none() {
            next.inventory = view.inventory.take();
        }
        *view = next;
    } else {
        view.connected = false;
    }
    if !view.connected {
        return (
            "RunnerMesh · Agent 未连接".into(),
            IconState::Offline,
            false,
            false,
        );
    }
    let mut busiest = 0;
    let mut attention = 0;
    let mut icon = IconState::Stopped;
    for row in &view.records {
        let service = view
            .services
            .iter()
            .find(|status| status.key == row.local_runner_key);
        let state = icon_state(row, service);
        busiest += u32::from(state == IconState::Busy);
        attention += u32::from(state == IconState::Attention);
        icon = icon.max(state);
    }
    let zen = view
        .snapshot
        .as_ref()
        .is_some_and(|snapshot| snapshot.zen == ZenOverride::Enabled);
    (
        format!(
            "RunnerMesh · {} 台在管 · {busiest} 忙碌 · {attention} 需处理",
            view.records.len()
        ),
        icon,
        true,
        zen,
    )
}

fn epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_millis() as u64)
        .unwrap_or_default()
}

fn icon_state(row: &RunnerRecordView, _service: Option<&InventoryStatus>) -> IconState {
    // Authoritative RunnersStatus presentation takes priority over cached
    // inventory across all states (matching Overview fleetBucket and List).
    match row.presentation_status {
        RunnerPresentationStatus::Draining => IconState::Draining,
        RunnerPresentationStatus::Refused | RunnerPresentationStatus::Unknown => {
            IconState::Attention
        }
        RunnerPresentationStatus::Busy => IconState::Busy,
        RunnerPresentationStatus::Enabled => IconState::Listening,
        RunnerPresentationStatus::Disabled => IconState::Stopped,
        RunnerPresentationStatus::Stopped if !row.desired_enabled => IconState::Stopped,
        RunnerPresentationStatus::Stopped => IconState::Attention,
    }
}

fn mesh_icon(state: IconState) -> Image<'static> {
    // Two input nodes feed the Runner node. A distinct badge carries fleet state.
    const SIZE: usize = 32;
    let mut rgba = vec![0; SIZE * SIZE * 4];
    let ink = if state == IconState::Offline {
        [161, 173, 191, 255]
    } else {
        [122, 164, 255, 255]
    };
    let node = |x: i32, y: i32, ox: i32, oy: i32| (x - ox).abs() <= 3 && (y - oy).abs() <= 3;
    for y in 0..SIZE as i32 {
        for x in 0..SIZE as i32 {
            let offset = (y as usize * SIZE + x as usize) * 4;
            let feed = (6..=25).contains(&x)
                && ((2 * (y - 8) - (x - 6)).abs() <= 2 || (2 * (22 - y) - (x - 6)).abs() <= 2);
            let mark = if feed || node(x, y, 6, 8) || node(x, y, 6, 22) || node(x, y, 24, 15) {
                Some(ink)
            } else {
                None
            };
            let (dx, dy) = ((x - 26).abs(), (y - 26).abs());
            let badge = match state {
                IconState::Offline if dx * dx + dy * dy >= 8 && dx * dx + dy * dy <= 18 => {
                    Some(ink)
                }
                IconState::Stopped if dx <= 3 && dy <= 1 => Some([178, 185, 197, 255]),
                IconState::Listening if dx * dx + dy * dy <= 17 => Some([76, 205, 148, 255]),
                IconState::Busy if dx <= 3 && dy <= 3 => Some([194, 165, 253, 255]),
                IconState::Draining if dx + dy <= 5 => Some([248, 188, 89, 255]),
                IconState::Attention if (22..=30).contains(&y) && dx <= (y - 22) / 2 => {
                    Some([255, 186, 95, 255])
                }
                _ => None,
            };
            if let Some(pixel) = badge.or(mark) {
                rgba[offset..offset + 4].copy_from_slice(&pixel);
            }
        }
    }
    Image::new_owned(rgba, SIZE as u32, SIZE as u32)
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    #[test]
    fn bottom_tray_keeps_the_near_edge_at_mixed_dpi() {
        let placement = PopupPlacement::from_rects(
            PhysicalPosition::new(-1200, 0),
            PhysicalSize::new(1200, 800),
            Rect {
                position: PhysicalPosition::new(-75, 800).into(),
                size: PhysicalSize::new(35, 45).into(),
            },
            2.0,
        );
        let (short, short_size) = placement.geometry(150.0);
        let (long, long_size) = placement.geometry(320.0);
        assert_eq!(
            short.y + short_size.height as i32,
            long.y + long_size.height as i32
        );
        assert_eq!(short.x, long.x);
        assert_eq!(short.x + long_size.width as i32, 0);
        assert_eq!(long_size.height, 640);
    }

    #[test]
    fn top_tray_clamps_to_the_work_area() {
        let placement = PopupPlacement::from_rects(
            PhysicalPosition::new(0, 40),
            PhysicalSize::new(280, 260),
            Rect {
                position: PhysicalPosition::new(200, 0).into(),
                size: PhysicalSize::new(30, 40).into(),
            },
            1.0,
        );
        let (position, size) = placement.geometry(500.0);
        assert_eq!(position, PhysicalPosition::new(0, 48));
        assert_eq!(size, PhysicalSize::new(280, 252));
    }

    #[test]
    fn icon_state_prefers_authoritative_status_over_stale_inventory() {
        let stale_listening = InventoryStatus {
            key: "runner-a".to_owned(),
            lifecycle: runnermesh::DiscoveredLifecycle::Listening,
            checked_at_unix_ms: epoch_ms(),
            reason: None,
            service_state: None,
            resources: Vec::new(),
        };
        let make_row = |status: RunnerPresentationStatus| RunnerRecordView {
            local_runner_key: "runner-a".to_owned(),
            runner_id: 1,
            expected_runner_name: "fixture".to_owned(),
            desired_enabled: true,
            enrollment_state: EnrollmentState::Enrolled,
            managed_admission: true,
            backend_kind: "windows-service".to_owned(),
            presentation_status: status,
            memory_samples: Vec::new(),
            resource_samples: Vec::new(),
            item_applied: None,
            item_reason_code: None,
            observation: None,
            credential_ref_key: None,
        };

        assert_eq!(
            icon_state(
                &make_row(RunnerPresentationStatus::Unknown),
                Some(&stale_listening)
            ),
            IconState::Attention
        );
        assert_eq!(
            icon_state(
                &make_row(RunnerPresentationStatus::Refused),
                Some(&stale_listening)
            ),
            IconState::Attention
        );
        assert_eq!(
            icon_state(
                &make_row(RunnerPresentationStatus::Draining),
                Some(&stale_listening)
            ),
            IconState::Draining
        );
        assert_eq!(
            icon_state(
                &make_row(RunnerPresentationStatus::Busy),
                Some(&stale_listening)
            ),
            IconState::Busy
        );
        // STOPPED with desired_enabled=true must NEVER show Listening even if
        // cached inventory still reports listening.
        assert_eq!(
            icon_state(
                &make_row(RunnerPresentationStatus::Stopped),
                Some(&stale_listening)
            ),
            IconState::Attention
        );
        let mut stopped_disabled = make_row(RunnerPresentationStatus::Stopped);
        stopped_disabled.desired_enabled = false;
        assert_eq!(
            icon_state(&stopped_disabled, Some(&stale_listening)),
            IconState::Stopped
        );
    }
}
