//! Running one attempt at one work item (spec §52): a worker in its own
//! copy of the project, with its own journal, budget and context.

use std::{path::PathBuf, sync::Arc, time::Duration};

use director_contracts::{AcceptanceCriterion, BudgetLimits, GoalContract, TaskState, Usage};
use director_core::{
    Journal, Kernel, RunConfig, context::HostTools, context::TaskContext, policy::Policies,
    run_task_with, runner::Backend,
};
use director_providers::ModelProvider;
use director_tools::{SecretEnv, ToolLimits, Toolbox, Workspace};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::board::Item;

/// What a worker is given.
pub struct Job {
    pub item: Item,
    pub worker: String,
    /// The worker's copy of the project.
    pub workspace: PathBuf,
    /// The worker's own state: journal and evidence.
    pub state_dir: PathBuf,
    /// The message bus, as tools of the run.
    pub bus: Arc<dyn HostTools>,
    pub max_calls: u32,
    pub max_minutes: u64,
    /// Commands the project forbids (`deny_commands` policy).
    pub deny_commands: Vec<String>,
}

/// How a worker ended.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Outcome {
    /// The Completion Gate verified the work in the worker's copy.
    pub verified: bool,
    pub state: String,
    pub summary: String,
    pub usage: Usage,
    pub task_id: Option<String>,
    /// Why it did not verify, when it did not.
    pub failure: Option<String>,
}

/// Runs workers. The supervisor uses [`NativeExecutor`]; tests may use
/// their own.
#[director_providers::async_trait]
pub trait Executor: Send + Sync {
    async fn run(&self, job: Job, cancel: CancellationToken) -> Outcome;
}

/// A Director-native worker on a model.
pub struct NativeExecutor {
    pub provider: Arc<dyn ModelProvider>,
    /// Secrets for the checks of the work.
    pub secrets: SecretEnv,
}

impl NativeExecutor {
    async fn attempt(&self, job: Job, cancel: CancellationToken) -> Result<Outcome, String> {
        let ws = Workspace::new(&job.workspace).map_err(|e| e.to_string())?;
        let toolbox = Toolbox::new(ws, ToolLimits::default()).denying(&job.deny_commands);
        std::fs::create_dir_all(&job.state_dir).map_err(|e| e.to_string())?;
        let journal = Journal::open(&job.state_dir.join("director.db"))
            .await
            .map_err(|e| e.to_string())?;
        let criteria = job
            .item
            .checks
            .iter()
            .map(|c| AcceptanceCriterion::deterministic(format!("`{c}` exits 0"), c.clone()))
            .collect();
        let mut objective = format!(
            "{}\n\n{}\n\nYou are worker {} on work item {} of an orchestrated plan. You work in an \
             isolated copy of the project; Director integrates your changes once they verify. \
             Use send_message to ask the Orchestrator when something is unclear, and \
             read_messages to see answers and direction.",
            job.item.title, job.item.objective, job.worker, job.item.id
        );
        if let Some(g) = &job.item.guidance {
            objective.push_str("\n\nDirection for this attempt: ");
            objective.push_str(g);
        }
        if let Some(n) = &job.item.note {
            objective.push_str("\n\nThe previous attempt ended with: ");
            objective.push_str(n);
        }
        let goal = GoalContract::from_objective(objective, criteria);
        let limits = BudgetLimits {
            max_model_calls: Some(job.max_calls),
            max_tokens: None,
            max_cost_usd: None,
            max_wall_ms: Some(job.max_minutes.saturating_mul(60_000)),
        };
        let mut kernel = Kernel::start(journal, goal, self.provider.model_ref(), limits, None)
            .await
            .map_err(|e| e.to_string())?;
        let cfg = RunConfig {
            check_timeout: Duration::from_secs(600),
            secrets: self.secrets.clone(),
            ..RunConfig::default()
        };
        let ctx = TaskContext {
            host_tools: Some(job.bus.clone()),
            ..TaskContext::default()
        };
        let r = run_task_with(
            &mut kernel,
            &toolbox,
            Backend::Native(self.provider.as_ref()),
            None,
            &cfg,
            &cancel,
            &ctx,
        )
        .await
        .map_err(|e| e.to_string())?;
        let verified = r.state == TaskState::Verified;
        let failure = (!verified).then(|| {
            let mut why = format!(
                "ended {}: {} of {} checks passed",
                r.state, r.gate.passed, r.gate.mandatory
            );
            if let Some(b) = &r.blocker {
                why.push_str("; ");
                why.push_str(b);
            }
            why
        });
        Ok(Outcome {
            verified,
            state: r.state.to_string(),
            summary: r.summary,
            usage: r.usage,
            task_id: Some(r.task_id),
            failure,
        })
    }
}

#[director_providers::async_trait]
impl Executor for NativeExecutor {
    async fn run(&self, job: Job, cancel: CancellationToken) -> Outcome {
        match self.attempt(job, cancel).await {
            Ok(o) => o,
            Err(e) => Outcome {
                state: "error".into(),
                failure: Some(format!("the worker could not run: {e}")),
                ..Outcome::default()
            },
        }
    }
}

/// The project's `deny_commands`, for workers.
pub fn deny_commands(repo: &std::path::Path) -> Vec<String> {
    Policies::load(repo)
        .map(|p| p.deny_commands)
        .unwrap_or_default()
}
