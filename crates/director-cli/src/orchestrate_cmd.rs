//! `director orchestrate`: the optional project head (spec §45, §46, §50).
//! The Orchestrator plans and supervises; workers change isolated copies;
//! Director integrates what they verify. It never writes production code.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use director_core::{runner::Backend, secrets::Place, spending::By};
use director_orchestrator::{
    AnyExecutor, Board, Hands, NewItem, Settings, Status, Supervisor, Who,
    remote::{Find, Places},
    who::Agent,
};
use director_providers::ModelProvider;
use serde_json::json;
use tokio_util::sync::CancellationToken;

/// Text from the board can come from a model: neutralise control
/// characters and bidi overrides before printing it.
macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

#[derive(Args)]
pub struct OrchestrateArgs {
    #[command(subcommand)]
    pub command: OrchestrateCommand,
    #[arg(long, default_value = ".", global = true)]
    pub repo: PathBuf,
    #[arg(long, global = true)]
    pub state_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Args, Default)]
pub struct SettingsArgs {
    /// Who plans: a model (`preset/model`), or an agent CLI of this computer
    /// that can be kept from writing (`agent/claude`, `agent/codex`).
    #[arg(long)]
    model: Option<String>,
    /// Who does the work: a model (`preset/model`), or an agent CLI of this
    /// computer (`agent/codex`, `agent/codex:gpt-5@high`). The
    /// Orchestrator's model when not given.
    #[arg(long, visible_alias = "worker")]
    worker_model: Option<String>,
    /// Someone else the Orchestrator may choose for a piece of work, named
    /// the same way (repeatable; replaces the current list).
    #[arg(long = "other-worker", conflicts_with = "no_other_workers")]
    other_workers: Vec<String>,
    /// Only the usual worker does the work.
    #[arg(long)]
    no_other_workers: bool,
    /// An OpenAI-compatible endpoint for both models.
    #[arg(long)]
    base_url: Option<String>,
    #[arg(long)]
    max_workers: Option<u32>,
    /// Run workers on this machine too, by its name in `director host list`
    /// (repeatable; replaces the current list). It needs Director
    /// (`director host install`), and gets the project's files but no model
    /// key.
    #[arg(long = "machine")]
    machines: Vec<String>,
    /// Run workers on this computer only.
    #[arg(long, conflicts_with_all = ["machines", "work_here"])]
    only_here: bool,
    /// Whether this computer runs workers when there are other machines.
    #[arg(long)]
    work_here: Option<bool>,
    #[arg(long)]
    max_items: Option<u32>,
    /// How deep workers may delegate to subagents (0: none).
    #[arg(long)]
    max_depth: Option<u32>,
    /// Attempts per item; each further attempt gets a new worker.
    #[arg(long)]
    max_attempts: Option<u32>,
    /// A worker's lease, after which it is stopped and replaced.
    #[arg(long)]
    worker_minutes: Option<u64>,
    #[arg(long)]
    worker_max_calls: Option<u32>,
    /// Tokens the Orchestrator may use per orchestration.
    #[arg(long)]
    max_tokens: Option<u64>,
    #[arg(long)]
    max_invocations: Option<u32>,
    /// A command that must pass on the merged result before any work
    /// reaches the project (repeatable; replaces the current list).
    #[arg(long = "check")]
    checks: Vec<String>,
    /// A command the Orchestrator may give work items as a check
    /// (repeatable; replaces the current list). Nothing it writes itself is
    /// ever run as a command.
    #[arg(long = "allow-check")]
    allowed: Vec<String>,
    /// Verified work waits for `director orchestrate approve`.
    #[arg(long)]
    require_approval: Option<bool>,
}

#[derive(Subcommand)]
pub enum OrchestrateCommand {
    /// Turn the Orchestrator on for this project, with any settings given.
    Enable(SettingsArgs),
    /// Change settings without turning it on or off.
    Set(SettingsArgs),
    /// Turn it off: a running orchestration stops and its workers' items
    /// go back to the queue.
    Disable,
    /// Start no new workers; running ones finish.
    Pause,
    Resume,
    /// Settings, work items, workers and recent events.
    Status {
        #[arg(long, default_value_t = 20)]
        events: u32,
    },
    /// Run the orchestration until it is finished, the budget is spent or
    /// Ctrl-C. With --goal the Orchestrator starts on a new goal; without
    /// a model only the work already on the board is run.
    Run {
        #[arg(long)]
        goal: Option<String>,
    },
    /// Add a work item by hand.
    Plan {
        #[arg(long)]
        title: String,
        #[arg(long)]
        objective: String,
        #[arg(long = "check", required = true)]
        checks: Vec<String>,
        /// Items it depends on.
        #[arg(long = "after")]
        depends_on: Vec<String>,
        /// A file or folder it will change. Items that share one take
        /// turns; the rest run at the same time.
        #[arg(long = "touches")]
        touches: Vec<String>,
        /// Who does it, when it is not the usual worker: `preset/model` or
        /// `agent/codex:model@effort`.
        #[arg(long)]
        worker: Option<String>,
    },
    /// Messages between the agents and to you.
    Messages {
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Send the Orchestrator a message; it reads it at its next turn.
    Say {
        message: String,
    },
    /// Integrate a verified item that waits for approval.
    Approve {
        item: String,
    },
    /// Cancel a pending, running or waiting item.
    Cancel {
        item: String,
    },
    /// Give an ended item another attempt by a new worker.
    Retry {
        item: String,
        #[arg(long)]
        guidance: Option<String>,
        /// Gives it to somebody else: `preset/model` or
        /// `agent/codex:model@effort`.
        #[arg(long)]
        worker: Option<String>,
    },
}

/// The models and agents of this computer, as workers.
pub(crate) struct Mine {
    repo: PathBuf,
    state: PathBuf,
    settings: Settings,
    models: Mutex<HashMap<String, Arc<dyn ModelProvider>>>,
}

impl Mine {
    pub(crate) fn new(repo: &std::path::Path, state: &std::path::Path, settings: Settings) -> Self {
        Self {
            repo: repo.to_path_buf(),
            state: state.to_path_buf(),
            settings,
            models: Mutex::default(),
        }
    }
}

impl Hands for Mine {
    fn model(&self, name: &str) -> Result<Arc<dyn ModelProvider>, String> {
        let mut known = self.models.lock().map_err(|e| e.to_string())?;
        if let Some(p) = known.get(name) {
            return Ok(p.clone());
        }
        // The endpoint is for the two models it was given with.
        let url = self.settings.base_url.as_deref();
        let url = url.filter(|_| self.settings.worker_model() == Some(name));
        let p = crate::costs_cmd::metered(name, url, By::Worker, &self.state)
            .map_err(|e| format!("{e:#}"))?;
        let p: Arc<dyn ModelProvider> = Arc::new(p);
        known.insert(name.to_owned(), p.clone());
        Ok(p)
    }

    fn agent(&self, a: &Agent) -> Result<Backend<'static>, String> {
        let told = crate::AgentTold {
            model: a.model.clone(),
            effort: a.effort.clone(),
            ..crate::AgentTold::default()
        };
        crate::resolve_agent(a.id, crate::TransportArg::Auto)
            .and_then(|found| crate::agent_backend(&self.repo, found, told))
            .map_err(|e| format!("{e:#}"))
    }
}

fn apply(s: &mut Settings, a: SettingsArgs) -> Result<()> {
    if a.only_here {
        s.machines.clear();
        s.work_here = true;
    }
    if !a.machines.is_empty() {
        s.machines.clear();
        for m in a.machines {
            crate::host_cmd::find(&m)?;
            if !s.machines.contains(&m) {
                s.machines.push(m);
            }
        }
    }
    if let Some(v) = a.work_here {
        s.work_here = v;
    }
    if let Some(v) = a.model {
        s.model = Some(v);
    }
    if let Some(v) = a.worker_model {
        s.worker_model = Some(v);
    }
    if a.no_other_workers {
        s.other_workers.clear();
    }
    if !a.other_workers.is_empty() {
        s.other_workers = a.other_workers;
    }
    if let Some(v) = a.base_url {
        s.base_url = Some(v);
    }
    if let Some(v) = a.max_workers {
        s.max_workers = v;
    }
    if let Some(v) = a.max_items {
        s.max_items = v;
    }
    if let Some(v) = a.max_depth {
        s.max_depth = v;
    }
    if let Some(v) = a.max_attempts {
        s.max_attempts = v;
    }
    if let Some(v) = a.worker_minutes {
        s.worker_minutes = v;
    }
    if let Some(v) = a.worker_max_calls {
        s.worker_max_calls = v;
    }
    if let Some(v) = a.max_tokens {
        s.max_tokens = v;
    }
    if let Some(v) = a.max_invocations {
        s.max_invocations = v;
    }
    if !a.checks.is_empty() {
        s.integration_checks = a.checks;
    }
    if !a.allowed.is_empty() {
        s.allowed_checks = a.allowed;
    }
    if let Some(v) = a.require_approval {
        s.require_approval = v;
    }
    Ok(())
}

pub async fn run(args: OrchestrateArgs) -> Result<std::process::ExitCode> {
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("repo {}", args.repo.display()))?;
    let state = crate::state_dir(&repo, args.state_dir.clone())?;
    let board = Board::open(&state).await?;
    let json = args.json;
    match args.command {
        OrchestrateCommand::Enable(a) => {
            let mut s = board.settings().await?;
            apply(&mut s, a)?;
            s.enabled = true;
            board.save_settings(&s).await?;
            board
                .event("user_intervention", None, json!({"action": "enable"}))
                .await?;
            show_settings(&s, json);
        }
        OrchestrateCommand::Set(a) => {
            let mut s = board.settings().await?;
            apply(&mut s, a)?;
            board.save_settings(&s).await?;
            show_settings(&s, json);
        }
        OrchestrateCommand::Disable | OrchestrateCommand::Pause | OrchestrateCommand::Resume => {
            let mut s = board.settings().await?;
            let action = match args.command {
                OrchestrateCommand::Disable => {
                    s.enabled = false;
                    "disable"
                }
                OrchestrateCommand::Pause => {
                    s.paused = true;
                    "pause"
                }
                _ => {
                    s.paused = false;
                    "resume"
                }
            };
            board.save_settings(&s).await?;
            board
                .event("user_intervention", None, json!({"action": action}))
                .await?;
            show_settings(&s, json);
        }
        OrchestrateCommand::Status { events } => {
            let s = board.settings().await?;
            let items = board.items().await?;
            let workers = board.workers().await?;
            let ev = board.recent_events(events).await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &json!({"settings": s, "goal": board.goal().await?,
                        "finished": board.finished().await?, "items": items,
                        "workers": workers, "events": ev})
                    )?
                );
            } else {
                say!(
                    "Orchestrator: {}{}",
                    if s.enabled { "enabled" } else { "disabled" },
                    if s.paused { " (paused)" } else { "" }
                );
                if let Some(g) = board.goal().await? {
                    say!("goal: {g}");
                }
                if let Some(f) = board.finished().await? {
                    say!("finished: {f}");
                }
                for i in &items {
                    let indent = "  ".repeat(i.depth as usize);
                    say!(
                        "{indent}{} [{}] {} (attempts {}){}",
                        i.id,
                        i.status,
                        i.title,
                        i.attempts,
                        i.note
                            .as_deref()
                            .map(|n| format!(": {n}"))
                            .unwrap_or_default()
                    );
                    for w in workers.iter().filter(|w| w.item == i.id) {
                        let at = w.machine.as_deref().unwrap_or("this computer");
                        let who = w.who.as_deref().map(|w| format!(", {w}"));
                        say!(
                            "{indent}    worker {} [{}] on {at}{}",
                            w.id,
                            w.status,
                            who.unwrap_or_default()
                        );
                    }
                }
                for e in ev {
                    say!(
                        "#{} {} {}{}",
                        e.seq,
                        e.at.format("%H:%M:%S"),
                        e.kind,
                        e.item.map(|i| format!(" {i}")).unwrap_or_default()
                    );
                }
            }
        }
        OrchestrateCommand::Run { goal } => {
            let s = board.settings().await?;
            if !s.enabled {
                bail!("the Orchestrator is disabled; run `director orchestrate enable` first");
            }
            let brain = s
                .model
                .as_deref()
                .map(|m| {
                    let url = s.base_url.as_deref();
                    crate::costs_cmd::thinker(m, url, By::Orchestrator, &repo, &state)
                })
                .transpose()?;
            if goal.is_some() && brain.is_none() {
                bail!(
                    "a goal needs the Orchestrator's model: `director orchestrate set --model <preset/model or agent/claude>`"
                );
            }
            let Some(worker_model) = s.worker_model() else {
                bail!(
                    "somebody must do the work: `director orchestrate set --worker <preset/model or agent/codex>`"
                );
            };
            let hands: Arc<dyn Hands> = Arc::new(Mine::new(&repo, &state, s.clone()));
            // What is wrong with the usual worker is said now, not after
            // each attempt.
            match Who::parse(worker_model).map_err(anyhow::Error::msg)? {
                Who::Model(m) => drop(hands.model(&m).map_err(anyhow::Error::msg)?),
                Who::Agent(a) => drop(hands.agent(&a).map_err(anyhow::Error::msg)?),
            }
            let cancel = CancellationToken::new();
            let on_signal = cancel.clone();
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    eprintln!("\nstopping the orchestration...");
                    on_signal.cancel();
                }
            });
            let secrets = crate::secrets_cmd::for_checks(&state, Place::Here)?;
            // What may not leave this computer is missing there, and the
            // checks that need it fail there.
            let away = crate::secrets_cmd::for_checks(&state, Place::Machine)?;
            let here = Arc::new(AnyExecutor {
                hands: hands.clone(),
                secrets: secrets.clone(),
            });
            let project = repo.clone();
            let find: Find = Box::new(move |name| {
                let m = crate::worker_cmd::FarHost::new(name, &project);
                Ok(Arc::new(m.map_err(|e| format!("{e:#}"))?))
            });
            let (verified, versions) = tokio::sync::mpsc::unbounded_channel();
            let syncing = tokio::spawn(crate::verified_sync::follow(
                repo.clone(),
                state.clone(),
                versions,
                cancel.clone(),
            ));
            let sup = Supervisor {
                repo: repo.clone(),
                state_dir: state.clone(),
                board: board.clone(),
                executor: Arc::new(Places::new(here, find, hands, board.clone(), away)),
                brain,
                tick: Duration::from_millis(500),
                verified: Some(verified),
                secrets,
            };
            let report = sup.run(goal.as_deref(), &cancel).await;
            // With the sender gone, the push under way is the last.
            drop(sup);
            let _ = syncing.await;
            let report = report?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                match (&report.finished, &report.stopped) {
                    (Some(f), _) => say!("finished: {f}"),
                    (None, Some(s)) => say!("stopped: {s}"),
                    _ => {}
                }
                if let (None, Some(s)) = (&report.finished, &report.said) {
                    say!("it said: {s}");
                }
                for (status, n) in &report.items {
                    say!("  {n} {status}");
                }
                say!(
                    "Orchestrator: {} invocations, {} tokens{}; workers: {} model calls{}",
                    report.invocations,
                    report.orchestrator_usage.tokens_in + report.orchestrator_usage.tokens_out,
                    crate::costs_cmd::about(report.orchestrator_usage.cost_usd_estimate),
                    report.worker_usage.model_calls,
                    crate::costs_cmd::about(report.worker_usage.cost_usd_estimate)
                );
            }
            // Success: the Orchestrator finished, or, without one, every
            // item on the board reached the project.
            let all_integrated = report.items.iter().all(|(status, n)| {
                *n == 0
                    || status
                        .parse::<Status>()
                        .is_ok_and(|s| s == Status::Integrated || s == Status::Cancelled)
            });
            let ok = report.finished.is_some()
                || (all_integrated
                    && report.stopped.as_deref() == Some("all work on the board has ended"));
            return Ok(if ok {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::from(1)
            });
        }
        OrchestrateCommand::Plan {
            title,
            objective,
            checks,
            depends_on,
            touches,
            worker,
        } => {
            let s = board.settings().await?;
            if let Some(w) = &worker {
                Who::parse(w).map_err(anyhow::Error::msg)?;
            }
            let made = board
                .add_items(
                    &[NewItem {
                        key: None,
                        title,
                        objective,
                        checks,
                        depends_on,
                        touches,
                        who: worker,
                    }],
                    "user",
                    None,
                    0,
                    s.max_items,
                )
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&made)?);
            } else {
                say!("added {}", made[0].id);
            }
        }
        OrchestrateCommand::Messages { limit } => {
            let msgs = board.messages(limit).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&msgs)?);
            } else {
                for m in msgs {
                    say!(
                        "{} {} -> {} [{}]: {}",
                        m.at.format("%H:%M:%S"),
                        m.from,
                        m.to,
                        m.kind,
                        m.body
                    );
                }
            }
        }
        OrchestrateCommand::Say { message } => {
            let message = message.trim();
            if message.is_empty() {
                bail!("the message is empty");
            }
            board
                .send("user", "orchestrator", "direction", message, None)
                .await?;
            board
                .event("user_message", None, json!({"body": message}))
                .await?;
            say!("sent; the Orchestrator reads it at its next turn");
        }
        OrchestrateCommand::Approve { item } => {
            if !board
                .transition(
                    &item,
                    &[Status::AwaitingApproval],
                    Status::Approved,
                    Some("approved by the user"),
                )
                .await?
            {
                bail!("{item} is not waiting for approval");
            }
            board
                .event(
                    "user_intervention",
                    Some(&item),
                    json!({"action": "approve"}),
                )
                .await?;
            say!("{item} approved; it is integrated at the orchestration's next step");
        }
        OrchestrateCommand::Cancel { item } => {
            if !board
                .transition(
                    &item,
                    &[Status::Pending, Status::Running, Status::AwaitingApproval],
                    Status::Cancelled,
                    Some("cancelled by the user"),
                )
                .await?
            {
                bail!("{item} is not pending, running or waiting");
            }
            board
                .event(
                    "user_intervention",
                    Some(&item),
                    json!({"action": "cancel"}),
                )
                .await?;
            say!("{item} cancelled");
        }
        OrchestrateCommand::Retry {
            item,
            guidance,
            worker,
        } => {
            let s = board.settings().await?;
            if let Some(w) = &worker {
                Who::parse(w).map_err(anyhow::Error::msg)?;
            }
            if !board
                .retry(&item, guidance.as_deref(), s.max_attempts + 2)
                .await?
            {
                bail!("{item} has not ended, so it cannot be retried");
            }
            if let Some(w) = &worker {
                board.assign(&item, w.trim()).await?;
            }
            board
                .event("user_intervention", Some(&item), json!({"action": "retry"}))
                .await?;
            say!("{item} is queued for a new worker");
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}

fn show_settings(s: &Settings, json: bool) {
    if json {
        println!("{}", serde_json::to_string_pretty(s).unwrap_or_default());
        return;
    }
    say!(
        "Orchestrator {}{}; model {}, workers {}{}; up to {} workers on {}, {} attempts, depth {}; \
         integration checks: {}; allowed checks: {}{}",
        if s.enabled { "enabled" } else { "disabled" },
        if s.paused { " (paused)" } else { "" },
        s.model.as_deref().unwrap_or("none"),
        s.worker_model().unwrap_or("none"),
        if s.other_workers.is_empty() {
            String::new()
        } else {
            format!(" or {}", s.other_workers.join(", "))
        },
        s.max_workers,
        s.machines
            .iter()
            .map(String::as_str)
            .chain(s.work_here.then_some("this computer"))
            .collect::<Vec<_>>()
            .join(", "),
        s.max_attempts,
        s.max_depth,
        if s.integration_checks.is_empty() {
            "none".to_owned()
        } else {
            s.integration_checks.join(" ; ")
        },
        if s.allowed_checks.is_empty() {
            "none".to_owned()
        } else {
            s.allowed_checks.join(" ; ")
        },
        if s.require_approval {
            "; integration needs approval"
        } else {
            ""
        }
    );
}
