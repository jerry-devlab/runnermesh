//! Optional read-only Linux workstation power and desktop session probes (v0.6-B G03).
//!
//! Safety invariants:
//! - Strictly read-only sysfs (`/sys/class/power_supply/*`) inspection; zero elevation.
//! - Cleanly returns `ObservationValidity::Unavailable` on headless Linux servers and WSL2
//!   where battery/mains sysfs or graphical desktop sessions are absent.
//! - Never fabricates `Ac` or `Idle` from missing files.

use std::{fs, path::Path};

use crate::{
    ObservationValidity, PowerEvidence, PowerSourceState, ReasonCode, SessionEvidence,
    WorkstationSessionState,
};

/// Reads AC/battery power evidence from a Linux `/sys/class/power_supply`-shaped directory.
///
/// Returns `ObservationValidity::Unavailable` when no Mains or Battery entries exist
/// (e.g., headless cloud servers or containers).
pub fn read_linux_power_supply_dir(power_supply_root: &Path, now_ms: u64) -> PowerEvidence {
    let Ok(entries) = fs::read_dir(power_supply_root) else {
        return PowerEvidence {
            validity: ObservationValidity::Unavailable,
            source: PowerSourceState::Unavailable,
            battery_percent: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("linux-power-sysfs-unavailable")),
        };
    };

    let mut mains_online: Option<bool> = None;
    let mut battery_seen = false;
    let mut battery_discharging = false;
    let mut min_battery_pct: Option<u8> = None;

    for entry in entries.flatten() {
        let dir = entry.path();
        let kind = fs::read_to_string(dir.join("type"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match kind.as_str() {
            "mains" | "usb" => {
                if let Ok(online) = fs::read_to_string(dir.join("online")) {
                    match online.trim() {
                        "1" => mains_online = Some(true),
                        "0" if mains_online.is_none() => mains_online = Some(false),
                        _ => {}
                    }
                }
            }
            "battery" => {
                battery_seen = true;
                if let Ok(cap) = fs::read_to_string(dir.join("capacity")) {
                    if let Ok(v) = cap.trim().parse::<u64>() {
                        if v <= 100 {
                            let pct = v as u8;
                            min_battery_pct = Some(min_battery_pct.map_or(pct, |cur| cur.min(pct)));
                        }
                    }
                }
                if let Ok(status) = fs::read_to_string(dir.join("status")) {
                    if status.trim().eq_ignore_ascii_case("discharging") {
                        battery_discharging = true;
                    }
                }
            }
            _ => {}
        }
    }

    if !battery_seen && mains_online.is_none() {
        return PowerEvidence {
            validity: ObservationValidity::Unavailable,
            source: PowerSourceState::Unavailable,
            battery_percent: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("linux-power-sysfs-unavailable")),
        };
    }

    let source = if battery_discharging || mains_online == Some(false) {
        PowerSourceState::Battery
    } else if mains_online == Some(true) || battery_seen {
        PowerSourceState::Ac
    } else {
        PowerSourceState::Unknown
    };

    PowerEvidence {
        validity: ObservationValidity::Valid,
        source,
        battery_percent: min_battery_pct,
        observed_at_ms: now_ms,
        reason_code: None,
    }
}

/// Parses `loginctl show-session` key=value output into normalized `SessionEvidence`.
pub fn parse_loginctl_session_output(output: &str, now_ms: u64) -> SessionEvidence {
    let mut locked_hint: Option<bool> = None;
    let mut active_state: Option<String> = None;
    for line in output.lines() {
        if let Some(v) = line.strip_prefix("LockedHint=") {
            locked_hint = match v.trim() {
                "yes" => Some(true),
                "no" => Some(false),
                _ => None,
            };
        } else if let Some(v) = line.strip_prefix("State=") {
            active_state = Some(v.trim().to_ascii_lowercase());
        }
    }
    match (locked_hint, active_state.as_deref()) {
        (Some(true), _) => SessionEvidence {
            validity: ObservationValidity::Valid,
            state: WorkstationSessionState::Locked,
            resumed_at_ms: None,
            observed_at_ms: now_ms,
            reason_code: None,
        },
        (Some(false), Some("active")) => SessionEvidence {
            validity: ObservationValidity::Valid,
            state: WorkstationSessionState::Unlocked,
            resumed_at_ms: None,
            observed_at_ms: now_ms,
            reason_code: None,
        },
        (_, Some("closing") | Some("online")) => SessionEvidence {
            validity: ObservationValidity::Valid,
            state: WorkstationSessionState::Inactive,
            resumed_at_ms: None,
            observed_at_ms: now_ms,
            reason_code: None,
        },
        _ => SessionEvidence {
            validity: ObservationValidity::Unavailable,
            state: WorkstationSessionState::Unavailable,
            resumed_at_ms: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("linux-session-probe-unavailable")),
        },
    }
}

/// Parses macOS `pmset -g batt` output into normalized `PowerEvidence`.
/// Returns `Unavailable` on headless Mac desktops without battery/mains lines.
pub fn parse_macos_pmset_batt(output: &str, now_ms: u64) -> PowerEvidence {
    let mut source = None;
    let mut battery_percent = None;

    for line in output.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("now drawing from 'ac power'") {
            source = Some(PowerSourceState::Ac);
        } else if lower.contains("now drawing from 'battery power'") {
            source = Some(PowerSourceState::Battery);
        }
        if battery_percent.is_none() {
            for token in line.split(|c: char| !c.is_ascii_digit() && c != '%') {
                if let Some(num) = token.strip_suffix('%') {
                    if let Ok(v) = num.parse::<u64>() {
                        if v <= 100 {
                            battery_percent = Some(v as u8);
                            break;
                        }
                    }
                }
            }
        }
    }

    match source {
        Some(src) => PowerEvidence {
            validity: ObservationValidity::Valid,
            source: src,
            battery_percent,
            observed_at_ms: now_ms,
            reason_code: None,
        },
        None => PowerEvidence {
            validity: ObservationValidity::Unavailable,
            source: PowerSourceState::Unavailable,
            battery_percent: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("macos-power-probe-unavailable")),
        },
    }
}

/// Parses macOS `ioreg -c IOHIDSystem` output for `HIDIdleTime` (nanoseconds).
pub fn parse_macos_hid_idle_ns(output: &str) -> Option<u64> {
    for line in output.lines() {
        if let Some(idx) = line.find("HIDIdleTime") {
            let after = &line[idx + "HIDIdleTime".len()..];
            if let Some((_, rhs)) = after.split_once('=') {
                let token = rhs.split_whitespace().next()?;
                if let Ok(ns) = token.parse::<u64>() {
                    return Some(ns);
                }
            }
        }
    }
    None
}

/// Probes optional Linux/macOS workstation power state; cleanly returns `Unavailable`
/// on headless servers when no battery/mains source exists.
pub fn probe_linux_workstation_power(now_ms: u64) -> PowerEvidence {
    #[cfg(target_os = "linux")]
    {
        read_linux_power_supply_dir(Path::new("/sys/class/power_supply"), now_ms)
    }
    #[cfg(target_os = "macos")]
    {
        let Ok(mut child) = std::process::Command::new("/usr/bin/pmset")
            .args(["-g", "batt"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            return PowerEvidence {
                validity: ObservationValidity::Unavailable,
                source: PowerSourceState::Unavailable,
                battery_percent: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("macos-power-probe-unavailable")),
            };
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let Some(status) = status.filter(|st| st.success()) else {
            return PowerEvidence {
                validity: ObservationValidity::Unavailable,
                source: PowerSourceState::Unavailable,
                battery_percent: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("macos-power-probe-unavailable")),
            };
        };
        let mut stdout = String::new();
        if let Some(out) = child.stdout.take() {
            use std::io::Read;
            let _ = out.take(4096).read_to_string(&mut stdout);
        }
        parse_macos_pmset_batt(&stdout, now_ms)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        PowerEvidence {
            validity: ObservationValidity::Unavailable,
            source: PowerSourceState::Unavailable,
            battery_percent: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("linux-power-sysfs-unavailable")),
        }
    }
}

/// Probes optional Linux desktop session state when a graphical session (`DISPLAY` or
/// `WAYLAND_DISPLAY` + `XDG_SESSION_ID`) is present; cleanly `Unavailable` on headless servers.
pub fn probe_linux_workstation_session(now_ms: u64) -> SessionEvidence {
    #[cfg(target_os = "linux")]
    {
        let has_display =
            std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
        let Ok(session_id) = std::env::var("XDG_SESSION_ID") else {
            return SessionEvidence {
                validity: ObservationValidity::Unavailable,
                state: WorkstationSessionState::Unavailable,
                resumed_at_ms: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("linux-session-probe-unavailable")),
            };
        };
        if !has_display
            || session_id.is_empty()
            || session_id.len() > 64
            || !session_id.as_bytes()[0].is_ascii_alphanumeric()
            || !session_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return SessionEvidence {
                validity: ObservationValidity::Unavailable,
                state: WorkstationSessionState::Unavailable,
                resumed_at_ms: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("linux-session-probe-unavailable")),
            };
        }
        let loginctl_bin = ["/usr/bin/loginctl", "/bin/loginctl"]
            .into_iter()
            .find(|p| Path::new(p).is_file());
        let Some(loginctl_bin) = loginctl_bin else {
            return SessionEvidence {
                validity: ObservationValidity::Unavailable,
                state: WorkstationSessionState::Unavailable,
                resumed_at_ms: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("linux-session-probe-unavailable")),
            };
        };
        let Ok(mut child) = std::process::Command::new(loginctl_bin)
            .args([
                "show-session",
                "-p",
                "LockedHint",
                "-p",
                "State",
                "--",
                &session_id,
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            return SessionEvidence {
                validity: ObservationValidity::Unavailable,
                state: WorkstationSessionState::Unavailable,
                resumed_at_ms: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("linux-session-probe-unavailable")),
            };
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let Some(status) = status else {
            return SessionEvidence {
                validity: ObservationValidity::Unavailable,
                state: WorkstationSessionState::Unavailable,
                resumed_at_ms: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("linux-session-probe-unavailable")),
            };
        };
        if !status.success() {
            return SessionEvidence {
                validity: ObservationValidity::Unavailable,
                state: WorkstationSessionState::Unavailable,
                resumed_at_ms: None,
                observed_at_ms: now_ms,
                reason_code: Some(static_reason("linux-session-probe-unavailable")),
            };
        }
        let mut stdout = String::new();
        if let Some(out) = child.stdout.take() {
            use std::io::Read;
            let _ = out.take(4096).read_to_string(&mut stdout);
        }
        parse_loginctl_session_output(&stdout, now_ms)
    }
    #[cfg(not(target_os = "linux"))]
    {
        SessionEvidence {
            validity: ObservationValidity::Unavailable,
            state: WorkstationSessionState::Unavailable,
            resumed_at_ms: None,
            observed_at_ms: now_ms,
            reason_code: Some(static_reason("linux-session-probe-unavailable")),
        }
    }
}

fn static_reason(code: &str) -> ReasonCode {
    ReasonCode::new(code).expect("static Linux workstation probe reason code must be valid")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysfs_power_reader_distinguishes_ac_battery_and_headless_unavailable() {
        let dir = std::env::temp_dir().join(format!(
            "runnermesh-linux-power-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        // Empty directory (headless server) -> Unavailable, NEVER Ac!
        let headless = read_linux_power_supply_dir(&dir, 1_000);
        assert_eq!(headless.validity, ObservationValidity::Unavailable);
        assert_eq!(headless.source, PowerSourceState::Unavailable);

        // Laptop discharging on battery (42%).
        fs::create_dir_all(dir.join("AC")).unwrap();
        fs::write(dir.join("AC/type"), "Mains\n").unwrap();
        fs::write(dir.join("AC/online"), "0\n").unwrap();
        fs::create_dir_all(dir.join("BAT0")).unwrap();
        fs::write(dir.join("BAT0/type"), "Battery\n").unwrap();
        fs::write(dir.join("BAT0/capacity"), "42\n").unwrap();
        fs::write(dir.join("BAT0/status"), "Discharging\n").unwrap();

        let on_batt = read_linux_power_supply_dir(&dir, 2_000);
        assert_eq!(on_batt.validity, ObservationValidity::Valid);
        assert_eq!(on_batt.source, PowerSourceState::Battery);
        assert_eq!(on_batt.battery_percent, Some(42));

        // Plugged back in to AC.
        fs::write(dir.join("AC/online"), "1\n").unwrap();
        fs::write(dir.join("BAT0/status"), "Charging\n").unwrap();
        let on_ac = read_linux_power_supply_dir(&dir, 3_000);
        assert_eq!(on_ac.validity, ObservationValidity::Valid);
        assert_eq!(on_ac.source, PowerSourceState::Ac);
        assert_eq!(on_ac.battery_percent, Some(42));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loginctl_session_parser_maps_locked_unlocked_and_unavailable() {
        let locked = parse_loginctl_session_output("LockedHint=yes\nState=active\n", 10);
        assert_eq!(locked.validity, ObservationValidity::Valid);
        assert_eq!(locked.state, WorkstationSessionState::Locked);

        let unlocked = parse_loginctl_session_output("LockedHint=no\nState=active\n", 20);
        assert_eq!(unlocked.validity, ObservationValidity::Valid);
        assert_eq!(unlocked.state, WorkstationSessionState::Unlocked);

        let empty = parse_loginctl_session_output("", 30);
        assert_eq!(empty.validity, ObservationValidity::Unavailable);
        assert_eq!(empty.state, WorkstationSessionState::Unavailable);
    }
}
