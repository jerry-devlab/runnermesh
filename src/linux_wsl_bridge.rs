//! WSL2 opt-in read-only Windows host activity bridge reader and evaluator (v0.6-B G01).
//!
//! Safety invariants:
//! - Opt-in by default (`WslHostBridgeConfig::default().enabled == false`).
//! - Pure read-only file access with hard `4096`-byte size cap and symlink refusal.
//! - Clock-regression safe TTL freshness enforcement (`now - observed_at_unix_ms <= ttl_secs * 1000`).
//! - Conservative fail-closed on missing, unreadable, malformed, oversize, or stale hints
//!   (`wsl-host-hint-stale`) when `fail_closed_on_stale == true` (default).
//! - When Windows host reports Work/Gaming/HighPerformance/Zen/Battery/allow_new_work=false,
//!   immediately triggers `wsl-host-busy-protect` to withdraw `runnermesh-admit` and throttle
//!   active Workers via cgroup/nice without ever killing active Workers.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    EffectiveActivityContext, HostActivityHint, PowerContextSummary, ReasonCode,
    ResourcePolicyProfileKey, UserMode, ZenOverride, MAX_HOST_HINT_BYTES,
};

/// Maximum tolerated forward clock skew (ms) before treating a future timestamp as stale/invalid.
const MAX_FORWARD_CLOCK_SKEW_MS: u64 = 5_000;

/// Opt-in configuration for WSL2 read-only host activity hint consumption.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WslHostBridgeConfig {
    /// Explicit opt-in switch (default `false`).
    #[serde(default)]
    pub enabled: bool,
    /// Optional explicit absolute path to the Windows host's `host-activity-hint.json`
    /// (e.g. `/mnt/c/Users/<user>/AppData/Local/RunnerMesh/state/agent/host-activity-hint.json`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint_file_path: Option<PathBuf>,
    /// Conservative fail-closed when bridge is enabled and hint is missing/malformed/stale (default `true`).
    #[serde(default = "default_true")]
    pub fail_closed_on_stale: bool,
}

const fn default_true() -> bool {
    true
}

impl Default for WslHostBridgeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            hint_file_path: None,
            fail_closed_on_stale: true,
        }
    }
}

impl WslHostBridgeConfig {
    pub fn validate(&self) -> Result<(), ReasonCode> {
        if let Some(ref p) = self.hint_file_path {
            let s = p.to_string_lossy();
            if s.trim().is_empty()
                || s.bytes().any(|b| b.is_ascii_control())
                || p.components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err(static_reason("wsl-host-bridge-path-invalid"));
            }
            if !p.is_absolute() {
                return Err(static_reason("wsl-host-bridge-path-invalid"));
            }
        } else if self.enabled {
            return Err(static_reason("wsl-host-bridge-path-required"));
        }
        Ok(())
    }
}

/// Sanitized bridge status exposed in `AgentSnapshot` (never leaks raw local filesystem paths).
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct WslHostBridgeStatus {
    pub enabled: bool,
    pub fresh: bool,
    pub protecting: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_activity: Option<EffectiveActivityContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_power: Option<PowerContextSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<ReasonCode>,
}

/// Pure deterministic evaluation result of one WSL2 host-bridge tick.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WslHostBridgeEvaluation {
    pub active: bool,
    pub protecting: bool,
    pub fresh: bool,
    pub parent_node_id: Option<String>,
    pub recommended_resource_profile: Option<ResourcePolicyProfileKey>,
    pub host_activity: Option<EffectiveActivityContext>,
    pub host_power: Option<PowerContextSummary>,
    pub reason_code: Option<ReasonCode>,
}

impl WslHostBridgeEvaluation {
    pub fn inactive() -> Self {
        Self {
            active: false,
            protecting: false,
            fresh: false,
            parent_node_id: None,
            recommended_resource_profile: None,
            host_activity: None,
            host_power: None,
            reason_code: None,
        }
    }

    pub fn to_status(&self, enabled: bool) -> WslHostBridgeStatus {
        WslHostBridgeStatus {
            enabled,
            fresh: self.fresh,
            protecting: self.protecting,
            parent_node_id: self.parent_node_id.clone(),
            host_activity: self.host_activity,
            host_power: self.host_power,
            reason_code: self.reason_code.clone(),
        }
    }
}

/// Reads and validates `host-activity-hint.json` strictly read-only with a `4096`-byte ceiling
/// and symlink refusal.
pub fn read_host_activity_hint_readonly(path: &Path) -> Result<HostActivityHint, &'static str> {
    let meta = fs::symlink_metadata(path).map_err(|_| "wsl-host-hint-unreadable")?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err("wsl-host-hint-not-regular-file");
    }
    if meta.len() > MAX_HOST_HINT_BYTES as u64 {
        return Err("wsl-host-hint-too-large");
    }

    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = opts.open(path).map_err(|_| "wsl-host-hint-unreadable")?;
    let fd_meta = file.metadata().map_err(|_| "wsl-host-hint-unreadable")?;
    if !fd_meta.file_type().is_file() || fd_meta.len() > MAX_HOST_HINT_BYTES as u64 {
        return Err("wsl-host-hint-too-large");
    }

    let mut buf = Vec::with_capacity((fd_meta.len() as usize).min(MAX_HOST_HINT_BYTES));
    file.take((MAX_HOST_HINT_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|_| "wsl-host-hint-unreadable")?;
    if buf.len() > MAX_HOST_HINT_BYTES {
        return Err("wsl-host-hint-too-large");
    }

    let hint: HostActivityHint =
        serde_json::from_slice(&buf).map_err(|_| "wsl-host-hint-malformed")?;
    hint.validate()?;
    Ok(hint)
}

/// Evaluates a read-only `HostActivityHint` result against `now_unix_ms` (clock-regression safe).
pub fn evaluate_wsl_host_hint(
    cfg: &WslHostBridgeConfig,
    hint_result: Result<HostActivityHint, &str>,
    now_unix_ms: u64,
) -> WslHostBridgeEvaluation {
    if !cfg.enabled {
        return WslHostBridgeEvaluation::inactive();
    }

    let hint = match hint_result {
        Ok(h) if h.validate().is_ok() => h,
        _ => {
            return WslHostBridgeEvaluation {
                active: true,
                protecting: cfg.fail_closed_on_stale,
                fresh: false,
                parent_node_id: None,
                recommended_resource_profile: if cfg.fail_closed_on_stale {
                    Some(ResourcePolicyProfileKey::Work)
                } else {
                    None
                },
                host_activity: None,
                host_power: None,
                reason_code: Some(static_reason("wsl-host-hint-stale")),
            };
        }
    };

    // Clock-regression safe TTL freshness check:
    // Reject future timestamps beyond small tolerance, and reject elapsed age > ttl_secs * 1000.
    let ttl_ms = hint.ttl_secs.saturating_mul(1_000);
    let too_far_in_future =
        hint.observed_at_unix_ms > now_unix_ms.saturating_add(MAX_FORWARD_CLOCK_SKEW_MS);
    let age_ms = now_unix_ms.saturating_sub(hint.observed_at_unix_ms);
    if too_far_in_future || age_ms > ttl_ms {
        return WslHostBridgeEvaluation {
            active: true,
            protecting: cfg.fail_closed_on_stale,
            fresh: false,
            parent_node_id: hint.parent_node_id,
            recommended_resource_profile: if cfg.fail_closed_on_stale {
                Some(ResourcePolicyProfileKey::Work)
            } else {
                None
            },
            host_activity: Some(hint.effective_activity),
            host_power: Some(hint.power_context),
            reason_code: Some(static_reason("wsl-host-hint-stale")),
        };
    }

    // Host is busy/protected if Zen, non-Auto mode (Work/Gaming/Maintenance/ForceCi? wait:
    // only ForceCi explicitly permits CI; Work/Gaming/Maintenance/Offline deny admission),
    // allow_new_work == false, active non-Idle activity, or Battery/LowBattery power.
    let host_power_busy = matches!(
        hint.power_context,
        PowerContextSummary::Battery | PowerContextSummary::LowBattery
    );
    let host_activity_busy = matches!(
        hint.effective_activity,
        EffectiveActivityContext::Productive
            | EffectiveActivityContext::Gaming
            | EffectiveActivityContext::HighPerformance
            | EffectiveActivityContext::Unknown
    );
    let host_mode_busy = hint.zen == ZenOverride::Enabled
        || (!hint.allow_new_work)
        || (hint.user_mode != UserMode::Auto && hint.user_mode != UserMode::ForceCi);

    if host_mode_busy || host_activity_busy || host_power_busy {
        let profile = if hint.zen == ZenOverride::Enabled {
            ResourcePolicyProfileKey::Zen
        } else if matches!(
            hint.effective_activity,
            EffectiveActivityContext::Gaming | EffectiveActivityContext::HighPerformance
        ) || hint.user_mode == UserMode::Gaming
        {
            ResourcePolicyProfileKey::Gaming
        } else if host_power_busy {
            ResourcePolicyProfileKey::Battery
        } else {
            ResourcePolicyProfileKey::Work
        };
        return WslHostBridgeEvaluation {
            active: true,
            protecting: true,
            fresh: true,
            parent_node_id: hint.parent_node_id,
            recommended_resource_profile: Some(profile),
            host_activity: Some(hint.effective_activity),
            host_power: Some(hint.power_context),
            reason_code: Some(static_reason("wsl-host-busy-protect")),
        };
    }

    WslHostBridgeEvaluation {
        active: true,
        protecting: false,
        fresh: true,
        parent_node_id: hint.parent_node_id,
        recommended_resource_profile: None,
        host_activity: Some(hint.effective_activity),
        host_power: Some(hint.power_context),
        reason_code: Some(static_reason("wsl-host-idle-clear")),
    }
}

fn static_reason(code: &str) -> ReasonCode {
    ReasonCode::new(code).expect("static WSL bridge reason code must be valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        write_host_activity_hint_atomic, DEFAULT_HOST_HINT_TTL_SECS,
        HOST_ACTIVITY_HINT_SCHEMA_VERSION,
    };

    fn sample_hint(observed_at_unix_ms: u64) -> HostActivityHint {
        HostActivityHint {
            schema_version: HOST_ACTIVITY_HINT_SCHEMA_VERSION,
            parent_node_id: Some("node-06000000000000aa".to_owned()),
            effective_activity: EffectiveActivityContext::Idle,
            power_context: PowerContextSummary::Ac,
            user_mode: UserMode::Auto,
            zen: ZenOverride::Disabled,
            allow_new_work: true,
            observed_at_unix_ms,
            ttl_secs: DEFAULT_HOST_HINT_TTL_SECS,
        }
    }

    fn enabled_cfg() -> WslHostBridgeConfig {
        WslHostBridgeConfig {
            enabled: true,
            hint_file_path: Some(PathBuf::from(if cfg!(windows) {
                r"C:\RunnerMesh\host-activity-hint.json"
            } else {
                "/mnt/c/RunnerMesh/host-activity-hint.json"
            })),
            fail_closed_on_stale: true,
        }
    }

    #[test]
    fn disabled_bridge_is_inert_and_validates_paths() {
        let default_cfg = WslHostBridgeConfig::default();
        assert!(!default_cfg.enabled);
        assert!(default_cfg.validate().is_ok());
        let eval = evaluate_wsl_host_hint(&default_cfg, Err("missing"), 1_000_000);
        assert!(!eval.active);
        assert!(!eval.protecting);

        let bad_missing_path = WslHostBridgeConfig {
            enabled: true,
            hint_file_path: None,
            fail_closed_on_stale: true,
        };
        assert!(bad_missing_path.validate().is_err());

        let bad_traversal = WslHostBridgeConfig {
            enabled: true,
            hint_file_path: Some(PathBuf::from("/mnt/c/../etc/passwd")),
            fail_closed_on_stale: true,
        };
        assert!(bad_traversal.validate().is_err());
    }

    #[test]
    fn fresh_idle_vs_busy_vs_stale_and_clock_regression_behave_conservatively() {
        let cfg = enabled_cfg();
        let now = 1_700_000_100_000u64;

        // Fresh idle host clears protection and propagates parent_node_id.
        let idle = evaluate_wsl_host_hint(&cfg, Ok(sample_hint(now - 5_000)), now);
        assert!(idle.active && idle.fresh && !idle.protecting);
        assert_eq!(
            idle.parent_node_id.as_deref(),
            Some("node-06000000000000aa")
        );

        // Active Gaming host triggers wsl-host-busy-protect + Gaming throttle profile.
        let mut gaming_hint = sample_hint(now - 2_000);
        gaming_hint.effective_activity = EffectiveActivityContext::Gaming;
        gaming_hint.allow_new_work = false;
        let gaming = evaluate_wsl_host_hint(&cfg, Ok(gaming_hint), now);
        assert!(gaming.active && gaming.fresh && gaming.protecting);
        assert_eq!(
            gaming.reason_code.as_ref().map(|r| r.as_str()),
            Some("wsl-host-busy-protect")
        );
        assert_eq!(
            gaming.recommended_resource_profile,
            Some(ResourcePolicyProfileKey::Gaming)
        );

        // Stale past 30s TTL fails closed with wsl-host-hint-stale.
        let stale = evaluate_wsl_host_hint(&cfg, Ok(sample_hint(now - 31_000)), now);
        assert!(stale.active && !stale.fresh && stale.protecting);
        assert_eq!(
            stale.reason_code.as_ref().map(|r| r.as_str()),
            Some("wsl-host-hint-stale")
        );

        // Future timestamp (clock regression > 5s) fails closed.
        let future = evaluate_wsl_host_hint(&cfg, Ok(sample_hint(now + 12_000)), now);
        assert!(future.active && !future.fresh && future.protecting);
        assert_eq!(
            future.reason_code.as_ref().map(|r| r.as_str()),
            Some("wsl-host-hint-stale")
        );

        // Missing or corrupt hint fails closed.
        let missing = evaluate_wsl_host_hint(&cfg, Err("wsl-host-hint-unreadable"), now);
        assert!(missing.active && !missing.fresh && missing.protecting);
        assert_eq!(
            missing.reason_code.as_ref().map(|r| r.as_str()),
            Some("wsl-host-hint-stale")
        );
    }

    #[test]
    fn readonly_file_reader_enforces_size_cap_and_rejects_corruption() {
        let dir = std::env::temp_dir().join(format!(
            "runnermesh-wsl-bridge-read-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let ok_path = dir.join("host-activity-hint.json");
        let hint = sample_hint(1_700_000_000_000);
        write_host_activity_hint_atomic(&ok_path, &hint).unwrap();
        assert_eq!(read_host_activity_hint_readonly(&ok_path).unwrap(), hint);

        let huge_path = dir.join("huge.json");
        fs::write(&huge_path, vec![b' '; MAX_HOST_HINT_BYTES + 16]).unwrap();
        assert_eq!(
            read_host_activity_hint_readonly(&huge_path),
            Err("wsl-host-hint-too-large")
        );

        let bad_path = dir.join("corrupt.json");
        fs::write(&bad_path, b"{\"schema_version\": 1, \"extra\": true}").unwrap();
        assert_eq!(
            read_host_activity_hint_readonly(&bad_path),
            Err("wsl-host-hint-malformed")
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
