//! Offline read-only static GitHub Actions workflow security & PR-flood auditor (v1.1).
//!
//! Scans `.github/workflows/*.{yml,yaml}` purely locally (zero network, zero file mutation) to
//! catch the classic pitfalls of attaching personal laptops or self-hosted runners to public
//! or busy repositories:
//! - `RM-WF-001` (CRITICAL): `pull_request_target` combined with `self-hosted`/`runnermesh-admit`
//!   or untrusted PR head checkout.
//! - `RM-WF-002` (HIGH): `pull_request` workflow routing a job to `self-hosted`/`runnermesh-admit`
//!   without an explicit trust gate in job `if:` (same-repo check, `push`-only check, or explicit
//!   maintainer approval label).
//! - `RM-WF-003` (MEDIUM): PR-triggered workflow missing `concurrency:` with `cancel-in-progress: true`.
//! - `RM-WF-004` (MEDIUM): Self-hosted / `runnermesh-admit` job missing explicit `timeout-minutes:`.
//! - `RM-WF-005` (LOW): Push/PR workflow missing `paths:` / `paths-ignore:` filtering for docs-only edits.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::installation::is_reparse_or_symlink_meta;

pub const WORKFLOW_AUDIT_SCHEMA_VERSION: u32 = 1;
pub const WORKFLOW_INIT_SCHEMA_VERSION: u32 = 1;
const MAX_WORKFLOW_FILE_BYTES: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WorkflowAuditSeverity {
    Critical,
    High,
    Medium,
    Low,
}

impl WorkflowAuditSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "CRITICAL",
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowAuditFinding {
    pub rule_id: String,
    pub severity: WorkflowAuditSeverity,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    pub message: String,
    pub remediation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_hint: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowAuditReport {
    pub schema_version: u32,
    pub scanned_files: usize,
    /// `true` iff zero `CRITICAL` and zero `HIGH` findings exist.
    pub passed: bool,
    pub critical_count: usize,
    pub high_count: usize,
    pub medium_count: usize,
    pub low_count: usize,
    pub findings: Vec<WorkflowAuditFinding>,
}

fn ensure_no_reparse_ancestors_readonly(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Err("workflow path must not be empty".to_owned());
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("workflow path must not contain `..` traversal".to_owned());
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
        let meta = fs::symlink_metadata(&cur)
            .map_err(|e| format!("workflow path cannot be inspected {}: {e}", cur.display()))?;
        if is_reparse_or_symlink_meta(&cur, &meta) {
            return Err(format!(
                "refusing to follow symlink or reparse workflow path: {}",
                cur.display()
            ));
        }
    }
    Ok(())
}

/// Audits either a single workflow YAML file or a directory of `.yml`/`.yaml` files.
/// Refuses `..`, ancestor/leaf symlinks, Windows NTFS junctions/reparse points, and reads
/// strictly bounded bytes (`<= 512 KiB`) per file.
pub fn audit_workflow_path(target: &Path) -> Result<WorkflowAuditReport, String> {
    ensure_no_reparse_ancestors_readonly(target)?;
    let target_meta = fs::symlink_metadata(target).map_err(|e| {
        format!(
            "workflow path cannot be inspected {}: {e}",
            target.display()
        )
    })?;
    if is_reparse_or_symlink_meta(target, &target_meta) {
        return Err(format!(
            "refusing to follow symlink or reparse workflow path: {}",
            target.display()
        ));
    }
    let mut files: Vec<PathBuf> = Vec::new();
    if target_meta.file_type().is_file() {
        files.push(target.to_path_buf());
    } else if target_meta.file_type().is_dir() {
        let entries = fs::read_dir(target).map_err(|e| {
            format!(
                "failed to read workflow directory {}: {e}",
                target.display()
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("failed to iterate workflow directory: {e}"))?;
            let path = entry.path();
            let ft = entry
                .file_type()
                .map_err(|e| format!("failed to inspect entry {}: {e}", path.display()))?;
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .map(str::to_ascii_lowercase);
            if matches!(ext.as_deref(), Some("yml" | "yaml")) {
                let entry_meta = fs::symlink_metadata(&path).map_err(|e| {
                    format!("failed to inspect workflow entry {}: {e}", path.display())
                })?;
                if ft.is_symlink() || is_reparse_or_symlink_meta(&path, &entry_meta) {
                    return Err(format!(
                        "refusing to follow symlink or reparse workflow file: {}",
                        path.display()
                    ));
                }
                if entry_meta.file_type().is_file() {
                    files.push(path);
                }
            }
        }
        files.sort();
    } else {
        return Err(format!(
            "workflow target is neither a regular file nor directory: {}",
            target.display()
        ));
    }

    let mut findings = Vec::new();
    for file in &files {
        let meta = fs::symlink_metadata(file)
            .map_err(|e| format!("failed to stat workflow {}: {e}", file.display()))?;
        if is_reparse_or_symlink_meta(file, &meta) || !meta.file_type().is_file() {
            return Err(format!(
                "refusing non-regular, symlink, or reparse workflow file: {}",
                file.display()
            ));
        }
        if meta.len() > MAX_WORKFLOW_FILE_BYTES as u64 {
            return Err(format!(
                "workflow file exceeds 512 KiB safety bound: {}",
                file.display()
            ));
        }
        let f = File::open(file)
            .map_err(|e| format!("failed to open workflow {}: {e}", file.display()))?;
        let mut buf = Vec::new();
        f.take((MAX_WORKFLOW_FILE_BYTES + 1) as u64)
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed to read workflow {}: {e}", file.display()))?;
        if buf.len() > MAX_WORKFLOW_FILE_BYTES {
            return Err(format!(
                "workflow file exceeds 512 KiB safety bound: {}",
                file.display()
            ));
        }
        let content = String::from_utf8(buf)
            .map_err(|_| format!("workflow file is not valid UTF-8: {}", file.display()))?;
        let display_name = file
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workflow.yml")
            .to_owned();
        audit_workflow_yaml_str(&display_name, &content, &mut findings);
    }

    findings.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });

    let critical_count = findings
        .iter()
        .filter(|f| f.severity == WorkflowAuditSeverity::Critical)
        .count();
    let high_count = findings
        .iter()
        .filter(|f| f.severity == WorkflowAuditSeverity::High)
        .count();
    let medium_count = findings
        .iter()
        .filter(|f| f.severity == WorkflowAuditSeverity::Medium)
        .count();
    let low_count = findings
        .iter()
        .filter(|f| f.severity == WorkflowAuditSeverity::Low)
        .count();

    Ok(WorkflowAuditReport {
        schema_version: WORKFLOW_AUDIT_SCHEMA_VERSION,
        scanned_files: files.len(),
        passed: critical_count == 0 && high_count == 0,
        critical_count,
        high_count,
        medium_count,
        low_count,
        findings,
    })
}

#[derive(Default)]
struct ParsedJob {
    name: String,
    start_line: usize,
    runs_on_lines: Vec<String>,
    if_lines: Vec<String>,
    has_timeout: bool,
    checks_out_pr_head: bool,
}

impl ParsedJob {
    fn uses_self_hosted_or_runnermesh(&self) -> bool {
        let joined = self.runs_on_lines.join(" ").to_ascii_lowercase();
        joined.contains("self-hosted") || joined.contains("runnermesh-admit")
    }

    fn has_explicit_pr_trust_gate(&self) -> bool {
        let joined = self.if_lines.join(" ").to_ascii_lowercase();
        let trimmed = joined.trim();
        if trimmed.is_empty() {
            return false;
        }
        // Every `||` disjunction branch must either exclude `pull_request` (e.g. `event_name == 'push'`)
        // or explicitly enforce a trust predicate (same-repo, non-fork, explicit approval label, or actor).
        let branches: Vec<&str> = trimmed
            .split("||")
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .collect();
        if branches.is_empty() {
            return false;
        }
        branches.iter().all(|branch| {
            let excludes_pr = branch.contains("github.event_name == 'push'")
                || branch.contains("github.event_name == \"push\"")
                || branch.contains("github.event_name == 'workflow_dispatch'")
                || branch.contains("github.event_name == 'schedule'")
                || branch.contains("github.event_name != 'pull_request'")
                || branch.contains("github.event_name != \"pull_request\"");
            let trusts_pr = branch.contains("head.repo.full_name == github.repository")
                || branch.contains("head.repo.full_name == '")
                || branch.contains("head.repo.full_name == \"")
                || branch.contains("head.repo.fork == false")
                || branch.contains("!github.event.pull_request.head.repo.fork")
                || branch.contains("labels.*.name")
                || branch.contains("github.actor ==");
            excludes_pr || trusts_pr
        })
    }
}

fn strip_top_level_key<'a>(trimmed: &'a str, key: &str) -> Option<&'a str> {
    let (lhs, rhs) = trimmed.split_once(':')?;
    let unquoted = lhs.trim().trim_matches('"').trim_matches('\'');
    if unquoted.eq_ignore_ascii_case(key) {
        Some(rhs)
    } else {
        None
    }
}

/// Pure deterministic static analyzer for a single workflow YAML text.
pub fn audit_workflow_yaml_str(
    file_name: &str,
    content: &str,
    findings: &mut Vec<WorkflowAuditFinding>,
) {
    let mut has_pull_request = false;
    let mut has_pull_request_target = false;
    let mut has_push = false;
    let mut has_paths_filter = false;
    let mut has_concurrency_cancel = false;
    let mut pull_request_target_line: Option<usize> = None;

    let mut in_on = false;
    let mut in_concurrency = false;
    let mut in_jobs = false;
    let mut jobs_child_indent: Option<usize> = None;
    let mut current_job: Option<ParsedJob> = None;
    let mut jobs: Vec<ParsedJob> = Vec::new();
    let mut collecting_runs_on_indent: Option<usize> = None;
    let mut collecting_if_indent: Option<usize> = None;
    let mut in_steps_indent: Option<usize> = None;

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let stripped = strip_yaml_comment(raw_line);
        let trimmed = stripped.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start_matches(' ').len();

        // Top-level keys reset section state.
        if indent == 0 {
            if let Some(job) = current_job.take() {
                jobs.push(job);
            }
            collecting_runs_on_indent = None;
            collecting_if_indent = None;
            in_steps_indent = None;
            in_on = false;
            in_concurrency = false;
            in_jobs = false;

            if let Some(rest) = strip_top_level_key(trimmed, "on") {
                in_on = true;
                let lower = rest.to_ascii_lowercase();
                if lower.contains("pull_request_target") {
                    has_pull_request_target = true;
                    pull_request_target_line = Some(line_no);
                }
                if contains_trigger_token(&lower, "pull_request") {
                    has_pull_request = true;
                }
                if contains_trigger_token(&lower, "push") {
                    has_push = true;
                }
            } else if let Some(rest) = strip_top_level_key(trimmed, "concurrency") {
                in_concurrency = true;
                let lower = rest.to_ascii_lowercase();
                if lower.contains("cancel-in-progress") && lower.contains("true") {
                    has_concurrency_cancel = true;
                }
            } else if strip_top_level_key(trimmed, "jobs").is_some() {
                in_jobs = true;
                jobs_child_indent = None;
            }
            continue;
        }

        if in_on {
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("pull_request_target:")
                || lower == "- pull_request_target"
                || lower.contains("pull_request_target")
            {
                has_pull_request_target = true;
                pull_request_target_line.get_or_insert(line_no);
            } else if lower.starts_with("pull_request:") || lower == "- pull_request" {
                has_pull_request = true;
            } else if lower.starts_with("push:") || lower == "- push" {
                has_push = true;
            }
            if lower.starts_with("paths:") || lower.starts_with("paths-ignore:") {
                has_paths_filter = true;
            }
            continue;
        }

        if in_concurrency {
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("cancel-in-progress:") && lower.contains("true") {
                has_concurrency_cancel = true;
            }
            continue;
        }

        if in_jobs {
            let job_indent = match jobs_child_indent {
                Some(ji) => ji,
                None => {
                    jobs_child_indent = Some(indent);
                    indent
                }
            };
            if indent == job_indent && trimmed.ends_with(':') && !trimmed.starts_with('-') {
                if let Some(job) = current_job.take() {
                    jobs.push(job);
                }
                collecting_runs_on_indent = None;
                collecting_if_indent = None;
                in_steps_indent = None;
                current_job = Some(ParsedJob {
                    name: trimmed.trim_end_matches(':').trim().to_owned(),
                    start_line: line_no,
                    ..ParsedJob::default()
                });
                continue;
            }

            if let Some(ref mut job) = current_job {
                let lower = trimmed.to_ascii_lowercase();
                if lower.contains("github.event.pull_request.head") || lower.contains("refs/pull/")
                {
                    job.checks_out_pr_head = true;
                }

                // Exit `steps:` block only when indentation returns to or above `steps:` with a non-sequence key.
                if let Some(steps_indent) = in_steps_indent {
                    if indent > steps_indent || (indent == steps_indent && trimmed.starts_with('-'))
                    {
                        continue;
                    } else {
                        in_steps_indent = None;
                    }
                }

                if let Some(ro_indent) = collecting_runs_on_indent {
                    if indent > ro_indent || (indent == ro_indent && trimmed.starts_with('-')) {
                        job.runs_on_lines.push(trimmed.to_owned());
                        continue;
                    } else {
                        collecting_runs_on_indent = None;
                    }
                }
                if let Some(if_indent) = collecting_if_indent {
                    if indent > if_indent {
                        job.if_lines.push(trimmed.to_owned());
                        continue;
                    } else {
                        collecting_if_indent = None;
                    }
                }

                // Direct job-level properties sit immediately inside the job block (outside `steps:`).
                if indent <= job_indent + 4 {
                    if let Some(rest) = trimmed.strip_prefix("runs-on:") {
                        let rest_t = rest.trim();
                        if !rest_t.is_empty() {
                            job.runs_on_lines.push(rest_t.to_owned());
                        }
                        collecting_runs_on_indent = Some(indent);
                    } else if let Some(rest) = trimmed.strip_prefix("if:") {
                        let rest_t = rest.trim();
                        if !rest_t.is_empty() && rest_t != ">" && rest_t != ">-" && rest_t != "|" {
                            job.if_lines.push(rest_t.to_owned());
                        }
                        collecting_if_indent = Some(indent);
                    } else if trimmed.starts_with("timeout-minutes:") {
                        job.has_timeout = true;
                    } else if trimmed.starts_with("steps:") {
                        in_steps_indent = Some(indent);
                    }
                }
            }
        }
    }

    if let Some(job) = current_job.take() {
        jobs.push(job);
    }

    let any_self_hosted = jobs.iter().any(ParsedJob::uses_self_hosted_or_runnermesh);

    // RM-WF-001 (CRITICAL): pull_request_target + self-hosted OR PR head checkout.
    if has_pull_request_target {
        for job in &jobs {
            if job.uses_self_hosted_or_runnermesh() || job.checks_out_pr_head {
                findings.push(WorkflowAuditFinding {
                    rule_id: "RM-WF-001".to_owned(),
                    severity: WorkflowAuditSeverity::Critical,
                    file: file_name.to_owned(),
                    job: Some(job.name.clone()),
                    line: Some(job.start_line),
                    message: "Workflow uses `pull_request_target` with a self-hosted runner or untrusted PR head checkout, enabling arbitrary code execution with base-repo privileges.".to_owned(),
                    remediation: "Replace `pull_request_target` with `pull_request` on GitHub-hosted runners (`ubuntu-latest`/`windows-latest`), or strictly avoid checking out PR code and self-hosted execution.".to_owned(),
                    fix_hint: Some("on:\n  pull_request:\njobs:\n  public-ci:\n    runs-on: ubuntu-latest".to_owned()),
                });
            }
        }
        if jobs.is_empty() || (!any_self_hosted && !jobs.iter().any(|j| j.checks_out_pr_head)) {
            let _ = pull_request_target_line;
        }
    }

    // RM-WF-002 (HIGH): pull_request routing to self-hosted / runnermesh-admit without trust gate.
    if has_pull_request {
        for job in &jobs {
            if job.uses_self_hosted_or_runnermesh() && !job.has_explicit_pr_trust_gate() {
                findings.push(WorkflowAuditFinding {
                    rule_id: "RM-WF-002".to_owned(),
                    severity: WorkflowAuditSeverity::High,
                    file: file_name.to_owned(),
                    job: Some(job.name.clone()),
                    line: Some(job.start_line),
                    message: "Self-hosted / `runnermesh-admit` job runs on `pull_request` without an explicit trust gate (fork PRs could execute untrusted code on your workstation).".to_owned(),
                    remediation: "Keep public fork PRs on free GitHub-hosted runners, or gate the self-hosted job with `if: github.event_name == 'push' || github.event.pull_request.head.repo.full_name == github.repository || contains(github.event.pull_request.labels.*.name, 'self-hosted-ok')`.".to_owned(),
                    fix_hint: Some(format!(
                        "jobs:\n  {}:\n    if: >-\n      github.event_name == 'push' ||\n      github.event.pull_request.head.repo.full_name == github.repository ||\n      contains(github.event.pull_request.labels.*.name, 'self-hosted-ok')",
                        job.name
                    )),
                });
            }
        }
    }

    // RM-WF-003 (MEDIUM): PR workflow missing concurrency cancel-in-progress.
    if has_pull_request && !has_concurrency_cancel {
        findings.push(WorkflowAuditFinding {
            rule_id: "RM-WF-003".to_owned(),
            severity: WorkflowAuditSeverity::Medium,
            file: file_name.to_owned(),
            job: None,
            line: None,
            message: "PR-triggered workflow does not configure `concurrency` with `cancel-in-progress: true`, risking redundant builds during rapid pushes.".to_owned(),
            remediation: "Add top-level `concurrency: { group: ci-${{ github.workflow }}-${{ github.event.pull_request.number || github.ref }}, cancel-in-progress: true }`.".to_owned(),
            fix_hint: Some("concurrency:\n  group: ci-${{ github.workflow }}-${{ github.event.pull_request.number || github.ref }}\n  cancel-in-progress: true".to_owned()),
        });
    }

    // RM-WF-004 (MEDIUM): Self-hosted / runnermesh-admit job missing timeout-minutes.
    for job in &jobs {
        if job.uses_self_hosted_or_runnermesh() && !job.has_timeout {
            findings.push(WorkflowAuditFinding {
                rule_id: "RM-WF-004".to_owned(),
                severity: WorkflowAuditSeverity::Medium,
                file: file_name.to_owned(),
                job: Some(job.name.clone()),
                line: Some(job.start_line),
                message: "Self-hosted / `runnermesh-admit` job omits `timeout-minutes`, allowing hung tests to occupy your workstation for up to 6 hours.".to_owned(),
                remediation: "Add an explicit `timeout-minutes: 30` (or appropriate bound) to every self-hosted job.".to_owned(),
                fix_hint: Some(format!("jobs:\n  {}:\n    timeout-minutes: 30", job.name)),
            });
        }
    }

    // RM-WF-005 (LOW): Push/PR workflow without paths/paths-ignore filter.
    if (has_push || has_pull_request) && any_self_hosted && !has_paths_filter {
        findings.push(WorkflowAuditFinding {
            rule_id: "RM-WF-005".to_owned(),
            severity: WorkflowAuditSeverity::Low,
            file: file_name.to_owned(),
            job: None,
            line: None,
            message: "Self-hosted workflow does not specify `paths` or `paths-ignore`, so documentation-only edits will wake self-hosted runners.".to_owned(),
            remediation: "Add `paths-ignore: ['**.md', 'docs/**', 'LICENSE']` under `push:` and `pull_request:` triggers.".to_owned(),
            fix_hint: Some("on:\n  push:\n    paths-ignore: ['**.md', 'docs/**', 'LICENSE']\n  pull_request:\n    paths-ignore: ['**.md', 'docs/**', 'LICENSE']".to_owned()),
        });
    }
}

pub fn render_workflow_audit_text(report: &WorkflowAuditReport) -> String {
    render_workflow_audit_text_with_hints(report, false)
}

pub fn render_workflow_audit_text_with_hints(
    report: &WorkflowAuditReport,
    include_fix_hints: bool,
) -> String {
    let mut lines = Vec::new();
    let status = if report.passed { "PASS" } else { "FAIL" };
    lines.push(format!(
        "Workflow audit: {status} (files={}, critical={}, high={}, medium={}, low={})",
        report.scanned_files,
        report.critical_count,
        report.high_count,
        report.medium_count,
        report.low_count
    ));
    if report.findings.is_empty() {
        lines.push("No self-hosted CI security or PR-flood issues detected.".to_owned());
    } else {
        for f in &report.findings {
            let loc = match (&f.job, f.line) {
                (Some(j), Some(l)) => format!("{} (job `{j}`, line {l})", f.file),
                (Some(j), None) => format!("{} (job `{j}`)", f.file),
                (None, Some(l)) => format!("{} (line {l})", f.file),
                (None, None) => f.file.clone(),
            };
            lines.push(format!(
                "- [{}] {} @ {}: {}",
                f.severity.as_str(),
                f.rule_id,
                loc,
                f.message
            ));
            lines.push(format!("  fix: {}", f.remediation));
            if include_fix_hints {
                if let Some(ref hint) = f.fix_hint {
                    lines.push("  patch-hint:".to_owned());
                    for hline in hint.lines() {
                        lines.push(format!("    {hline}"));
                    }
                }
            }
        }
    }
    lines.join("\n")
}

/// Built-in offline workflow template presets for `runnermesh workflow init` (v1.3).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkflowInitPreset {
    OssDualTrack,
    DemandBridge,
    All,
}

impl WorkflowInitPreset {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "oss-dual-track" => Some(Self::OssDualTrack),
            "demand-bridge" => Some(Self::DemandBridge),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OssDualTrack => "oss-dual-track",
            Self::DemandBridge => "demand-bridge",
            Self::All => "all",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WorkflowInitFileStatus {
    Created,
    Overwritten,
    SkippedExisting,
}

impl WorkflowInitFileStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "CREATED",
            Self::Overwritten => "OVERWRITTEN",
            Self::SkippedExisting => "SKIPPED_EXISTING",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowInitFileResult {
    pub file_name: String,
    pub status: WorkflowInitFileStatus,
    pub bytes: usize,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowInitReport {
    pub schema_version: u32,
    pub preset: String,
    pub files: Vec<WorkflowInitFileResult>,
}

const TEMPLATE_OSS_DUAL_TRACK: &str = r#"# Generated by `runnermesh workflow init --preset oss-dual-track`
# Dual-track OSS CI:
# - Public fork PRs run safely on free GitHub-hosted runners (`ubuntu-latest`).
# - Trusted main pushes, same-repo PRs, or maintainer-labeled PRs (`self-hosted-ok`)
#   route to RunnerMesh-admitted self-hosted runners (`runnermesh-admit`).
# Security note: review fork PR commits before adding (or keeping) `self-hosted-ok`,
# because subsequent pushes to an already-labeled PR also trigger `synchronize`.
name: RunnerMesh Dual-Track CI

on:
  push:
    branches: [main]
    paths-ignore: ['**.md', 'docs/**', 'LICENSE']
  pull_request:
    types: [opened, synchronize, reopened, labeled]
    paths-ignore: ['**.md', 'docs/**', 'LICENSE']

permissions:
  contents: read

concurrency:
  group: ci-${{ github.workflow }}-${{ github.event.pull_request.number || github.ref }}
  cancel-in-progress: true

jobs:
  public-fast-check:
    name: Public Fast Check (GitHub-hosted)
    runs-on: ubuntu-latest
    timeout-minutes: 15
    steps:
      - uses: actions/checkout@v4
      - name: Run lightweight lint and unit tests
        run: echo "Replace with your fast public lint/test command"

  trusted-self-hosted:
    name: Trusted Heavy Build (RunnerMesh)
    if: >-
      github.event_name == 'push' ||
      github.event.pull_request.head.repo.full_name == github.repository ||
      contains(github.event.pull_request.labels.*.name, 'self-hosted-ok')
    runs-on: [self-hosted, runnermesh-admit]
    timeout-minutes: 30
    steps:
      - uses: actions/checkout@v4
      - name: Run full build and integration suite
        run: echo "Replace with your heavy self-hosted build/test command"
"#;

const TEMPLATE_DEMAND_BRIDGE: &str = r#"# Generated by `runnermesh workflow init --preset demand-bridge`
# Optional lightweight queue-demand signal bridge to RunnerMesh Hub.
# Configure repository secrets `RUNNERMESH_HUB_URL` (https://...) and
# `RUNNERMESH_MANAGER_TOKEN` (manager-control scope). Hub never stores GitHub PATs.
name: RunnerMesh Demand Signal Bridge

on:
  workflow_dispatch:
    inputs:
      queued_jobs:
        description: "Bounded queued job hint (0..100)"
        required: true
        default: "1"

permissions:
  contents: read

concurrency:
  group: runnermesh-demand-${{ github.ref }}
  cancel-in-progress: true

jobs:
  signal-hub:
    name: Post Redacted Demand Hint
    runs-on: ubuntu-latest
    timeout-minutes: 5
    steps:
      - name: Post bounded demand signal to RunnerMesh Hub
        env:
          HUB_URL: ${{ secrets.RUNNERMESH_HUB_URL }}
          MANAGER_TOKEN: ${{ secrets.RUNNERMESH_MANAGER_TOKEN }}
          QUEUED_JOBS: ${{ inputs.queued_jobs }}
        run: |
          if [ -z "$HUB_URL" ] || [ -z "$MANAGER_TOKEN" ]; then
            echo "RUNNERMESH_HUB_URL or RUNNERMESH_MANAGER_TOKEN not configured; skipping."
            exit 0
          fi
          case "$HUB_URL" in
            https://*) ;;
            *)
              echo "RUNNERMESH_HUB_URL must use https://" >&2
              exit 1
              ;;
          esac
          case "$QUEUED_JOBS" in
            0|[1-9]|[1-9][0-9]|100) ;;
            *)
              echo "queued_jobs must be an integer between 0 and 100 without leading zeros" >&2
              exit 1
              ;;
          esac
          curl -fsS --max-time 15 -X POST "${HUB_URL%/}/api/v1/coordination/demand-signal" \
            -H "Authorization: Bearer ${MANAGER_TOKEN}" \
            -H "Content-Type: application/json" \
            -d "{\"schema_version\":1,\"source_id\":\"gh-demand-bridge\",\"queued_jobs\":${QUEUED_JOBS},\"ttl_secs\":300,\"capability_tags\":[]}"
"#;

fn ensure_safe_workflow_output_dir(output_dir: &Path) -> Result<(), String> {
    if output_dir.as_os_str().is_empty() {
        return Err("workflow output directory must not be empty".to_owned());
    }
    if output_dir
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("workflow output directory must not contain `..` traversal".to_owned());
    }
    let mut cur = PathBuf::new();
    for comp in output_dir.components() {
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
                    return Err(format!(
                        "refusing symlink or junction in workflow output path: {}",
                        cur.display()
                    ));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => {
                return Err(format!(
                    "failed to inspect workflow output directory: {err}"
                ))
            }
        }
    }
    fs::create_dir_all(output_dir)
        .map_err(|e| format!("failed to create workflow output directory: {e}"))?;
    let meta = fs::symlink_metadata(output_dir)
        .map_err(|e| format!("failed to verify workflow output directory: {e}"))?;
    if is_reparse_or_symlink_meta(output_dir, &meta) || !meta.file_type().is_dir() {
        return Err("workflow output path is a symlink, junction, or not a directory".to_owned());
    }
    Ok(())
}

/// Safely scaffolds RunnerMesh workflow templates into `output_dir`.
/// Never follows symlinks, never modifies unrelated workflow files, and preserves
/// existing files unless `force == true`.
pub fn init_workflow_templates(
    output_dir: &Path,
    preset: WorkflowInitPreset,
    force: bool,
) -> Result<WorkflowInitReport, String> {
    ensure_safe_workflow_output_dir(output_dir)?;

    let templates: Vec<(&'static str, &'static str)> = match preset {
        WorkflowInitPreset::OssDualTrack => {
            vec![("runnermesh-dual-track.yml", TEMPLATE_OSS_DUAL_TRACK)]
        }
        WorkflowInitPreset::DemandBridge => {
            vec![("runnermesh-demand-signal.yml", TEMPLATE_DEMAND_BRIDGE)]
        }
        WorkflowInitPreset::All => vec![
            ("runnermesh-dual-track.yml", TEMPLATE_OSS_DUAL_TRACK),
            ("runnermesh-demand-signal.yml", TEMPLATE_DEMAND_BRIDGE),
        ],
    };

    let mut files = Vec::with_capacity(templates.len());
    for (file_name, content) in templates {
        let dest = output_dir.join(file_name);
        let existed = match fs::symlink_metadata(&dest) {
            Ok(meta) => {
                if is_reparse_or_symlink_meta(&dest, &meta) {
                    return Err(format!(
                        "refusing symlink or reparse workflow file: {file_name}"
                    ));
                }
                if !meta.file_type().is_file() {
                    return Err(format!("refusing non-file destination: {file_name}"));
                }
                true
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(err) => return Err(format!("failed to inspect {file_name}: {err}")),
        };

        if existed && !force {
            files.push(WorkflowInitFileResult {
                file_name: file_name.to_owned(),
                status: WorkflowInitFileStatus::SkippedExisting,
                bytes: content.len(),
            });
            continue;
        }

        if existed {
            // Atomic replacement via sibling temp file (never follows symlink/reparse; cleans up on error).
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let tmp = output_dir.join(format!(
                ".{file_name}.rm-tmp-{}-{nonce}",
                std::process::id()
            ));
            if let Ok(meta) = fs::symlink_metadata(&tmp) {
                if is_reparse_or_symlink_meta(&tmp, &meta) {
                    return Err("refusing symlink temp file during workflow init".to_owned());
                }
                let _ = fs::remove_file(&tmp);
            }
            let write_result = (|| -> Result<(), String> {
                let mut f = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp)
                    .map_err(|e| format!("failed to open temp workflow file: {e}"))?;
                f.write_all(content.as_bytes())
                    .map_err(|e| format!("failed to write temp workflow file: {e}"))?;
                f.sync_all()
                    .map_err(|e| format!("failed to flush temp workflow file: {e}"))?;
                drop(f);
                fs::rename(&tmp, &dest)
                    .map_err(|e| format!("failed to replace workflow file {file_name}: {e}"))?;
                Ok(())
            })();
            if let Err(err) = write_result {
                let _ = fs::remove_file(&tmp);
                return Err(err);
            }
            files.push(WorkflowInitFileResult {
                file_name: file_name.to_owned(),
                status: WorkflowInitFileStatus::Overwritten,
                bytes: content.len(),
            });
        } else {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)
                .map_err(|e| format!("failed to create workflow file {file_name}: {e}"))?;
            f.write_all(content.as_bytes())
                .map_err(|e| format!("failed to write workflow file {file_name}: {e}"))?;
            f.sync_all()
                .map_err(|e| format!("failed to flush workflow file {file_name}: {e}"))?;
            files.push(WorkflowInitFileResult {
                file_name: file_name.to_owned(),
                status: WorkflowInitFileStatus::Created,
                bytes: content.len(),
            });
        }
    }

    Ok(WorkflowInitReport {
        schema_version: WORKFLOW_INIT_SCHEMA_VERSION,
        preset: preset.as_str().to_owned(),
        files,
    })
}

pub fn render_workflow_init_text(report: &WorkflowInitReport) -> String {
    let mut lines = vec![format!(
        "workflow init preset={} files={}",
        report.preset,
        report.files.len()
    )];
    for f in &report.files {
        lines.push(format!(
            "- {} [{}] ({} bytes)",
            f.file_name,
            f.status.as_str(),
            f.bytes
        ));
    }
    lines.join("\n")
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double && (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
                return &line[..i];
            }
            _ => {}
        }
    }
    line
}

fn contains_trigger_token(text: &str, token: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|part| part == token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_untrusted_pr_and_missing_flood_guards_on_self_hosted_workflow() {
        let bad_yaml = r#"
name: Unsafe OSS CI
on:
  pull_request:
jobs:
  build:
    runs-on: [self-hosted, Windows, X64, runnermesh-admit]
    steps:
      - uses: actions/checkout@v4
"#;
        let mut findings = Vec::new();
        audit_workflow_yaml_str("unsafe.yml", bad_yaml, &mut findings);
        assert!(findings.iter().any(|f| f.rule_id == "RM-WF-002"));
        assert!(findings.iter().any(|f| f.rule_id == "RM-WF-003"));
        assert!(findings.iter().any(|f| f.rule_id == "RM-WF-004"));
        assert!(findings.iter().any(|f| f.rule_id == "RM-WF-005"));
    }

    #[test]
    fn flags_critical_pull_request_target_on_self_hosted() {
        let bad_yaml = r#"
name: Critical RCE
on:
  pull_request_target:
jobs:
  run:
    runs-on: self-hosted
    timeout-minutes: 15
    steps:
      - uses: actions/checkout@v4
        with:
          ref: ${{ github.event.pull_request.head.sha }}
"#;
        let mut findings = Vec::new();
        audit_workflow_yaml_str("rce.yml", bad_yaml, &mut findings);
        assert!(findings
            .iter()
            .any(|f| f.rule_id == "RM-WF-001" && f.severity == WorkflowAuditSeverity::Critical));
    }

    #[test]
    fn dual_track_guarded_workflow_passes_cleanly_with_zero_findings() {
        let safe_yaml = r#"
name: Safe Dual-Track CI
on:
  push:
    branches: [main]
    paths-ignore: ['**.md', 'docs/**']
  pull_request:
    paths-ignore: ['**.md', 'docs/**']
concurrency:
  group: ci-${{ github.workflow }}-${{ github.event.pull_request.number || github.ref }}
  cancel-in-progress: true
jobs:
  public-fast:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
  heavy-self-hosted:
    if: >-
      github.event_name == 'push' ||
      github.event.pull_request.head.repo.full_name == github.repository ||
      contains(github.event.pull_request.labels.*.name, 'self-hosted-ok')
    runs-on:
      - self-hosted
      - Windows
      - X64
      - runnermesh-admit
    timeout-minutes: 30
    steps:
      - uses: actions/checkout@v4
"#;
        let mut findings = Vec::new();
        audit_workflow_yaml_str("safe.yml", safe_yaml, &mut findings);
        assert!(
            findings.is_empty(),
            "expected zero findings for safe dual-track workflow, got: {findings:?}"
        );
    }

    #[test]
    fn catches_zero_indented_runs_on_quoted_on_step_bleed_and_unguarded_disjunction() {
        let tricky_yaml = r#"
name: Tricky YAML
"on":
  pull_request:
    paths-ignore: ['**.md']
concurrency: { group: ci-tricky, cancel-in-progress: true }
jobs:
  build:
    runs-on:
    - self-hosted
    - runnermesh-admit
    steps:
    - name: Misleading step
      if: github.event_name == 'push'
      timeout-minutes: 10
      run: echo hi
"#;
        let mut findings = Vec::new();
        audit_workflow_yaml_str("tricky.yml", tricky_yaml, &mut findings);
        assert!(
            findings.iter().any(|f| f.rule_id == "RM-WF-002"),
            "must catch zero-indented runs-on and ignore step-level if: {findings:?}"
        );
        assert!(
            findings.iter().any(|f| f.rule_id == "RM-WF-004"),
            "must ignore step-level timeout-minutes: {findings:?}"
        );
        assert!(
            !findings.iter().any(|f| f.rule_id == "RM-WF-003"),
            "must accept inline concurrency cancel-in-progress: true: {findings:?}"
        );

        let unguarded_or = r#"
name: Bad Disjunction
on: [push, pull_request]
concurrency: { group: x, cancel-in-progress: true }
jobs:
  build:
    if: github.event_name == 'push' || github.event_name == 'pull_request'
    runs-on: self-hosted
    timeout-minutes: 15
    steps:
      - run: echo hi
"#;
        let mut findings2 = Vec::new();
        audit_workflow_yaml_str("bad-or.yml", unguarded_or, &mut findings2);
        assert!(
            findings2.iter().any(|f| f.rule_id == "RM-WF-002"),
            "must reject unguarded `|| pull_request` disjunction: {findings2:?}"
        );
    }

    #[test]
    fn generated_workflow_templates_pass_audit_with_zero_findings_and_preserve_existing() {
        let mut f1 = Vec::new();
        audit_workflow_yaml_str(
            "runnermesh-dual-track.yml",
            TEMPLATE_OSS_DUAL_TRACK,
            &mut f1,
        );
        assert!(
            f1.is_empty(),
            "generated oss-dual-track template must pass audit cleanly, got: {f1:?}"
        );

        let mut f2 = Vec::new();
        audit_workflow_yaml_str(
            "runnermesh-demand-signal.yml",
            TEMPLATE_DEMAND_BRIDGE,
            &mut f2,
        );
        assert!(
            f2.is_empty(),
            "generated demand-bridge template must pass audit cleanly, got: {f2:?}"
        );

        let dir = std::env::temp_dir().join(format!(
            "rm-wf-init-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        let first = init_workflow_templates(&dir, WorkflowInitPreset::All, false).unwrap();
        assert_eq!(first.files.len(), 2);
        assert!(first
            .files
            .iter()
            .all(|f| f.status == WorkflowInitFileStatus::Created));

        let audit = audit_workflow_path(&dir).unwrap();
        assert!(audit.passed && audit.findings.is_empty());

        // Second run without --force skips existing files cleanly.
        let second = init_workflow_templates(&dir, WorkflowInitPreset::All, false).unwrap();
        assert!(second
            .files
            .iter()
            .all(|f| f.status == WorkflowInitFileStatus::SkippedExisting));

        // With --force replaces cleanly.
        let third = init_workflow_templates(&dir, WorkflowInitPreset::OssDualTrack, true).unwrap();
        assert_eq!(third.files.len(), 1);
        assert_eq!(third.files[0].status, WorkflowInitFileStatus::Overwritten);

        // Text rendering with fix hints includes patch-hint snippets.
        let mut bad = Vec::new();
        audit_workflow_yaml_str(
            "bad.yml",
            "on:\n  pull_request:\njobs:\n  b:\n    runs-on: [self-hosted, runnermesh-admit]\n",
            &mut bad,
        );
        let rep = WorkflowAuditReport {
            schema_version: WORKFLOW_AUDIT_SCHEMA_VERSION,
            scanned_files: 1,
            passed: false,
            critical_count: 0,
            high_count: 1,
            medium_count: 2,
            low_count: 1,
            findings: bad,
        };
        let with_hints = render_workflow_audit_text_with_hints(&rep, true);
        assert!(with_hints.contains("patch-hint:"));
        assert!(with_hints.contains("timeout-minutes: 30"));

        #[cfg(windows)]
        {
            let j_real = dir.join("j-real");
            let j_link = dir.join("j-link");
            fs::create_dir_all(&j_real).unwrap();
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&j_link)
                .arg(&j_real)
                .status()
                .expect("spawn mklink /J");
            if status.success() {
                assert!(
                    init_workflow_templates(&j_link, WorkflowInitPreset::OssDualTrack, false)
                        .is_err(),
                    "workflow init must refuse Windows NTFS junction output_dir"
                );
                assert!(
                    audit_workflow_path(&j_link).is_err(),
                    "workflow audit must refuse Windows NTFS junction path"
                );
                let _ = std::process::Command::new("cmd")
                    .args(["/C", "rmdir"])
                    .arg(&j_link)
                    .status();
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
