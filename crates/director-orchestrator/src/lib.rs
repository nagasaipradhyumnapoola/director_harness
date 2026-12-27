//! The Orchestrator (spec §45, §46, §51, §52, §125): an optional project
//! head that plans work, creates workers, supervises them and integrates
//! what they verify, without ever writing production code itself.
//!
//! The split follows spec §46. Deterministic software does the scheduling:
//! the [`board`] holds work items, dependencies, workers, messages and an
//! event log; the [`supervisor`] dispatches ready work to isolated copies of
//! the project, enforces leases and limits, replaces failed workers and
//! integrates verified work through [`integrate`]. Workers run here or,
//! through [`remote`], on the user's other machines. The model ([`agent`]) is
//! called only on events that need judgement, and its tools can read the
//! project and manage work but cannot write a file or run a command.

pub mod agent;
pub mod board;
pub mod bus;
pub mod claims;
pub mod guard;
pub mod integrate;
pub mod look;
pub mod remote;
pub mod settings;
pub mod supervisor;
pub mod who;
pub mod worker;

pub use board::{Board, Event, Item, Message, NewItem, Status};
pub use settings::Settings;
pub use supervisor::{Report, Supervisor};
pub use who::{Hands, OneModel, Who};
pub use worker::{AnyExecutor, Executor, Job, NativeExecutor, Outcome};

/// Errors of the orchestration layer.
#[derive(Debug, thiserror::Error)]
pub enum OrchestratorError {
    #[error("board: {0}")]
    Db(#[from] sqlx::Error),
    #[error("versions: {0}")]
    Vcs(#[from] director_vcs::VcsError),
    #[error("versions: {0}")]
    Versions(#[from] director_core::versions::VersionsError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T, E = OrchestratorError> = std::result::Result<T, E>;

/// Where orchestration keeps its files, in the project's private state.
pub fn dir(state_dir: &std::path::Path) -> std::path::PathBuf {
    state_dir.join("orchestrator")
}
