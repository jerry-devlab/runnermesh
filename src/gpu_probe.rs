//! Read-only GPU utilization observation for Windows & Linux (v0.6-B G03).
//!
//! Strict safety invariants:
//! - Strictly read-only observational telemetry ONLY — ZERO GPU hard caps, ZERO driver hooks,
//!   ZERO overclock/power/clock mutations, ZERO UAC elevation.
//! - Non-blocking and fail-safe: returns `ObservationValidity::Unavailable` cleanly when GPU
//!   performance counters or DRM sysfs nodes are absent (e.g. headless VMs, CI runners, WSL2).

use std::time::{Duration, Instant};

use crate::{ObservationValidity, ReasonCode};

/// Minimum interval between live OS GPU counter queries so rapid command-driven
/// reconciles (mode switches, Zen toggles, IPC bursts) never stall on Windows PDH
/// `\GPU Engine(*)` enumeration (~50-100ms per collect) while normal 2-5s Agent
/// ticks always receive fresh samples.
const MIN_GPU_SAMPLE_INTERVAL: Duration = Duration::from_secs(2);

/// Sanitized read-only GPU utilization observation sample.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GpuSample {
    pub validity: ObservationValidity,
    pub utilization_percent: Option<u8>,
    pub reason_code: Option<ReasonCode>,
}

impl GpuSample {
    pub fn unavailable(reason: &str) -> Self {
        Self {
            validity: ObservationValidity::Unavailable,
            utilization_percent: None,
            reason_code: Some(static_reason(reason)),
        }
    }

    pub fn valid(percent: u8) -> Self {
        Self {
            validity: ObservationValidity::Valid,
            utilization_percent: Some(percent.min(100)),
            reason_code: None,
        }
    }
}

/// Parses a Linux `/sys/class/drm/card*/device/gpu_busy_percent` file into `0..=100`.
pub fn parse_drm_gpu_busy_percent(content: &str) -> Option<u8> {
    let pct: u64 = content.trim().parse().ok()?;
    if pct > 100 {
        return None;
    }
    Some(pct as u8)
}

/// Aggregates multiple GPU engine counter samples (e.g., 3D / Copy / Compute / Video engines)
/// into a single bounded utilization percentage (`0..=100`).
pub fn aggregate_gpu_engine_samples(values: &[f64]) -> Option<u8> {
    let mut peak: Option<f64> = None;
    for &v in values {
        if v.is_finite() && v >= 0.0 {
            let clamped = v.clamp(0.0, 100.0);
            peak = Some(match peak {
                Some(cur) => cur.max(clamped),
                None => clamped,
            });
        }
    }
    peak.map(|p| p.round().clamp(0.0, 100.0) as u8)
}

/// Stateful, non-blocking read-only GPU utilization sampler.
#[derive(Debug)]
pub struct GpuProbeSampler {
    #[cfg(windows)]
    pdh: Option<windows_pdh::PdhGpuQuery>,
    last_sampled_at: Option<Instant>,
    last_sample: Option<GpuSample>,
}

impl Default for GpuProbeSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuProbeSampler {
    pub fn new() -> Self {
        #[cfg(windows)]
        {
            Self {
                pdh: windows_pdh::PdhGpuQuery::open(),
                last_sampled_at: None,
                last_sample: None,
            }
        }
        #[cfg(not(windows))]
        {
            Self {
                last_sampled_at: None,
                last_sample: None,
            }
        }
    }

    /// Samples current read-only GPU utilization (`0..=100`) without blocking or requiring elevation.
    /// Caches the most recent sample for `MIN_GPU_SAMPLE_INTERVAL` to avoid stalling rapid
    /// command-triggered reconciles on Windows PDH wildcard GPU counter enumeration.
    pub fn sample(&mut self) -> GpuSample {
        if let (Some(ts), Some(cached)) = (self.last_sampled_at, self.last_sample.as_ref()) {
            if ts.elapsed() < MIN_GPU_SAMPLE_INTERVAL {
                return cached.clone();
            }
        }
        let sample = self.sample_uncached();
        self.last_sampled_at = Some(Instant::now());
        self.last_sample = Some(sample.clone());
        sample
    }

    fn sample_uncached(&mut self) -> GpuSample {
        #[cfg(windows)]
        {
            match self.pdh.as_mut() {
                Some(query) => query.sample(),
                None => GpuSample::unavailable("gpu-counters-unavailable"),
            }
        }
        #[cfg(target_os = "linux")]
        {
            read_linux_drm_gpu_busy(std::path::Path::new("/sys/class/drm"))
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            GpuSample::unavailable("gpu-probe-unsupported-platform")
        }
    }
}

/// Read-only scan of `<drm_root>/card*/device/gpu_busy_percent` (returns max across cards).
pub fn read_linux_drm_gpu_busy(drm_root: &std::path::Path) -> GpuSample {
    let Ok(entries) = std::fs::read_dir(drm_root) else {
        return GpuSample::unavailable("gpu-sysfs-unavailable");
    };
    let mut max_pct: Option<u8> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with("card")
            || name_str.contains('-')
            || name_str.len() <= 4
            || !name_str[4..].bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let busy_path = entry.path().join("device").join("gpu_busy_percent");
        if let Ok(text) = std::fs::read_to_string(&busy_path) {
            if let Some(pct) = parse_drm_gpu_busy_percent(&text) {
                max_pct = Some(max_pct.map_or(pct, |cur| cur.max(pct)));
            }
        }
    }
    match max_pct {
        Some(pct) => GpuSample::valid(pct),
        None => GpuSample::unavailable("gpu-sysfs-unavailable"),
    }
}

fn static_reason(code: &str) -> ReasonCode {
    ReasonCode::new(code).expect("static GPU probe reason code must be valid")
}

#[cfg(windows)]
mod windows_pdh {
    use std::ffi::c_void;
    use std::ptr;

    use super::{aggregate_gpu_engine_samples, GpuSample};

    type PdhHQuery = *mut c_void;
    type PdhHCounter = *mut c_void;
    type PdhStatus = i32;

    const PDH_CSTATUS_VALID_DATA: u32 = 0x0000_0000;
    const PDH_CSTATUS_NEW_DATA: u32 = 0x0000_0001;
    const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
    const PDH_MORE_DATA: PdhStatus = 0x8000_07D2u32 as i32;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PdhFmtCounterValue {
        c_status: u32,
        _pad: u32,
        double_value: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PdhFmtCounterValueItemW {
        sz_name: *mut u16,
        fmt_value: PdhFmtCounterValue,
    }

    type FnPdhOpenQueryW =
        unsafe extern "system" fn(*const u16, usize, *mut PdhHQuery) -> PdhStatus;
    type FnPdhAddEnglishCounterW =
        unsafe extern "system" fn(PdhHQuery, *const u16, usize, *mut PdhHCounter) -> PdhStatus;
    type FnPdhCollectQueryData = unsafe extern "system" fn(PdhHQuery) -> PdhStatus;
    type FnPdhGetFormattedCounterArrayW = unsafe extern "system" fn(
        PdhHCounter,
        u32,
        *mut u32,
        *mut u32,
        *mut PdhFmtCounterValueItemW,
    ) -> PdhStatus;
    type FnPdhCloseQuery = unsafe extern "system" fn(PdhHQuery) -> PdhStatus;

    #[derive(Debug)]
    pub struct PdhGpuQuery {
        module: windows_sys::Win32::Foundation::HMODULE,
        query: PdhHQuery,
        counter: PdhHCounter,
        collect: FnPdhCollectQueryData,
        get_array: FnPdhGetFormattedCounterArrayW,
        close: FnPdhCloseQuery,
        primed: bool,
    }

    // Safety: PDH query handles are owned exclusively by one `GpuProbeSampler` on the Agent thread.
    unsafe impl Send for PdhGpuQuery {}

    impl PdhGpuQuery {
        pub fn open() -> Option<Self> {
            use windows_sys::Win32::Foundation::FreeLibrary;
            use windows_sys::Win32::System::LibraryLoader::{
                GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
            };

            let dll_w: Vec<u16> = "pdh.dll\0".encode_utf16().collect();
            let module = unsafe {
                LoadLibraryExW(
                    dll_w.as_ptr(),
                    ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            if module.is_null() {
                return None;
            }

            let load_sym = |name: &[u8]| -> Option<*const c_void> {
                let p = unsafe { GetProcAddress(module, name.as_ptr()) };
                p.map(|f| f as *const c_void)
            };

            let (open_q, add_c, collect, get_array, close) = match (
                load_sym(b"PdhOpenQueryW\0"),
                load_sym(b"PdhAddEnglishCounterW\0"),
                load_sym(b"PdhCollectQueryData\0"),
                load_sym(b"PdhGetFormattedCounterArrayW\0"),
                load_sym(b"PdhCloseQuery\0"),
            ) {
                (Some(a), Some(b), Some(c), Some(d), Some(e)) => unsafe {
                    (
                        std::mem::transmute::<*const c_void, FnPdhOpenQueryW>(a),
                        std::mem::transmute::<*const c_void, FnPdhAddEnglishCounterW>(b),
                        std::mem::transmute::<*const c_void, FnPdhCollectQueryData>(c),
                        std::mem::transmute::<*const c_void, FnPdhGetFormattedCounterArrayW>(d),
                        std::mem::transmute::<*const c_void, FnPdhCloseQuery>(e),
                    )
                },
                _ => {
                    unsafe { FreeLibrary(module) };
                    return None;
                }
            };

            let mut query: PdhHQuery = ptr::null_mut();
            if unsafe { open_q(ptr::null(), 0, &mut query) } != 0 || query.is_null() {
                unsafe { FreeLibrary(module) };
                return None;
            }

            let path_w: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage\0"
                .encode_utf16()
                .collect();
            let mut counter: PdhHCounter = ptr::null_mut();
            if unsafe { add_c(query, path_w.as_ptr(), 0, &mut counter) } != 0 || counter.is_null() {
                unsafe {
                    close(query);
                    FreeLibrary(module);
                }
                return None;
            }

            // Prime first counter snapshot (rate counters require two samples).
            let primed = unsafe { collect(query) } == 0;
            Some(Self {
                module,
                query,
                counter,
                collect,
                get_array,
                close,
                primed,
            })
        }

        pub fn sample(&mut self) -> GpuSample {
            if unsafe { (self.collect)(self.query) } != 0 {
                return GpuSample::unavailable("gpu-counters-unavailable");
            }
            if !self.primed {
                self.primed = true;
                return GpuSample::unavailable("gpu-counters-warming");
            }

            let mut buf_size: u32 = 0;
            let mut item_count: u32 = 0;
            let status = unsafe {
                (self.get_array)(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut buf_size,
                    &mut item_count,
                    ptr::null_mut(),
                )
            };
            if status != PDH_MORE_DATA || buf_size == 0 || buf_size > 2 * 1024 * 1024 {
                return GpuSample::unavailable("gpu-counters-unavailable");
            }

            let alloc_words = (buf_size as usize).div_ceil(std::mem::size_of::<u64>());
            let alloc_bytes = alloc_words.saturating_mul(std::mem::size_of::<u64>());
            debug_assert!(
                std::mem::align_of::<PdhFmtCounterValueItemW>() <= std::mem::align_of::<u64>()
            );
            let mut raw = vec![0u64; alloc_words];
            let items_ptr = raw.as_mut_ptr().cast::<PdhFmtCounterValueItemW>();
            let mut out_buf_size = alloc_bytes as u32;
            let status2 = unsafe {
                (self.get_array)(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut out_buf_size,
                    &mut item_count,
                    items_ptr,
                )
            };
            if status2 != 0 || item_count == 0 {
                return GpuSample::unavailable("gpu-counters-unavailable");
            }

            let usable_bytes = alloc_bytes.min(out_buf_size as usize);
            let count = (item_count as usize)
                .min(usable_bytes / std::mem::size_of::<PdhFmtCounterValueItemW>());
            let mut vals = Vec::with_capacity(count);
            for i in 0..count {
                let item = unsafe { ptr::read_unaligned(items_ptr.add(i)) };
                if item.fmt_value.c_status == PDH_CSTATUS_VALID_DATA
                    || item.fmt_value.c_status == PDH_CSTATUS_NEW_DATA
                {
                    vals.push(item.fmt_value.double_value);
                }
            }
            match aggregate_gpu_engine_samples(&vals) {
                Some(pct) => GpuSample::valid(pct),
                None => GpuSample::unavailable("gpu-counters-unavailable"),
            }
        }
    }

    impl Drop for PdhGpuQuery {
        fn drop(&mut self) {
            unsafe {
                (self.close)(self.query);
                windows_sys::Win32::Foundation::FreeLibrary(self.module);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drm_and_engine_sample_parsers_enforce_bounds_and_graceful_unavailable() {
        assert_eq!(parse_drm_gpu_busy_percent("42\n"), Some(42));
        assert_eq!(parse_drm_gpu_busy_percent("0"), Some(0));
        assert_eq!(parse_drm_gpu_busy_percent("100"), Some(100));
        assert_eq!(parse_drm_gpu_busy_percent("101"), None);
        assert_eq!(parse_drm_gpu_busy_percent("bad"), None);

        assert_eq!(aggregate_gpu_engine_samples(&[12.4, 78.6, 5.0]), Some(79));
        assert_eq!(aggregate_gpu_engine_samples(&[f64::NAN, -1.0]), None);
        assert_eq!(aggregate_gpu_engine_samples(&[135.0]), Some(100));

        // Synthetic Linux DRM sysfs hierarchy.
        let dir = std::env::temp_dir().join(format!(
            "runnermesh-gpu-drm-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("card0/device")).unwrap();
        std::fs::create_dir_all(dir.join("card1/device")).unwrap();
        std::fs::create_dir_all(dir.join("card0-DP-1/device")).unwrap();
        std::fs::write(dir.join("card0/device/gpu_busy_percent"), "18\n").unwrap();
        std::fs::write(dir.join("card1/device/gpu_busy_percent"), "73\n").unwrap();
        std::fs::write(dir.join("card0-DP-1/device/gpu_busy_percent"), "99\n").unwrap();

        let sample = read_linux_drm_gpu_busy(&dir);
        assert_eq!(sample.validity, ObservationValidity::Valid);
        assert_eq!(sample.utilization_percent, Some(73));

        let missing = read_linux_drm_gpu_busy(&dir.join("does-not-exist"));
        assert_eq!(missing.validity, ObservationValidity::Unavailable);
        assert_eq!(missing.utilization_percent, None);

        // Live sampler construction + sample must NEVER panic or block regardless of GPU presence.
        let mut live = GpuProbeSampler::new();
        let live_sample = live.sample();
        assert!(matches!(
            live_sample.validity,
            ObservationValidity::Valid | ObservationValidity::Unavailable
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
