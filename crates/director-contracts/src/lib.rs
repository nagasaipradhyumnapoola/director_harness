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
pub mod memory;
pub mod review;
pub mod state;
pub mod tool;
pub mod twin;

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
