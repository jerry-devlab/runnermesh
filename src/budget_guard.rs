//! Opt-in local Supply Budget & Thermal Cooldown guard (v1.1).
//!
//! Protects personal laptops and workstations from running CI indefinitely during
//! back-to-back PR/commit bursts without ever force-killing active `Runner.Worker` processes:
//! - `daily_ci_minutes_budget`: caps total cumulative busy CI time per local calendar day.
//! - `max_continuous_busy_minutes` + `cooldown_minutes`: enforces periodic cool-down breaks
//!   after sustained continuous busy stretches.
//! - Non-destructive: withdraws `runnermesh-admit` (`allow_new_work = false`) and lets any
//!   in-flight job finish naturally.
//! - Strict precedence: `HardSafety > Zen > Manual (e.g. ForceCI) > Auto (incl. Budget)`.

use serde::{Deserialize, Serialize};

use crate::ReasonCode;

pub const DEFAULT_DAILY_CI_MINUTES_BUDGET: u32 = 180;
pub const DEFAULT_MAX_CONTINUOUS_BUSY_MINUTES: u32 = 45;
pub const DEFAULT_COOLDOWN_MINUTES: u32 = 15;
pub const MAX_DAILY_CI_MINUTES_BUDGET: u32 = 1440;
pub const MAX_CONTINUOUS_BUSY_MINUTES: u32 = 720;
pub const MAX_COOLDOWN_MINUTES: u32 = 240;

fn default_daily_ci_minutes_budget() -> u32 {
    DEFAULT_DAILY_CI_MINUTES_BUDGET
}

fn default_max_continuous_busy_minutes() -> u32 {
    DEFAULT_MAX_CONTINUOUS_BUSY_MINUTES
}

fn default_cooldown_minutes() -> u32 {
    DEFAULT_COOLDOWN_MINUTES
}

/// Persistent opt-in Supply Budget & Thermal Cooldown configuration stored in `AgentConfig`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SupplyBudgetConfig {
    /// Explicit opt-in (default `false` to preserve backwards-compatible v1.0 behavior).
    #[serde(default)]
    pub enabled: bool,
    /// Maximum cumulative busy CI minutes per local calendar day (`0` disables daily cap; `1..=1440`).
    #[serde(default = "default_daily_ci_minutes_budget")]
    pub daily_ci_minutes_budget: u32,
    /// Maximum continuous busy CI minutes before triggering a cool-down break (`0` disables; `1..=720`).
    #[serde(default = "default_max_continuous_busy_minutes")]
    pub max_continuous_busy_minutes: u32,
    /// Cool-down pause duration in minutes after hitting `max_continuous_busy_minutes` (`1..=240`).
    #[serde(default = "default_cooldown_minutes")]
    pub cooldown_minutes: u32,
    /// Local calendar-day UTC offset in minutes for daily reset (`-720..=840`, e.g. `+480` for UTC+8).
    #[serde(default)]
    pub reset_utc_offset_minutes: i16,
}

impl Default for SupplyBudgetConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            daily_ci_minutes_budget: DEFAULT_DAILY_CI_MINUTES_BUDGET,
            max_continuous_busy_minutes: DEFAULT_MAX_CONTINUOUS_BUSY_MINUTES,
            cooldown_minutes: DEFAULT_COOLDOWN_MINUTES,
            reset_utc_offset_minutes: 0,
        }
    }
}

impl SupplyBudgetConfig {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.daily_ci_minutes_budget > MAX_DAILY_CI_MINUTES_BUDGET {
            return Err("supply-budget-daily-minutes-out-of-range");
        }
        if self.max_continuous_busy_minutes > MAX_CONTINUOUS_BUSY_MINUTES {
            return Err("supply-budget-continuous-minutes-out-of-range");
        }
        if self.cooldown_minutes == 0 || self.cooldown_minutes > MAX_COOLDOWN_MINUTES {
            return Err("supply-budget-cooldown-minutes-out-of-range");
        }
        if !(-720..=840).contains(&self.reset_utc_offset_minutes) {
            return Err("supply-budget-utc-offset-out-of-range");
        }
        Ok(())
    }
}

/// Machine-readable runtime disposition of the Supply Budget & Thermal Cooldown guard.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SupplyBudgetState {
    #[default]
    Disabled,
    WithinBudget,
    ThermalCooldown,
    BudgetExhausted,
}

impl SupplyBudgetState {
    pub fn as_protocol_str(self) -> &'static str {
        match self {
            Self::Disabled => "DISABLED",
            Self::WithinBudget => "WITHIN_BUDGET",
            Self::ThermalCooldown => "THERMAL_COOLDOWN",
            Self::BudgetExhausted => "BUDGET_EXHAUSTED",
        }
    }
}

/// Sanitized runtime status snapshot of the Supply Budget & Thermal Cooldown guard.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SupplyBudgetStatus {
    pub enabled: bool,
    pub state: SupplyBudgetState,
    pub protecting: bool,
    pub daily_used_secs: u64,
    pub daily_budget_secs: u64,
    pub continuous_busy_secs: u64,
    pub max_continuous_busy_secs: u64,
    pub cooldown_remaining_secs: u64,
    pub day_key: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<ReasonCode>,
}

/// Deterministic stateful tracker using monotonic timestamps for elapsed busy/cooldown intervals
/// and wall-clock UTC+offset solely for local calendar-day rollovers.
#[derive(Clone, Debug, Default)]
pub struct SupplyBudgetTracker {
    day_key: Option<i64>,
    daily_used_ms: u64,
    continuous_busy_ms: u64,
    continuous_idle_ms: u64,
    last_eval_ms: Option<u64>,
    cooldown_until_ms: Option<u64>,
    last_status: SupplyBudgetStatus,
}

impl SupplyBudgetTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn last_status(&self) -> SupplyBudgetStatus {
        self.last_status.clone()
    }

    /// Hydrates today's persisted busy seconds on Agent startup so restarting does not
    /// reset cumulative daily CI contribution counters.
    pub fn restore_daily_usage(&mut self, day_key: i64, daily_used_secs: u64) {
        let clamped_secs = daily_used_secs.min(86_400);
        self.day_key = Some(day_key);
        self.daily_used_ms = clamped_secs.saturating_mul(1_000);
        self.last_status.day_key = day_key;
        self.last_status.daily_used_secs = clamped_secs;
    }

    /// Manually resets daily usage, continuous busy streak, and any active cool-down.
    pub fn reset_counters(&mut self, wall_unix_ms: u64, offset_minutes: i16) {
        self.day_key = Some(local_day_key(wall_unix_ms, offset_minutes));
        self.daily_used_ms = 0;
        self.continuous_busy_ms = 0;
        self.continuous_idle_ms = 0;
        self.cooldown_until_ms = None;
        self.last_status.daily_used_secs = 0;
        self.last_status.continuous_busy_secs = 0;
        self.last_status.cooldown_remaining_secs = 0;
        self.last_status.protecting = false;
        self.last_status.reason_code = None;
        if self.last_status.enabled {
            self.last_status.state = SupplyBudgetState::WithinBudget;
        }
    }

    /// Evaluates one Agent tick and returns the updated `SupplyBudgetStatus`.
    ///
    /// - `now_ms`: monotonic Agent uptime milliseconds.
    /// - `wall_unix_ms`: wall-clock Unix epoch milliseconds (used strictly for calendar-day rollover).
    /// - `is_busy`: true when any local Runner Worker is currently executing a job.
    pub fn evaluate(
        &mut self,
        config: &SupplyBudgetConfig,
        is_busy: bool,
        now_ms: u64,
        wall_unix_ms: u64,
    ) -> SupplyBudgetStatus {
        let day_key = local_day_key(wall_unix_ms, config.reset_utc_offset_minutes);
        let dt_ms = self
            .last_eval_ms
            .map(|prev| now_ms.saturating_sub(prev))
            .unwrap_or(0)
            // Bound a single tick delta (e.g. after long system sleep) to at most 60s of
            // attributed busy time so wake-from-sleep never fabricates hours of CI work.
            .min(60_000);
        self.last_eval_ms = Some(now_ms);

        // Reset daily counter cleanly when local calendar day rolls over.
        if self.day_key != Some(day_key) {
            self.day_key = Some(day_key);
            self.daily_used_ms = 0;
        }

        let daily_budget_secs = u64::from(config.daily_ci_minutes_budget) * 60;
        let max_continuous_secs = u64::from(config.max_continuous_busy_minutes) * 60;
        let cooldown_ms = u64::from(config.cooldown_minutes) * 60_000;

        if !config.enabled {
            self.continuous_busy_ms = 0;
            self.continuous_idle_ms = 0;
            self.cooldown_until_ms = None;
            let status = SupplyBudgetStatus {
                enabled: false,
                state: SupplyBudgetState::Disabled,
                protecting: false,
                daily_used_secs: self.daily_used_ms / 1000,
                daily_budget_secs,
                continuous_busy_secs: 0,
                max_continuous_busy_secs: max_continuous_secs,
                cooldown_remaining_secs: 0,
                day_key,
                reason_code: None,
            };
            self.last_status = status.clone();
            return status;
        }

        if is_busy {
            self.daily_used_ms = self.daily_used_ms.saturating_add(dt_ms);
            self.continuous_busy_ms = self.continuous_busy_ms.saturating_add(dt_ms);
            self.continuous_idle_ms = 0;
        } else {
            self.continuous_idle_ms = self.continuous_idle_ms.saturating_add(dt_ms);
            // After resting idle for at least one full cooldown window, clear prior busy streak.
            if cooldown_ms > 0 && self.continuous_idle_ms >= cooldown_ms {
                self.continuous_busy_ms = 0;
            }
        }

        // Clear any active cooldown if continuous busy cap is disabled.
        let max_continuous_ms = max_continuous_secs.saturating_mul(1000);
        if max_continuous_ms == 0 {
            self.cooldown_until_ms = None;
        } else if is_busy {
            // While a job is still running past the threshold (or while already in cooldown),
            // keep refreshing cooldown_until_ms so the full cooldown duration elapses strictly
            // during idle rest after the active job finishes naturally.
            if self.cooldown_until_ms.is_some() || self.continuous_busy_ms >= max_continuous_ms {
                self.cooldown_until_ms = Some(now_ms.saturating_add(cooldown_ms));
            }
        } else if let Some(until) = self.cooldown_until_ms {
            // Expire completed cooldown window only after full idle rest.
            if now_ms >= until {
                self.cooldown_until_ms = None;
                self.continuous_busy_ms = 0;
            }
        }

        let daily_used_secs = self.daily_used_ms / 1000;
        let continuous_busy_secs = self.continuous_busy_ms / 1000;
        let cooldown_remaining_secs = self
            .cooldown_until_ms
            .map(|until| until.saturating_sub(now_ms).div_ceil(1000))
            .unwrap_or(0);

        let (state, protecting, reason_code) =
            if daily_budget_secs > 0 && daily_used_secs >= daily_budget_secs {
                (
                    SupplyBudgetState::BudgetExhausted,
                    true,
                    Some(static_reason("supply-daily-budget-exhausted")),
                )
            } else if cooldown_remaining_secs > 0 {
                (
                    SupplyBudgetState::ThermalCooldown,
                    true,
                    Some(static_reason("supply-continuous-busy-cooldown")),
                )
            } else {
                (SupplyBudgetState::WithinBudget, false, None)
            };

        let status = SupplyBudgetStatus {
            enabled: true,
            state,
            protecting,
            daily_used_secs,
            daily_budget_secs,
            continuous_busy_secs,
            max_continuous_busy_secs: max_continuous_secs,
            cooldown_remaining_secs,
            day_key,
            reason_code,
        };
        self.last_status = status.clone();
        status
    }
}

pub fn local_day_key(wall_unix_ms: u64, offset_minutes: i16) -> i64 {
    let unix_secs = (wall_unix_ms / 1000) as i64;
    let offset_secs = i64::from(offset_minutes) * 60;
    unix_secs.saturating_add(offset_secs).div_euclid(86_400)
}

fn static_reason(code: &str) -> ReasonCode {
    ReasonCode::new(code).expect("static budget reason code must be valid")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_config_validation_enforces_bounds() {
        assert!(SupplyBudgetConfig::default().validate().is_ok());

        let bad_daily = SupplyBudgetConfig {
            daily_ci_minutes_budget: 1441,
            ..Default::default()
        };
        assert!(bad_daily.validate().is_err());

        let bad_cool = SupplyBudgetConfig {
            cooldown_minutes: 0,
            ..Default::default()
        };
        assert!(bad_cool.validate().is_err());

        let bad_offset = SupplyBudgetConfig {
            reset_utc_offset_minutes: 900,
            ..Default::default()
        };
        assert!(bad_offset.validate().is_err());
    }

    #[test]
    fn continuous_busy_triggers_thermal_cooldown_and_recovers_after_window() {
        let cfg = SupplyBudgetConfig {
            enabled: true,
            daily_ci_minutes_budget: 180,
            max_continuous_busy_minutes: 2,
            cooldown_minutes: 1,
            reset_utc_offset_minutes: 0,
        };
        let mut tracker = SupplyBudgetTracker::new();
        let day_wall = 1_798_000_000_000u64;

        // Prime initial timestamp.
        let s0 = tracker.evaluate(&cfg, true, 0, day_wall);
        assert_eq!(s0.state, SupplyBudgetState::WithinBudget);
        assert!(!s0.protecting);

        // Two 60s busy ticks hit the 2-minute continuous threshold.
        let _ = tracker.evaluate(&cfg, true, 60_000, day_wall + 60_000);
        let s2 = tracker.evaluate(&cfg, true, 120_000, day_wall + 120_000);
        assert_eq!(s2.state, SupplyBudgetState::ThermalCooldown);
        assert!(s2.protecting);
        assert_eq!(s2.cooldown_remaining_secs, 60);
        assert_eq!(
            s2.reason_code.as_ref().map(ReasonCode::as_str),
            Some("supply-continuous-busy-cooldown")
        );

        // 30s into idle cooldown: still cooling down.
        let s3 = tracker.evaluate(&cfg, false, 150_000, day_wall + 150_000);
        assert_eq!(s3.state, SupplyBudgetState::ThermalCooldown);
        assert_eq!(s3.cooldown_remaining_secs, 30);

        // At 180s (60s cooldown elapsed): recovered to WithinBudget and continuous streak cleared.
        let s4 = tracker.evaluate(&cfg, false, 180_000, day_wall + 180_000);
        assert_eq!(s4.state, SupplyBudgetState::WithinBudget);
        assert!(!s4.protecting);
        assert_eq!(s4.continuous_busy_secs, 0);
    }

    #[test]
    fn daily_budget_exhaustion_blocks_until_next_local_day_or_manual_reset() {
        let cfg = SupplyBudgetConfig {
            enabled: true,
            daily_ci_minutes_budget: 2,
            max_continuous_busy_minutes: 0,
            cooldown_minutes: 5,
            reset_utc_offset_minutes: 480, // UTC+8
        };
        let mut tracker = SupplyBudgetTracker::new();
        let day1_wall = 1_798_000_000_000u64;

        let _ = tracker.evaluate(&cfg, true, 0, day1_wall);
        let _ = tracker.evaluate(&cfg, true, 60_000, day1_wall + 60_000);
        let exhausted = tracker.evaluate(&cfg, true, 120_000, day1_wall + 120_000);
        assert_eq!(exhausted.state, SupplyBudgetState::BudgetExhausted);
        assert!(exhausted.protecting);
        assert_eq!(
            exhausted.reason_code.as_ref().map(ReasonCode::as_str),
            Some("supply-daily-budget-exhausted")
        );

        // Next calendar day (+24h) resets daily usage cleanly.
        let day2_wall = day1_wall + 86_400_000;
        let next_day = tracker.evaluate(&cfg, false, 180_000, day2_wall);
        assert_eq!(next_day.state, SupplyBudgetState::WithinBudget);
        assert_eq!(next_day.daily_used_secs, 0);
        assert!(!next_day.protecting);
    }

    #[test]
    fn long_running_job_holds_cooldown_until_full_idle_rest_after_completion() {
        let cfg = SupplyBudgetConfig {
            enabled: true,
            daily_ci_minutes_budget: 180,
            max_continuous_busy_minutes: 1,
            cooldown_minutes: 1,
            reset_utc_offset_minutes: 0,
        };
        let mut tracker = SupplyBudgetTracker::new();
        let wall = 1_798_000_000_000u64;

        let _ = tracker.evaluate(&cfg, true, 0, wall);
        // Hit 1m continuous busy -> cooldown armed.
        let s1 = tracker.evaluate(&cfg, true, 60_000, wall + 60_000);
        assert_eq!(s1.state, SupplyBudgetState::ThermalCooldown);
        // Job stays busy for 2 MORE minutes (> cooldown duration): MUST stay in ThermalCooldown!
        let s2 = tracker.evaluate(&cfg, true, 120_000, wall + 120_000);
        assert_eq!(s2.state, SupplyBudgetState::ThermalCooldown);
        let s3 = tracker.evaluate(&cfg, true, 180_000, wall + 180_000);
        assert_eq!(s3.state, SupplyBudgetState::ThermalCooldown);
        assert_eq!(s3.cooldown_remaining_secs, 60);

        // Job finally finishes (idle) at t=210s: still cooling down (30s left).
        let s4 = tracker.evaluate(&cfg, false, 210_000, wall + 210_000);
        assert_eq!(s4.state, SupplyBudgetState::ThermalCooldown);
        assert_eq!(s4.cooldown_remaining_secs, 30);

        // Full 60s idle rest completes at t=240s -> WithinBudget!
        let s5 = tracker.evaluate(&cfg, false, 240_000, wall + 240_000);
        assert_eq!(s5.state, SupplyBudgetState::WithinBudget);
        assert!(!s5.protecting);

        // Re-trigger cooldown then disable continuous limit -> clears active cooldown immediately.
        let _ = tracker.evaluate(&cfg, true, 300_000, wall + 300_000);
        let s6 = tracker.evaluate(&cfg, true, 360_000, wall + 360_000);
        assert_eq!(s6.state, SupplyBudgetState::ThermalCooldown);
        let disabled_cont = SupplyBudgetConfig {
            max_continuous_busy_minutes: 0,
            ..cfg
        };
        let s7 = tracker.evaluate(&disabled_cont, false, 370_000, wall + 370_000);
        assert_eq!(s7.state, SupplyBudgetState::WithinBudget);
        assert_eq!(s7.cooldown_remaining_secs, 0);
    }
}
