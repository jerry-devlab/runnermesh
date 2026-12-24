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
    /// Linux 1-minute load average scaled by 100 (e.g. `1.42` -> `142`); `None` on Windows.
    #[serde(default)]
    pub load_avg_1m_x100: Option<u32>,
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
        let load_avg_1m_x100 = read_host_load_avg_1m_x100();
        self.last_sample = HostMetricsSample {
            cpu_utilization_percent,
            memory_total_mib,
            memory_available_mib,
            load_avg_1m_x100,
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

/// Parses the aggregate `cpu ` line from Linux `/proc/stat` into `(idle, kernel_plus_idle, user)`
/// counters compatible with `compute_cpu_utilization_percent`.
pub fn parse_proc_stat_cpu_line(content: &str) -> Option<(u64, u64, u64)> {
    let line = content.lines().find(|l| l.starts_with("cpu "))?;
    let fields: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|t| t.parse::<u64>().ok())
        .collect();
    if fields.len() < 4 {
        return None;
    }
    let user = fields[0];
    let nice = fields[1];
    let system = fields[2];
    let idle = fields[3];
    let iowait = *fields.get(4).unwrap_or(&0);
    let irq = *fields.get(5).unwrap_or(&0);
    let softirq = *fields.get(6).unwrap_or(&0);
    let steal = *fields.get(7).unwrap_or(&0);

    let idle_total = idle.checked_add(iowait)?;
    let kernel_busy = system
        .checked_add(irq)?
        .checked_add(softirq)?
        .checked_add(steal)?;
    let kernel_plus_idle = idle_total.checked_add(kernel_busy)?;
    let user_total = user.checked_add(nice)?;
    Some((idle_total, kernel_plus_idle, user_total))
}

/// Parses Linux `/proc/loadavg` first token into integer `load_avg_1m * 100` (e.g. `1.42` -> `142`).
pub fn parse_proc_loadavg_1m_x100(content: &str) -> Option<u32> {
    let first = content.split_whitespace().next()?;
    let (whole_str, frac_str) = match first.split_once('.') {
        Some((w, f)) => (w, f),
        None => (first, ""),
    };
    if whole_str.is_empty() || !whole_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !frac_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let whole = whole_str.parse::<u64>().ok()?;
    let mut frac_bytes = frac_str.as_bytes().iter();
    let d1 = frac_bytes.next().map(|b| u64::from(b - b'0')).unwrap_or(0);
    let d2 = frac_bytes.next().map(|b| u64::from(b - b'0')).unwrap_or(0);
    let scaled = whole.checked_mul(100)?.checked_add(d1 * 10 + d2)?;
    if scaled > 1_000_000 {
        return None;
    }
    u32::try_from(scaled).ok()
}

#[cfg(windows)]
fn read_host_load_avg_1m_x100() -> Option<u32> {
    None
}

#[cfg(not(windows))]
fn read_host_load_avg_1m_x100() -> Option<u32> {
    let content = std::fs::read_to_string("/proc/loadavg").ok()?;
    parse_proc_loadavg_1m_x100(&content)
}

#[cfg(not(windows))]
fn read_host_system_times() -> Option<(u64, u64, u64)> {
    let content = std::fs::read_to_string("/proc/stat").ok()?;
    parse_proc_stat_cpu_line(&content)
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

    #[test]
    fn proc_stat_and_loadavg_parsers_handle_normal_and_overflow_cases() {
        let s1 = "cpu  100 20 80 800 0 0 0 0 0 0\ncpu0 50 10 40 400 0 0 0 0\n";
        let s2 = "cpu  150 30 120 900 0 0 0 0 0 0\n";
        let t1 = parse_proc_stat_cpu_line(s1).unwrap();
        let t2 = parse_proc_stat_cpu_line(s2).unwrap();
        // delta user=60, delta system=40, delta idle=100 => total=200, busy=100 => 50%
        assert_eq!(
            compute_cpu_utilization_percent(t1.0, t1.1, t1.2, t2.0, t2.1, t2.2),
            Some(50)
        );
        // Overflow / regression returns None.
        assert_eq!(
            compute_cpu_utilization_percent(t2.0, t2.1, t2.2, t1.0, t1.1, t1.2),
            None
        );
        assert_eq!(parse_proc_stat_cpu_line("not-a-cpu-line"), None);
        assert_eq!(parse_proc_stat_cpu_line("cpu  1 2"), None);

        assert_eq!(
            parse_proc_loadavg_1m_x100("1.42 0.88 0.51 2/410 9981\n"),
            Some(142)
        );
        assert_eq!(
            parse_proc_loadavg_1m_x100("0.05 0.01 0.00 1/200 10"),
            Some(5)
        );
        assert_eq!(parse_proc_loadavg_1m_x100("3 1.0 0.5"), Some(300));
        assert_eq!(parse_proc_loadavg_1m_x100("2.5 1.0"), Some(250));
        assert_eq!(parse_proc_loadavg_1m_x100("bad 0.1"), None);
        assert_eq!(parse_proc_loadavg_1m_x100("-1.0 0.1"), None);
    }
}
