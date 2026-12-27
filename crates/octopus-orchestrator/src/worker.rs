//! Running one attempt at one work item (spec §52): a worker in its own
//! copy of the project, with its own journal, budget and context.

use std::{path::PathBuf, sync::Arc, time::Duration};

use octopus_contracts::{AcceptanceCriterion, BudgetLimits, GoalContract, TaskState, Usage};
use octopus_core::{
    FinishReason, Journal, Kernel, RunConfig, context::HostTools, context::TaskContext,
    policy::Policies, run_task_with, runner::Backend,
};
use octopus_providers::ModelProvider;
use octopus_tools::{SecretEnv, ToolLimits, Toolbox, Workspace};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::{board::Item, who::Hands, who::Who};

/// What a worker is given.
pub struct Job {
    pub item: Item,
    pub worker: String,
    /// The worker's copy of the project.
    pub workspace: PathBuf,
    /// The project the copy was made from, when it is on this computer: its
    /// installed packages are shared with the copy.
    pub repo: Option<PathBuf>,
    /// The worker's own state: journal and evidence.
    pub state_dir: PathBuf,
    /// The message bus, as tools of the run.
    pub bus: Arc<dyn HostTools>,
    pub max_calls: u32,
    pub max_minutes: u64,
    /// Commands the project forbids (`deny_commands` policy). Octopus's
    /// own workers keep to it; an agent CLI has its own rules.
    pub deny_commands: Vec<String>,
    /// Who does it, as [`crate::who`] writes it.
    pub who: Option<String>,
}

/// How a worker ended.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Outcome {
    /// The Completion Gate verified the work in the worker's copy.
    pub verified: bool,
    /// It ended well, and no check says whether it is what was asked for:
    /// there is none, or all of them passed before too. Somebody has to look
    /// at it.
    #[serde(default)]
    pub unchecked: bool,
    pub state: String,
    pub summary: String,
    pub usage: Usage,
    pub task_id: Option<String>,
    /// Why it did not verify, when it did not.
    pub failure: Option<String>,
}

/// Runs workers. The supervisor uses [`NativeExecutor`]; tests may use
/// their own.
#[octopus_providers::async_trait]
pub trait Executor: Send + Sync {
    async fn run(&self, job: Job, cancel: CancellationToken) -> Outcome;
}

/// An Octopus-native worker on a model.
pub struct NativeExecutor {
    pub provider: Arc<dyn ModelProvider>,
    /// Secrets for the checks of the work.
    pub secrets: SecretEnv,
}

/// A worker that is what its work asks for: any model the user connected,
/// or an agent CLI of this computer.
pub struct AnyExecutor {
    pub hands: Arc<dyn Hands>,
    /// Secrets for the checks of the work.
    pub secrets: SecretEnv,
}

/// What an agent CLI is told where a model of Octopus's has the message
/// bus.
const ALONE: &str = "Nobody can answer you while you work: where something is unclear, decide, \
                     and say at the end what you decided. Do not commit, and do not work \
                     outside of this folder.";
const WITH_BUS: &str = "Use send_message to ask the Orchestrator when something is unclear, and \
                        read_messages to see answers and direction.";

/// One attempt at the job by `backend`, checked by Octopus.
async fn attempt(
    job: Job,
    cancel: CancellationToken,
    backend: Backend<'_>,
    name: &str,
    secrets: &SecretEnv,
) -> Result<Outcome, String> {
    let native = matches!(backend, Backend::Native(_));
    // Without its packages the checks of most projects cannot pass.
    let mut lacks = None;
    if let Some(repo) = &job.repo {
        lacks = crate::integrate::outfit(repo, &job.workspace).await.err();
    }
    let ws = Workspace::new(&job.workspace).map_err(|e| e.to_string())?;
    let toolbox = Toolbox::new(ws, ToolLimits::default()).denying(&job.deny_commands);
    std::fs::create_dir_all(&job.state_dir).map_err(|e| e.to_string())?;
    let journal = Journal::open(&octopus_contracts::before::journal(&job.state_dir))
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
             isolated copy of the project; Octopus integrates your changes once they verify. {}",
        job.item.title,
        job.item.objective,
        job.worker,
        job.item.id,
        if native { WITH_BUS } else { ALONE }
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
    let mut kernel = Kernel::start(journal, goal, name, limits, None)
        .await
        .map_err(|e| e.to_string())?;
    let cfg = RunConfig {
        check_timeout: Duration::from_secs(600),
        secrets: secrets.clone(),
        ..RunConfig::default()
    };
    let ctx = TaskContext {
        host_tools: native.then(|| job.bus.clone()),
        ..TaskContext::default()
    };
    let r = run_task_with(&mut kernel, &toolbox, backend, None, &cfg, &cancel, &ctx)
        .await
        .map_err(|e| e.to_string())?;
    let verified = r.state == TaskState::Verified;
    let unchecked = if job.item.checks.is_empty() {
        r.state == TaskState::CompletedWithLimitations
    } else {
        r.ended == FinishReason::ModelDone && r.gate.only_guarded()
    };
    let failure = (!verified && !unchecked).then(|| {
        let mut why = format!(
            "ended {}: {} of {} checks passed",
            r.state, r.gate.passed, r.gate.mandatory
        );
        if let Some(b) = &r.blocker {
            why.push_str("; ");
            why.push_str(b);
        }
        if let Some(l) = &lacks {
            why.push_str("; its copy is not complete: ");
            why.push_str(l);
        }
        why
    });
    Ok(Outcome {
        verified,
        unchecked,
        state: r.state.to_string(),
        summary: r.summary,
        usage: r.usage,
        task_id: Some(r.task_id),
        failure,
    })
}

#[octopus_providers::async_trait]
impl Executor for NativeExecutor {
    async fn run(&self, job: Job, cancel: CancellationToken) -> Outcome {
        let p = self.provider.as_ref();
        let r = attempt(
            job,
            cancel,
            Backend::Native(p),
            p.model_ref(),
            &self.secrets,
        )
        .await;
        ended(r)
    }
}

fn ended(r: Result<Outcome, String>) -> Outcome {
    r.unwrap_or_else(|e| Outcome {
        state: "error".into(),
        failure: Some(format!("the worker could not run: {e}")),
        ..Outcome::default()
    })
}

#[octopus_providers::async_trait]
impl Executor for AnyExecutor {
    async fn run(&self, job: Job, cancel: CancellationToken) -> Outcome {
        let work = async {
            let who = job.who.as_deref().ok_or("nobody was named to do it")?;
            match Who::parse(who)? {
                Who::Model(m) => {
                    let p = self.hands.model(&m)?;
                    let p = p.as_ref();
                    attempt(
                        job,
                        cancel,
                        Backend::Native(p),
                        p.model_ref(),
                        &self.secrets,
                    )
                    .await
                }
                Who::Agent(a) => {
                    let b = self.hands.agent(&a)?;
                    let name = format!("agent/{}", a.id);
                    attempt(job, cancel, b, &name, &self.secrets).await
                }
            }
        };
        ended(work.await)
    }
}

/// The project's `deny_commands`, for workers.
pub fn deny_commands(repo: &std::path::Path) -> Vec<String> {
    Policies::load(repo)
        .map(|p| p.deny_commands)
        .unwrap_or_default()
}
