//! Linux `/proc` & `.runner` official GitHub Runner discovery and observation (ADR 0010 / v0.6-A G03).
//!
//! Safety & ownership invariants:
//! - Strictly read-only observation of official GitHub Runner `.runner` metadata and `/proc/<pid>`.
//! - Verifies exact execution UID (`uid == geteuid()`) and owned work-root before claiming
//!   control authority; never weakens Git `safe.directory` or reuses active work roots across UIDs.
//! - Cross-UID or external systemd units (`actions.runner.*.service`) degrade explicitly to
//!   `OBSERVE_ONLY` and preserve fail-closed global drain semantics.
//! - Never sends SIGTERM/SIGKILL to any `Runner.Worker` process.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    ConnectionEvidence, ExecutionIdentityEvidence, OwnershipEvidence, RunnerLocalEvidence,
    RunnerSource,
};

/// Parsed `.runner` metadata from an official Linux GitHub Runner home directory.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct LinuxRunnerMetadata {
    #[serde(rename = "agentId")]
    pub agent_id: u64,
    #[serde(rename = "agentName")]
    pub agent_name: String,
    #[serde(rename = "gitHubUrl")]
    pub github_url: String,
    #[serde(rename = "workFolder")]
    pub work_folder: String,
}

/// Parses an official `.runner` JSON file, tolerating an optional UTF-8 BOM.
pub fn parse_runner_metadata_json(raw: &str) -> Result<LinuxRunnerMetadata, &'static str> {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let parsed: LinuxRunnerMetadata =
        serde_json::from_str(trimmed).map_err(|_| "linux-runner-metadata-invalid")?;
    if parsed.agent_id == 0
        || parsed.agent_name.trim().is_empty()
        || parsed.github_url.trim().is_empty()
        || parsed.work_folder.trim().is_empty()
    {
        return Err("linux-runner-metadata-incomplete");
    }
    let work_path = Path::new(&parsed.work_folder);
    if work_path.is_absolute()
        || work_path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err("linux-runner-metadata-invalid");
    }
    Ok(parsed)
}

/// Parsed fields from `/proc/<pid>/{cmdline,cwd,status,stat}` for one Linux process.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinuxProcEntry {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub start_ticks: u64,
    pub vm_rss_bytes: Option<u64>,
    pub cmdline: Vec<String>,
    pub cwd: Option<PathBuf>,
}

/// Parses `/proc/<pid>/status` to extract `(uid, ppid, vm_rss_bytes)`.
pub fn parse_proc_status(content: &str) -> Option<(u32, u32, Option<u64>)> {
    let mut uid = None;
    let mut ppid = None;
    let mut vm_rss_bytes = None;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            // Format: real effective saved fs — use effective UID (2nd field) or real (1st).
            let mut parts = rest.split_whitespace();
            let real = parts.next().and_then(|v| v.parse::<u32>().ok());
            let eff = parts.next().and_then(|v| v.parse::<u32>().ok());
            uid = eff.or(real);
        } else if let Some(rest) = line.strip_prefix("PPid:") {
            ppid = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u32>().ok());
        } else if let Some(rest) = line.strip_prefix("VmRSS:") {
            vm_rss_bytes = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .map(|kib| kib.saturating_mul(1024));
        }
    }
    Some((uid?, ppid.unwrap_or(0), vm_rss_bytes))
}

/// Parses `/proc/<pid>/stat` to extract `starttime` (field 22, immune to spaces/parens in comm).
pub fn parse_proc_stat_start_ticks(content: &str) -> Option<u64> {
    let close_paren = content.rfind(')')?;
    let after = content.get(close_paren + 1..)?.trim_start();
    // Fields after `)`: 0=state(3), 1=ppid(4), ..., 19=starttime(22).
    after.split_whitespace().nth(19)?.parse::<u64>().ok()
}

/// Parses NUL-delimited `/proc/<pid>/cmdline` bytes.
pub fn parse_proc_cmdline(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .collect()
}

/// Observed process & ownership state for one Linux GitHub Runner home.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinuxRunnerProcessObservation {
    pub listener_pid: Option<u32>,
    pub listener_uid: Option<u32>,
    pub worker_pid: Option<u32>,
    pub worker_uid: Option<u32>,
    pub worker_start_ticks: Option<u64>,
    pub worker_vm_rss_bytes: Option<u64>,
    pub descendant_pids: Vec<(u32, u64)>,
    pub cross_uid_external: bool,
    pub ownership_verified: bool,
}

fn entry_matches_runner_home(
    entry: &LinuxProcEntry,
    runner_home: &Path,
    binary_token: &str,
) -> bool {
    let Some(argv0) = entry.cmdline.first() else {
        return false;
    };
    let argv0_path = Path::new(argv0);
    let argv0_name = argv0_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let dll_name = format!("{binary_token}.dll");

    // Match strictly on executable basename (`Runner.Listener` / `Runner.Worker`) or
    // `dotnet <path>/Runner.{Listener,Worker}.dll`, never arbitrary argument substrings like `grep`.
    let (is_runner_exec, exec_path) = if argv0_name == binary_token {
        (true, Some(argv0_path))
    } else if argv0_name == "dotnet" {
        match entry.cmdline.get(1) {
            Some(arg1)
                if Path::new(arg1).file_name().and_then(|n| n.to_str())
                    == Some(dll_name.as_str()) =>
            {
                (true, Some(Path::new(arg1)))
            }
            _ => (false, None),
        }
    } else {
        (false, None)
    };
    if !is_runner_exec {
        return false;
    }

    // Component-aware path prefix check (prevents `/srv/runner-1` matching `/srv/runner-10`).
    let exec_matches_home = exec_path.is_some_and(|p| p.starts_with(runner_home));
    let cwd_matches_home = entry
        .cwd
        .as_deref()
        .is_some_and(|cwd| cwd.starts_with(runner_home));
    exec_matches_home || cwd_matches_home
}

/// Pure classifier mapping a `/proc` snapshot + current UID + path ownership onto exact Runner state.
pub fn classify_linux_runner_processes(
    runner_home: &Path,
    current_uid: u32,
    paths_owned_by_current_uid: bool,
    entries: &[LinuxProcEntry],
) -> LinuxRunnerProcessObservation {
    let listener = entries
        .iter()
        .find(|e| entry_matches_runner_home(e, runner_home, "Runner.Listener"));
    let worker = entries
        .iter()
        .find(|e| entry_matches_runner_home(e, runner_home, "Runner.Worker"));

    let cross_uid_listener = listener.is_some_and(|l| l.uid != current_uid);
    let cross_uid_worker = worker.is_some_and(|w| w.uid != current_uid);
    let cross_uid_external = cross_uid_listener || cross_uid_worker || !paths_owned_by_current_uid;

    let mut descendant_pids = Vec::new();
    if let Some(w) = worker {
        if w.uid == current_uid && paths_owned_by_current_uid {
            // BFS over same-UID descendants of the verified Worker PID.
            let mut frontier = vec![w.pid];
            let mut visited = std::collections::BTreeSet::new();
            visited.insert(w.pid);
            while let Some(parent) = frontier.pop() {
                for e in entries {
                    if e.ppid == parent && e.uid == current_uid && visited.insert(e.pid) {
                        descendant_pids.push((e.pid, e.start_ticks));
                        frontier.push(e.pid);
                    }
                }
            }
        }
    }

    LinuxRunnerProcessObservation {
        listener_pid: listener.map(|l| l.pid),
        listener_uid: listener.map(|l| l.uid),
        worker_pid: worker.map(|w| w.pid),
        worker_uid: worker.map(|w| w.uid),
        worker_start_ticks: worker.map(|w| w.start_ticks),
        worker_vm_rss_bytes: worker.and_then(|w| w.vm_rss_bytes),
        descendant_pids,
        cross_uid_external,
        ownership_verified: paths_owned_by_current_uid && !cross_uid_listener && !cross_uid_worker,
    }
}

/// Scans `/proc` read-only on Linux for candidate processes.
#[cfg(target_os = "linux")]
pub fn scan_linux_proc_entries() -> Result<Vec<LinuxProcEntry>, &'static str> {
    let mut out = Vec::new();
    let dir = std::fs::read_dir("/proc").map_err(|_| "linux-proc-unreadable")?;
    for entry in dir.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let proc_dir = entry.path();
        let Ok(status_str) = std::fs::read_to_string(proc_dir.join("status")) else {
            continue;
        };
        let Some((uid, ppid, vm_rss_bytes)) = parse_proc_status(&status_str) else {
            continue;
        };
        let Ok(stat_str) = std::fs::read_to_string(proc_dir.join("stat")) else {
            continue;
        };
        let Some(start_ticks) = parse_proc_stat_start_ticks(&stat_str) else {
            continue;
        };
        let cmdline = std::fs::read(proc_dir.join("cmdline"))
            .map(|b| parse_proc_cmdline(&b))
            .unwrap_or_default();
        let cwd = std::fs::read_link(proc_dir.join("cwd")).ok();
        out.push(LinuxProcEntry {
            pid,
            ppid,
            uid,
            start_ticks,
            vm_rss_bytes,
            cmdline,
            cwd,
        });
    }
    Ok(out)
}

/// Computes a deterministic 64-bit FNV-1a hash of a BSD `ps` `lstart` timestamp string
/// for PID-reuse verification on macOS.
pub fn hash_macos_lstart(lstart: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for token in lstart.split_whitespace() {
        for b in token.as_bytes() {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= u64::from(b' ');
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Parses read-only macOS `/bin/ps -axo pid=,ppid=,uid=,rss=,lstart=,args=` output into `LinuxProcEntry`.
pub fn parse_macos_ps_output(output: &str) -> Vec<LinuxProcEntry> {
    let mut entries = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut iter = trimmed.split_whitespace();
        let (Some(pid_s), Some(ppid_s), Some(uid_s), Some(rss_s)) =
            (iter.next(), iter.next(), iter.next(), iter.next())
        else {
            continue;
        };
        let (Ok(pid), Ok(ppid), Ok(uid), Ok(rss_kib)) = (
            pid_s.parse::<u32>(),
            ppid_s.parse::<u32>(),
            uid_s.parse::<u32>(),
            rss_s.parse::<u64>(),
        ) else {
            continue;
        };
        // BSD `lstart` emits 5 whitespace-separated fields: Day Mon DD HH:MM:SS YYYY.
        let mut lstart_parts = Vec::with_capacity(5);
        for _ in 0..5 {
            let Some(tok) = iter.next() else {
                break;
            };
            lstart_parts.push(tok);
        }
        if lstart_parts.len() != 5 {
            continue;
        }
        let start_ticks = hash_macos_lstart(&lstart_parts.join(" "));
        let cmdline: Vec<String> = iter.map(str::to_owned).collect();
        if cmdline.is_empty() {
            continue;
        }
        entries.push(LinuxProcEntry {
            pid,
            ppid,
            uid,
            start_ticks,
            vm_rss_bytes: Some(rss_kib.saturating_mul(1024)),
            cmdline,
            cwd: None,
        });
    }
    entries
}

/// Executes a read-only subprocess with `LC_ALL=C`, `stderr(null)`, concurrent bounded stdout
/// draining (preventing OS pipe-buffer deadlock on large output), and a strict wall-clock timeout.
#[cfg(target_os = "macos")]
pub(crate) fn run_bounded_command_stdout(
    program: &str,
    args: &[&str],
    timeout: std::time::Duration,
    max_bytes: usize,
) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    // Drain stdout concurrently on a helper thread so the child can never deadlock on a full pipe.
    let reader_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut limited = stdout.take(max_bytes as u64);
        let _ = limited.read_to_end(&mut buf);
        buf
    });
    let deadline = std::time::Instant::now() + timeout;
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
    let bytes = reader_handle.join().ok()?;
    if !status.is_some_and(|s| s.success()) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Scans read-only macOS process table via `/bin/ps` (bounded timeout, concurrent stdout drain, zero elevation).
#[cfg(target_os = "macos")]
pub fn scan_macos_proc_entries() -> Result<Vec<LinuxProcEntry>, &'static str> {
    let stdout = run_bounded_command_stdout(
        "/bin/ps",
        &["-axo", "pid=,ppid=,uid=,rss=,lstart=,args="],
        std::time::Duration::from_millis(800),
        2 * 1024 * 1024,
    )
    .ok_or("macos-ps-unreadable")?;
    Ok(parse_macos_ps_output(&stdout))
}

/// Read-only `RunnerSource` implementation for Linux `/proc` & macOS `ps` + `.runner` observation.
#[derive(Clone, Debug)]
pub struct LinuxRunnerSource {
    runner_home: Option<PathBuf>,
}

impl LinuxRunnerSource {
    pub fn new(runner_home: Option<PathBuf>) -> Self {
        Self { runner_home }
    }

    pub fn observe_processes(&self) -> Option<LinuxRunnerProcessObservation> {
        let home = self.runner_home.as_deref()?;
        #[cfg(target_os = "linux")]
        {
            let canonical_home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
            let entries = scan_linux_proc_entries().ok()?;
            let current_uid = unsafe { libc::geteuid() };
            let home_owned = crate::verify_path_and_ancestor_ownership(&canonical_home);
            let work_owned = std::fs::read_to_string(canonical_home.join(".runner"))
                .ok()
                .and_then(|raw| parse_runner_metadata_json(&raw).ok())
                .map(|m| {
                    crate::verify_path_and_ancestor_ownership(&canonical_home.join(&m.work_folder))
                })
                .unwrap_or(false);
            Some(classify_linux_runner_processes(
                &canonical_home,
                current_uid,
                home_owned && work_owned,
                &entries,
            ))
        }
        #[cfg(target_os = "macos")]
        {
            let canonical_home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
            let entries = scan_macos_proc_entries().ok()?;
            let current_uid = unsafe { libc::geteuid() };
            let home_owned = crate::verify_path_and_ancestor_ownership(&canonical_home);
            let work_owned = std::fs::read_to_string(canonical_home.join(".runner"))
                .ok()
                .and_then(|raw| parse_runner_metadata_json(&raw).ok())
                .map(|m| {
                    crate::verify_path_and_ancestor_ownership(&canonical_home.join(&m.work_folder))
                })
                .unwrap_or(false);
            Some(classify_linux_runner_processes(
                &canonical_home,
                current_uid,
                home_owned && work_owned,
                &entries,
            ))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = home;
            None
        }
    }
}

impl RunnerSource for LinuxRunnerSource {
    fn collect(&self) -> RunnerLocalEvidence {
        let Some(ref home) = self.runner_home else {
            return RunnerLocalEvidence {
                runner_home: None,
                metadata_present: false,
                listener_present: false,
                worker_present: false,
                execution_identity: ExecutionIdentityEvidence::Unknown,
                work_root: OwnershipEvidence::Unknown,
                connection: ConnectionEvidence::NotConfigured,
            };
        };

        let runner_file = home.join(".runner");
        let meta = std::fs::read_to_string(&runner_file)
            .ok()
            .and_then(|raw| parse_runner_metadata_json(&raw).ok());
        let Some(meta) = meta else {
            return RunnerLocalEvidence {
                runner_home: Some(home.clone()),
                metadata_present: false,
                listener_present: false,
                worker_present: false,
                execution_identity: ExecutionIdentityEvidence::Unknown,
                work_root: OwnershipEvidence::Unknown,
                connection: ConnectionEvidence::Insufficient,
            };
        };

        let work_root = home.join(&meta.work_folder);
        let home_owned = crate::verify_path_and_ancestor_ownership(home);
        let work_owned = crate::verify_path_and_ancestor_ownership(&work_root);
        let paths_owned = home_owned && work_owned;

        let Some(proc_obs) = self.observe_processes() else {
            return RunnerLocalEvidence {
                runner_home: Some(home.clone()),
                metadata_present: true,
                listener_present: false,
                worker_present: false,
                execution_identity: ExecutionIdentityEvidence::Unknown,
                work_root: if paths_owned {
                    OwnershipEvidence::Verified
                } else {
                    OwnershipEvidence::Unknown
                },
                connection: ConnectionEvidence::Insufficient,
            };
        };

        let listener_present = proc_obs.listener_pid.is_some();
        let worker_present = proc_obs.worker_pid.is_some();

        let execution_identity = if proc_obs.cross_uid_external {
            ExecutionIdentityEvidence::Mismatch
        } else if proc_obs.ownership_verified {
            ExecutionIdentityEvidence::Verified
        } else {
            ExecutionIdentityEvidence::Unknown
        };

        let work_root_evidence = if paths_owned {
            OwnershipEvidence::Verified
        } else {
            OwnershipEvidence::NotOwned
        };

        let connection = if listener_present || worker_present {
            ConnectionEvidence::Connected
        } else {
            ConnectionEvidence::Disconnected
        };

        RunnerLocalEvidence {
            runner_home: Some(home.clone()),
            metadata_present: true,
            listener_present,
            worker_present,
            execution_identity,
            work_root: work_root_evidence,
            connection,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_runner_metadata_and_proc_files() {
        let raw = "\u{feff}{\"agentId\": 42, \"agentName\": \"linux-ci-01\", \"gitHubUrl\": \"https://github.com/example/repo\", \"workFolder\": \"_work\"}";
        let meta = parse_runner_metadata_json(raw).unwrap();
        assert_eq!(meta.agent_id, 42);
        assert_eq!(meta.agent_name, "linux-ci-01");
        assert_eq!(meta.work_folder, "_work");

        let status =
            "Name:\tRunner.Worker\nPPid:\t1000\nUid:\t1001\t1001\t1001\t1001\nVmRSS:\t  65536 kB\n";
        let (uid, ppid, rss) = parse_proc_status(status).unwrap();
        assert_eq!(uid, 1001);
        assert_eq!(ppid, 1000);
        assert_eq!(rss, Some(65536 * 1024));

        // Process comm with spaces and parentheses must still parse field 22 (starttime).
        let stat = "1234 (Runner (Worker)) S 1000 1000 1000 0 -1 4194304 1 2 3 4 5 6 7 8 20 0 1 0 987654 100 10";
        assert_eq!(parse_proc_stat_start_ticks(stat), Some(987654));

        let cmd =
            parse_proc_cmdline(b"/opt/runner/bin/Runner.Worker\x00spawnclient\x0010\x0011\x00");
        assert_eq!(
            cmd,
            vec!["/opt/runner/bin/Runner.Worker", "spawnclient", "10", "11"]
        );
    }

    #[test]
    fn classifies_owned_worker_tree_and_degrades_cross_uid_external_service() {
        let home = Path::new("/srv/runner-a");
        let owned_entries = vec![
            LinuxProcEntry {
                pid: 100,
                ppid: 1,
                uid: 1001,
                start_ticks: 10,
                vm_rss_bytes: Some(20_000_000),
                cmdline: vec![
                    "/srv/runner-a/bin/Runner.Listener".to_owned(),
                    "run".to_owned(),
                ],
                cwd: Some(home.to_path_buf()),
            },
            LinuxProcEntry {
                pid: 200,
                ppid: 100,
                uid: 1001,
                start_ticks: 20,
                vm_rss_bytes: Some(80_000_000),
                cmdline: vec![
                    "/srv/runner-a/bin/Runner.Worker".to_owned(),
                    "spawnclient".to_owned(),
                ],
                cwd: Some(home.to_path_buf()),
            },
            LinuxProcEntry {
                pid: 201,
                ppid: 200,
                uid: 1001,
                start_ticks: 25,
                vm_rss_bytes: Some(40_000_000),
                cmdline: vec!["cargo".to_owned(), "build".to_owned()],
                cwd: Some(home.join("_work")),
            },
            // Unrelated process owned by another user must never be collected.
            LinuxProcEntry {
                pid: 999,
                ppid: 1,
                uid: 0,
                start_ticks: 5,
                vm_rss_bytes: Some(10_000_000),
                cmdline: vec!["nginx".to_owned()],
                cwd: Some(PathBuf::from("/")),
            },
        ];

        let obs = classify_linux_runner_processes(home, 1001, true, &owned_entries);
        assert_eq!(obs.listener_pid, Some(100));
        assert_eq!(obs.worker_pid, Some(200));
        assert_eq!(obs.worker_start_ticks, Some(20));
        assert_eq!(obs.descendant_pids, vec![(201, 25)]);
        assert!(obs.ownership_verified);
        assert!(!obs.cross_uid_external);

        // Cross-UID external runner degrades to OBSERVE_ONLY (`cross_uid_external = true`).
        let cross_obs = classify_linux_runner_processes(home, 2000, true, &owned_entries);
        assert!(cross_obs.cross_uid_external);
        assert!(!cross_obs.ownership_verified);
        assert!(cross_obs.descendant_pids.is_empty());

        // Prefix collision (`/srv/runner-1` vs `/srv/runner-10`) and unrelated `grep Runner.Worker` MUST NOT match.
        let tricky = vec![
            LinuxProcEntry {
                pid: 300,
                ppid: 1,
                uid: 1001,
                start_ticks: 30,
                vm_rss_bytes: Some(10_000_000),
                cmdline: vec!["/srv/runner-10/bin/Runner.Worker".to_owned()],
                cwd: Some(PathBuf::from("/srv/runner-10")),
            },
            LinuxProcEntry {
                pid: 301,
                ppid: 1,
                uid: 1001,
                start_ticks: 31,
                vm_rss_bytes: Some(5_000_000),
                cmdline: vec![
                    "/usr/bin/grep".to_owned(),
                    "Runner.Worker".to_owned(),
                    "/srv/runner-1/log".to_owned(),
                ],
                cwd: Some(PathBuf::from("/srv/runner-1")),
            },
        ];
        let no_match =
            classify_linux_runner_processes(Path::new("/srv/runner-1"), 1001, true, &tricky);
        assert_eq!(no_match.worker_pid, None);
        assert_eq!(no_match.listener_pid, None);

        // Path-traversal workFolder in `.runner` must be rejected.
        let bad_meta = r#"{"agentId": 42, "agentName": "x", "gitHubUrl": "https://github.com/a/b", "workFolder": "../escape"}"#;
        assert!(parse_runner_metadata_json(bad_meta).is_err());
    }
}
