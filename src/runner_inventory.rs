use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};

use crate::{
    runner_commands::{discovered_candidate_view, DiscoveredCandidateView},
    runtime::RunnerLocations,
    DiscoveredLifecycle, DiscoveryEnumerationStatus as Status, DiscoveryReport,
};

#[cfg(any(windows, test))]
pub(crate) const DISCOVERY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15 * 60);
const SCHEMA_VERSION: u32 = 1;
const MAX_CACHE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InventoryEntry {
    pub candidate: DiscoveredCandidateView,
    pub locations: RunnerLocations,
    pub last_seen_unix_ms: u64,
    pub stale: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RunnerInventory {
    schema_version: u32,
    pub scanned_at_unix_ms: Option<u64>,
    pub service_enumeration: Status,
    pub session_enumeration: Status,
    pub process_observation: Status,
    pub cache_write_failed: bool,
    /// Effective source fields above continue to describe the current inventory.
    /// This map preserves the baseline from the last full scan across retries.
    #[serde(default)]
    pub full_scan_statuses: BTreeMap<InventorySource, Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_scan_process_evidence: Option<ProcessRetryEvidence>,
    #[serde(default)]
    pub retried_sources: BTreeMap<InventorySource, u64>,
    #[serde(default)]
    pub retry_results: BTreeMap<InventorySource, InventoryRetryResult>,
    pub entries: Vec<InventoryEntry>,
}

impl Default for RunnerInventory {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            scanned_at_unix_ms: None,
            service_enumeration: Status::Unavailable,
            session_enumeration: Status::Unavailable,
            process_observation: Status::Unavailable,
            cache_write_failed: false,
            full_scan_statuses: BTreeMap::new(),
            full_scan_process_evidence: None,
            retried_sources: BTreeMap::new(),
            retry_results: BTreeMap::new(),
            entries: Vec::new(),
        }
    }
}

impl RunnerInventory {
    pub fn load_installed_cache() -> Self {
        std::env::var_os("LOCALAPPDATA")
            .and_then(|root| {
                let root = std::path::PathBuf::from(root);
                root.is_absolute()
                    .then(|| root.join("RunnerMesh/state/agent/runner-inventory.json"))
            })
            .and_then(|path| Self::read(&path))
            .unwrap_or_default()
    }

    pub(crate) fn from_report(report: &DiscoveryReport) -> Self {
        let observed = unix_ms();
        Self {
            schema_version: SCHEMA_VERSION,
            scanned_at_unix_ms: Some(observed),
            service_enumeration: report.service_enumeration,
            session_enumeration: report.session_enumeration,
            process_observation: report.process_observation,
            cache_write_failed: false,
            full_scan_statuses: BTreeMap::from([
                (InventorySource::Services, report.service_enumeration),
                (InventorySource::Sessions, report.session_enumeration),
                (InventorySource::Processes, report.process_observation),
            ]),
            full_scan_process_evidence: None,
            retried_sources: BTreeMap::new(),
            retry_results: BTreeMap::new(),
            entries: report
                .candidates
                .iter()
                .map(|runner| InventoryEntry {
                    candidate: discovered_candidate_view(runner),
                    locations: RunnerLocations {
                        runner_name: runner.identity.expected_runner_name.clone(),
                        runner_home: runner.identity.runner_home.clone(),
                        work_root: runner.identity.work_root.clone(),
                        entrypoint: runner
                            .service
                            .as_ref()
                            .and_then(|service| service.image_path.clone())
                            .or_else(|| {
                                runner
                                    .session
                                    .as_ref()
                                    .map(|_| runner.identity.runner_home.join("run.cmd"))
                            }),
                        service_name: runner
                            .service
                            .as_ref()
                            .map(|service| service.service_name.clone()),
                    },
                    last_seen_unix_ms: observed,
                    stale: false,
                })
                .collect(),
        }
    }

    pub(crate) fn record_full_scan_process_evidence(
        &mut self,
        evidence: ProcessRetryEvidence,
        clean_empty_scan: bool,
    ) {
        let status = if evidence.candidates == 0 && clean_empty_scan {
            Status::Ok
        } else {
            evidence.status()
        };
        self.process_observation = status;
        self.full_scan_statuses
            .insert(InventorySource::Processes, status);
        self.full_scan_process_evidence = Some(evidence);
    }

    pub(crate) fn merge_previous_scan(&mut self, previous: &Self) {
        self.retried_sources.clone_from(&previous.retried_sources);
        self.retry_results.clone_from(&previous.retry_results);
        for previous_entry in &previous.entries {
            let incomplete = match previous_entry.candidate.backend_kind.as_str() {
                "windows-service" => self.service_enumeration != Status::Ok,
                "user-session" => {
                    self.session_enumeration != Status::Ok || self.process_observation != Status::Ok
                }
                _ => false,
            };
            if incomplete
                && !self.entries.iter().any(|entry| {
                    entry.candidate.local_discovery_key
                        == previous_entry.candidate.local_discovery_key
                })
            {
                let mut entry = previous_entry.clone();
                entry.stale = true;
                entry.candidate.enrollment_eligible = false;
                self.entries.push(entry);
            }
        }
    }

    pub(crate) fn merge_retry(&mut self, source: InventorySource, mut retry: Self) {
        let (backend, status) = match source {
            InventorySource::Services => {
                self.service_enumeration = retry.service_enumeration;
                ("windows-service", retry.service_enumeration)
            }
            InventorySource::Sessions => {
                self.session_enumeration = retry.session_enumeration;
                ("user-session", retry.session_enumeration)
            }
            InventorySource::Processes => {
                self.record_process_retry(retry.process_observation, None);
                return;
            }
        };
        self.entries.retain_mut(|old| {
            if old.candidate.backend_kind != backend {
                return true;
            }
            if retry.entries.iter().any(|entry| {
                entry.candidate.local_discovery_key == old.candidate.local_discovery_key
            }) {
                return false;
            }
            old.stale = true;
            status != Status::Ok
        });
        self.entries.append(&mut retry.entries);
        // A single-source retry cannot certify cross-source registration uniqueness.
        for entry in &mut self.entries {
            entry.candidate.enrollment_eligible = false;
        }
        self.record_retry(source, status, None);
    }

    pub(crate) fn record_process_retry(
        &mut self,
        status: Status,
        evidence: Option<ProcessRetryEvidence>,
    ) {
        self.process_observation = status;
        self.record_retry(InventorySource::Processes, status, evidence);
    }

    fn record_retry(
        &mut self,
        source: InventorySource,
        status: Status,
        process_evidence: Option<ProcessRetryEvidence>,
    ) {
        self.retried_sources.insert(source, unix_ms());
        self.retry_results.insert(
            source,
            InventoryRetryResult {
                status,
                process_evidence,
            },
        );
    }

    fn restore_legacy_scan_metadata(&mut self) {
        if self.scanned_at_unix_ms.is_none() {
            return;
        }
        for (source, status) in [
            (InventorySource::Services, self.service_enumeration),
            (InventorySource::Sessions, self.session_enumeration),
            (InventorySource::Processes, self.process_observation),
        ] {
            // Old writers replaced the effective status on retry and cleared
            // timestamps on every full scan. A surviving timestamp therefore
            // identifies a retry result, with no recoverable full-scan status.
            if self.retried_sources.contains_key(&source) {
                self.retry_results
                    .entry(source)
                    .or_insert(InventoryRetryResult {
                        status,
                        process_evidence: None,
                    });
            } else {
                self.full_scan_statuses.entry(source).or_insert(status);
            }
        }
    }

    pub(crate) fn read(path: &Path) -> Option<Self> {
        let _guard = crate::installation::guard_existing_directories(path.parent()?).ok()?;
        if crate::installation::is_reparse_point(path).ok()? || !path.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .ok()?
            .take(MAX_CACHE_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_CACHE_BYTES {
            return None;
        }
        let mut inventory: Self = serde_json::from_slice(&bytes).ok()?;
        if inventory.schema_version != SCHEMA_VERSION {
            return None;
        }
        inventory.restore_legacy_scan_metadata();
        for entry in &mut inventory.entries {
            entry.stale = true;
            entry.candidate.enrollment_eligible = false;
        }
        Some(inventory)
    }

    pub(crate) fn save(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() as u64 > MAX_CACHE_BYTES {
            return Err(std::io::Error::other(
                "inventory exceeds the cache size limit",
            ));
        }
        crate::installation::atomic_write(path, &bytes)
    }
}

/// Scan input is captured under the Agent lock. Both discovery and candidate
/// observation run on the worker before the generation is checked at publish.
pub(crate) struct InventoryScanInput {
    pub generation: u64,
    pub session_homes: Vec<PathBuf>,
    pub previous: RunnerInventory,
}

pub(crate) struct InventoryScan {
    pub generation: u64,
    pub discovery: DiscoveryReport,
    pub inventory: RunnerInventory,
}

/// Settlement of a background full scan against the live Agent generation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InventoryScanOutcome {
    /// The scan matched the current generation and replaced inventory.
    Applied,
    /// A newer retry or candidate-set change invalidated this result; reschedule.
    Superseded,
    /// Discovery override or another non-retryable ignore path.
    Ignored,
}

impl InventoryScanInput {
    pub(crate) fn collect(self) -> InventoryScan {
        let discovery = crate::discover_local_runners_read_only(self.session_homes);
        let mut inventory = RunnerInventory::from_report(&discovery);
        // The raw discovery report still governs coverage, stale entries and
        // enrollment. Source presentation counts how many paths we can verify.
        inventory.merge_previous_scan(&self.previous);
        let evidence = ProcessRetryEvidence::observe(
            &inventory.entries,
            #[cfg(windows)]
            &mut crate::service_inventory::ServiceCounters::default(),
        );
        inventory.record_full_scan_process_evidence(evidence, !discovery.is_incomplete());
        InventoryScan {
            generation: self.generation,
            discovery,
            inventory,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InventoryStatus {
    pub key: String,
    pub lifecycle: DiscoveredLifecycle,
    pub checked_at_unix_ms: u64,
    pub reason: Option<String>,
    pub service_state: Option<InventoryServiceState>,
    pub resources: Vec<InventoryResource>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InventoryRetryResult {
    pub status: Status,
    pub process_evidence: Option<ProcessRetryEvidence>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProcessRetryEvidence {
    pub candidates: usize,
    pub verified: usize,
    pub reason_counts: BTreeMap<String, usize>,
}

impl ProcessRetryEvidence {
    pub(crate) fn observe(
        entries: &[InventoryEntry],
        #[cfg(windows)] counters: &mut crate::service_inventory::ServiceCounters,
    ) -> Self {
        Self::from_statuses(
            &crate::windows_runner_discovery::observe_inventory_statuses(
                entries,
                #[cfg(windows)]
                counters,
            ),
        )
    }

    pub(crate) fn from_statuses(statuses: &[InventoryStatus]) -> Self {
        let mut reason_counts = BTreeMap::new();
        let mut verified = 0;
        for status in statuses {
            if status.lifecycle == DiscoveredLifecycle::Unknown {
                let reason = status
                    .reason
                    .as_deref()
                    .unwrap_or("process-state-unverified");
                *reason_counts.entry(reason.to_owned()).or_insert(0) += 1;
            } else {
                verified += 1;
            }
        }
        Self {
            candidates: statuses.len(),
            verified,
            reason_counts,
        }
    }

    pub(crate) fn status(&self) -> Status {
        match self.verified {
            0 => Status::Unavailable,
            count if count == self.candidates => Status::Ok,
            _ => Status::Incomplete,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InventorySource {
    Services,
    Sessions,
    Processes,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct InventoryResource {
    pub role: crate::RunnerResourceRole,
    pub pid: u32,
    pub working_set_bytes: u64,
    pub cpu_basis_points: Option<u32>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InventoryServiceState {
    Running,
    Stopped,
    Transitioning,
}

pub(crate) fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: &str, key: &str) -> InventoryEntry {
        InventoryEntry {
            candidate: DiscoveredCandidateView {
                local_discovery_key: key.to_owned(),
                backend_kind: kind.to_owned(),
                disposition: "OBSERVED_ONLY".to_owned(),
                refusal_reason: None,
                enrollment_eligible: true,
                same_scope_collision: false,
            },
            locations: RunnerLocations {
                runner_name: Some(key.to_owned()),
                runner_home: "test-home".into(),
                work_root: None,
                entrypoint: None,
                service_name: None,
            },
            last_seen_unix_ms: 12,
            stale: false,
        }
    }

    #[test]
    fn retry_preserves_other_rows_and_the_last_full_scan() {
        let mut inventory = RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        inventory.entries = vec![
            entry("windows-service", "service"),
            entry("user-session", "session"),
        ];
        let last_full_scan = inventory.scanned_at_unix_ms;
        let mut retry = RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        retry.process_observation = Status::Incomplete;
        inventory.merge_retry(InventorySource::Processes, retry);
        assert_eq!(inventory.entries.len(), 2);
        assert_eq!(inventory.service_enumeration, Status::Ok);
        assert_eq!(inventory.session_enumeration, Status::Ok);
        assert_eq!(inventory.scanned_at_unix_ms, last_full_scan);
        let mut service_retry = RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        service_retry.service_enumeration = Status::Unavailable;
        inventory.merge_retry(InventorySource::Services, service_retry);
        assert!(inventory.entries[0].stale);
        assert!(!inventory.entries[1].stale);
        assert_eq!(inventory.process_observation, Status::Incomplete);
    }

    #[test]
    fn a_partial_refresh_keeps_only_missing_rows_from_incomplete_sources() {
        let mut previous = RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        previous.entries = vec![
            entry("windows-service", "old-service"),
            entry("user-session", "old-session"),
        ];
        let mut next = RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        next.service_enumeration = Status::Incomplete;
        next.entries = vec![entry("windows-service", "new-service")];
        next.merge_previous_scan(&previous);
        assert_eq!(next.entries.len(), 2);
        assert_eq!(next.entries[1].candidate.local_discovery_key, "old-service");
        assert!(next.entries[1].stale);
        assert!(!next.entries[1].candidate.enrollment_eligible);
        assert_eq!(next.entries[1].last_seen_unix_ms, 12);
    }

    #[test]
    fn full_scan_updates_its_own_status_and_retains_the_retry_receipt() {
        let mut previous = RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        let source = InventorySource::Processes;
        let evidence = ProcessRetryEvidence::from_statuses(&[
            InventoryStatus {
                key: "unverified".into(),
                lifecycle: DiscoveredLifecycle::Unknown,
                checked_at_unix_ms: 1,
                reason: Some("process-state-unverified".into()),
                service_state: None,
                resources: Vec::new(),
            },
            InventoryStatus {
                key: "verified".into(),
                lifecycle: DiscoveredLifecycle::Listening,
                checked_at_unix_ms: 1,
                reason: None,
                service_state: Some(InventoryServiceState::Running),
                resources: Vec::new(),
            },
        ]);
        previous.record_process_retry(evidence.status(), Some(evidence.clone()));
        assert_eq!(previous.full_scan_statuses[&source], Status::Ok);
        assert_eq!(previous.process_observation, Status::Incomplete);

        let report = DiscoveryReport {
            process_observation: Status::Unavailable,
            ..DiscoveryReport::empty_ok()
        };
        let mut next = RunnerInventory::from_report(&report);
        next.merge_previous_scan(&previous);
        next.record_full_scan_process_evidence(evidence.clone(), !report.is_incomplete());
        assert_eq!(report.process_observation, Status::Unavailable);
        assert_eq!(next.full_scan_statuses[&source], Status::Incomplete);
        assert_eq!(next.process_observation, Status::Incomplete);
        assert_eq!(next.full_scan_process_evidence, Some(evidence.clone()));
        assert_eq!(next.retried_sources, previous.retried_sources);
        assert_eq!(next.retry_results[&source].status, Status::Incomplete);
        assert_eq!(next.retry_results[&source].process_evidence, Some(evidence));
    }

    #[test]
    fn full_scan_shares_verification_rules_and_preserves_a_known_empty_scan() {
        for (candidates, verified, clean, expected) in [
            (2, 0, true, Status::Unavailable),
            (2, 1, false, Status::Incomplete),
            (2, 2, true, Status::Ok),
            (0, 0, false, Status::Unavailable),
            (0, 0, true, Status::Ok),
        ] {
            let evidence = ProcessRetryEvidence {
                candidates,
                verified,
                reason_counts: BTreeMap::new(),
            };
            let observed = evidence.status();
            let mut inventory = RunnerInventory::from_report(&DiscoveryReport::empty_ok());
            inventory.record_full_scan_process_evidence(evidence, clean);
            assert_eq!(inventory.process_observation, expected);
            if candidates > 0 {
                assert_eq!(inventory.process_observation, observed);
            }
        }
    }

    #[test]
    fn legacy_retry_is_recoverable_without_inventing_the_prior_scan_status() {
        let old = serde_json::json!({
            "schema_version": 1, "scanned_at_unix_ms": 1,
            "service_enumeration": "ok", "session_enumeration": "ok",
            "process_observation": "incomplete", "cache_write_failed": false,
            "retried_sources": {"processes": 2}, "entries": [],
        });
        let mut inventory: RunnerInventory = serde_json::from_value(old).unwrap();
        inventory.restore_legacy_scan_metadata();
        assert_eq!(
            inventory.full_scan_statuses[&InventorySource::Services],
            Status::Ok
        );
        assert!(!inventory
            .full_scan_statuses
            .contains_key(&InventorySource::Processes));
        assert_eq!(
            inventory.retry_results[&InventorySource::Processes].status,
            Status::Incomplete
        );
        assert_eq!(inventory.retried_sources[&InventorySource::Processes], 2);
    }

    #[test]
    fn reloaded_inventory_preserves_presentation_without_enrollment_authority() {
        let root = std::env::temp_dir().join(format!(
            "runnermesh-inventory-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        fs::create_dir(&root).unwrap();
        let cache = root.join("runner-inventory.json");
        let mut inventory = RunnerInventory::from_report(&DiscoveryReport::empty_ok());
        inventory.entries = vec![entry("user-session", "runner")];
        inventory.record_process_retry(Status::Unavailable, None);
        inventory.save(&cache).unwrap();
        let reloaded = RunnerInventory::read(&cache).unwrap();
        assert_eq!(inventory.scanned_at_unix_ms, reloaded.scanned_at_unix_ms);
        assert_eq!(inventory.full_scan_statuses, reloaded.full_scan_statuses);
        assert_eq!(inventory.retried_sources, reloaded.retried_sources);
        assert_eq!(inventory.retry_results, reloaded.retry_results);
        assert_eq!(
            inventory.entries[0].locations,
            reloaded.entries[0].locations
        );
        assert!(reloaded.entries[0].stale);
        assert!(!reloaded.entries[0].candidate.enrollment_eligible);
        fs::remove_file(cache).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn unreadable_and_oversized_caches_fail_closed_to_empty_inventory() {
        let root = std::env::temp_dir().join(format!(
            "runnermesh-inventory-bad-{}-{}",
            std::process::id(),
            unix_ms()
        ));
        fs::create_dir(&root).unwrap();
        let corrupt = root.join("corrupt.json");
        fs::write(&corrupt, b"{not-json").unwrap();
        assert!(RunnerInventory::read(&corrupt).is_none());

        let oversized = root.join("oversized.json");
        fs::write(&oversized, vec![b'x'; (MAX_CACHE_BYTES as usize) + 8]).unwrap();
        assert!(RunnerInventory::read(&oversized).is_none());

        let wrong_schema = root.join("schema.json");
        fs::write(
            &wrong_schema,
            serde_json::json!({
                "schema_version": 99,
                "scanned_at_unix_ms": 1,
                "service_enumeration": "ok",
                "session_enumeration": "ok",
                "process_observation": "ok",
                "cache_write_failed": false,
                "entries": [],
            })
            .to_string(),
        )
        .unwrap();
        assert!(RunnerInventory::read(&wrong_schema).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn one_of_three_verified_is_partial_with_stable_reason_counts() {
        let statuses = [
            InventoryStatus {
                key: "verified".into(),
                lifecycle: DiscoveredLifecycle::Listening,
                checked_at_unix_ms: 1,
                reason: None,
                service_state: Some(InventoryServiceState::Running),
                resources: Vec::new(),
            },
            InventoryStatus {
                key: "unverified".into(),
                lifecycle: DiscoveredLifecycle::Unknown,
                checked_at_unix_ms: 1,
                reason: Some("process-state-unverified".into()),
                service_state: None,
                resources: Vec::new(),
            },
            InventoryStatus {
                key: "stale".into(),
                lifecycle: DiscoveredLifecycle::Unknown,
                checked_at_unix_ms: 1,
                reason: Some("inventory-evidence-stale".into()),
                service_state: None,
                resources: Vec::new(),
            },
        ];
        let evidence = ProcessRetryEvidence::from_statuses(&statuses);
        assert_eq!(evidence.candidates, 3);
        assert_eq!(evidence.verified, 1);
        assert_eq!(evidence.status(), Status::Incomplete);
        assert_eq!(evidence.reason_counts["process-state-unverified"], 1);
        assert_eq!(evidence.reason_counts["inventory-evidence-stale"], 1);
    }

    #[test]
    fn missing_resource_samples_stay_distinguishable_from_unknown_lifecycle() {
        let status = InventoryStatus {
            key: "listener-only".into(),
            lifecycle: DiscoveredLifecycle::Listening,
            checked_at_unix_ms: 1,
            reason: None,
            service_state: Some(InventoryServiceState::Running),
            resources: Vec::new(),
        };
        let evidence = ProcessRetryEvidence::from_statuses(std::slice::from_ref(&status));
        assert_eq!(evidence.verified, 1);
        assert!(status.resources.is_empty());
        assert!(status.reason.is_none());
    }

    #[test]
    fn ipc_response_samples_cover_completed_partial_unavailable_and_stale() {
        #[derive(Deserialize)]
        struct LegacyInventoryView {
            scanned_at_unix_ms: Option<u64>,
            service_enumeration: Status,
            session_enumeration: Status,
            process_observation: Status,
            cache_write_failed: bool,
            entries: Vec<serde_json::Value>,
        }

        let samples: serde_json::Value =
            serde_json::from_str(include_str!("../examples/inventory_scan_evidence_ipc.json"))
                .unwrap();
        for key in [
            "legacy_client_inventory_subset",
            "completed_full_scan",
            "partial_one_of_three_verified",
            "unavailable_process_observation",
            "stale_entries_after_incomplete_rescan",
        ] {
            let response = &samples[key];
            let inventory: RunnerInventory =
                serde_json::from_value(response["payload"].clone()).unwrap();
            let encoded =
                serde_json::to_value(crate::AgentResponse::RunnerInventory(inventory.clone()))
                    .unwrap();
            assert_eq!(encoded["type"], "runner-inventory");
            let legacy: LegacyInventoryView =
                serde_json::from_value(encoded["payload"].clone()).unwrap();
            assert_eq!(legacy.scanned_at_unix_ms, inventory.scanned_at_unix_ms);
            assert_eq!(legacy.service_enumeration, inventory.service_enumeration);
            assert_eq!(legacy.session_enumeration, inventory.session_enumeration);
            assert_eq!(legacy.process_observation, inventory.process_observation);
            assert_eq!(legacy.entries.len(), inventory.entries.len());
            assert_eq!(legacy.cache_write_failed, inventory.cache_write_failed);
        }

        let partial: RunnerInventory =
            serde_json::from_value(samples["partial_one_of_three_verified"]["payload"].clone())
                .unwrap();
        let evidence = partial.full_scan_process_evidence.as_ref().unwrap();
        assert_eq!(evidence.candidates, 3);
        assert_eq!(evidence.verified, 1);
        assert_eq!(partial.process_observation, Status::Incomplete);
        assert!(partial
            .retry_results
            .contains_key(&InventorySource::Processes));
        assert!(partial.entries.iter().any(|entry| entry.stale));

        let statuses: Vec<InventoryStatus> = serde_json::from_value(
            samples["inventory_statuses_mixed_visibility"]["payload"].clone(),
        )
        .unwrap();
        assert_eq!(statuses.len(), 3);
        assert_eq!(statuses[0].lifecycle, DiscoveredLifecycle::Listening);
        assert_eq!(
            statuses[1].reason.as_deref(),
            Some("process-state-unverified")
        );
        assert_eq!(
            statuses[2].reason.as_deref(),
            Some("process-state-unverified")
        );
        assert!(statuses[1].resources.is_empty());
        assert!(!statuses[0].resources.is_empty());
    }

    #[test]
    fn discovery_interval_is_fifteen_minutes() {
        assert_eq!(DISCOVERY_INTERVAL, std::time::Duration::from_secs(15 * 60));
    }
}
