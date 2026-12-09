use std::sync::Mutex;

use runnermesh::{HostSource, WindowsHostSource};
use serde::Serialize;

#[derive(Default)]
pub struct HostMetricsSource(Mutex<WindowsHostSource>);

#[derive(Serialize)]
pub struct HostMetrics {
    cpu_percent: Option<u8>,
    memory_available_bytes: Option<u64>,
    memory_total_bytes: Option<u64>,
}

#[tauri::command]
pub fn host_metrics(
    source: tauri::State<'_, HostMetricsSource>,
    connection: tauri::State<'_, crate::DesktopConnection>,
) -> Result<Option<HostMetrics>, String> {
    if connection.sandbox {
        return Ok(None);
    }
    let evidence = source
        .0
        .lock()
        .map_err(|error| error.to_string())?
        .collect();
    Ok(Some(HostMetrics {
        cpu_percent: evidence.cpu_percent,
        memory_available_bytes: evidence.memory_available_bytes,
        memory_total_bytes: memory_total_bytes(),
    }))
}

#[cfg(windows)]
fn memory_total_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys)
}

#[cfg(not(windows))]
fn memory_total_bytes() -> Option<u64> {
    None
}
