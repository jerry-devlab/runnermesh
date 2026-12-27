//! Read-only host CPU utilization and memory availability sampling (zero elevation).
//!
//! Uses non-blocking Win32 `GlobalMemoryStatusEx` and `GetSystemTimes` delta math on Windows
//! (and `/proc/meminfo` memory readback on Linux) without spawning subprocesses, touching any
//! Runner processes, or exposing hostnames/paths/user identities.

use serde::{Deserialize, Serialize};

/// Non-sensitive runtime host CPU, memory, and read-only GPU telemetry summary.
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
    /// Attribution-aware non-Runner host CPU% (`0..=100`, populated only when attribution is complete).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_runner_cpu_percent: Option<u8>,
    /// Read-only GPU engine utilization (`0..=100`, observational only; ZERO GPU hard caps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_utilization_percent: Option<u8>,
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

#[cfg(target_os = "macos")]
const MIN_MACOS_MEMORY_SAMPLE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// Stateful, non-blocking sampler producing `HostMetricsSample` on each Agent observation tick.
#[derive(Debug, Default)]
pub struct HostMetricsSampler {
    prev_system_times: Option<(u64, u64, u64)>,
    last_total_cpu_delta: Option<u64>,
    prev_runner_proc_ticks: std::collections::BTreeMap<u32, u64>,
    gpu_sampler: crate::GpuProbeSampler,
    last_gpu_sample: Option<crate::GpuSample>,
    #[cfg(target_os = "macos")]
    last_macos_mem_at: Option<std::time::Instant>,
    #[cfg(target_os = "macos")]
    last_macos_mem: (Option<u64>, Option<u64>),
    last_sample: HostMetricsSample,
}

impl HostMetricsSampler {
    pub fn new() -> Self {
        Self {
            prev_system_times: None,
            last_total_cpu_delta: None,
            prev_runner_proc_ticks: std::collections::BTreeMap::new(),
            gpu_sampler: crate::GpuProbeSampler::new(),
            last_gpu_sample: None,
            #[cfg(target_os = "macos")]
            last_macos_mem_at: None,
            #[cfg(target_os = "macos")]
            last_macos_mem: (None, None),
            last_sample: HostMetricsSample::default(),
        }
    }

    /// Returns the most recently observed sample without triggering an OS syscall.
    pub fn last_sample(&self) -> HostMetricsSample {
        self.last_sample
    }

    /// Returns the most recently observed read-only GPU sample.
    pub fn last_gpu_sample(&self) -> crate::GpuSample {
        self.last_gpu_sample
            .clone()
            .unwrap_or_else(|| crate::GpuSample::unavailable("gpu-probe-uninitialized"))
    }

    /// Samples host memory, delta CPU utilization, and read-only GPU utilization.
    pub fn sample(&mut self) -> HostMetricsSample {
        #[cfg(target_os = "macos")]
        let (memory_total_mib, memory_available_mib) = {
            let fresh = self
                .last_macos_mem_at
                .is_some_and(|ts| ts.elapsed() < MIN_MACOS_MEMORY_SAMPLE_INTERVAL);
            if fresh {
                self.last_macos_mem
            } else {
                let sample = read_host_memory_mib();
                self.last_macos_mem = sample;
                self.last_macos_mem_at = Some(std::time::Instant::now());
                sample
            }
        };
        #[cfg(not(target_os = "macos"))]
        let (memory_total_mib, memory_available_mib) = read_host_memory_mib();
        let mut total_delta = None;
        let cpu_utilization_percent = read_host_system_times().and_then(|cur| {
            let pct = self.prev_system_times.and_then(|(pi, pk, pu)| {
                let d_kernel = cur.1.checked_sub(pk)?;
                let d_user = cur.2.checked_sub(pu)?;
                let total = d_kernel.checked_add(d_user)?;
                if total > 0 {
                    total_delta = Some(total);
                }
                compute_cpu_utilization_percent(pi, pk, pu, cur.0, cur.1, cur.2)
            });
            self.prev_system_times = Some(cur);
            pct
        });
        self.last_total_cpu_delta = total_delta;
        let load_avg_1m_x100 = read_host_load_avg_1m_x100();
        let gpu_sample = self.gpu_sampler.sample();
        let gpu_utilization_percent = gpu_sample.utilization_percent;
        self.last_gpu_sample = Some(gpu_sample);
        self.last_sample = HostMetricsSample {
            cpu_utilization_percent,
            memory_total_mib,
            memory_available_mib,
            load_avg_1m_x100,
            non_runner_cpu_percent: None,
            gpu_utilization_percent,
        };
        self.last_sample
    }

    /// Samples delta CPU% (`0..=100`) consumed by owned Runner Worker PIDs and updates
    /// `last_sample.non_runner_cpu_percent` ONLY when every PID is provably readable AND has
    /// a monotonic prior baseline sample (`cur_ticks >= prev_ticks`).
    ///
    /// On unprimed warmup ticks, counter wrap/PID reuse, or missing host delta, still seeds
    /// `prev_runner_proc_ticks` and returns `(None, false)` rather than fabricating `0%` runner CPU.
    pub fn sample_runner_cpu_attribution(
        &mut self,
        owned_worker_pids: &[u32],
        all_runners_attributable: bool,
    ) -> (Option<u8>, bool) {
        if !all_runners_attributable {
            self.prev_runner_proc_ticks.clear();
            self.last_sample.non_runner_cpu_percent = None;
            return (None, false);
        }
        if owned_worker_pids.is_empty() {
            self.prev_runner_proc_ticks.clear();
            self.last_sample.non_runner_cpu_percent = self.last_sample.cpu_utilization_percent;
            return (Some(0), true);
        }
        let mut next_map = std::collections::BTreeMap::new();
        let mut runner_delta: u128 = 0;
        let mut all_ok = true;
        let mut all_primed = true;
        for &pid in owned_worker_pids {
            if let Some(cur_ticks) = read_process_cpu_ticks(pid) {
                match self.prev_runner_proc_ticks.get(&pid) {
                    Some(&prev_ticks) if cur_ticks >= prev_ticks => {
                        runner_delta =
                            runner_delta.saturating_add(u128::from(cur_ticks - prev_ticks));
                    }
                    _ => {
                        // First tick for this PID or PID-reuse/counter wrap: cannot attribute delta yet.
                        all_primed = false;
                    }
                }
                next_map.insert(pid, cur_ticks);
            } else {
                all_ok = false;
            }
        }
        self.prev_runner_proc_ticks = next_map;
        let Some(host_total_delta) = self.last_total_cpu_delta.filter(|&d| d > 0) else {
            self.last_sample.non_runner_cpu_percent = None;
            return (None, false);
        };
        if !all_ok || !all_primed {
            self.last_sample.non_runner_cpu_percent = None;
            return (None, false);
        }
        let denom = u128::from(host_total_delta);
        let runner_pct = ((runner_delta * 100 + denom / 2) / denom).min(100) as u8;
        self.last_sample.non_runner_cpu_percent = self
            .last_sample
            .cpu_utilization_percent
            .map(|h| h.saturating_sub(runner_pct));
        (Some(runner_pct), true)
    }

    /// Updates `last_sample.non_runner_cpu_percent` and `gpu_utilization_percent` from external
    /// normalized `PressureEvidence` (used by synthetic tests and platform observers).
    pub fn apply_pressure_evidence(&mut self, pressure: &crate::PressureEvidence) {
        if pressure.attributed {
            self.last_sample.non_runner_cpu_percent = pressure.non_runner_cpu_percent;
        }
        if pressure.gpu_utilization_percent.is_some() {
            self.last_sample.gpu_utilization_percent = pressure.gpu_utilization_percent;
        }
    }
}

#[cfg(windows)]
fn read_process_cpu_ticks(pid: u32) -> Option<u64> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };

    fn ft_to_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
    }

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut create = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = FILETIME {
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
    let ok = unsafe { GetProcessTimes(handle, &mut create, &mut exit, &mut kernel, &mut user) };
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        return None;
    }
    ft_to_u64(kernel).checked_add(ft_to_u64(user))
}

#[cfg(target_os = "linux")]
fn read_process_cpu_ticks(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rparen = stat.rfind(')')?;
    let rest = stat.get(rparen + 2..)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After ') ': index 11 = utime, index 12 = stime (matching `/proc/stat` jiffies).
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    utime.checked_add(stime)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn read_process_cpu_ticks(_pid: u32) -> Option<u64> {
    None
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

#[cfg(target_os = "linux")]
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

/// Parses macOS `vm_stat` output into approximate available MiB (free + inactive + speculative + purgeable).
pub fn parse_macos_vm_stat_available_mib(output: &str) -> Option<u64> {
    let mut page_size: Option<u64> = None;
    let mut avail_pages: u64 = 0;
    let mut saw_any = false;
    for line in output.lines() {
        if let Some(idx) = line.find("page size of ") {
            let rest = &line[idx + "page size of ".len()..];
            page_size = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|&n| (4096..=1024 * 1024).contains(&n));
            continue;
        }
        let is_avail_key = line.starts_with("Pages free:")
            || line.starts_with("Pages inactive:")
            || line.starts_with("Pages speculative:")
            || line.starts_with("Pages purgeable:");
        if is_avail_key {
            if let Some((_, rhs)) = line.split_once(':') {
                let digits = rhs.trim().trim_end_matches('.');
                if let Ok(pages) = digits.parse::<u64>() {
                    avail_pages = avail_pages.saturating_add(pages);
                    saw_any = true;
                }
            }
        }
    }
    let ps = page_size?;
    if !saw_any {
        return None;
    }
    Some(avail_pages.saturating_mul(ps) / (1024 * 1024))
}

#[cfg(target_os = "macos")]
fn read_macos_total_memory_mib() -> Option<u64> {
    let mut memsize: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    let rc = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&mut memsize as *mut u64).cast::<libc::c_void>(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || size != std::mem::size_of::<u64>() || memsize == 0 {
        return None;
    }
    Some(memsize / (1024 * 1024))
}

#[cfg(target_os = "macos")]
fn read_host_memory_mib() -> (Option<u64>, Option<u64>) {
    let total_mib = read_macos_total_memory_mib();
    let avail_mib = crate::linux_runner_observer::run_bounded_command_stdout(
        "/usr/bin/vm_stat",
        &[],
        std::time::Duration::from_millis(500),
        64 * 1024,
    )
    .and_then(|s| parse_macos_vm_stat_available_mib(&s));
    match (total_mib, avail_mib) {
        (Some(t), Some(a)) => (Some(t), Some(a.min(t))),
        (total, avail) => (total, avail),
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn read_host_memory_mib() -> (Option<u64>, Option<u64>) {
    (None, None)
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

#[cfg(target_os = "linux")]
fn read_host_load_avg_1m_x100() -> Option<u32> {
    let content = std::fs::read_to_string("/proc/loadavg").ok()?;
    parse_proc_loadavg_1m_x100(&content)
}

#[cfg(target_os = "macos")]
fn read_host_load_avg_1m_x100() -> Option<u32> {
    let mut avgs = [0.0f64; 3];
    let rc = unsafe { libc::getloadavg(avgs.as_mut_ptr(), 3) };
    if rc < 1 || !avgs[0].is_finite() || avgs[0] < 0.0 {
        return None;
    }
    let scaled = (avgs[0] * 100.0).round();
    if scaled > 1_000_000.0 {
        return None;
    }
    Some(scaled as u32)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn read_host_load_avg_1m_x100() -> Option<u32> {
    None
}

#[cfg(target_os = "linux")]
fn read_host_system_times() -> Option<(u64, u64, u64)> {
    let content = std::fs::read_to_string("/proc/stat").ok()?;
    parse_proc_stat_cpu_line(&content)
}

#[cfg(not(any(windows, target_os = "linux")))]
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
