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

use std::{fmt::Write as _, path::PathBuf, time::Duration};

use director_agents::{AgentInvocation, AgentPermissions, AgentSpec};
use director_contracts::{
    CriterionStatus, InvocationId, Pricing, ReviewFinding, ReviewReport, Severity, ToolCall,
    ToolSpec, ToolStatus, Usage, WorkspaceVersion,
};
use director_providers::{Block, Message, ModelProvider, ModelRequest, Role};
use director_tools::{Toolbox, WorkspaceDiff, workspace_diff};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::kernel::Kernel;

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
/// Model calls one review may use (reads plus the final submission).
const MAX_ROUNDS: usize = 10;
const READ_ONLY_TOOLS: &[&str] = &["read_file", "list_dir", "search"];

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

/// Who reviews: a model through Director's own loop, or an agent CLI the
/// user already has (in its read-only mode).
pub enum Reviewer<'a> {
    Model(&'a dyn ModelProvider),
    Agent(AgentReviewer),
}

pub struct AgentReviewer {
    pub spec: &'static AgentSpec,
    pub exe: PathBuf,
    pub model: Option<String>,
    /// Upper bound for one review; the run's wall-time budget can lower it.
    pub timeout: Duration,
}

impl Reviewer<'_> {
    pub fn name(&self) -> String {
        match self {
            Self::Model(p) => p.model_ref().to_owned(),
            Self::Agent(a) => match &a.model {
                Some(m) => format!("agent/{}/{m}", a.spec.id),
                None => format!("agent/{}", a.spec.id),
            },
        }
    }
}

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

/// Settings for one review.
#[derive(Debug, Clone, Copy)]
pub struct ReviewSettings {
    pub max_output_tokens: u32,
    pub pricing: Option<Pricing>,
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

    match reviewer {
        Reviewer::Model(p) => {
            unchanged(model_review(kernel, toolbox, *p, &diff, settings, cancel, report).await)
        }
        Reviewer::Agent(a) => agent_review(kernel, toolbox, a, base, &diff, cancel, report).await,
    }
}

/// Director's own loop: read-only tools, then `submit_review`.
async fn model_review(
    kernel: &Kernel,
    toolbox: &Toolbox,
    provider: &dyn ModelProvider,
    diff: &WorkspaceDiff,
    settings: ReviewSettings,
    cancel: &CancellationToken,
    mut report: ReviewReport,
) -> ReviewReport {
    // The reviewer reads through a toolbox that refuses secret-looking files.
    let reader = toolbox.hiding_secrets();
    let mut tools: Vec<ToolSpec> = Toolbox::specs()
        .into_iter()
        .filter(|t| READ_ONLY_TOOLS.contains(&t.name.as_str()))
        .collect();
    tools.push(submit_tool());
    let mut conversation = vec![Message::user_text(review_prompt(kernel, diff))];

    for round in 0..MAX_ROUNDS {
        if cancel.is_cancelled() {
            report.error = Some("cancelled".into());
            return report;
        }
        if out_of_budget(kernel, &report.usage) {
            report.error = Some("budget exhausted before the review finished".into());
            return report;
        }
        if round == MAX_ROUNDS - 1 {
            conversation.push(Message::user_text(
                "Out of reading rounds. Call submit_review now with what you have.",
            ));
        }
        let req = ModelRequest {
            system: REVIEW_SYSTEM_PROMPT.to_owned(),
            messages: conversation.clone(),
            tools: tools.clone(),
            max_output_tokens: settings.max_output_tokens,
        };
        let resp = tokio::select! {
            r = provider.complete(&req) => r,
            () = cancel.cancelled() => {
                report.error = Some("cancelled".into());
                return report;
            }
        };
        let resp = match resp {
            Ok(r) => r,
            Err(e) => {
                report.error = Some(format!("reviewer call failed: {e}"));
                return report;
            }
        };
        let mut usage = resp.usage;
        if let Some(p) = settings.pricing {
            usage.cost_usd_estimate = p.cost(&usage);
        }
        report.usage.add(&usage);
        conversation.push(resp.to_message());

        if let Some(tc) = resp.tool_calls.iter().find(|t| t.name == "submit_review") {
            let (summary, findings) = parse_submission(&tc.args);
            report.summary = summary;
            report.findings = findings;
            return report;
        }
        if resp.tool_calls.is_empty() {
            // Some models answer in text; accept a JSON object if there is one.
            if let Some(v) = json_in_text(&resp.text) {
                let (summary, findings) = parse_submission(&v);
                report.summary = summary;
                report.findings = findings;
                return report;
            }
            conversation.push(Message::user_text(
                "Call submit_review with your findings (an empty list is fine).",
            ));
            continue;
        }

        let mut results = Vec::with_capacity(resp.tool_calls.len());
        for tc in &resp.tool_calls {
            let content = if READ_ONLY_TOOLS.contains(&tc.name.as_str()) {
                let call = ToolCall {
                    id: InvocationId::new(),
                    provider_call_id: tc.id.clone(),
                    name: tc.name.clone(),
                    args: tc.args.clone(),
                };
                let obs = reader.execute(&call).await;
                (obs.summary, obs.status != ToolStatus::Ok)
            } else {
                (
                    format!("`{}` is not available to the reviewer", tc.name),
                    true,
                )
            };
            results.push(Block::ToolResult {
                id: tc.id.clone(),
                name: tc.name.clone(),
                content: content.0,
                is_error: content.1,
            });
        }
        conversation.push(Message {
            role: Role::User,
            content: results,
        });
    }
    report.error = Some("reviewer never submitted a review".into());
    report
}

/// An agent CLI in its read-only mode reviews the same diff and answers with
/// a JSON object. Its own "read-only" is not trusted: the workspace is
/// diffed again afterwards.
async fn agent_review(
    kernel: &Kernel,
    toolbox: &Toolbox,
    a: &AgentReviewer,
    base: &str,
    diff: &WorkspaceDiff,
    cancel: &CancellationToken,
    mut report: ReviewReport,
) -> ReviewOutcome {
    let root = toolbox.workspace().root();
    let prompt = format!("{AGENT_REVIEW_PROMPT}\n\n{}", review_prompt(kernel, diff));
    let timeout = kernel
        .budget()
        .remaining()
        .max_wall_ms
        .map_or(a.timeout, |ms| a.timeout.min(Duration::from_millis(ms)));
    let inv = AgentInvocation {
        prompt: &prompt,
        model: a.model.as_deref(),
        permissions: AgentPermissions::ReadOnly,
        timeout,
    };
    let (lines, _ignored) = mpsc::unbounded_channel();
    let run = director_agents::run(a.spec, &a.exe, root, &inv, lines);
    let outcome = tokio::select! {
        r = run => r,
        () = cancel.cancelled() => Err(director_agents::AgentError::Spawn(a.spec.id, "cancelled".into())),
    };

    let workspace_changed = match workspace_diff(root, base, MAX_DIFF_BYTES).await {
        Ok(after) => after != *diff,
        Err(_) => true, // cannot tell, so assume the worst
    };
    let fail = |mut report: ReviewReport, why: String| {
        report.error = Some(why);
        ReviewOutcome {
            report,
            workspace_changed,
        }
    };
    let out = match outcome {
        Ok(o) => o,
        Err(e) => return fail(report, e.to_string()),
    };
    report.usage.add(&out.usage);
    if workspace_changed {
        return fail(
            report,
            "the reviewer changed the workspace in read-only mode; its review is not used".into(),
        );
    }
    if out.timed_out {
        return fail(report, "the reviewer timed out".into());
    }
    if out.exit_code != Some(0) {
        let (tail, _) = director_tools::bound(out.stderr_tail.trim(), 300);
        return fail(
            report,
            format!("the reviewer exited with {:?}: {tail}", out.exit_code),
        );
    }
    let Some(v) = json_in_text(&out.final_text) else {
        return fail(report, "the reviewer's answer had no JSON review".into());
    };
    let (summary, findings) = parse_submission(&v);
    report.summary = summary;
    report.findings = findings;
    ReviewOutcome {
        report,
        workspace_changed: false,
    }
}

/// The review is charged to the run only once it ends; until then its
/// spending is counted here so it cannot run past the run's limits.
fn out_of_budget(kernel: &Kernel, spent: &Usage) -> bool {
    if kernel.budget().exhausted().is_some() {
        return true;
    }
    let left = kernel.budget().remaining();
    left.max_model_calls.is_some_and(|n| spent.model_calls >= n)
        || left.max_tokens.is_some_and(|n| spent.total_tokens() >= n)
        || left
            .max_cost_usd
            .is_some_and(|c| spent.cost_usd_estimate >= c)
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

/// Finds the review object in a text answer: the first `{` from which the
/// rest of the text, up to the last `}`, parses as an object with
/// `findings`. Braces in prose or code before it are skipped.
fn json_in_text(text: &str) -> Option<Value> {
    let end = text.rfind('}')?;
    text.char_indices()
        .filter(|&(i, c)| c == '{' && i < end)
        .find_map(|(i, _)| {
            serde_json::from_str::<Value>(&text[i..=end])
                .ok()
                .filter(|v| v.get("findings").is_some_and(Value::is_array))
        })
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
        let v =
            json_in_text("Here you go: {\"summary\":\"s\",\"findings\":[]} thanks").expect("json");
        assert_eq!(v["summary"], "s");
        assert!(json_in_text("no json").is_none());
        // Braces earlier in the answer, e.g. in a code snippet, are skipped.
        let v = json_in_text(
            "In `fn f() { x }` the bug is...\n```json\n{\"summary\":\"t\",\"findings\":[{\"severity\":\"major\",\"title\":\"x\"}]}\n```",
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
