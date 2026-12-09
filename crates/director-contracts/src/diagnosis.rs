//! Diagnosis records (spec §23–25): what failed, where it seems to come
//! from, how sure Director is, and how it was resolved.
//!
//! Everything here is derived from observable execution: check output,
//! evidence, diffs and tool calls. Nothing claims to know a model's
//! reasoning.

use serde::{Deserialize, Serialize};

use crate::{CriterionId, EvidenceId, FailureId, TaskId, WorkspaceVersion};

/// One frame of a stack trace.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StackFrame {
    /// Workspace-relative with `/` separators when the file is in the
    /// workspace; as printed otherwise.
    pub path: String,
    pub line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    /// The file is part of the project: in the workspace, and not a
    /// dependency (`site-packages`, `node_modules`, a virtualenv...).
    pub in_project: bool,
}

/// One failure found in a check's output: a traceback, a panic, a failed
/// test. Frames go from the outermost call to the innermost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceFailure {
    /// The error line, e.g. `TypeError: can only concatenate str (not "int") to str`.
    pub symptom: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_type: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<StackFrame>,
}

impl TraceFailure {
    /// The innermost frame inside the project: where the failure surfaced
    /// in the project's own code.
    pub fn innermost_project_frame(&self) -> Option<&StackFrame> {
        self.frames.iter().rev().find(|f| f.in_project)
    }
}

/// How well a hypothesis is supported (spec §24). Only evidence moves it
/// up; a model's explanation never does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Unresolved,
    Probable,
    StronglySupported,
    /// A fix at the hypothesised origin made the failing checks pass.
    Confirmed,
}

/// Where the underlying problem lies (spec §25), for the categories
/// Director can observe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Attribution {
    /// The project's code is wrong.
    ImplementationDefect,
    /// A dependency is missing or broken.
    DependencyFailure,
    /// The environment: a missing command, a timeout, the machine.
    EnvironmentFailure,
    /// The check itself: flaky, or its definition was changed.
    VerificationFailure,
    /// The evaluator found a requirement not met.
    MissingRequirement,
    Unknown,
}

/// A place in the code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
}

impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.path)?;
        if let Some(l) = self.line {
            write!(f, ":{l}")?;
        }
        if let Some(func) = &self.function {
            write!(f, " in `{func}`")?;
        }
        Ok(())
    }
}

/// A causal hypothesis with what supports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hypothesis {
    pub statement: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    pub attribution: Attribution,
    pub confidence: Confidence,
    /// Observations that support it, in words.
    #[serde(default)]
    pub support: Vec<String>,
}

/// A compact record of one diagnosed failure (spec §25).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureRecord {
    pub schema_version: u32,
    pub id: FailureId,
    pub task_id: TaskId,
    /// The repair round it was found in (1 = after the first attempt).
    pub round: u32,
    pub workspace_version: WorkspaceVersion,
    pub criterion_ids: Vec<CriterionId>,
    pub evidence_ids: Vec<EvidenceId>,
    /// What was observed, e.g. the error line.
    pub symptom: String,
    /// Whether running the failing checks again failed the same way.
    #[serde(default)]
    pub reproduced: Option<bool>,
    /// Best first.
    pub hypotheses: Vec<Hypothesis>,
    /// Stable across rounds for the same failure, to detect repeats.
    pub signature: String,
}

/// How a failure ended (spec §25: correction, verification, prevention).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureResolution {
    pub failure_id: FailureId,
    /// Files changed between the diagnosis and the passing checks.
    pub correction_paths: Vec<String>,
    /// The correction changed the hypothesised origin.
    pub touched_origin: bool,
    /// The failing checks pass on fresh evidence.
    pub verified: bool,
    /// The leading hypothesis's confidence after the outcome.
    pub confidence: Confidence,
    /// One line to keep for next time.
    pub lesson: String,
}
