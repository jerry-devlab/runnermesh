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
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

pub const WORKFLOW_AUDIT_SCHEMA_VERSION: u32 = 1;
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

/// Audits either a single workflow YAML file or a directory of `.yml`/`.yaml` files.
/// Refuses symlinks and reads strictly bounded bytes (`<= 512 KiB`) per file.
pub fn audit_workflow_path(target: &Path) -> Result<WorkflowAuditReport, String> {
    let target_meta = fs::symlink_metadata(target).map_err(|e| {
        format!(
            "workflow path cannot be inspected {}: {e}",
            target.display()
        )
    })?;
    if target_meta.file_type().is_symlink() {
        return Err(format!(
            "refusing to follow symlink workflow path: {}",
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
                if ft.is_symlink() {
                    return Err(format!(
                        "refusing to follow symlink workflow file: {}",
                        path.display()
                    ));
                }
                if ft.is_file() {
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
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(format!(
                "refusing non-regular or symlink workflow file: {}",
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
        });
    }
}

pub fn render_workflow_audit_text(report: &WorkflowAuditReport) -> String {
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
        }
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
}
