//! Host environment profile detection and `linux-server` co-location pressure guard (ADR 0010 / v0.6-A).
//!
//! Architecture & safety invariants:
//! - Deterministic environment classification (`windows-workstation`, `linux-server`, `linux-wsl2`,
//!   `linux-workstation`) with explicit config lock override (`NodeProfile`).
//! - In `linux-server` mode, human desktop/Steam/battery probes are disabled and the co-location
//!   pressure guard protects co-hosted server services (reverse proxies, databases, containers, Hubs)
//!   by withdrawing `runnermesh-admit` when sustained host CPU or low available memory crosses
//!   configured thresholds — NEVER killing active `Runner.Worker` processes.
//! - Pure deterministic guard state machine driven by an explicit monotonic clock `now_ms`.

use serde::{Deserialize, Serialize};

use crate::ReasonCode;

pub const ENV_WINDOWS_WORKSTATION: &str = "windows-workstation";
pub const ENV_LINUX_SERVER: &str = "linux-server";
pub const ENV_LINUX_WSL2: &str = "linux-wsl2";
pub const ENV_LINUX_WORKSTATION: &str = "linux-workstation";
pub const ENV_MACOS_WORKSTATION: &str = "macos-workstation";

pub const MIN_SERVER_GUARD_CPU_PERCENT: u8 = 20;
pub const MAX_SERVER_GUARD_CPU_PERCENT: u8 = 95;
pub const DEFAULT_SERVER_GUARD_CPU_PERCENT: u8 = 70;

pub const MIN_SERVER_GUARD_AVAIL_MIB: u64 = 128;
pub const MAX_SERVER_GUARD_AVAIL_MIB: u64 = 65_536;
pub const DEFAULT_SERVER_GUARD_AVAIL_MIB: u64 = 1_024;

pub const MAX_SERVER_GUARD_DEBOUNCE_SECS: u64 = 120;
pub const DEFAULT_SERVER_GUARD_DEBOUNCE_SECS: u64 = 10;

pub const MIN_SERVER_GUARD_RECOVER_SECS: u64 = 10;
pub const MAX_SERVER_GUARD_RECOVER_SECS: u64 = 600;
pub const DEFAULT_SERVER_GUARD_RECOVER_SECS: u64 = 60;

/// Explicit or auto-detected host runtime profile persisted in `agent.json`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NodeProfile {
    #[default]
    Auto,
    LinuxServer,
    LinuxWsl2,
    LinuxWorkstation,
    WindowsWorkstation,
    MacosWorkstation,
}

impl NodeProfile {
    pub fn parse_cli(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "linux-server" => Some(Self::LinuxServer),
            "linux-wsl2" => Some(Self::LinuxWsl2),
            "linux-workstation" => Some(Self::LinuxWorkstation),
            "windows-workstation" => Some(Self::WindowsWorkstation),
            "macos-workstation" => Some(Self::MacosWorkstation),
            _ => None,
        }
    }

    pub const fn as_env_str(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::LinuxServer => Some(ENV_LINUX_SERVER),
            Self::LinuxWsl2 => Some(ENV_LINUX_WSL2),
            Self::LinuxWorkstation => Some(ENV_LINUX_WORKSTATION),
            Self::WindowsWorkstation => Some(ENV_WINDOWS_WORKSTATION),
            Self::MacosWorkstation => Some(ENV_MACOS_WORKSTATION),
        }
    }
}

/// Co-location host pressure guard configuration for always-on `linux-server` nodes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServerGuardConfig {
    /// Explicit override (`None` = auto-enabled on `linux-server`, disabled on other profiles).
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Host / non-runner CPU percentage threshold above which admission is withdrawn (`20..=95`).
    #[serde(default = "default_server_guard_cpu")]
    pub max_non_runner_cpu_percent: u8,
    /// Minimum available host memory in MiB below which admission is withdrawn (`128..=65536`).
    #[serde(default = "default_server_guard_avail_mib")]
    pub min_available_memory_mib: u64,
    /// Sustained seconds above threshold before withdrawing admission (`0..=120`).
    #[serde(default = "default_server_guard_debounce_secs")]
    pub protect_debounce_secs: u64,
    /// Sustained clear seconds before restoring admission (`10..=600`).
    #[serde(default = "default_server_guard_recover_secs")]
    pub recover_cooldown_secs: u64,
}

const fn default_server_guard_cpu() -> u8 {
    DEFAULT_SERVER_GUARD_CPU_PERCENT
}
const fn default_server_guard_avail_mib() -> u64 {
    DEFAULT_SERVER_GUARD_AVAIL_MIB
}
const fn default_server_guard_debounce_secs() -> u64 {
    DEFAULT_SERVER_GUARD_DEBOUNCE_SECS
}
const fn default_server_guard_recover_secs() -> u64 {
    DEFAULT_SERVER_GUARD_RECOVER_SECS
}

impl Default for ServerGuardConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            max_non_runner_cpu_percent: DEFAULT_SERVER_GUARD_CPU_PERCENT,
            min_available_memory_mib: DEFAULT_SERVER_GUARD_AVAIL_MIB,
            protect_debounce_secs: DEFAULT_SERVER_GUARD_DEBOUNCE_SECS,
            recover_cooldown_secs: DEFAULT_SERVER_GUARD_RECOVER_SECS,
        }
    }
}

impl ServerGuardConfig {
    pub fn is_active_for_environment(&self, environment: &str) -> bool {
        self.enabled
            .unwrap_or_else(|| environment == ENV_LINUX_SERVER)
    }

    pub fn validate(&self) -> Result<(), ReasonCode> {
        if !(MIN_SERVER_GUARD_CPU_PERCENT..=MAX_SERVER_GUARD_CPU_PERCENT)
            .contains(&self.max_non_runner_cpu_percent)
        {
            return Err(static_reason("server-guard-cpu-out-of-range"));
        }
        if !(MIN_SERVER_GUARD_AVAIL_MIB..=MAX_SERVER_GUARD_AVAIL_MIB)
            .contains(&self.min_available_memory_mib)
        {
            return Err(static_reason("server-guard-memory-out-of-range"));
        }
        if self.protect_debounce_secs > MAX_SERVER_GUARD_DEBOUNCE_SECS {
            return Err(static_reason("server-guard-debounce-out-of-range"));
        }
        if !(MIN_SERVER_GUARD_RECOVER_SECS..=MAX_SERVER_GUARD_RECOVER_SECS)
            .contains(&self.recover_cooldown_secs)
        {
            return Err(static_reason("server-guard-recover-out-of-range"));
        }
        Ok(())
    }
}

/// Reconstructable host environment detection result.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DetectedHostEnvironment {
    pub environment: &'static str,
    pub is_wsl2: bool,
    pub has_systemd: bool,
}

/// Pure deterministic Linux environment classifier from OS release text and runtime indicators.
pub fn classify_linux_environment(
    profile: NodeProfile,
    osrelease: Option<&str>,
    has_wsl_env: bool,
    has_systemd: bool,
    has_desktop_display: bool,
) -> DetectedHostEnvironment {
    let osrelease_wsl = osrelease
        .map(|s| {
            let lower = s.to_ascii_lowercase();
            lower.contains("wsl2") || lower.contains("microsoft-standard-wsl")
        })
        .unwrap_or(false);
    let is_wsl2 = osrelease_wsl || has_wsl_env;
    let environment = match profile.as_env_str() {
        Some(explicit) => explicit,
        None => {
            if is_wsl2 {
                ENV_LINUX_WSL2
            } else if has_desktop_display {
                ENV_LINUX_WORKSTATION
            } else {
                ENV_LINUX_SERVER
            }
        }
    };
    DetectedHostEnvironment {
        environment,
        is_wsl2,
        has_systemd,
    }
}

/// Detects the current host environment according to `NodeProfile` (`Auto` or explicit override).
pub fn detect_host_environment(profile: NodeProfile) -> DetectedHostEnvironment {
    #[cfg(windows)]
    {
        DetectedHostEnvironment {
            environment: profile.as_env_str().unwrap_or(ENV_WINDOWS_WORKSTATION),
            is_wsl2: false,
            has_systemd: false,
        }
    }
    #[cfg(target_os = "macos")]
    {
        DetectedHostEnvironment {
            environment: profile.as_env_str().unwrap_or(ENV_MACOS_WORKSTATION),
            is_wsl2: false,
            has_systemd: false,
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let osrelease = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok();
        let has_wsl_env = std::env::var_os("WSL_DISTRO_NAME").is_some()
            || std::env::var_os("WSL_INTEROP").is_some();
        let has_systemd = std::path::Path::new("/run/systemd/system").is_dir();
        let has_desktop_display =
            std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
        classify_linux_environment(
            profile,
            osrelease.as_deref(),
            has_wsl_env,
            has_systemd,
            has_desktop_display,
        )
    }
}

/// Output of evaluating one co-location host pressure tick.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ServerGuardDecision {
    pub active: bool,
    pub protecting: bool,
    pub reason_code: Option<ReasonCode>,
}

/// Pure deterministic co-location host pressure guard for `linux-server` nodes.
#[derive(Clone, Debug, Default)]
pub struct ServerCoLocationGuard {
    protecting: bool,
    pressure_started_ms: Option<u64>,
    clear_started_ms: Option<u64>,
    last_reason: Option<ReasonCode>,
}

impl ServerCoLocationGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_protecting(&self) -> bool {
        self.protecting
    }

    pub fn evaluate(
        &mut self,
        config: &ServerGuardConfig,
        environment: &str,
        non_runner_cpu_percent: Option<u8>,
        memory_available_mib: Option<u64>,
        now_ms: u64,
    ) -> ServerGuardDecision {
        if !config.is_active_for_environment(environment) {
            self.protecting = false;
            self.pressure_started_ms = None;
            self.clear_started_ms = None;
            self.last_reason = None;
            return ServerGuardDecision {
                active: false,
                protecting: false,
                reason_code: None,
            };
        }

        let cpu_high =
            non_runner_cpu_percent.is_some_and(|pct| pct >= config.max_non_runner_cpu_percent);
        let mem_low =
            memory_available_mib.is_some_and(|mib| mib <= config.min_available_memory_mib);

        let trigger_reason = if cpu_high && mem_low {
            Some(static_reason("server-colocation-cpu-memory-pressure"))
        } else if cpu_high {
            Some(static_reason("server-colocation-cpu-pressure"))
        } else if mem_low {
            Some(static_reason("server-colocation-memory-pressure"))
        } else {
            None
        };

        if let Some(reason) = trigger_reason {
            self.clear_started_ms = None;
            let started = *self.pressure_started_ms.get_or_insert(now_ms);
            let elapsed_ms = now_ms.saturating_sub(started);
            if elapsed_ms >= config.protect_debounce_secs.saturating_mul(1_000) {
                self.protecting = true;
                self.last_reason = Some(reason);
            }
        } else {
            self.pressure_started_ms = None;
            if self.protecting {
                let clear_since = *self.clear_started_ms.get_or_insert(now_ms);
                let elapsed_ms = now_ms.saturating_sub(clear_since);
                if elapsed_ms >= config.recover_cooldown_secs.saturating_mul(1_000) {
                    self.protecting = false;
                    self.clear_started_ms = None;
                    self.last_reason = None;
                }
            }
        }

        ServerGuardDecision {
            active: true,
            protecting: self.protecting,
            reason_code: if self.protecting {
                self.last_reason
                    .clone()
                    .or_else(|| Some(static_reason("server-colocation-host-pressure")))
            } else {
                None
            },
        }
    }
}

fn static_reason(code: &'static str) -> ReasonCode {
    ReasonCode::new(code).expect("static server guard reason code must be valid")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_environment_detection_distinguishes_wsl2_server_and_workstation() {
        let wsl = classify_linux_environment(
            NodeProfile::Auto,
            Some("5.15.167.4-microsoft-standard-WSL2"),
            false,
            true,
            false,
        );
        assert_eq!(wsl.environment, ENV_LINUX_WSL2);
        assert!(wsl.is_wsl2);
        assert!(wsl.has_systemd);

        let srv = classify_linux_environment(
            NodeProfile::Auto,
            Some("6.8.0-45-generic"),
            false,
            true,
            false,
        );
        assert_eq!(srv.environment, ENV_LINUX_SERVER);
        assert!(!srv.is_wsl2);

        let ws = classify_linux_environment(
            NodeProfile::Auto,
            Some("6.8.0-45-generic"),
            false,
            true,
            true,
        );
        assert_eq!(ws.environment, ENV_LINUX_WORKSTATION);

        let forced = classify_linux_environment(
            NodeProfile::LinuxServer,
            Some("5.15.167.4-microsoft-standard-WSL2"),
            true,
            false,
            true,
        );
        assert_eq!(forced.environment, ENV_LINUX_SERVER);
    }

    #[test]
    fn server_colocation_guard_enforces_debounce_and_recovery_cooldown() {
        let cfg = ServerGuardConfig {
            enabled: None,
            max_non_runner_cpu_percent: 70,
            min_available_memory_mib: 1024,
            protect_debounce_secs: 10,
            recover_cooldown_secs: 60,
        };
        assert!(cfg.validate().is_ok());

        let mut guard = ServerCoLocationGuard::new();
        // Inactive on Windows workstation by default.
        let win = guard.evaluate(&cfg, ENV_WINDOWS_WORKSTATION, Some(95), Some(256), 1_000);
        assert!(!win.active);
        assert!(!win.protecting);

        // On linux-server: spike starts at t=10s -> debounce not met yet.
        let d1 = guard.evaluate(&cfg, ENV_LINUX_SERVER, Some(80), Some(4096), 10_000);
        assert!(d1.active);
        assert!(!d1.protecting);

        // Sustained at t=20s -> triggers protection.
        let d2 = guard.evaluate(&cfg, ENV_LINUX_SERVER, Some(82), Some(4096), 20_000);
        assert!(d2.protecting);
        assert_eq!(
            d2.reason_code.as_ref().map(ReasonCode::as_str),
            Some("server-colocation-cpu-pressure")
        );

        // Pressure clears at t=25s -> still protecting during 60s cooldown.
        let d3 = guard.evaluate(&cfg, ENV_LINUX_SERVER, Some(20), Some(4096), 25_000);
        assert!(d3.protecting);

        let d4 = guard.evaluate(&cfg, ENV_LINUX_SERVER, Some(20), Some(4096), 84_000);
        assert!(d4.protecting);

        // At t=85s (60s clear) -> recovers cleanly.
        let d5 = guard.evaluate(&cfg, ENV_LINUX_SERVER, Some(20), Some(4096), 85_000);
        assert!(!d5.protecting);
        assert!(d5.reason_code.is_none());

        // Low memory triggers memory pressure.
        let _ = guard.evaluate(&cfg, ENV_LINUX_SERVER, Some(10), Some(512), 100_000);
        let d6 = guard.evaluate(&cfg, ENV_LINUX_SERVER, Some(10), Some(512), 110_000);
        assert!(d6.protecting);
        assert_eq!(
            d6.reason_code.as_ref().map(ReasonCode::as_str),
            Some("server-colocation-memory-pressure")
        );
    }
}
