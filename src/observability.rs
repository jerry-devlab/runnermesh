//! Enhanced read-only workstation observation layer for v0.3 Intelligent Auto (G01).
//!
//! Privacy & safety invariants:
//! - Strictly read-only, ordinary standard-user session APIs only (never requires UAC).
//! - Captures ONLY minimal normalized metadata: input idle duration, same-user foreground
//!   executable basename (no window titles, no document paths, no keystrokes), Steam
//!   `RunningAppID`, user-configured exact process-name matches, AC/battery status, and
//!   session lock / sleep-resume freshness.
//! - Distinguishes `Valid`, `Stale`, `Unavailable`, `Disabled`, and `Unknown` explicitly;
//!   `Unknown` and `Unavailable` never masquerade as `Inactive` or `Idle`.
//! - Never guesses gaming activity from CPU/GPU utilization alone.
//! - P1 attribution-aware CPU/memory pressure and read-only GPU telemetry (v0.6-B)
//!   subtract owned Worker load ONLY when provably complete and never impose GPU hard caps.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ReasonCode;

/// Maximum number of user-defined non-Steam application rules permitted in config.
pub const MAX_APP_RULES: usize = 64;
/// Maximum byte length of a rule ID or executable basename.
pub const MAX_RULE_FIELD_LEN: usize = 64;
/// Default wall-clock vs monotonic-clock jump threshold (ms) treated as sleep/resume.
pub const DEFAULT_RESUME_JUMP_MS: u64 = 15_000;

/// Normalized validity status for any individual observation signal.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ObservationValidity {
    Valid,
    Stale,
    Unavailable,
    Disabled,
    #[default]
    Unknown,
}

/// Interactive workstation session state (never mutated by RunnerMesh).
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WorkstationSessionState {
    Unlocked,
    Locked,
    Inactive,
    #[default]
    Unknown,
    Unavailable,
}

/// Host AC / battery power state.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PowerSourceState {
    Ac,
    Battery,
    #[default]
    Unknown,
    Unavailable,
}

/// Category assigned to a user-configured non-Steam application rule.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppRuleCategory {
    Gaming,
    #[default]
    Productive,
    HighPerformance,
}

/// Matching scope for a user-configured exact executable rule.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppMatchScope {
    #[default]
    ForegroundOnly,
    AnyRunning,
}

/// One user-configured exact non-Steam executable matching rule.
///
/// RunnerMesh ships no hidden app/game database; owners explicitly configure rules
/// matching exact executable basenames (e.g. `blender.exe`, `cyberpunk2077.exe`).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AppRule {
    pub id: String,
    pub executable_name: String,
    pub category: AppRuleCategory,
    pub match_scope: AppMatchScope,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

const fn default_true() -> bool {
    true
}

impl AppRule {
    /// Validates rule identity and exact executable basename hygiene.
    pub fn validate(&self) -> Result<(), ReasonCode> {
        let id = self.id.trim();
        if id.is_empty() || id.len() > MAX_RULE_FIELD_LEN {
            return Err(static_reason("auto-policy-rule-id-invalid"));
        }
        if !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(static_reason("auto-policy-rule-id-invalid"));
        }

        let exe = self.executable_name.trim();
        if exe.is_empty() || exe.len() > MAX_RULE_FIELD_LEN {
            return Err(static_reason("auto-policy-rule-exe-invalid"));
        }
        // Reject paths, wildcards, drive letters, parent segments, and whitespace-only/control chars.
        if exe.contains('/')
            || exe.contains('\\')
            || exe.contains(':')
            || exe.contains('*')
            || exe.contains('?')
            || exe.contains("..")
            || exe.bytes().any(|b| b.is_ascii_control())
        {
            return Err(static_reason("auto-policy-rule-exe-invalid"));
        }
        Ok(())
    }

    pub fn normalized_executable(&self) -> String {
        self.executable_name.trim().to_ascii_lowercase()
    }
}

/// Validates a full list of user-defined non-Steam application rules.
pub fn validate_app_rules(rules: &[AppRule]) -> Result<(), ReasonCode> {
    if rules.len() > MAX_APP_RULES {
        return Err(static_reason("auto-policy-too-many-rules"));
    }
    let mut seen_ids = BTreeSet::new();
    for rule in rules {
        rule.validate()?;
        let norm_id = rule.id.trim().to_ascii_lowercase();
        if !seen_ids.insert(norm_id) {
            return Err(static_reason("auto-policy-duplicate-rule-id"));
        }
    }
    Ok(())
}

/// Normalized keyboard/mouse idle observation with monotonic timestamp & wrap safety.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct UserInputEvidence {
    pub validity: ObservationValidity,
    pub idle_seconds: Option<u64>,
    pub clock_wrap_or_rollback: bool,
    pub observed_at_ms: u64,
    pub reason_code: Option<ReasonCode>,
}

/// Normalized interactive session & sleep/resume freshness observation.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct SessionEvidence {
    pub validity: ObservationValidity,
    pub state: WorkstationSessionState,
    /// Monotonic timestamp (ms) when a sleep/resume jump was most recently detected.
    pub resumed_at_ms: Option<u64>,
    pub observed_at_ms: u64,
    pub reason_code: Option<ReasonCode>,
}

/// Normalized same-user foreground executable observation (basename ONLY; never title or path).
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct ForegroundAppEvidence {
    pub validity: ObservationValidity,
    /// Lowercase executable basename (e.g. `code.exe`) strictly when `same_user == Some(true)`.
    pub executable_name: Option<String>,
    pub same_user: Option<bool>,
    pub observed_at_ms: u64,
    pub reason_code: Option<ReasonCode>,
}

/// Normalized Steam `RunningAppID` evidence (never inferred from `steam.exe` presence).
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct SteamEvidence {
    pub validity: ObservationValidity,
    pub app_active: Option<bool>,
    pub observed_at_ms: u64,
    pub reason_code: Option<ReasonCode>,
}

/// Normalized evaluation of user-configured exact non-Steam application rules.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct AppRuleMatchEvidence {
    pub validity: ObservationValidity,
    pub matched_category: Option<AppRuleCategory>,
    pub matched_rule_id: Option<String>,
    pub match_scope: Option<AppMatchScope>,
    pub observed_at_ms: u64,
    pub reason_code: Option<ReasonCode>,
}

/// Normalized host AC/battery power evidence.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct PowerEvidence {
    pub validity: ObservationValidity,
    pub source: PowerSourceState,
    pub battery_percent: Option<u8>,
    pub observed_at_ms: u64,
    pub reason_code: Option<ReasonCode>,
}

/// Attribution-aware CPU/memory pressure and read-only GPU observational evidence (v0.6-B G03).
///
/// Safety invariants:
/// - `non_runner_cpu_percent` and `non_runner_memory_available_mib` are populated ONLY when
///   `attributed == true` (all owned Runner Worker process trees were provably attributed).
/// - When external cross-identity services or inaccessible processes exist, `attributed` stays
///   `false` rather than fabricating attribution.
/// - GPU telemetry is strictly read-only observation (ZERO GPU hard caps or driver hooks).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PressureEvidence {
    pub validity: ObservationValidity,
    #[serde(default)]
    pub attributed: bool,
    #[serde(default)]
    pub host_cpu_percent: Option<u8>,
    #[serde(default)]
    pub runner_cpu_percent: Option<u8>,
    #[serde(default)]
    pub non_runner_cpu_percent: Option<u8>,
    #[serde(default)]
    pub host_memory_available_mib: Option<u64>,
    #[serde(default)]
    pub runner_memory_mib: Option<u64>,
    #[serde(default)]
    pub non_runner_memory_available_mib: Option<u64>,
    #[serde(default)]
    pub gpu_utilization_percent: Option<u8>,
    #[serde(default)]
    pub gpu_validity: ObservationValidity,
    pub observed_at_ms: u64,
    pub reason_code: Option<ReasonCode>,
}

impl Default for PressureEvidence {
    fn default() -> Self {
        Self {
            validity: ObservationValidity::Unavailable,
            attributed: false,
            host_cpu_percent: None,
            runner_cpu_percent: None,
            non_runner_cpu_percent: None,
            host_memory_available_mib: None,
            runner_memory_mib: None,
            non_runner_memory_available_mib: None,
            gpu_utilization_percent: None,
            gpu_validity: ObservationValidity::Unavailable,
            observed_at_ms: 0,
            reason_code: Some(static_reason("pressure-probe-unavailable")),
        }
    }
}

/// Computes attribution-aware `PressureEvidence` by subtracting owned Runner Worker CPU% and
/// memory from total host pressure ONLY when attribution is complete (`all_runners_attributable`).
#[allow(clippy::too_many_arguments)]
pub fn compute_attributed_pressure(
    host_cpu_percent: Option<u8>,
    host_memory_total_mib: Option<u64>,
    host_memory_available_mib: Option<u64>,
    runner_cpu_percent: Option<u8>,
    runner_memory_mib: Option<u64>,
    all_runners_attributable: bool,
    gpu_validity: ObservationValidity,
    gpu_utilization_percent: Option<u8>,
    observed_at_ms: u64,
) -> PressureEvidence {
    let clamped_host_cpu = host_cpu_percent.map(|p| p.min(100));
    let clamped_runner_cpu = runner_cpu_percent.map(|p| p.min(100));
    let clamped_gpu = gpu_utilization_percent.map(|p| p.min(100));

    if !all_runners_attributable {
        return PressureEvidence {
            validity: if clamped_host_cpu.is_some() || host_memory_available_mib.is_some() {
                ObservationValidity::Valid
            } else {
                ObservationValidity::Unavailable
            },
            attributed: false,
            host_cpu_percent: clamped_host_cpu,
            runner_cpu_percent: None,
            non_runner_cpu_percent: None,
            host_memory_available_mib,
            runner_memory_mib: None,
            non_runner_memory_available_mib: None,
            gpu_utilization_percent: clamped_gpu,
            gpu_validity,
            observed_at_ms,
            reason_code: Some(static_reason("pressure-attribution-incomplete")),
        };
    }

    let non_runner_cpu_percent = clamped_host_cpu.map(|host| {
        let runner = clamped_runner_cpu.unwrap_or(0);
        host.saturating_sub(runner).min(100)
    });
    let non_runner_memory_available_mib = host_memory_available_mib.map(|avail| {
        let adjusted = avail.saturating_add(runner_memory_mib.unwrap_or(0));
        match host_memory_total_mib {
            Some(total) => adjusted.min(total),
            None => adjusted,
        }
    });
    let has_cpu_or_mem =
        non_runner_cpu_percent.is_some() || non_runner_memory_available_mib.is_some();

    PressureEvidence {
        validity: if has_cpu_or_mem {
            ObservationValidity::Valid
        } else {
            ObservationValidity::Unavailable
        },
        attributed: has_cpu_or_mem,
        host_cpu_percent: clamped_host_cpu,
        runner_cpu_percent: clamped_runner_cpu,
        non_runner_cpu_percent,
        host_memory_available_mib,
        runner_memory_mib,
        non_runner_memory_available_mib,
        gpu_utilization_percent: clamped_gpu,
        gpu_validity,
        observed_at_ms,
        reason_code: if has_cpu_or_mem {
            None
        } else {
            Some(static_reason("pressure-probe-unavailable"))
        },
    }
}

/// Complete normalized workstation evidence bundle consumed by `IntelligentAutoEngine`.
///
/// Policy consumes ONLY this normalized structure — never Win32 handles, titles, paths,
/// or provider-specific types.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct WorkstationEvidence {
    /// Monotonic observation timestamp in milliseconds.
    pub observed_at_ms: u64,
    pub user_input: UserInputEvidence,
    pub session: SessionEvidence,
    pub foreground_app: ForegroundAppEvidence,
    pub steam: SteamEvidence,
    /// Verified same-user running executable basenames (lowercase, deduplicated) used strictly
    /// inside the local Agent to evaluate user-configured `AppRule`s — never exported to Hub/UI.
    #[serde(skip)]
    pub same_user_running_exes: BTreeSet<String>,
    /// Validity of `same_user_running_exes` snapshot.
    pub process_snapshot_validity: ObservationValidity,
    pub power: PowerEvidence,
    pub pressure: PressureEvidence,
}

impl WorkstationEvidence {
    pub fn unavailable(now_ms: u64) -> Self {
        Self {
            observed_at_ms: now_ms,
            user_input: UserInputEvidence {
                validity: ObservationValidity::Unavailable,
                idle_seconds: None,
                clock_wrap_or_rollback: false,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("user-activity-unavailable")),
            },
            session: SessionEvidence {
                validity: ObservationValidity::Unavailable,
                state: WorkstationSessionState::Unavailable,
                resumed_at_ms: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("session-state-unavailable")),
            },
            foreground_app: ForegroundAppEvidence {
                validity: ObservationValidity::Unavailable,
                executable_name: None,
                same_user: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("foreground-app-unavailable")),
            },
            steam: SteamEvidence {
                validity: ObservationValidity::Unavailable,
                app_active: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("steam-source-unavailable")),
            },
            same_user_running_exes: BTreeSet::new(),
            process_snapshot_validity: ObservationValidity::Unavailable,
            power: PowerEvidence {
                validity: ObservationValidity::Unavailable,
                source: PowerSourceState::Unavailable,
                battery_percent: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("power-status-unavailable")),
            },
            pressure: PressureEvidence {
                validity: ObservationValidity::Unavailable,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("pressure-probe-unavailable")),
                ..PressureEvidence::default()
            },
        }
    }
}

/// Evaluates user-defined exact non-Steam `AppRule`s against normalized same-user evidence.
///
/// Priority when multiple rules match simultaneously: `Gaming` > `HighPerformance` > `Productive`.
pub fn evaluate_app_rules(
    rules: &[AppRule],
    foreground: &ForegroundAppEvidence,
    running_exes: &BTreeSet<String>,
    process_snapshot_validity: ObservationValidity,
    now_ms: u64,
) -> AppRuleMatchEvidence {
    let enabled_rules: Vec<&AppRule> = rules.iter().filter(|r| r.enabled).collect();
    if enabled_rules.is_empty() {
        return AppRuleMatchEvidence {
            validity: ObservationValidity::Disabled,
            matched_category: None,
            matched_rule_id: None,
            match_scope: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("app-rules-none-enabled")),
        };
    }

    let fg_exe = if foreground.validity == ObservationValidity::Valid
        && foreground.same_user == Some(true)
    {
        foreground
            .executable_name
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
    } else {
        None
    };

    let needs_any_running = enabled_rules
        .iter()
        .any(|r| r.match_scope == AppMatchScope::AnyRunning);
    let needs_foreground = enabled_rules
        .iter()
        .any(|r| r.match_scope == AppMatchScope::ForegroundOnly);

    let mut best: Option<(u8, &AppRule)> = None;
    for rule in &enabled_rules {
        let target_exe = rule.normalized_executable();
        let matched = match rule.match_scope {
            AppMatchScope::ForegroundOnly => fg_exe.as_deref() == Some(target_exe.as_str()),
            AppMatchScope::AnyRunning => {
                (fg_exe.as_deref() == Some(target_exe.as_str()))
                    || (process_snapshot_validity == ObservationValidity::Valid
                        && running_exes.contains(&target_exe))
            }
        };
        if matched {
            let rank = match rule.category {
                AppRuleCategory::Gaming => 3,
                AppRuleCategory::HighPerformance => 2,
                AppRuleCategory::Productive => 1,
            };
            if best.is_none_or(|(best_rank, _)| rank > best_rank) {
                best = Some((rank, *rule));
            }
        }
    }

    if let Some((_, rule)) = best {
        let reason = match rule.category {
            AppRuleCategory::Gaming => "app-rule-gaming-matched",
            AppRuleCategory::HighPerformance => "app-rule-high-performance-matched",
            AppRuleCategory::Productive => "app-rule-productive-matched",
        };
        return AppRuleMatchEvidence {
            validity: ObservationValidity::Valid,
            matched_category: Some(rule.category),
            matched_rule_id: Some(rule.id.clone()),
            match_scope: Some(rule.match_scope),
            observed_at_ms: now_ms,
            reason_code: Some(static_reason(reason)),
        };
    }

    // No match: verify the required underlying sources were actually readable before claiming clean no-match.
    let any_running_degraded =
        needs_any_running && process_snapshot_validity != ObservationValidity::Valid;
    let foreground_degraded = needs_foreground
        && !matches!(
            foreground.validity,
            ObservationValidity::Valid | ObservationValidity::Unavailable
        );
    if any_running_degraded || foreground_degraded {
        return AppRuleMatchEvidence {
            validity: ObservationValidity::Unknown,
            matched_category: None,
            matched_rule_id: None,
            match_scope: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("app-rules-source-degraded")),
        };
    }

    AppRuleMatchEvidence {
        validity: ObservationValidity::Valid,
        matched_category: None,
        matched_rule_id: None,
        match_scope: None,
        observed_at_ms: now_ms,
        reason_code: Some(static_reason("app-rules-no-match")),
    }
}

/// Pure helper that detects sleep/resume by comparing wall-clock progression against
/// monotonic-clock progression. Returns `true` when wall time jumped forward significantly
/// faster than monotonic elapsed time (classic suspend/hibernate wake signature).
pub fn detect_sleep_resume_jump(
    prev_monotonic_ms: u64,
    curr_monotonic_ms: u64,
    prev_wall_ms: u64,
    curr_wall_ms: u64,
    jump_threshold_ms: u64,
) -> bool {
    let Some(mono_delta) = curr_monotonic_ms.checked_sub(prev_monotonic_ms) else {
        return false;
    };
    let Some(wall_delta) = curr_wall_ms.checked_sub(prev_wall_ms) else {
        return false;
    };
    wall_delta.saturating_sub(mono_delta) >= jump_threshold_ms
}

/// Pure helper that extracts a lowercase executable basename from a full path without
/// leaking directory components.
pub fn extract_executable_basename(path: &Path) -> Option<String> {
    let raw = path.to_str()?.trim();
    let name = raw
        .rsplit(['\\', '/'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    if name.len() > MAX_RULE_FIELD_LEN {
        return None;
    }
    Some(name.to_ascii_lowercase())
}

/// Read-only source boundary for collecting normalized `WorkstationEvidence`.
pub trait WorkstationEvidenceSource {
    fn collect(&mut self) -> WorkstationEvidence;
}

/// Read-only Windows workstation observer combining `GetLastInputInfo`, `GetForegroundWindow`
/// (same-user basename only), ToolHelp same-user executable snapshot, Steam `RunningAppID`,
/// `GetSystemPowerStatus`, read-only input-desktop lock check, and sleep/resume detection.
pub struct WindowsWorkstationObserver {
    start_instant: std::time::Instant,
    last_monotonic_ms: Option<u64>,
    last_wall_ms: Option<u64>,
    last_resumed_at_ms: Option<u64>,
    last_tick64: Option<u64>,
}

impl Default for WindowsWorkstationObserver {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsWorkstationObserver {
    pub fn new() -> Self {
        Self {
            start_instant: std::time::Instant::now(),
            last_monotonic_ms: None,
            last_wall_ms: None,
            last_resumed_at_ms: None,
            last_tick64: None,
        }
    }

    fn monotonic_now_ms(&self) -> u64 {
        self.start_instant.elapsed().as_millis() as u64
    }

    fn wall_now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

impl WorkstationEvidenceSource for WindowsWorkstationObserver {
    fn collect(&mut self) -> WorkstationEvidence {
        let now_ms = self.monotonic_now_ms();
        let wall_ms = Self::wall_now_ms();

        if let (Some(prev_m), Some(prev_w)) = (self.last_monotonic_ms, self.last_wall_ms) {
            if detect_sleep_resume_jump(prev_m, now_ms, prev_w, wall_ms, DEFAULT_RESUME_JUMP_MS) {
                self.last_resumed_at_ms = Some(now_ms);
            }
        }
        self.last_monotonic_ms = Some(now_ms);
        self.last_wall_ms = Some(wall_ms);

        #[cfg(windows)]
        {
            let user_input = read_windows_user_input(now_ms, &mut self.last_tick64);
            let session = read_windows_session(now_ms, self.last_resumed_at_ms);
            let foreground_app = read_windows_foreground_app(now_ms);
            let steam = read_windows_steam(now_ms);
            let (same_user_running_exes, process_snapshot_validity) = read_windows_same_user_exes();
            let power = read_windows_power(now_ms);

            WorkstationEvidence {
                observed_at_ms: now_ms,
                user_input,
                session,
                foreground_app,
                steam,
                same_user_running_exes,
                process_snapshot_validity,
                power,
                pressure: PressureEvidence {
                    validity: ObservationValidity::Unavailable,
                    observed_at_ms: now_ms,
                    reason_code: Some(static_reason("pressure-probe-unavailable")),
                    ..PressureEvidence::default()
                },
            }
        }

        #[cfg(not(windows))]
        {
            let _ = &mut self.last_tick64;
            WorkstationEvidence::unavailable(now_ms)
        }
    }
}

#[cfg(windows)]
fn read_windows_user_input(now_ms: u64, last_tick64: &mut Option<u64>) -> UserInputEvidence {
    use windows_sys::Win32::{
        System::SystemInformation::GetTickCount64,
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    };

    let tick64 = unsafe { GetTickCount64() };
    let rollback = last_tick64.is_some_and(|prev| tick64 < prev);
    *last_tick64 = Some(tick64);

    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return UserInputEvidence {
            validity: ObservationValidity::Unknown,
            idle_seconds: None,
            clock_wrap_or_rollback: rollback,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("user-activity-read-failed")),
        };
    }
    let current_low = tick64 as u32;
    let idle_millis = u64::from(current_low.wrapping_sub(info.dwTime));
    // Guard against 32-bit wrap ambiguity (> 24 days elapsed in 32-bit tick counter).
    let suspicious_wrap = idle_millis > 24 * 24 * 60 * 60 * 1_000;
    if rollback || suspicious_wrap {
        return UserInputEvidence {
            validity: ObservationValidity::Unknown,
            idle_seconds: None,
            clock_wrap_or_rollback: true,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("user-activity-clock-wrap-or-rollback")),
        };
    }

    UserInputEvidence {
        validity: ObservationValidity::Valid,
        idle_seconds: Some(idle_millis / 1_000),
        clock_wrap_or_rollback: false,
        observed_at_ms: now_ms,
        reason_code: Some(static_reason("user-activity-observed")),
    }
}

#[cfg(windows)]
fn read_windows_session(now_ms: u64, resumed_at_ms: Option<u64>) -> SessionEvidence {
    use std::ffi::c_void;
    use windows_sys::Win32::{
        Foundation::{GetLastError, ERROR_ACCESS_DENIED},
        System::{
            RemoteDesktop::{ProcessIdToSessionId, WTSGetActiveConsoleSessionId},
            StationsAndDesktops::{
                CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
            },
        },
    };

    const DESKTOP_READOBJECTS_ACCESS: u32 = 0x0001;

    let mut current_session = 0u32;
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut current_session) } == 0 {
        return SessionEvidence {
            validity: ObservationValidity::Unknown,
            state: WorkstationSessionState::Unknown,
            resumed_at_ms,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("session-id-read-failed")),
        };
    }
    let active_console = unsafe { WTSGetActiveConsoleSessionId() };
    if active_console == u32::MAX {
        return SessionEvidence {
            validity: ObservationValidity::Unknown,
            state: WorkstationSessionState::Unknown,
            resumed_at_ms,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("session-console-unknown")),
        };
    }
    if current_session != active_console {
        return SessionEvidence {
            validity: ObservationValidity::Valid,
            state: WorkstationSessionState::Inactive,
            resumed_at_ms,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("session-not-active-console")),
        };
    }

    let desktop = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS_ACCESS) };
    if desktop.is_null() {
        let err = unsafe { GetLastError() };
        if err == ERROR_ACCESS_DENIED {
            // Standard Windows lock/secure desktop (Winlogon) denies DESKTOP_READOBJECTS to ordinary users.
            return SessionEvidence {
                validity: ObservationValidity::Valid,
                state: WorkstationSessionState::Locked,
                resumed_at_ms,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("session-input-station-locked")),
            };
        }
        return SessionEvidence {
            validity: ObservationValidity::Unknown,
            state: WorkstationSessionState::Unknown,
            resumed_at_ms,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("session-station-probe-failed")),
        };
    }

    let mut buf = [0u16; 128];
    let mut needed = 0u32;
    let ok = unsafe {
        GetUserObjectInformationW(
            desktop as _,
            UOI_NAME,
            buf.as_mut_ptr().cast::<c_void>(),
            (buf.len() * std::mem::size_of::<u16>()) as u32,
            &mut needed,
        )
    };
    unsafe { CloseDesktop(desktop) };

    if ok == 0 {
        return SessionEvidence {
            validity: ObservationValidity::Unknown,
            state: WorkstationSessionState::Unknown,
            resumed_at_ms,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("session-desktop-name-failed")),
        };
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let name = String::from_utf16_lossy(&buf[..len]);
    if name.eq_ignore_ascii_case("Default") {
        SessionEvidence {
            validity: ObservationValidity::Valid,
            state: WorkstationSessionState::Unlocked,
            resumed_at_ms,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("session-unlocked")),
        }
    } else {
        SessionEvidence {
            validity: ObservationValidity::Valid,
            state: WorkstationSessionState::Locked,
            resumed_at_ms,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("session-non-default-desktop")),
        }
    }
}

#[cfg(windows)]
fn read_windows_foreground_app(now_ms: u64) -> ForegroundAppEvidence {
    use std::path::PathBuf;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };

    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return ForegroundAppEvidence {
            validity: ObservationValidity::Unavailable,
            executable_name: None,
            same_user: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("foreground-window-none")),
        };
    }

    let mut pid = 0u32;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if tid == 0 || pid == 0 {
        return ForegroundAppEvidence {
            validity: ObservationValidity::Unavailable,
            executable_name: None,
            same_user: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("foreground-pid-unavailable")),
        };
    }

    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return ForegroundAppEvidence {
            validity: ObservationValidity::Unavailable,
            executable_name: None,
            same_user: Some(false),
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("foreground-process-inaccessible")),
        };
    }

    let (same_user, _sid) = crate::process_snapshot::process_handle_user_info(raw);
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let got_name = unsafe {
        QueryFullProcessImageNameW(raw, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0
    };
    unsafe { CloseHandle(raw) };

    if same_user != Some(true) {
        return ForegroundAppEvidence {
            validity: ObservationValidity::Unavailable,
            executable_name: None,
            same_user,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("foreground-foreign-user")),
        };
    }

    if !got_name {
        return ForegroundAppEvidence {
            validity: ObservationValidity::Unknown,
            executable_name: None,
            same_user: Some(true),
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("foreground-image-read-failed")),
        };
    }

    let full_path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
    // Privacy invariant: keep ONLY the basename, never the directory or window title.
    match extract_executable_basename(&full_path) {
        Some(basename) => ForegroundAppEvidence {
            validity: ObservationValidity::Valid,
            executable_name: Some(basename),
            same_user: Some(true),
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("foreground-app-observed")),
        },
        None => ForegroundAppEvidence {
            validity: ObservationValidity::Unknown,
            executable_name: None,
            same_user: Some(true),
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("foreground-basename-invalid")),
        },
    }
}

#[cfg(windows)]
fn read_windows_steam(now_ms: u64) -> SteamEvidence {
    use crate::{ProbeReadError, SteamAppIdSource, WindowsSteamAppIdSource};

    match WindowsSteamAppIdSource.running_app_id() {
        Ok(Some(app_id)) if app_id != 0 => SteamEvidence {
            validity: ObservationValidity::Valid,
            app_active: Some(true),
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("steam-app-active")),
        },
        Ok(Some(_)) => SteamEvidence {
            validity: ObservationValidity::Valid,
            app_active: Some(false),
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("steam-no-app-running")),
        },
        Ok(None) | Err(ProbeReadError::Unavailable) => SteamEvidence {
            validity: ObservationValidity::Unavailable,
            app_active: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("steam-source-unavailable")),
        },
        Err(ProbeReadError::Failed) => SteamEvidence {
            validity: ObservationValidity::Unknown,
            app_active: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("steam-read-failed")),
        },
    }
}

#[cfg(windows)]
fn read_windows_same_user_exes() -> (BTreeSet<String>, ObservationValidity) {
    match crate::process_snapshot::executable_images() {
        Ok(images) => {
            let exes = images
                .into_iter()
                .filter(|img| img.user_matches_current == Some(true))
                .map(|img| img.executable_name.trim().to_ascii_lowercase())
                .filter(|name| !name.is_empty())
                .collect();
            (exes, ObservationValidity::Valid)
        }
        Err(crate::process_snapshot::ProcessSnapshotError::Unavailable) => {
            (BTreeSet::new(), ObservationValidity::Unavailable)
        }
        Err(crate::process_snapshot::ProcessSnapshotError::Failed) => {
            (BTreeSet::new(), ObservationValidity::Unknown)
        }
    }
}

#[cfg(windows)]
fn read_windows_power(now_ms: u64) -> PowerEvidence {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

    let mut status = SYSTEM_POWER_STATUS {
        ACLineStatus: 255,
        BatteryFlag: 255,
        BatteryLifePercent: 255,
        SystemStatusFlag: 0,
        BatteryLifeTime: u32::MAX,
        BatteryFullLifeTime: u32::MAX,
    };
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return PowerEvidence {
            validity: ObservationValidity::Unknown,
            source: PowerSourceState::Unknown,
            battery_percent: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("power-status-read-failed")),
        };
    }
    let source = match status.ACLineStatus {
        1 => PowerSourceState::Ac,
        0 => PowerSourceState::Battery,
        _ => PowerSourceState::Unknown,
    };
    let no_battery = (status.BatteryFlag & 128) != 0;
    let battery_percent = if no_battery || status.BatteryLifePercent > 100 {
        None
    } else {
        Some(status.BatteryLifePercent)
    };
    let (validity, reason) = match source {
        PowerSourceState::Ac => (ObservationValidity::Valid, "power-ac-online"),
        PowerSourceState::Battery => (ObservationValidity::Valid, "power-on-battery"),
        PowerSourceState::Unknown | PowerSourceState::Unavailable => {
            (ObservationValidity::Unknown, "power-ac-status-unknown")
        }
    };
    PowerEvidence {
        validity,
        source,
        battery_percent,
        observed_at_ms: now_ms,
        reason_code: Some(static_reason(reason)),
    }
}

fn static_reason(value: &'static str) -> ReasonCode {
    ReasonCode::new(value).expect("static observability reason code must be valid kebab-case")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(id: &str, exe: &str, category: AppRuleCategory, scope: AppMatchScope) -> AppRule {
        AppRule {
            id: id.to_owned(),
            executable_name: exe.to_owned(),
            category,
            match_scope: scope,
            enabled: true,
        }
    }

    #[test]
    fn app_rule_validation_rejects_paths_wildcards_duplicates_and_oversized_lists() {
        assert!(rule(
            "game-1",
            "cyberpunk2077.exe",
            AppRuleCategory::Gaming,
            AppMatchScope::ForegroundOnly
        )
        .validate()
        .is_ok());

        for bad_exe in [
            "",
            "C:\\Games\\game.exe",
            "dir/game.exe",
            "game*.exe",
            "game?.exe",
            "..\\game.exe",
            "a:b.exe",
        ] {
            let err = rule(
                "r1",
                bad_exe,
                AppRuleCategory::Gaming,
                AppMatchScope::AnyRunning,
            )
            .validate()
            .unwrap_err();
            assert_eq!(
                err.as_str(),
                "auto-policy-rule-exe-invalid",
                "exe={bad_exe}"
            );
        }

        let dup = vec![
            rule(
                "Dup-1",
                "a.exe",
                AppRuleCategory::Gaming,
                AppMatchScope::AnyRunning,
            ),
            rule(
                "dup-1",
                "b.exe",
                AppRuleCategory::Productive,
                AppMatchScope::AnyRunning,
            ),
        ];
        assert_eq!(
            validate_app_rules(&dup).unwrap_err().as_str(),
            "auto-policy-duplicate-rule-id"
        );

        let too_many: Vec<AppRule> = (0..=MAX_APP_RULES)
            .map(|i| {
                rule(
                    &format!("r-{i}"),
                    "app.exe",
                    AppRuleCategory::Productive,
                    AppMatchScope::ForegroundOnly,
                )
            })
            .collect();
        assert_eq!(
            validate_app_rules(&too_many).unwrap_err().as_str(),
            "auto-policy-too-many-rules"
        );
    }

    #[test]
    fn evaluate_app_rules_enforces_exact_same_user_scope_and_category_precedence() {
        let rules = vec![
            rule(
                "prod-fg",
                "code.exe",
                AppRuleCategory::Productive,
                AppMatchScope::ForegroundOnly,
            ),
            rule(
                "hp-any",
                "blender.exe",
                AppRuleCategory::HighPerformance,
                AppMatchScope::AnyRunning,
            ),
            rule(
                "game-any",
                "eldenring.exe",
                AppRuleCategory::Gaming,
                AppMatchScope::AnyRunning,
            ),
        ];

        // Foreign-user foreground app must NEVER match ForegroundOnly rule.
        let foreign_fg = ForegroundAppEvidence {
            validity: ObservationValidity::Valid,
            executable_name: Some("code.exe".to_owned()),
            same_user: Some(false),
            observed_at_ms: 1000,
            reason_code: None,
        };
        let empty = BTreeSet::new();
        let res = evaluate_app_rules(
            &rules,
            &foreign_fg,
            &empty,
            ObservationValidity::Valid,
            1000,
        );
        assert_eq!(res.validity, ObservationValidity::Valid);
        assert_eq!(res.matched_category, None);

        // ForegroundOnly rule does NOT match when exe is only in background running_exes.
        let bg_code: BTreeSet<String> = ["code.exe".to_owned()].into_iter().collect();
        let other_fg = ForegroundAppEvidence {
            validity: ObservationValidity::Valid,
            executable_name: Some("explorer.exe".to_owned()),
            same_user: Some(true),
            observed_at_ms: 1000,
            reason_code: None,
        };
        let res = evaluate_app_rules(
            &rules,
            &other_fg,
            &bg_code,
            ObservationValidity::Valid,
            1000,
        );
        assert_eq!(res.matched_category, None);

        // Gaming outranks HighPerformance and Productive when multiple match simultaneously.
        let multi: BTreeSet<String> = ["blender.exe".to_owned(), "eldenring.exe".to_owned()]
            .into_iter()
            .collect();
        let prod_fg = ForegroundAppEvidence {
            validity: ObservationValidity::Valid,
            executable_name: Some("code.exe".to_owned()),
            same_user: Some(true),
            observed_at_ms: 1000,
            reason_code: None,
        };
        let res = evaluate_app_rules(&rules, &prod_fg, &multi, ObservationValidity::Valid, 1000);
        assert_eq!(res.matched_category, Some(AppRuleCategory::Gaming));
        assert_eq!(res.matched_rule_id.as_deref(), Some("game-any"));

        // Degraded process snapshot with AnyRunning rules degrades to Unknown (never false no-match).
        let res = evaluate_app_rules(
            &rules,
            &other_fg,
            &empty,
            ObservationValidity::Unknown,
            1000,
        );
        assert_eq!(res.validity, ObservationValidity::Unknown);
        assert_eq!(
            res.reason_code.as_ref().map(|r| r.as_str()),
            Some("app-rules-source-degraded")
        );
    }

    #[test]
    fn sleep_resume_jump_detection_handles_normal_drift_and_suspend_jump() {
        // Normal 1s poll -> false
        assert!(!detect_sleep_resume_jump(
            1_000,
            2_000,
            100_000,
            101_000,
            DEFAULT_RESUME_JUMP_MS
        ));
        // Wall clock jumped +60s while monotonic advanced +1s -> sleep/resume detected!
        assert!(detect_sleep_resume_jump(
            1_000,
            2_000,
            100_000,
            161_000,
            DEFAULT_RESUME_JUMP_MS
        ));
        // Backward NTP wall adjustment -> does not panic or falsely trigger resume
        assert!(!detect_sleep_resume_jump(
            1_000,
            2_000,
            100_000,
            90_000,
            DEFAULT_RESUME_JUMP_MS
        ));
    }

    #[test]
    fn basename_extraction_strips_private_directories() {
        assert_eq!(
            extract_executable_basename(Path::new(r"C:\opt\sample-project\MyTool.EXE")),
            Some("mytool.exe".to_owned())
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_read_only_workstation_observer_collects_without_mutation() {
        let mut observer = WindowsWorkstationObserver::new();
        let ev = observer.collect();
        // Standard-user host probe must report valid power & process snapshot without elevation.
        assert_eq!(ev.process_snapshot_validity, ObservationValidity::Valid);
        assert!(!ev.same_user_running_exes.is_empty());
        assert_eq!(ev.pressure.validity, ObservationValidity::Unavailable);
        // Privacy check: if a foreground exe was observed, it must be basename-only (no path separators).
        if let Some(ref exe) = ev.foreground_app.executable_name {
            assert!(!exe.contains('\\') && !exe.contains('/'));
        }
    }
}
