//! Read-only host CPU utilization and memory availability sampling (zero elevation).
//!
//! Uses non-blocking Win32 `GlobalMemoryStatusEx` and `GetSystemTimes` delta math on Windows
//! (and `/proc/meminfo` memory readback on Linux) without spawning subprocesses, touching any
//! Runner processes, or exposing hostnames/paths/user identities.

use serde::{Deserialize, Serialize};

/// Non-sensitive runtime host CPU & memory telemetry summary.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct HostMetricsSample {
    #[serde(default)]
    pub cpu_utilization_percent: Option<u8>,
    #[serde(default)]
    pub memory_total_mib: Option<u64>,
    #[serde(default)]
    pub memory_available_mib: Option<u64>,
}

/// Computes whole-host CPU utilization percentage (`0..=100`) from two consecutive
/// `(idle, kernel, user)` cumulative counter readings where `kernel` includes `idle`
/// (matching Windows `GetSystemTimes`).
///
/// Returns `None` on zero elapsed ticks, counter wrap/regression, or anomalous `d_idle > d_kernel`.
pub fn compute_cpu_utilization_percent(
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    cur_idle: u64,
    cur_kernel: u64,
    cur_user: u64,
) -> Option<u8> {
    let d_idle = cur_idle.checked_sub(prev_idle)?;
    let d_kernel = cur_kernel.checked_sub(prev_kernel)?;
    let d_user = cur_user.checked_sub(prev_user)?;
    if d_idle > d_kernel {
        return None;
    }
    let total = d_kernel.checked_add(d_user)?;
    if total == 0 {
        return None;
    }
    let busy = (d_kernel - d_idle).saturating_add(d_user);
    let rounded = ((busy as u128) * 100 + (total as u128) / 2) / (total as u128);
    Some(rounded.min(100) as u8)
}

/// Stateful, non-blocking sampler producing `HostMetricsSample` on each Agent observation tick.
#[derive(Debug, Default)]
pub struct HostMetricsSampler {
    prev_system_times: Option<(u64, u64, u64)>,
    last_sample: HostMetricsSample,
}

impl HostMetricsSampler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the most recently observed sample without triggering an OS syscall.
    pub fn last_sample(&self) -> HostMetricsSample {
        self.last_sample
    }

    /// Samples host memory and (from the second tick onward) delta CPU utilization.
    pub fn sample(&mut self) -> HostMetricsSample {
        let (memory_total_mib, memory_available_mib) = read_host_memory_mib();
        let cpu_utilization_percent = read_host_system_times().and_then(|cur| {
            let pct = self.prev_system_times.and_then(|(pi, pk, pu)| {
                compute_cpu_utilization_percent(pi, pk, pu, cur.0, cur.1, cur.2)
            });
            self.prev_system_times = Some(cur);
            pct
        });
        self.last_sample = HostMetricsSample {
            cpu_utilization_percent,
            memory_total_mib,
            memory_available_mib,
        };
        self.last_sample
    }
}

#[cfg(windows)]
fn read_host_memory_mib() -> (Option<u64>, Option<u64>) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return (None, None);
    }
    let total_mib = status.ullTotalPhys >> 20;
    let avail_mib = status.ullAvailPhys >> 20;
    if total_mib == 0 {
        return (None, None);
    }
    (Some(total_mib), Some(avail_mib.min(total_mib)))
}

#[cfg(windows)]
fn read_host_system_times() -> Option<(u64, u64, u64)> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::GetSystemTimes};

    fn ft_to_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
    }

    let mut idle = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut kernel = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut user = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    Some((ft_to_u64(idle), ft_to_u64(kernel), ft_to_u64(user)))
}

#[cfg(not(windows))]
fn read_host_memory_mib() -> (Option<u64>, Option<u64>) {
    let Ok(content) = std::fs::read_to_string("/proc/meminfo") else {
        return (None, None);
    };
    let mut total_kib = None;
    let mut avail_kib = None;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kib = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kib = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok());
        }
    }
    match (total_kib, avail_kib) {
        (Some(t), Some(a)) if t > 0 => {
            let total_mib = t / 1024;
            let avail_mib = (a / 1024).min(total_mib);
            (Some(total_mib), Some(avail_mib))
        }
        (Some(t), None) if t > 0 => (Some(t / 1024), None),
        _ => (None, None),
    }
}

#[cfg(not(windows))]
fn read_host_system_times() -> Option<(u64, u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_utilization_delta_math_handles_bounds_and_wraps() {
        assert_eq!(
            compute_cpu_utilization_percent(100, 200, 0, 200, 300, 0),
            Some(0)
        );
        assert_eq!(
            compute_cpu_utilization_percent(100, 200, 100, 150, 300, 200),
            Some(75)
        );
        assert_eq!(
            compute_cpu_utilization_percent(100, 200, 100, 100, 300, 200),
            Some(100)
        );
        assert_eq!(
            compute_cpu_utilization_percent(100, 200, 100, 100, 200, 100),
            None
        );
        assert_eq!(
            compute_cpu_utilization_percent(200, 300, 100, 100, 350, 100),
            None
        );
        assert_eq!(
            compute_cpu_utilization_percent(100, 200, 100, 250, 300, 100),
            None
        );
    }

    #[test]
    fn sampler_reports_valid_memory_without_panicking() {
        let mut sampler = HostMetricsSampler::new();
        let first = sampler.sample();
        assert_eq!(first.cpu_utilization_percent, None);
        #[cfg(windows)]
        {
            assert!(first.memory_total_mib.unwrap_or(0) > 0);
            assert!(first.memory_available_mib.is_some());
        }
    }
}
