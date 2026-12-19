//! Isolated Windows desktop acceptance. Uses the ordinary installed Agent IPC
//! loop, local child processes, and an in-memory GitHub selector. It cannot
//! control SCM or any process it did not create.

#[cfg(not(windows))]
fn main() {
    eprintln!("The desktop fixture requires Windows");
}

#[cfg(windows)]
mod fixture {
    use runnermesh::{
        agent_runtime::{start_installed_agent_sandbox, InstalledAgentSandboxConfig},
        AgentConfig, DiscoveredLifecycle, DiscoveredRunner, DiscoveredRunnerIdentity,
        DiscoveredSessionBinding, DiscoveryCapabilities, DiscoveryDisposition,
        DiscoveryEnumerationStatus, DiscoveryReport, FileRegistryStore, IpcEndpoint,
        MultiRunnerLifecycleBackend, OpaqueIdentityReference, PerRunnerObservation,
        PreparedSessionAction, PrivilegedScmReport, PrivilegedScmRequest, RegistrationScope,
        RegistryStore, RunnerBackendKind, RunnerRecord, RunnerRegistryEditor, ServiceStartMode,
        UserMode,
    };
    use std::{
        env, fs,
        io::{self, BufRead},
        os::windows::process::CommandExt,
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        sync::{Arc, Mutex},
        thread,
        time::{Duration, Instant},
    };

    struct OwnedChild(Child);

    impl OwnedChild {
        fn start(path: &Path) -> io::Result<Self> {
            Command::new(path)
                .arg("--fixture-child")
                .creation_flags(0x0800_0000)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(Self)
        }
    }

    impl Drop for OwnedChild {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let deadline = Instant::now() + Duration::from_secs(1);
            while matches!(self.0.try_wait(), Ok(None)) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(15));
            }
            if matches!(self.0.try_wait(), Ok(None)) {
                // Only a child created and retained by this test driver.
                let _ = self.0.kill();
            }
            let _ = self.0.wait();
        }
    }

    struct Entry {
        identity: DiscoveredRunner,
        listener: Option<OwnedChild>,
        worker: Option<OwnedChild>,
        selector: bool,
    }

    impl Entry {
        fn lifecycle(&mut self) -> DiscoveredLifecycle {
            for slot in [&mut self.worker, &mut self.listener] {
                if slot
                    .as_mut()
                    .is_some_and(|child| matches!(child.0.try_wait(), Ok(Some(_))))
                {
                    *slot = None;
                }
            }
            if self.worker.is_some() {
                DiscoveredLifecycle::Busy
            } else if self.listener.is_some() {
                DiscoveredLifecycle::Listening
            } else {
                DiscoveredLifecycle::Stopped
            }
        }

        fn start(&mut self, worker: bool) -> io::Result<()> {
            let dir = self.identity.identity.runner_home.join("bin");
            if self.listener.is_none() {
                self.listener = Some(OwnedChild::start(&dir.join("Runner.Listener.exe"))?);
            }
            if worker && self.worker.is_none() {
                self.worker = Some(OwnedChild::start(&dir.join("Runner.Worker.exe"))?);
            }
            Ok(())
        }
    }

    struct LocalFixture(Mutex<Vec<Entry>>);

    impl LocalFixture {
        fn set_selector(
            &self,
            scope: &RegistrationScope,
            id: u64,
            value: bool,
        ) -> Result<bool, String> {
            let mut entries = self.0.lock().map_err(|_| "fixture lock".to_owned())?;
            let entry = entries
                .iter_mut()
                .find(|entry| {
                    entry.identity.identity.registration_scope.as_ref() == Some(scope)
                        && entry.identity.identity.runner_id == Some(id)
                })
                .ok_or_else(|| "fixture target mismatch".to_owned())?;
            entry.selector = value;
            Ok(true)
        }
    }

    impl MultiRunnerLifecycleBackend for LocalFixture {
        fn observe_runners(&self, keys: &[String]) -> Vec<PerRunnerObservation> {
            let mut entries = self.0.lock().expect("fixture lock");
            entries
                .iter_mut()
                .filter_map(|entry| {
                    let key = entry.identity.local_discovery_key.clone();
                    if !keys.contains(&key) {
                        return None;
                    }
                    let lifecycle = entry.lifecycle();
                    Some(PerRunnerObservation {
                        local_runner_key: key,
                        lifecycle,
                        ownership_verified: true,
                        worker_present: lifecycle == DiscoveredLifecycle::Busy,
                        remote_busy: None,
                        process_evidence_complete: true,
                        selector_present: Some(entry.selector),
                        selector_observation_unknown: false,
                        legacy_generic_label_routing: false,
                        same_scope_managed_collision: false,
                        scm_state: None,
                        listener_state: None,
                        reason_code: None,
                    })
                })
                .collect()
        }

        fn dispatch_scm(&self, request: &PrivilegedScmRequest) -> PrivilegedScmReport {
            PrivilegedScmReport {
                service_name: request.service_name.clone(),
                transaction_id: request.transaction_id.clone(),
                applied: false,
                achieved_state: DiscoveredLifecycle::Unknown,
                achieved_start_mode: ServiceStartMode::Disabled,
                refusal_reason: Some("fixture-no-scm".into()),
            }
        }

        fn withdraw_selector(
            &self,
            scope: &RegistrationScope,
            id: u64,
        ) -> Result<(bool, Option<bool>), String> {
            self.set_selector(scope, id, false)
                .map(|verified| (verified, None))
        }

        fn advertise_selector(&self, scope: &RegistrationScope, id: u64) -> Result<bool, String> {
            self.set_selector(scope, id, true)
        }

        fn dispatch_session(
            &self,
            record: &RunnerRecord,
            action: PreparedSessionAction,
        ) -> Result<bool, String> {
            let mut entries = self.0.lock().map_err(|_| "fixture lock".to_owned())?;
            let entry = entries
                .iter_mut()
                .find(|entry| {
                    entry.identity.local_discovery_key == record.local_runner_key
                        && entry.identity.identity.runner_home == record.runner_home
                        && entry.identity.identity.runner_id == Some(record.runner_id)
                })
                .ok_or_else(|| "fixture target mismatch".to_owned())?;
            match action {
                PreparedSessionAction::LaunchOwnedListener if entry.selector => {
                    entry.start(false).map_err(|error| error.to_string())?;
                    println!("fixture launch {}", record.local_runner_key);
                    Ok(true)
                }
                PreparedSessionAction::RequestGracefulStop
                    if !entry.selector && entry.worker.is_none() =>
                {
                    entry.listener.take();
                    println!("fixture stop {}", record.local_runner_key);
                    Ok(true)
                }
                _ => Ok(false),
            }
        }

        fn observe_session(&self, record: &RunnerRecord) -> Option<DiscoveredLifecycle> {
            self.0
                .lock()
                .ok()?
                .iter_mut()
                .find(|entry| entry.identity.local_discovery_key == record.local_runner_key)
                .map(Entry::lifecycle)
        }
    }

    fn make_entry(
        root: &Path,
        image: &Path,
        key: &str,
        id: u64,
        listening: bool,
        busy: bool,
    ) -> Result<Entry, Box<dyn std::error::Error>> {
        let home = root.join(key);
        fs::create_dir_all(home.join("bin"))?;
        fs::create_dir_all(home.join("_work"))?;
        fs::copy(image, home.join("bin").join("Runner.Listener.exe"))?;
        if busy {
            fs::copy(image, home.join("bin").join("Runner.Worker.exe"))?;
        }
        fs::write(
            home.join("run.cmd"),
            "@echo off\r
\"%~dp0bin\\Runner.Listener.exe\" --fixture-child\r
",
        )?;
        let lifecycle = if busy {
            DiscoveredLifecycle::Busy
        } else if listening {
            DiscoveredLifecycle::Listening
        } else {
            DiscoveredLifecycle::Stopped
        };
        let identity = DiscoveredRunner {
            local_discovery_key: key.into(),
            backend: RunnerBackendKind::UserSession,
            disposition: DiscoveryDisposition::ObservedOnly,
            refusal: None,
            identity: DiscoveredRunnerIdentity {
                registration_scope: Some(RegistrationScope::Repository {
                    owner: "fixture-owner".into(),
                    repository: key.into(),
                }),
                runner_id: Some(id),
                expected_runner_name: Some(key.into()),
                runner_home: home.clone(),
                work_root: Some(home.join("_work")),
                execution_identity_ref: Some(OpaqueIdentityReference::new(
                    "windows-sid-sha256-v1",
                    "a".repeat(64),
                )?),
            },
            service: None,
            session: Some(DiscoveredSessionBinding {
                current_user_owned: true,
                listener_present: listening,
                worker_present: busy,
            }),
            observed_lifecycle: lifecycle,
            same_scope_collision: false,
            capabilities: DiscoveryCapabilities {
                service_control_contract: false,
                user_session_control_contract: true,
                enrollment_eligible: true,
            },
            process_evidence_complete: true,
        };
        let mut entry = Entry {
            identity,
            listener: None,
            worker: None,
            selector: listening,
        };
        if listening {
            entry.start(busy)?;
        }
        Ok(entry)
    }

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let mut args = env::args_os().skip(1);
        let first = args
            .next()
            .ok_or("usage: desktop_fixture <new-absolute-root> <32 hex characters>")?;
        if first == "--fixture-child" {
            io::stdin().lock().read_line(&mut String::new())?;
            return Ok(());
        }
        let root = PathBuf::from(first);
        let scope = args
            .next()
            .and_then(|arg| arg.into_string().ok())
            .ok_or("missing fixture scope")?;
        if !root.is_absolute()
            || root.exists()
            || scope.len() != 32
            || !scope.bytes().all(|byte| byte.is_ascii_hexdigit())
            || args.next().is_some()
        {
            return Err("expected a new absolute fixture root and an isolated scope".into());
        }
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let image = env::current_exe()?;
        let entries = vec![
            make_entry(&root, &image, "fixture-build", 101, true, false)?,
            make_entry(&root, &image, "fixture-tests", 102, true, true)?,
            make_entry(&root, &image, "fixture-docs", 103, false, false)?,
        ];
        let candidates = entries.iter().map(|entry| entry.identity.clone()).collect();
        let mut registry = RunnerRegistryEditor::empty();
        for entry in entries.iter().take(2) {
            registry
                .enroll_from_discovery(&entry.identity, None, true)
                .map_err(|e| format!("fixture enrollment: {e:?}"))?;
        }
        FileRegistryStore::new(root.join("runners-registry.json"))
            .save(registry.registry())
            .map_err(|e| format!("fixture registry: {e:?}"))?;
        let config = AgentConfig {
            user_mode: UserMode::Idle,
            ..Default::default()
        };
        fs::write(
            root.join("config.json"),
            serde_json::to_vec_pretty(&config)?,
        )?;
        let mut runtime = start_installed_agent_sandbox(InstalledAgentSandboxConfig {
            install_root: root.clone(),
            ipc_endpoint: IpcEndpoint::for_test_scope(format!("rm-ui-fixture-{scope}")),
            multi_runner_backend: Some(Arc::new(LocalFixture(Mutex::new(entries)))),
            discovery_report: Some(DiscoveryReport {
                schema_version: runnermesh::RUNNER_DISCOVERY_SCHEMA_VERSION,
                read_only: true,
                exhaustive: false,
                service_enumeration: DiscoveryEnumerationStatus::Ok,
                session_enumeration: DiscoveryEnumerationStatus::Ok,
                process_observation: DiscoveryEnumerationStatus::Ok,
                candidates,
            }),
            poll_interval: Duration::from_millis(400),
            enable_periodic_scheduler: true,
        })?;
        fs::write(root.join("ready"), "ready")?;
        while !root.join("shutdown").exists() && !runtime.is_exit_requested() {
            thread::sleep(Duration::from_millis(100));
        }
        runtime.shutdown_with_timeout(Duration::from_secs(6))?;
        Ok(())
    }
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    fixture::run()
}
