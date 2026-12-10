//! Journal events. The journal is append-only; state is derived from it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    budget::Usage,
    goal::{EvidenceRecord, GoalContract, WorkspaceVersion},
    ids::{EventId, RunId, TaskId},
    state::TaskState,
    tool::{ToolCall, ToolObservation},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: EventId,
    pub task_id: TaskId,
    pub run_id: RunId,
    /// Monotonic per run, starting at 1.
    pub seq: u64,
    pub at: DateTime<Utc>,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum EventKind {
    TaskCreated {
        goal: GoalContract,
    },
    StateChanged {
        from: TaskState,
        to: TaskState,
        reason: String,
    },
    ModelResponse {
        text: String,
        tool_calls: usize,
        usage: Usage,
    },
    ToolRequested {
        call: ToolCall,
    },
    ToolCompleted {
        observation: ToolObservation,
        workspace_version: WorkspaceVersion,
    },
    EvidenceRecorded {
        evidence: EvidenceRecord,
    },
    /// One output line from an external agent CLI (bounded).
    AgentOutput {
        agent: String,
        line: String,
    },
    /// Files changed outside Director's own tools (e.g. by an external agent).
    WorkspaceChanged {
        workspace_version: WorkspaceVersion,
        /// Files whose contents changed, when Director measured it (bounded).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<String>,
    },
    /// Protected files (tests, check scripts) differ from how the run found
    /// them. Until they are restored the run cannot be verified.
    ProtectedChanged {
        paths: Vec<String>,
    },
    /// A diagnosed failure (spec §25): symptoms, suspected cause, confidence.
    FailureDiagnosed {
        record: crate::FailureRecord,
    },
    /// How a diagnosed failure ended: the correction and whether it held.
    FailureResolved {
        resolution: crate::FailureResolution,
    },
    /// The agent's first message was compiled from these sections
    /// (spec §29); their sizes measure what the context cost.
    ContextCompiled {
        sections: Vec<crate::ContextSection>,
        #[serde(default)]
        skills: Vec<String>,
        /// Each skill's version (its fingerprint, shortened), in the same
        /// order, so an upgraded skill is measured apart from the old one.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skill_versions: Vec<String>,
    },
    /// The execution profile the run used (spec §17): its name and version,
    /// the scaffolding elements that were on, and why it was chosen.
    ProfileSelected {
        profile: String,
        version: u32,
        /// `strong` or `light` (native runs); empty for an external agent.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        model_tier: String,
        /// The kind of task (`sensitive`, `failure`, `small`, `ordinary`).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        category: String,
        elements: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reasons: Vec<String>,
    },
    /// The run moved up the profile ladder (spec §17) because verification
    /// failed; `evidence` says what failed.
    ProfileEscalated {
        from: String,
        to: String,
        version: u32,
        elements: Vec<String>,
        evidence: String,
    },
    /// An automated code review of the run's changes (ADR-013).
    ReviewCompleted {
        report: crate::ReviewReport,
    },
    RunFinished {
        state: TaskState,
        summary: String,
        usage: Usage,
        /// The workspace digest the gate judged at the end, which binds the
        /// outcome to that exact content (spec §65: a project version with
        /// the same digest carries this verification, any other does not).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_digest: Option<String>,
    },
}
