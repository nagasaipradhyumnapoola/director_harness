//! Typed records shared by every Director crate.
//!
//! See `docs/RUNTIME_CONTRACTS.md`. Every persisted record is serde-serialisable
//! and versioned by [`SCHEMA_VERSION`]. Records carry no behaviour beyond small
//! helpers; the kernel in `director-core` owns all state changes.

pub mod budget;
pub mod context;
pub mod diagnosis;
pub mod event;
pub mod goal;
pub mod ids;
pub mod managed;
pub mod memory;
pub mod review;
pub mod state;
pub mod tool;
pub mod twin;

/// Director's per-user directory: `$DIRECTOR_HOME`, or `.director` in the
/// user's home directory. Here so every crate finds the same folder.
pub fn director_home() -> Option<std::path::PathBuf> {
    if let Some(h) = std::env::var_os("DIRECTOR_HOME").filter(|h| !h.is_empty()) {
        return Some(std::path::PathBuf::from(h));
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(|h| std::path::PathBuf::from(h).join(".director"))
}

/// Version of the persisted record shapes in this crate.
pub const SCHEMA_VERSION: u32 = 1;

pub use budget::{BudgetLimits, Pricing, Usage};
pub use context::ContextSection;
pub use diagnosis::{
    Attribution, Confidence, FailureRecord, FailureResolution, Hypothesis, Location, StackFrame,
    TraceFailure,
};
pub use event::{Event, EventKind};
pub use goal::{
    AcceptanceCriterion, CriterionKind, CriterionStatus, EvidenceRecord, GoalContract,
    VerificationMethod, WorkspaceVersion,
};
pub use ids::*;
pub use memory::{MemoryCategory, MemoryKind, MemoryRecord};
pub use review::{ReviewFinding, ReviewReport, Severity};
pub use state::TaskState;
pub use tool::{ToolCall, ToolObservation, ToolSpec, ToolStatus};
pub use twin::{Component, Manifest, ProjectTwin, TaskSummary};
