//! Non-blocking, bounded, coalescing, revision-aware admission dispatcher for v0.3 (G04).
//!
//! Solves local IPC stalls caused by synchronous GitHub REST I/O holding `Mutex<AgentCore>`:
//! - All GitHub admission HTTP calls run on a dedicated background worker thread strictly
//!   outside `Mutex<AgentCore>`, keeping local observation, policy decisions, resource
//!   control, and Named Pipe IPC responsive (<5ms).
//! - Bounded coalescing slot per `(scope, runner_id)` guarantees O(N runners) memory and
//!   prevents duplicate API floods during rapid mode switches.
//! - Every desired state transition increments a monotonic `desired_revision`. A slow or
//!   out-of-order response from an older revision NEVER overwrites a newer safety/withdrawal
//!   intent and immediately schedules the latest revision with independent readback.
//! - `Pending`, `Failed`, and `Stale` states never masquerade as `Applied` or `Drained`.

use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{
    AdmissionSelectorObservation, MultiRunnerAdmissionCoordinator, ReasonCode, RegistrationScope,
};

/// Minimum interval between background read-only selector refreshes when no mutation is pending.
const OBSERVE_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
/// Backoff after a transport failure before retrying the same desired revision.
const FAILURE_RETRY_BACKOFF: Duration = Duration::from_secs(5);

/// Honest synchronization state of a runner's remote GitHub admission selector.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AdmissionSyncState {
    #[default]
    Unknown,
    Pending,
    Applied,
    Failed,
    Stale,
}

/// Desired remote selector action submitted by Agent policy.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DesiredSelectorIntent {
    ObserveOnly,
    Advertise,
    Withdraw,
}

/// Privacy-safe opaque SHA-256 fingerprint of a `RegistrationScope`.
/// Allows correlating `(RegistrationScope, runner_id)` without ever exposing raw org/repo names.
pub fn scope_fingerprint(scope: &RegistrationScope) -> String {
    match scope {
        RegistrationScope::Repository { owner, repository } => {
            runnermesh_protocol::opaque_sha256_prefix(
                "runnermesh-scope-fp-v1",
                &[
                    "repo",
                    &owner.to_ascii_lowercase(),
                    &repository.to_ascii_lowercase(),
                ],
                32,
            )
        }
        RegistrationScope::Organization { organization } => {
            runnermesh_protocol::opaque_sha256_prefix(
                "runnermesh-scope-fp-v1",
                &["org", &organization.to_ascii_lowercase()],
                32,
            )
        }
    }
}

/// Privacy-safe per-runner admission sync status exposed to `AgentSnapshot` / `NodeSnapshot`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RunnerAdmissionSyncStatus {
    pub runner_id: u64,
    /// Opaque SHA-256 scope fingerprint disambiguating identical numeric `runner_id`s across scopes.
    #[serde(default)]
    pub scope_fingerprint: Option<String>,
    /// Optional local registry key enriched by `AgentCore::snapshot()` for exact UI matching.
    #[serde(default)]
    pub local_runner_key: Option<String>,
    pub desired_revision: u64,
    pub applied_revision: u64,
    pub desired_intent: DesiredSelectorIntent,
    pub sync_state: AdmissionSyncState,
    pub selector_present: Option<bool>,
    pub runner_busy: Option<bool>,
    pub last_observed_unix_ms: u64,
    pub reason_code: Option<ReasonCode>,
}

type RunnerTargetKey = (RegistrationScope, u64);

#[derive(Clone, Debug)]
struct RunnerSlot {
    scope: RegistrationScope,
    runner_id: u64,
    desired_revision: u64,
    applied_revision: u64,
    desired_intent: DesiredSelectorIntent,
    pending: bool,
    in_flight: bool,
    sync_state: AdmissionSyncState,
    selector_present: Option<bool>,
    runner_busy: Option<bool>,
    last_observed_unix_ms: u64,
    last_observe_instant: Option<Instant>,
    next_retry_at: Option<Instant>,
    reason_code: Option<ReasonCode>,
}

impl RunnerSlot {
    fn new(scope: RegistrationScope, runner_id: u64, intent: DesiredSelectorIntent) -> Self {
        Self {
            scope,
            runner_id,
            desired_revision: 1,
            applied_revision: 0,
            desired_intent: intent,
            pending: true,
            in_flight: false,
            sync_state: AdmissionSyncState::Pending,
            selector_present: None,
            runner_busy: None,
            last_observed_unix_ms: 0,
            last_observe_instant: None,
            next_retry_at: None,
            reason_code: Some(static_reason("admission-sync-pending")),
        }
    }

    fn status(&self) -> RunnerAdmissionSyncStatus {
        RunnerAdmissionSyncStatus {
            runner_id: self.runner_id,
            scope_fingerprint: Some(scope_fingerprint(&self.scope)),
            local_runner_key: None,
            desired_revision: self.desired_revision,
            applied_revision: self.applied_revision,
            desired_intent: self.desired_intent,
            sync_state: self.sync_state,
            selector_present: self.selector_present,
            runner_busy: self.runner_busy,
            last_observed_unix_ms: self.last_observed_unix_ms,
            reason_code: self.reason_code.clone(),
        }
    }
}

#[derive(Default)]
struct DispatcherState {
    slots: BTreeMap<RunnerTargetKey, RunnerSlot>,
}

/// Non-blocking wrapper around any `MultiRunnerAdmissionCoordinator`.
///
/// Safe to share via `Arc`; shuts down its background worker cleanly on drop.
pub struct BackgroundAdmissionCoordinator {
    state: Arc<(Mutex<DispatcherState>, Condvar)>,
    shutdown: Arc<AtomicBool>,
    observe_refresh: Duration,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl BackgroundAdmissionCoordinator {
    /// Spawns one dedicated background worker thread executing GitHub admission calls
    /// outside `Mutex<AgentCore>`.
    pub fn spawn<C>(inner: C) -> Self
    where
        C: MultiRunnerAdmissionCoordinator + 'static,
    {
        Self::spawn_with_intervals(inner, OBSERVE_REFRESH_INTERVAL, FAILURE_RETRY_BACKOFF)
    }

    /// Configurable intervals for deterministic fast tests.
    pub fn spawn_with_intervals<C>(
        inner: C,
        observe_refresh: Duration,
        failure_backoff: Duration,
    ) -> Self
    where
        C: MultiRunnerAdmissionCoordinator + 'static,
    {
        let state = Arc::new((Mutex::new(DispatcherState::default()), Condvar::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_state = Arc::clone(&state);
        let worker_shutdown = Arc::clone(&shutdown);
        let inner = Arc::new(inner);

        let handle = thread::Builder::new()
            .name("runnermesh-admission-io".to_owned())
            .spawn(move || {
                worker_loop(
                    inner,
                    worker_state,
                    worker_shutdown,
                    observe_refresh,
                    failure_backoff,
                );
            })
            .expect("spawn runnermesh-admission-io thread");

        Self {
            state,
            shutdown,
            observe_refresh,
            worker: Mutex::new(Some(handle)),
        }
    }

    /// Returns a snapshot of current per-runner admission sync statuses (non-blocking).
    pub fn sync_statuses(&self) -> Vec<RunnerAdmissionSyncStatus> {
        let guard = self
            .state
            .0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.slots.values().map(RunnerSlot::status).collect()
    }

    /// Submits desired intent without blocking on network I/O and returns current cached status.
    pub fn submit_desired(
        &self,
        scope: &RegistrationScope,
        runner_id: u64,
        intent: DesiredSelectorIntent,
    ) -> RunnerAdmissionSyncStatus {
        let key = (scope.clone(), runner_id);
        let (lock, cvar) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        let now = Instant::now();
        let mut notify = false;

        let slot = guard.slots.entry(key).or_insert_with(|| {
            notify = true;
            RunnerSlot::new(scope.clone(), runner_id, intent)
        });

        match intent {
            DesiredSelectorIntent::ObserveOnly => {
                // Observe-only never overwrites an explicit pending Advertise/Withdraw revision;
                // it only schedules a periodic refresh when idle or uninitialized.
                let needs_refresh = slot
                    .last_observe_instant
                    .is_none_or(|prev| now.saturating_duration_since(prev) >= self.observe_refresh);
                if !slot.pending && !slot.in_flight && needs_refresh {
                    slot.desired_intent = DesiredSelectorIntent::ObserveOnly;
                    slot.pending = true;
                    notify = true;
                }
            }
            DesiredSelectorIntent::Advertise | DesiredSelectorIntent::Withdraw => {
                if slot.desired_intent != intent {
                    slot.desired_revision = slot.desired_revision.saturating_add(1);
                    slot.desired_intent = intent;
                    slot.pending = true;
                    slot.next_retry_at = None;
                    slot.sync_state = AdmissionSyncState::Pending;
                    slot.reason_code = Some(static_reason("admission-sync-pending"));
                    notify = true;
                } else if slot.sync_state == AdmissionSyncState::Failed {
                    if slot.next_retry_at.is_none_or(|at| now >= at) && !slot.in_flight {
                        slot.pending = true;
                        slot.sync_state = AdmissionSyncState::Pending;
                        slot.reason_code = Some(static_reason("admission-sync-retrying"));
                        notify = true;
                    }
                } else if slot.applied_revision < slot.desired_revision && !slot.in_flight {
                    slot.pending = true;
                    notify = true;
                }
            }
        }

        let status = slot.status();
        drop(guard);
        if notify {
            cvar.notify_one();
        }
        status
    }
}

impl MultiRunnerAdmissionCoordinator for BackgroundAdmissionCoordinator {
    fn observe_selector_detail(
        &self,
        scope: &RegistrationScope,
        runner_id: u64,
    ) -> Result<AdmissionSelectorObservation, String> {
        let status = self.submit_desired(scope, runner_id, DesiredSelectorIntent::ObserveOnly);
        if status.sync_state == AdmissionSyncState::Failed {
            return Err(status
                .reason_code
                .map(|r| r.as_str().to_owned())
                .unwrap_or_else(|| "admission-transport-failed".to_owned()));
        }
        Ok(AdmissionSelectorObservation {
            present: status.selector_present,
            remote_busy: status.runner_busy,
        })
    }

    fn advertise_selector(
        &self,
        scope: &RegistrationScope,
        runner_id: u64,
    ) -> Result<bool, String> {
        let status = self.submit_desired(scope, runner_id, DesiredSelectorIntent::Advertise);
        match status.sync_state {
            AdmissionSyncState::Applied
                if status.applied_revision == status.desired_revision
                    && status.selector_present == Some(true) =>
            {
                Ok(true)
            }
            AdmissionSyncState::Failed => Err(status
                .reason_code
                .map(|r| r.as_str().to_owned())
                .unwrap_or_else(|| "admission-transport-failed".to_owned())),
            AdmissionSyncState::Pending
            | AdmissionSyncState::Stale
            | AdmissionSyncState::Unknown
            | AdmissionSyncState::Applied => Ok(false),
        }
    }

    fn withdraw_selector(
        &self,
        scope: &RegistrationScope,
        runner_id: u64,
    ) -> Result<(bool, Option<bool>), String> {
        let status = self.submit_desired(scope, runner_id, DesiredSelectorIntent::Withdraw);
        match status.sync_state {
            AdmissionSyncState::Applied
                if status.applied_revision == status.desired_revision
                    && status.selector_present == Some(false) =>
            {
                Ok((true, status.runner_busy))
            }
            AdmissionSyncState::Failed => Err(status
                .reason_code
                .map(|r| r.as_str().to_owned())
                .unwrap_or_else(|| "admission-transport-failed".to_owned())),
            AdmissionSyncState::Pending
            | AdmissionSyncState::Stale
            | AdmissionSyncState::Unknown
            | AdmissionSyncState::Applied => Ok((false, status.runner_busy)),
        }
    }

    fn sync_statuses(&self) -> Vec<RunnerAdmissionSyncStatus> {
        BackgroundAdmissionCoordinator::sync_statuses(self)
    }
}

impl Drop for BackgroundAdmissionCoordinator {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.state.1.notify_all();
        // Detach the worker handle rather than blocking synchronously in `join()`:
        // if a slow GitHub REST call is in flight during runner reconfigure/forget,
        // Drop MUST NEVER stall `Mutex<AgentCore>` or Named Pipe IPC. The worker
        // checks `shutdown` immediately on waking or completing its current call and
        // exits cleanly on its own.
        if let Ok(mut guard) = self.worker.lock() {
            let _ = guard.take();
        }
    }
}

fn worker_loop<C: MultiRunnerAdmissionCoordinator>(
    inner: Arc<C>,
    state: Arc<(Mutex<DispatcherState>, Condvar)>,
    shutdown: Arc<AtomicBool>,
    observe_refresh: Duration,
    failure_backoff: Duration,
) {
    let (lock, cvar) = &*state;
    loop {
        if shutdown.load(Ordering::Acquire) {
            break;
        }

        let next_work = {
            let mut guard = lock.lock().unwrap_or_else(|poison| poison.into_inner());
            let now = Instant::now();
            let chosen_key = guard
                .slots
                .iter()
                .find(|(_, slot)| {
                    slot.pending && !slot.in_flight && slot.next_retry_at.is_none_or(|at| now >= at)
                })
                .map(|(k, _)| k.clone());

            if let Some(key) = chosen_key {
                let slot = guard.slots.get_mut(&key).unwrap();
                slot.pending = false;
                slot.in_flight = true;
                Some((
                    key,
                    slot.scope.clone(),
                    slot.runner_id,
                    slot.desired_revision,
                    slot.desired_intent,
                ))
            } else {
                // Sleep briefly until woken by submit_desired or shutdown.
                let wait = observe_refresh.min(Duration::from_millis(200));
                let _ = cvar.wait_timeout(guard, wait);
                None
            }
        };

        let Some((key, scope, runner_id, target_rev, target_intent)) = next_work else {
            continue;
        };

        // Execute remote I/O strictly WITHOUT holding the dispatcher lock (or AgentCore lock).
        let outcome = match target_intent {
            DesiredSelectorIntent::ObserveOnly => {
                match inner.observe_selector_detail(&scope, runner_id) {
                    Ok(obs) => WorkerOutcome::Observed {
                        present: obs.present,
                        busy: obs.remote_busy,
                    },
                    Err(_) => WorkerOutcome::Failed,
                }
            }
            DesiredSelectorIntent::Advertise => match inner.advertise_selector(&scope, runner_id) {
                Ok(true) => WorkerOutcome::Mutated {
                    achieved: true,
                    present: Some(true),
                    busy: None,
                },
                Ok(false) => WorkerOutcome::Mutated {
                    achieved: false,
                    present: None,
                    busy: None,
                },
                Err(_) => WorkerOutcome::Failed,
            },
            DesiredSelectorIntent::Withdraw => match inner.withdraw_selector(&scope, runner_id) {
                Ok((true, busy)) => WorkerOutcome::Mutated {
                    achieved: true,
                    present: Some(false),
                    busy,
                },
                Ok((false, busy)) => WorkerOutcome::Mutated {
                    achieved: false,
                    present: None,
                    busy,
                },
                Err(_) => WorkerOutcome::Failed,
            },
        };

        let finished_unix_ms = now_unix_ms();
        let finished_instant = Instant::now();

        let mut guard = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        let Some(slot) = guard.slots.get_mut(&key) else {
            continue;
        };
        slot.in_flight = false;
        slot.last_observed_unix_ms = finished_unix_ms;
        slot.last_observe_instant = Some(finished_instant);

        // Stale / out-of-order completion check: a newer desired_revision supersedes this result!
        if slot.desired_revision > target_rev {
            slot.sync_state = AdmissionSyncState::Stale;
            slot.reason_code = Some(static_reason("admission-response-superseded"));
            slot.pending = true;
            slot.next_retry_at = None;
            continue;
        }

        match outcome {
            WorkerOutcome::Observed { present, busy } => {
                slot.selector_present = present;
                slot.runner_busy = busy;
                if present.is_some() {
                    slot.applied_revision = target_rev;
                    slot.sync_state = AdmissionSyncState::Applied;
                    slot.reason_code = Some(static_reason("admission-observed"));
                } else {
                    slot.sync_state = AdmissionSyncState::Unknown;
                    slot.reason_code = Some(static_reason("admission-observation-unknown"));
                }
            }
            WorkerOutcome::Mutated {
                achieved,
                present,
                busy,
            } => {
                slot.selector_present = present;
                slot.runner_busy = busy;
                if achieved {
                    slot.applied_revision = target_rev;
                    slot.sync_state = AdmissionSyncState::Applied;
                    slot.next_retry_at = None;
                    slot.reason_code = Some(static_reason(match target_intent {
                        DesiredSelectorIntent::Advertise => "admission-advertised-verified",
                        DesiredSelectorIntent::Withdraw => "admission-withdrawn-verified",
                        DesiredSelectorIntent::ObserveOnly => "admission-observed",
                    }));
                } else {
                    slot.sync_state = AdmissionSyncState::Failed;
                    slot.next_retry_at = Some(finished_instant + failure_backoff);
                    slot.reason_code = Some(static_reason("admission-readback-mismatch"));
                }
            }
            WorkerOutcome::Failed => {
                slot.selector_present = None;
                slot.sync_state = AdmissionSyncState::Failed;
                slot.next_retry_at = Some(finished_instant + failure_backoff);
                slot.reason_code = Some(static_reason("admission-transport-failed"));
            }
        }
    }
}

enum WorkerOutcome {
    Observed {
        present: Option<bool>,
        busy: Option<bool>,
    },
    Mutated {
        achieved: bool,
        present: Option<bool>,
        busy: Option<bool>,
    },
    Failed,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn static_reason(value: &'static str) -> ReasonCode {
    ReasonCode::new(value).expect("static async admission reason code must be valid kebab-case")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct DelayedFakeCoordinator {
        delay: Duration,
        fail_next: AtomicBool,
        calls: Mutex<Vec<&'static str>>,
        selector_present: AtomicBool,
        in_advertise: Arc<(Mutex<bool>, Condvar)>,
        release_advertise: Arc<(Mutex<bool>, Condvar)>,
        advertise_count: AtomicUsize,
        withdraw_count: AtomicUsize,
    }

    impl DelayedFakeCoordinator {
        fn new(delay: Duration) -> Self {
            Self {
                delay,
                fail_next: AtomicBool::new(false),
                calls: Mutex::new(Vec::new()),
                selector_present: AtomicBool::new(false),
                in_advertise: Arc::new((Mutex::new(false), Condvar::new())),
                release_advertise: Arc::new((Mutex::new(true), Condvar::new())),
                advertise_count: AtomicUsize::new(0),
                withdraw_count: AtomicUsize::new(0),
            }
        }
    }

    impl MultiRunnerAdmissionCoordinator for Arc<DelayedFakeCoordinator> {
        fn observe_selector_detail(
            &self,
            _scope: &RegistrationScope,
            _runner_id: u64,
        ) -> Result<AdmissionSelectorObservation, String> {
            self.calls.lock().unwrap().push("observe");
            Ok(AdmissionSelectorObservation {
                present: Some(self.selector_present.load(Ordering::Acquire)),
                remote_busy: Some(false),
            })
        }

        fn advertise_selector(
            &self,
            _scope: &RegistrationScope,
            _runner_id: u64,
        ) -> Result<bool, String> {
            self.advertise_count.fetch_add(1, Ordering::SeqCst);
            self.calls.lock().unwrap().push("advertise");
            {
                let (m, cv) = &*self.in_advertise;
                *m.lock().unwrap() = true;
                cv.notify_all();
            }
            if !self.delay.is_zero() {
                thread::sleep(self.delay);
            }
            {
                let (m, cv) = &*self.release_advertise;
                let mut rel = m.lock().unwrap();
                while !*rel {
                    rel = cv.wait(rel).unwrap();
                }
            }
            if self.fail_next.swap(false, Ordering::SeqCst) {
                return Err("simulated-network-error".to_owned());
            }
            self.selector_present.store(true, Ordering::Release);
            Ok(true)
        }

        fn withdraw_selector(
            &self,
            _scope: &RegistrationScope,
            _runner_id: u64,
        ) -> Result<(bool, Option<bool>), String> {
            self.withdraw_count.fetch_add(1, Ordering::SeqCst);
            self.calls.lock().unwrap().push("withdraw");
            if !self.delay.is_zero() {
                thread::sleep(self.delay);
            }
            if self.fail_next.swap(false, Ordering::SeqCst) {
                return Err("simulated-network-error".to_owned());
            }
            self.selector_present.store(false, Ordering::Release);
            Ok((true, Some(false)))
        }
    }

    fn scope() -> RegistrationScope {
        RegistrationScope::Repository {
            owner: "fixture-owner".to_owned(),
            repository: "fixture-repo".to_owned(),
        }
    }

    #[test]
    fn slow_github_io_does_not_block_local_caller_and_stale_advertise_cannot_override_withdraw() {
        let fake = Arc::new(DelayedFakeCoordinator::new(Duration::from_millis(20)));
        *fake.release_advertise.0.lock().unwrap() = false;
        let bg = BackgroundAdmissionCoordinator::spawn_with_intervals(
            Arc::clone(&fake),
            Duration::from_millis(25),
            Duration::from_millis(25),
        );

        // 1. Submit Advertise — must return immediately (< 50ms) as Pending (never fakes Applied).
        let t0 = Instant::now();
        let res = bg.advertise_selector(&scope(), 42).unwrap();
        assert!(
            t0.elapsed() < Duration::from_millis(50),
            "submit must be non-blocking"
        );
        assert!(!res, "pending advertise must not falsely report achieved");

        // Wait until background worker enters slow advertise_selector.
        {
            let (m, cv) = &*fake.in_advertise;
            let mut entered = m.lock().unwrap();
            while !*entered {
                entered = cv.wait(entered).unwrap();
            }
        }

        // 2. While Advertise (rev 1) is stuck in flight, user switches to Gaming -> Withdraw (rev 2)!
        let t1 = Instant::now();
        let withdraw_res = bg.withdraw_selector(&scope(), 42).unwrap();
        assert!(
            t1.elapsed() < Duration::from_millis(50),
            "withdraw submit must not block on slow advertise"
        );
        assert!(!withdraw_res.0);

        // 3. Release the slow Advertise (rev 1) so it finishes AFTER Withdraw (rev 2) was requested!
        {
            let (m, cv) = &*fake.release_advertise;
            *m.lock().unwrap() = true;
            cv.notify_all();
        }

        // Wait for worker to notice rev 1 was superseded and execute rev 2 (Withdraw).
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let st = bg.sync_statuses();
            if st.len() == 1
                && st[0].sync_state == AdmissionSyncState::Applied
                && st[0].desired_intent == DesiredSelectorIntent::Withdraw
                && st[0].selector_present == Some(false)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for superseding withdraw: {st:?}"
            );
            thread::sleep(Duration::from_millis(20));
        }

        assert!(
            !fake.selector_present.load(Ordering::Acquire),
            "stale advertise must NEVER leave selector advertised after newer withdraw"
        );
        assert_eq!(fake.withdraw_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn transport_failure_reports_failed_honestly_and_coalesces_duplicate_submits() {
        let fake = Arc::new(DelayedFakeCoordinator::new(Duration::from_millis(10)));
        fake.fail_next.store(true, Ordering::SeqCst);
        let bg = BackgroundAdmissionCoordinator::spawn_with_intervals(
            Arc::clone(&fake),
            Duration::from_millis(50),
            Duration::from_millis(40),
        );

        // Rapid duplicate advertise submits coalesce into 1 revision.
        for _ in 0..5 {
            let _ = bg.advertise_selector(&scope(), 99);
        }

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_failed = false;
        while Instant::now() < deadline {
            if let Some(st) = bg.sync_statuses().first() {
                if st.sync_state == AdmissionSyncState::Failed {
                    saw_failed = true;
                    assert_eq!(st.selector_present, None);
                    break;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            saw_failed,
            "transport failure must be reported honestly as Failed"
        );

        // After backoff expires, a follow-up submit retries and converges cleanly to Applied.
        thread::sleep(Duration::from_millis(60));
        let _ = bg.advertise_selector(&scope(), 99);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let st = bg.sync_statuses();
            if st.first().is_some_and(|s| {
                s.sync_state == AdmissionSyncState::Applied && s.selector_present == Some(true)
            }) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for retry convergence: {st:?}"
            );
            thread::sleep(Duration::from_millis(15));
        }
        assert!(fake.advertise_count.load(Ordering::SeqCst) <= 3);
    }
}
