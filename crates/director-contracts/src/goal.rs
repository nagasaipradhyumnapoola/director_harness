//! Goal Contract, acceptance criteria and evidence (spec §14, §20).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::{CriterionId, EvidenceId, GoalId, TaskId};

/// Monotonic version of the workspace contents as seen by the kernel.
///
/// Every mutating tool call bumps it. Evidence records the version it checked;
/// evidence from an older version is stale and cannot satisfy the gate.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct WorkspaceVersion(pub u64);

impl WorkspaceVersion {
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationMethod {
    /// A command whose exit status decides the result.
    Deterministic,
    /// A model judgement (never sufficient alone for mandatory criteria; Phase 2+).
    Model,
    /// A person decides.
    Human,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CriterionStatus {
    #[default]
    NotEvaluated,
    Passed,
    Failed,
    Inconclusive,
    Blocked,
    NeedsHuman,
    /// Explicitly waived by the user. Not the same as passed.
    Waived,
}

/// What a criterion is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CriterionKind {
    /// Proves the requested change: expected to fail before the work and
    /// pass after it.
    #[default]
    Acceptance,
    /// Guards what already worked (spec §21 "Regression"): expected to pass
    /// before and after. It can never prove the change on its own.
    Regression,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AcceptanceCriterion {
    pub id: CriterionId,
    pub expected_behavior: String,
    pub verification_method: VerificationMethod,
    /// Command run for deterministic criteria (exit status 0 = pass).
    pub check_command: Option<String>,
    pub mandatory: bool,
    pub status: CriterionStatus,
    pub evidence_ids: Vec<EvidenceId>,
    #[serde(default)]
    pub kind: CriterionKind,
}

impl AcceptanceCriterion {
    pub fn deterministic(expected_behavior: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            id: CriterionId::new(),
            expected_behavior: expected_behavior.into(),
            verification_method: VerificationMethod::Deterministic,
            check_command: Some(command.into()),
            mandatory: true,
            status: CriterionStatus::NotEvaluated,
            evidence_ids: Vec::new(),
            kind: CriterionKind::Acceptance,
        }
    }

    /// A requirement no command can check, judged by an independent
    /// evaluator that reads the change (spec §20).
    pub fn requirement(expected_behavior: impl Into<String>) -> Self {
        Self {
            verification_method: VerificationMethod::Model,
            check_command: None,
            ..Self::deterministic(expected_behavior, String::new())
        }
    }

    /// A check that must keep passing, e.g. the existing test suite.
    pub fn regression(expected_behavior: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            kind: CriterionKind::Regression,
            ..Self::deterministic(expected_behavior, command)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalContract {
    pub schema_version: u32,
    pub id: GoalId,
    pub version: u32,
    pub user_objective: String,
    pub required_outcomes: Vec<String>,
    pub prohibited_changes: Vec<String>,
    pub acceptance_criteria: Vec<AcceptanceCriterion>,
    pub approved_assumptions: Vec<String>,
    pub unresolved_uncertainties: Vec<String>,
    /// Files or directories that define how the work is checked (tests,
    /// fixtures, check scripts). The implementer may not change them; if it
    /// does, the run cannot be verified (spec §20).
    #[serde(default)]
    pub protected_paths: Vec<String>,
    /// Trusted project rules (from `.director/policies`): pinned into every
    /// context and never trimmed (spec §29, §33).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<String>,
}

impl GoalContract {
    pub fn from_objective(
        objective: impl Into<String>,
        criteria: Vec<AcceptanceCriterion>,
    ) -> Self {
        Self {
            schema_version: crate::SCHEMA_VERSION,
            id: GoalId::new(),
            version: 1,
            user_objective: objective.into(),
            required_outcomes: Vec::new(),
            prohibited_changes: Vec::new(),
            acceptance_criteria: criteria,
            approved_assumptions: Vec::new(),
            unresolved_uncertainties: Vec::new(),
            protected_paths: Vec::new(),
            constraints: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceRecord {
    pub schema_version: u32,
    pub id: EvidenceId,
    pub task_id: TaskId,
    pub criterion_id: CriterionId,
    pub evaluated_version: WorkspaceVersion,
    pub method: VerificationMethod,
    pub executed_at: DateTime<Utc>,
    /// What was run, e.g. the check command.
    pub procedure: String,
    /// Bounded excerpt of what was observed (exit code, output tail).
    pub observed_result: String,
    pub status: CriterionStatus,
    pub limitations: Vec<String>,
    /// SHA-256 of the workspace contents the evaluator saw (spec §22). The
    /// gate counts the evidence only while the workspace still has this
    /// digest. Older records without one are never fresh.
    #[serde(default)]
    pub content_digest: Option<String>,
    /// Identity of the evaluator: the criterion, its method and its command.
    /// Changing what is checked invalidates the evidence.
    #[serde(default)]
    pub evaluator_digest: Option<String>,
    /// Where it ran, e.g. `windows-x86_64`.
    #[serde(default)]
    pub environment: Option<String>,
    /// Taken on the untouched workspace before any work: says what already
    /// held, never proves the change.
    #[serde(default)]
    pub baseline: bool,
    /// Failures parsed from the full output (before it was cut to fit
    /// `observed_result`): tracebacks, panics, failed tests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traces: Vec<crate::TraceFailure>,
}
