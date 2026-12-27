//! Persistent 7-day local CI contribution & protection ledger (v1.4).
//!
//! Solves restart amnesia for `SupplyBudgetTracker` while remaining strictly privacy-safe:
//! - Stores ONLY integer calendar `day_key` (`floor((unix_secs + utc_offset_secs) / 86400)`)
//!   and numeric counters (`ci_busy_secs`, `protected_events`, `cooldown_triggers`,
//!   `budget_exhausted_events`).
//! - Contains ZERO usernames, hostnames, filesystem paths, repository scopes, or secrets.
//! - Fail-closed atomic persistence: refuses symlinks and Windows NTFS junctions/reparse
//!   points (`is_reparse_or_symlink_meta`), enforces 64 KiB read bound, writes via sibling
//!   temp file (`create_new` + `sync_all` + `0600` on Unix + atomic `rename`), and cleans
//!   up temp files on error.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::installation::is_reparse_or_symlink_meta;

pub const BUDGET_LEDGER_SCHEMA_VERSION: u32 = 1;
pub const MAX_LEDGER_DAYS: usize = 7;
const MAX_LEDGER_FILE_BYTES: usize = 64 * 1024;
const MAX_SECS_PER_DAY: u64 = 86_400;

/// Privacy-safe per-day CI contribution & protection counters.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DailyContributionRecord {
    /// Local calendar day index (`(unix_secs + utc_offset_secs).div_euclid(86_400)`).
    pub day_key: i64,
    /// Cumulative busy CI seconds contributed during this local calendar day (capped at 86,400).
    #[serde(default)]
    pub ci_busy_secs: u64,
    /// Count of transitions into local protection (`allow_new_work`: true -> false).
    #[serde(default)]
    pub protected_events: u32,
    /// Count of thermal cooldown triggers on this day.
    #[serde(default)]
    pub cooldown_triggers: u32,
    /// Count of daily supply-budget exhaustion triggers on this day.
    #[serde(default)]
    pub budget_exhausted_events: u32,
}

/// Bounded 7-day local contribution ledger persisted alongside Agent state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalContributionLedger {
    pub schema_version: u32,
    #[serde(default)]
    pub updated_at_unix_ms: u64,
    #[serde(default)]
    pub days: Vec<DailyContributionRecord>,
}

impl Default for LocalContributionLedger {
    fn default() -> Self {
        Self {
            schema_version: BUDGET_LEDGER_SCHEMA_VERSION,
            updated_at_unix_ms: 0,
            days: Vec::new(),
        }
    }
}

impl LocalContributionLedger {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != BUDGET_LEDGER_SCHEMA_VERSION {
            return Err("budget-ledger-unsupported-schema");
        }
        if self.days.len() > MAX_LEDGER_DAYS * 2 {
            return Err("budget-ledger-too-many-days");
        }
        Ok(())
    }

    /// Returns persisted busy seconds for `day_key` (or `0` if absent).
    pub fn daily_used_secs_for(&self, day_key: i64) -> u64 {
        self.days
            .iter()
            .find(|d| d.day_key == day_key)
            .map(|d| d.ci_busy_secs.min(MAX_SECS_PER_DAY))
            .unwrap_or(0)
    }

    /// Total CI seconds contributed across all retained days (up to 7 days).
    pub fn total_ci_secs(&self) -> u64 {
        self.days
            .iter()
            .fold(0u64, |acc, d| acc.saturating_add(d.ci_busy_secs))
    }

    /// Updates today's cumulative busy CI seconds and prunes older entries beyond 7 days.
    /// Returns `true` iff ledger state materially changed.
    pub fn record_day_usage(&mut self, day_key: i64, ci_busy_secs: u64, wall_unix_ms: u64) -> bool {
        let clamped = ci_busy_secs.min(MAX_SECS_PER_DAY);
        let changed = match self.days.iter_mut().find(|d| d.day_key == day_key) {
            Some(rec) => {
                if rec.ci_busy_secs != clamped {
                    rec.ci_busy_secs = clamped;
                    true
                } else {
                    false
                }
            }
            None => {
                self.days.push(DailyContributionRecord {
                    day_key,
                    ci_busy_secs: clamped,
                    ..DailyContributionRecord::default()
                });
                true
            }
        };
        if changed {
            self.updated_at_unix_ms = wall_unix_ms;
            self.normalize_and_prune();
        }
        changed
    }

    /// Resets today's `ci_busy_secs` counter (invoked on explicit `ResetSupplyBudgetCounters`).
    pub fn reset_day_usage(&mut self, day_key: i64, wall_unix_ms: u64) {
        if let Some(rec) = self.days.iter_mut().find(|d| d.day_key == day_key) {
            rec.ci_busy_secs = 0;
        }
        self.updated_at_unix_ms = wall_unix_ms;
        self.normalize_and_prune();
    }

    /// Increments protection / cooldown / exhaustion counters for `day_key`.
    pub fn record_event(
        &mut self,
        day_key: i64,
        protected_delta: u32,
        cooldown_delta: u32,
        exhausted_delta: u32,
        wall_unix_ms: u64,
    ) {
        if protected_delta == 0 && cooldown_delta == 0 && exhausted_delta == 0 {
            return;
        }
        let rec = match self.days.iter_mut().find(|d| d.day_key == day_key) {
            Some(existing) => existing,
            None => {
                self.days.push(DailyContributionRecord {
                    day_key,
                    ..DailyContributionRecord::default()
                });
                self.days.last_mut().expect("just pushed")
            }
        };
        rec.protected_events = rec.protected_events.saturating_add(protected_delta);
        rec.cooldown_triggers = rec.cooldown_triggers.saturating_add(cooldown_delta);
        rec.budget_exhausted_events = rec.budget_exhausted_events.saturating_add(exhausted_delta);
        self.updated_at_unix_ms = wall_unix_ms;
        self.normalize_and_prune();
    }

    fn normalize_and_prune(&mut self) {
        self.days.sort_by_key(|d| d.day_key);
        // Deduplicate by day_key keeping the entry with max values.
        let mut deduped: Vec<DailyContributionRecord> = Vec::with_capacity(self.days.len());
        for rec in self.days.drain(..) {
            if let Some(last) = deduped.last_mut() {
                if last.day_key == rec.day_key {
                    last.ci_busy_secs = last
                        .ci_busy_secs
                        .max(rec.ci_busy_secs)
                        .min(MAX_SECS_PER_DAY);
                    last.protected_events = last.protected_events.max(rec.protected_events);
                    last.cooldown_triggers = last.cooldown_triggers.max(rec.cooldown_triggers);
                    last.budget_exhausted_events = last
                        .budget_exhausted_events
                        .max(rec.budget_exhausted_events);
                    continue;
                }
            }
            let mut clamped = rec;
            clamped.ci_busy_secs = clamped.ci_busy_secs.min(MAX_SECS_PER_DAY);
            deduped.push(clamped);
        }
        if deduped.len() > MAX_LEDGER_DAYS {
            let drain_count = deduped.len() - MAX_LEDGER_DAYS;
            deduped.drain(0..drain_count);
        }
        self.days = deduped;
    }
}

fn ensure_no_reparse_ancestors(path: &Path) -> Result<(), String> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("budget ledger path must not contain `..` traversal".to_owned());
    }
    let mut cur = PathBuf::new();
    for comp in path.components() {
        cur.push(comp);
        if matches!(
            comp,
            Component::Prefix(_) | Component::RootDir | Component::CurDir
        ) {
            continue;
        }
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_reparse_or_symlink_meta(&cur, &meta) {
                    return Err("refusing symlink or junction in budget ledger path".to_owned());
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => break,
            Err(err) => return Err(format!("failed to inspect budget ledger path: {err}")),
        }
    }
    Ok(())
}

/// Loads a bounded, non-symlink/non-junction `LocalContributionLedger` from disk.
/// Returns `Ok(None)` when the file does not yet exist; returns `Err` on symlink,
/// oversize, or corrupt JSON (fail-closed).
pub fn load_budget_ledger(path: &Path) -> Result<Option<LocalContributionLedger>, String> {
    ensure_no_reparse_ancestors(path)?;
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("failed to stat budget ledger: {err}")),
    };
    if is_reparse_or_symlink_meta(path, &meta) || !meta.file_type().is_file() {
        return Err("refusing symlink, junction, or non-regular budget ledger file".to_owned());
    }
    if meta.len() > MAX_LEDGER_FILE_BYTES as u64 {
        return Err("budget ledger exceeds 64 KiB safety bound".to_owned());
    }
    let f = File::open(path).map_err(|e| format!("failed to open budget ledger: {e}"))?;
    let mut buf = Vec::new();
    f.take((MAX_LEDGER_FILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read budget ledger: {e}"))?;
    if buf.len() > MAX_LEDGER_FILE_BYTES {
        return Err("budget ledger grew past 64 KiB safety bound".to_owned());
    }
    let mut parsed: LocalContributionLedger =
        serde_json::from_slice(&buf).map_err(|e| format!("corrupt budget ledger JSON: {e}"))?;
    parsed.validate().map_err(str::to_owned)?;
    parsed.normalize_and_prune();
    Ok(Some(parsed))
}

/// Atomically persists `LocalContributionLedger` via sibling temp file + rename.
/// Refuses symlinks and Windows NTFS junctions; cleans up temp file on error.
pub fn save_budget_ledger(path: &Path, ledger: &LocalContributionLedger) -> Result<(), String> {
    ledger.validate().map_err(str::to_owned)?;
    ensure_no_reparse_ancestors(path)?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    if parent != Path::new(".") {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create budget ledger parent dir: {e}"))?;
    }
    let parent_meta = fs::symlink_metadata(parent)
        .map_err(|e| format!("failed to inspect budget ledger parent dir: {e}"))?;
    if is_reparse_or_symlink_meta(parent, &parent_meta) || !parent_meta.file_type().is_dir() {
        return Err("budget ledger parent is a symlink, junction, or non-directory".to_owned());
    }

    if let Ok(meta) = fs::symlink_metadata(path) {
        if is_reparse_or_symlink_meta(path, &meta) || !meta.file_type().is_file() {
            return Err("refusing to overwrite symlink, junction, or non-file ledger".to_owned());
        }
    }

    let bytes = serde_json::to_vec_pretty(ledger)
        .map_err(|e| format!("failed to encode budget ledger JSON: {e}"))?;
    if bytes.len() > MAX_LEDGER_FILE_BYTES {
        return Err("encoded budget ledger exceeds 64 KiB safety bound".to_owned());
    }

    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("budget-ledger.json");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let tmp = parent.join(format!(
        ".{file_name}.rm-tmp-{}-{nonce}",
        std::process::id()
    ));
    if let Ok(meta) = fs::symlink_metadata(&tmp) {
        if is_reparse_or_symlink_meta(&tmp, &meta) {
            return Err("refusing symlink temp file for budget ledger".to_owned());
        }
        let _ = fs::remove_file(&tmp);
    }

    let write_res = (|| -> Result<(), String> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .map_err(|e| format!("failed to create temp budget ledger: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("failed to chmod temp budget ledger: {e}"))?;
        }
        f.write_all(&bytes)
            .map_err(|e| format!("failed to write temp budget ledger: {e}"))?;
        f.sync_all()
            .map_err(|e| format!("failed to sync temp budget ledger: {e}"))?;
        drop(f);
        fs::rename(&tmp, path).map_err(|e| format!("failed to replace budget ledger: {e}"))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "rm-budget-ledger-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn ledger_roundtrips_atomically_prunes_to_7_days_and_rejects_corrupt_or_junction() {
        let dir = temp_dir("rt");
        let path = dir.join("budget-ledger.json");

        assert!(load_budget_ledger(&path).unwrap().is_none());

        let mut ledger = LocalContributionLedger::default();
        for day in 20_000..20_010 {
            ledger.record_day_usage(day, (day as u64 - 19_999) * 600, 1_798_000_000_000);
        }
        ledger.record_event(20_009, 2, 1, 1, 1_798_000_001_000);
        assert_eq!(ledger.days.len(), MAX_LEDGER_DAYS);
        assert_eq!(ledger.days[0].day_key, 20_003);
        assert_eq!(ledger.days[6].day_key, 20_009);
        assert_eq!(ledger.daily_used_secs_for(20_009), 6_000);

        save_budget_ledger(&path, &ledger).unwrap();
        let loaded = load_budget_ledger(&path).unwrap().unwrap();
        assert_eq!(loaded, ledger);

        // Corrupt file fails closed.
        let bad_path = dir.join("corrupt.json");
        fs::write(&bad_path, b"{not json").unwrap();
        assert!(load_budget_ledger(&bad_path).is_err());

        #[cfg(windows)]
        {
            let real = dir.join("real");
            let junc = dir.join("junc");
            fs::create_dir_all(&real).unwrap();
            let st = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junc)
                .arg(&real)
                .status()
                .unwrap();
            if st.success() {
                assert!(save_budget_ledger(&junc.join("budget-ledger.json"), &ledger).is_err());
                let _ = std::process::Command::new("cmd")
                    .args(["/C", "rmdir"])
                    .arg(&junc)
                    .status();
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
