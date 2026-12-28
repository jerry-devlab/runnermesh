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
    // 4x4 supersampled anti-aliased Bridges Cuff-Link Ring + Central Chiral Strand Node.
    const SIZE: usize = 32;
    const SUB: usize = 4;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];

    let ring_rgb: [f32; 3] = match state {
        IconState::Offline => [128.0, 148.0, 165.0],
        IconState::Stopped => [145.0, 168.0, 184.0],
        IconState::Listening => [92.0, 225.0, 255.0], // Chiral Ice Cyan
        IconState::Busy => [242.0, 170.0, 54.0],      // Porter Cargo Gold
        IconState::Draining => [245.0, 186.0, 72.0],  // Timefall Amber
        IconState::Attention => [255.0, 84.0, 104.0], // Odradek Alert Coral
    };
    let core_rgb: [f32; 3] = match state {
        IconState::Offline => [100.0, 118.0, 134.0],
        IconState::Stopped => [130.0, 152.0, 168.0],
        IconState::Listening => [78.0, 240.0, 184.0],
        IconState::Busy => [255.0, 232.0, 172.0],
        IconState::Draining => [255.0, 210.0, 125.0],
        IconState::Attention => [255.0, 180.0, 188.0],
    };

    let center = 15.5_f32;
    for py in 0..SIZE {
        for px in 0..SIZE {
            let mut r_acc = 0.0_f32;
            let mut g_acc = 0.0_f32;
            let mut b_acc = 0.0_f32;
            let mut a_acc = 0.0_f32;

            for sy in 0..SUB {
                for sx in 0..SUB {
                    let fx = px as f32 + (sx as f32 + 0.5) / SUB as f32 - 0.5;
                    let fy = py as f32 + (sy as f32 + 0.5) / SUB as f32 - 0.5;
                    let dx = fx - center;
                    let dy = fy - center;
                    let dist = (dx * dx + dy * dy).sqrt();

                    // Segmented outer Cuff-Link ring (radius 10.2..13.2 with 3 precision breaks)
                    let angle = dy.atan2(dx);
                    let gap = (angle * 3.0).cos() > 0.92;
                    let in_ring = !gap && (10.1..=13.3).contains(&dist);

                    // Central Chiral diamond/circle core + vertical hanging strand filament
                    let in_core = dist <= 4.3;
                    let in_strand = dx.abs() <= 1.05 && (4.2..=10.3).contains(&dy);

                    if in_core {
                        r_acc += core_rgb[0];
                        g_acc += core_rgb[1];
                        b_acc += core_rgb[2];
                        a_acc += 1.0;
                    } else if in_ring || in_strand {
                        r_acc += ring_rgb[0];
                        g_acc += ring_rgb[1];
                        b_acc += ring_rgb[2];
                        a_acc += 1.0;
                    }
                }
            }

            let samples = (SUB * SUB) as f32;
            let alpha = a_acc / samples;
            if alpha > 0.0 {
                let offset = (py * SIZE + px) * 4;
                rgba[offset] = (r_acc / a_acc).round().clamp(0.0, 255.0) as u8;
                rgba[offset + 1] = (g_acc / a_acc).round().clamp(0.0, 255.0) as u8;
                rgba[offset + 2] = (b_acc / a_acc).round().clamp(0.0, 255.0) as u8;
                rgba[offset + 3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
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

    #[test]
    fn supersampled_cufflink_mesh_icon_renders_all_states_cleanly() {
        for state in [
            IconState::Offline,
            IconState::Stopped,
            IconState::Listening,
            IconState::Busy,
            IconState::Draining,
            IconState::Attention,
        ] {
            let img = mesh_icon(state);
            assert_eq!(img.width(), 32);
            assert_eq!(img.height(), 32);
            assert_eq!(img.rgba().len(), 32 * 32 * 4);
            // Verify opaque core pixels and smooth anti-aliased edge pixels exist.
            let mut opaque_count = 0usize;
            let mut aa_count = 0usize;
            for &alpha in img.rgba().iter().skip(3).step_by(4) {
                if alpha == 255 {
                    opaque_count += 1;
                } else if alpha > 0 {
                    aa_count += 1;
                }
            }
            assert!(
                opaque_count > 40,
                "expected solid Cuff-Link ring/core pixels"
            );
            assert!(
                aa_count > 20,
                "expected supersampled anti-aliased edge pixels"
            );
        }
    }
}
