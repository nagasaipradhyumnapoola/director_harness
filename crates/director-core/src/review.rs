//! Built-in code review stage (ADR-013).
//!
//! After the agent finishes and the acceptance checks pass, a reviewer model
//! reads the run's diff the way a review bot on a pull request would: it may
//! open files and search the repository (read-only), then submits structured
//! findings. Blocking findings (critical or major) go back to the agent as a
//! repair round, the same way failed checks do.
//!
//! The reviewer never decides `VERIFIED`: that stays with deterministic
//! checks. In `blocking` mode, unresolved blocking findings hold the run at
//! `PARTIALLY_VERIFIED`.

use std::fmt::Write as _;

use director_contracts::{
    CriterionStatus, ReviewFinding, ReviewReport, Severity, ToolSpec, Usage, WorkspaceVersion,
};
use director_tools::{Toolbox, WorkspaceDiff, workspace_diff};
use serde::Serialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    judge::{self, Ask},
    kernel::Kernel,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewMode {
    Off,
    /// Findings trigger repair rounds; leftovers are reported, state unchanged.
    #[default]
    Advisory,
    /// As advisory, and unresolved blocking findings cap the run below VERIFIED.
    Blocking,
}

/// Largest diff sent to the reviewer, in bytes.
pub const MAX_DIFF_BYTES: usize = 80_000;

macro_rules! review_rules {
    () => {
        "\
You are Director's code reviewer. You review one change, made by a coding agent, the way a careful senior engineer reviews a pull request.

Look for, in order of importance:
1. Bugs: wrong logic, broken edge cases, crashes, off-by-one, bad error handling, races.
2. The task: does the change actually do what was asked, completely? Anything missing?
3. Security: injection, path traversal, secrets, unsafe input handling.
4. Regressions: behaviour the change breaks for existing callers or tests.
5. Tests: is new behaviour covered where the project has tests?

Rules:
- Read the diff first. Open files and search the repository to check context before claiming a bug. Do not guess.
- Report only real problems you can point to. No praise, no restating the diff.
- Severity: critical = breaks the task, loses data or opens a security hole; major = a real bug or missed requirement; minor = worth fixing but not wrong; nit = style.
- Do not flag style unless it hides a bug. Formatting is never major.
- Give file and line (line numbers of the new file) when you can, and a concrete suggestion."
    };
}

pub const REVIEW_SYSTEM_PROMPT: &str = concat!(
    review_rules!(),
    "\n- Finish by calling submit_review exactly once. An empty findings list is a valid review."
);

/// For agent CLIs, which have their own tools and answer in text.
const AGENT_REVIEW_PROMPT: &str = concat!(
    review_rules!(),
    "\n- You are in read-only mode. Do not change, create or delete any file.",
    "\n- End your reply with one JSON object and nothing after it:",
    "\n  {\"summary\": \"two or three sentences\", \"findings\": [{\"severity\": \"critical|major|minor|nit\", \
     \"file\": \"path\", \"line\": 1, \"title\": \"...\", \"detail\": \"...\", \"suggestion\": \"...\"}]}",
    "\n  An empty findings list is a valid review."
);

pub use crate::judge::{AgentReviewer, ReviewSettings, Reviewer};

/// A finished review. `workspace_changed` is set when an agent reviewer
/// changed files despite its read-only mode; the run must then treat its
/// evidence as stale.
pub struct ReviewOutcome {
    pub report: ReviewReport,
    pub workspace_changed: bool,
}

/// A review that could not run, recorded so blocking mode can hold the run.
pub fn not_run(kernel: &Kernel, reviewer: &str, why: &str) -> ReviewReport {
    ReviewReport {
        reviewer: reviewer.to_owned(),
        workspace_version: kernel.workspace_version(),
        summary: String::new(),
        findings: Vec::new(),
        diff_bytes: 0,
        truncated: false,
        usage: Usage::default(),
        error: Some(why.to_owned()),
    }
}

fn submit_tool() -> ToolSpec {
    ToolSpec {
        name: "submit_review".into(),
        description: "Submit the review. Call once, at the end.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "summary": {"type": "string", "description": "Two or three sentences on the change and its risk."},
                "findings": {"type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "severity": {"type": "string", "enum": ["critical", "major", "minor", "nit"]},
                        "file": {"type": "string"},
                        "line": {"type": "integer", "minimum": 1},
                        "title": {"type": "string"},
                        "detail": {"type": "string"},
                        "suggestion": {"type": "string"}
                    },
                    "required": ["severity", "title"]
                }}
            },
            "required": ["summary", "findings"]
        }),
    }
}

/// Reviews everything that changed since `base`. Never fails the run: a
/// review that cannot finish comes back with `error` set.
pub async fn review(
    kernel: &Kernel,
    toolbox: &Toolbox,
    reviewer: &Reviewer<'_>,
    base: &str,
    settings: ReviewSettings,
    cancel: &CancellationToken,
) -> ReviewOutcome {
    let mut report = not_run(kernel, &reviewer.name(), "");
    report.error = None;
    let unchanged = |report| ReviewOutcome {
        report,
        workspace_changed: false,
    };
    let diff = match workspace_diff(toolbox.workspace().root(), base, MAX_DIFF_BYTES).await {
        Ok(d) => d,
        Err(e) => {
            report.error = Some(format!("could not diff the workspace: {e}"));
            return unchanged(report);
        }
    };
    report.diff_bytes = diff.bytes;
    report.truncated = diff.truncated;
    if diff.files.is_empty() && diff.hidden.is_empty() {
        if kernel.workspace_version() == WorkspaceVersion::default() {
            "No changes to review.".clone_into(&mut report.summary);
        } else {
            // Files changed during the run, yet git shows nothing: the change
            // may be hidden by ignore rules, or be ignored build output only.
            report.error = Some(
                "the workspace changed but git shows no change to review \
                 (ignored files only?)"
                    .into(),
            );
        }
        return unchanged(report);
    }

    let q = Ask {
        system: REVIEW_SYSTEM_PROMPT,
        agent_preamble: AGENT_REVIEW_PROMPT,
        prompt: review_prompt(kernel, &diff),
        submit: submit_tool(),
        key: "findings",
        role: "reviewer",
    };
    let answer = judge::ask(kernel, toolbox, reviewer, &q, settings, cancel).await;
    report.usage = answer.usage;
    match answer.value {
        Ok(v) => {
            let (summary, findings) = parse_submission(&v);
            report.summary = summary;
            report.findings = findings;
        }
        Err(e) => report.error = Some(e),
    }
    ReviewOutcome {
        report,
        workspace_changed: answer.workspace_changed,
    }
}

fn review_prompt(kernel: &Kernel, diff: &WorkspaceDiff) -> String {
    let goal = kernel.goal();
    let mut p = format!("Task given to the agent:\n{}\n", goal.user_objective.trim());
    let checks: Vec<_> = goal
        .acceptance_criteria
        .iter()
        .filter_map(|c| {
            c.check_command
                .as_deref()
                .map(|cmd| (cmd, c.status == CriterionStatus::Passed))
        })
        .collect();
    if !checks.is_empty() {
        p.push_str("\nAcceptance checks (run by Director, not by you):\n");
        for (cmd, passed) in checks {
            let _ = writeln!(
                p,
                "- `{cmd}`: {}",
                if passed { "passed" } else { "not passed" }
            );
        }
        p.push_str("Passing checks do not prove the change is correct; review it anyway.\n");
    }
    let _ = write!(
        p,
        "\nChanged files: {}\n\n```diff\n{}\n```\n",
        diff.files.join(", "),
        diff.text.trim_end()
    );
    if diff.truncated {
        p.push_str("\nThe diff was cut to fit. Read the remaining files before judging them.\n");
    }
    if !diff.hidden.is_empty() {
        let _ = write!(
            p,
            "\nAlso changed, not shown because they look like secret files: {}.\n\
             If the task did not call for changing them, report it.\n",
            diff.hidden.join(", ")
        );
    }
    p
}

/// Reads a `submit_review` payload leniently: unknown severities count as
/// minor, findings without a title are dropped.
fn parse_submission(v: &Value) -> (String, Vec<ReviewFinding>) {
    let summary = v["summary"].as_str().unwrap_or_default().trim().to_owned();
    let findings = v["findings"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|f| {
            let title = f["title"].as_str()?.trim();
            if title.is_empty() {
                return None;
            }
            let text = |k: &str| {
                f[k].as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            };
            Some(ReviewFinding {
                severity: f["severity"]
                    .as_str()
                    .and_then(Severity::parse)
                    .unwrap_or(Severity::Minor),
                file: text("file"),
                line: f["line"].as_u64().and_then(|n| u32::try_from(n).ok()),
                title: title.to_owned(),
                detail: text("detail").unwrap_or_default(),
                suggestion: text("suggestion"),
            })
        })
        .collect();
    (summary, findings)
}

/// The repair message for an agent after a review with blocking findings.
pub fn repair_prompt(report: &ReviewReport) -> String {
    let mut p = String::from(
        "Director's code review of your change found problems. Fix each blocking issue below, \
         then finish again. If a finding is wrong, leave that code as it is and explain why in \
         your finish summary.\n",
    );
    let fmt = |p: &mut String, n: usize, f: &ReviewFinding| {
        let place = match (&f.file, f.line) {
            (Some(file), Some(line)) => format!(" {file}:{line}"),
            (Some(file), None) => format!(" {file}"),
            _ => String::new(),
        };
        let sev = serde_json::to_value(f.severity)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let _ = write!(p, "\n{n}. [{sev}]{place}: {}\n", f.title);
        if !f.detail.is_empty() {
            let _ = writeln!(p, "   {}", f.detail);
        }
        if let Some(s) = &f.suggestion {
            let _ = writeln!(p, "   Suggestion: {s}");
        }
    };
    for (i, f) in report.blocking().enumerate() {
        fmt(&mut p, i + 1, f);
    }
    let optional: Vec<_> = report
        .findings
        .iter()
        .filter(|f| !f.severity.is_blocking())
        .collect();
    if !optional.is_empty() {
        p.push_str("\nAlso raised (optional):\n");
        for (i, f) in optional.into_iter().enumerate() {
            fmt(&mut p, i + 1, f);
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lenient_submissions() {
        let v = json!({"summary": " ok ", "findings": [
            {"severity": "HIGH", "file": "a.py", "line": 3, "title": "Off by one", "detail": "x"},
            {"severity": "weird", "title": "Odd"},
            {"severity": "major", "title": "  "}
        ]});
        let (summary, f) = parse_submission(&v);
        assert_eq!(summary, "ok");
        assert_eq!(f.len(), 2);
        assert_eq!(
            (f[0].severity, f[0].line, f[1].severity),
            (Severity::Major, Some(3), Severity::Minor)
        );
    }

    #[test]
    fn finds_json_in_prose() {
        let v = crate::judge::json_in_text(
            "Here you go: {\"summary\":\"s\",\"findings\":[]} thanks",
            "findings",
        )
        .expect("json");
        assert_eq!(v["summary"], "s");
        assert!(crate::judge::json_in_text("no json", "findings").is_none());
        // Braces earlier in the answer, e.g. in a code snippet, are skipped.
        let v = crate::judge::json_in_text(
            "In `fn f() { x }` the bug is...\n```json\n{\"summary\":\"t\",\"findings\":[{\"severity\":\"major\",\"title\":\"x\"}]}\n```",
            "findings",
        )
        .expect("json");
        assert_eq!(v["summary"], "t");
    }

    #[test]
    fn repair_prompt_lists_blocking_first() {
        let f = |severity, title: &str| ReviewFinding {
            severity,
            file: Some("calc.py".into()),
            line: Some(2),
            title: title.into(),
            detail: String::new(),
            suggestion: None,
        };
        let report = ReviewReport {
            reviewer: "m".into(),
            workspace_version: director_contracts::WorkspaceVersion::default(),
            summary: String::new(),
            findings: vec![f(Severity::Nit, "naming"), f(Severity::Major, "wrong sign")],
            diff_bytes: 0,
            truncated: false,
            usage: Usage::default(),
            error: None,
        };
        let p = repair_prompt(&report);
        assert!(p.find("wrong sign") < p.find("naming"));
        assert!(p.contains("[major] calc.py:2: wrong sign"));
    }
}
