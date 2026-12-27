//! Typed records shared by every Octopus crate.
//!
//! See `docs/RUNTIME_CONTRACTS.md`. Every persisted record is serde-serialisable
//! and versioned by [`SCHEMA_VERSION`]. Records carry no behaviour beyond small
//! helpers; the kernel in `octopus-core` owns all state changes.

pub mod before;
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

/// Octopus's per-user directory: `$OCTOPUS_HOME`, or `.octopus` in the
/// user's home directory. Here so every crate finds the same folder.
pub fn octopus_home() -> Option<std::path::PathBuf> {
    home_from_environment().or_else(|| user_home().map(|h| before::home_in(&h)))
}

/// The folder the user names. `DIRECTOR_HOME` is what it was called before.
pub(crate) fn home_from_environment() -> Option<std::path::PathBuf> {
    ["OCTOPUS_HOME", "DIRECTOR_HOME"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|h| !h.is_empty())
        .map(std::path::PathBuf::from)
}

pub(crate) fn user_home() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(std::path::PathBuf::from)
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
