//! Octopus's deterministic kernel: state machine, completion gate, budget
//! governor, event journal and the run loop. The model proposes; this crate
//! decides.

pub mod advisor;
pub mod agent_model;
pub mod annotations;
pub mod automations;
pub mod bot_kit;
pub mod bots;
pub mod budget;
pub mod catalogs;
pub mod context;
pub mod diagnose;
pub mod gate;
pub mod groups;
pub mod home;
pub mod hooks;
pub mod identity;
pub mod inbox;
pub mod journal;
pub mod judge;
pub mod kernel;
pub mod mask;
pub mod memory;
pub mod notes;
pub mod plugins;
pub mod policy;
pub mod preferences;
pub mod profile;
pub mod prompt;
pub mod quick_commands;
pub mod recipe;
pub mod requirements;
pub mod review;
pub mod runner;
pub mod say;
pub mod schedule;
pub mod secrets;
pub mod skill_assist;
pub mod skills;
pub mod spending;
pub mod sqlite;
pub mod state_machine;
pub mod status;
pub mod support;
pub mod together;
pub mod trace;
pub mod turn;
pub mod twin;
pub mod versions;
pub mod workspace_machines;
pub mod worktrees;

pub use budget::{BudgetGovernor, Exhausted};
pub use gate::{FinishReason, GateReport, Snapshot};
pub use journal::{Journal, JournalError};
pub use kernel::{Kernel, KernelError};
pub use review::{AgentReviewer, ReviewMode, ReviewSettings, Reviewer};
pub use runner::{
    Backend, Element, Elements, ModelTier, Profile, RunConfig, RunResult, Scaffold, run_task,
    run_task_with,
};
