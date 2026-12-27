//! External agent CLIs (ADR-012): registry, detection and headless runs.
//!
//! Director drives the agent, then verifies the result with its own
//! Completion Gate. The agent's own "done" is never trusted.

pub mod acp;
pub mod chat;
pub mod choices;
pub mod detect;
mod gemini;
pub mod headless;
pub mod limited;
pub mod login;
pub mod mcp;
pub mod mcp_from;
pub mod registry;
pub mod sessions;
pub mod settings;
pub mod shim;
pub mod usage;

pub use acp::run_acp;
pub use detect::{Detected, detect_all, locate, which};
pub use headless::{
    AgentInvocation, AgentLine, AgentOutcome, AgentPermissions, build_args, can_resume, run,
    valid_session,
};
pub use registry::{
    AGENTS, AgentSpec, AgentTransport, Headless, OutputDialect, find, reports_cost,
};

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("unknown agent `{0}` (run `director agents` to list them)")]
    Unknown(String),
    #[error("{0} is not installed or not on PATH")]
    NotInstalled(&'static str),
    #[error("{0} has no headless mode in the registry yet; run it interactively")]
    NoHeadless(&'static str),
    #[error("{0} has no model flag in the registry; omit --agent-model")]
    NoModelFlag(&'static str),
    #[error("{0} cannot be told how long to think; omit --agent-effort")]
    NoEffort(&'static str),
    #[error("could not run {0}: {1}")]
    Spawn(&'static str, String),
    #[error("{0}")]
    Managed(String),
    #[error("{0} has no ACP mode in the registry")]
    NoAcp(&'static str),
    #[error("{0} over ACP: {1}")]
    Acp(&'static str, String),
    #[error("{0} has no read-only mode in the registry, so it cannot review")]
    NoReadOnly(&'static str),
    #[error("{0} cannot go on with that session")]
    NoResume(&'static str),
}
