//! Event-driven supervision (spec §46, §52): deterministic software
//! schedules, starts, watches, replaces and integrates; the Orchestrator's
//! model is called only when an event needs judgement.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use chrono::Utc;
use octopus_contracts::Usage;
use octopus_providers::{Message, ModelProvider};
use octopus_tools::{SecretEnv, Workspace};
use octopus_vcs::{Checkpoint, CheckpointKind, ObjectId, Vcs};
use serde::Serialize;
use serde_json::json;
use tokio::{
    sync::Notify,
    task::{JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

use crate::{
    OrchestratorError, Result,
    agent::{self, AgentEnv, Turn},
    board::{self, Board, Event, Item, Status},
    bus::WorkerBus,
    claims,
    integrate::{self, Integration},
    settings::Settings,
    worker::{self, Executor, Job, Outcome},
};

/// Events the Orchestrator is called for. The rest it sees in the digest
/// when it is called anyway.
const JUDGEMENT: &[&str] = &[
    "goal",
    "task_failed",
    "conflict",
    "integration_rejected",
    "agent_question",
    "deadlock",
    "idle",
    "user_message",
    "policy_violation",
    "timeout",
];

/// How an orchestration ended.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub finished: Option<String>,
    /// Why it stopped, when not finished by the Orchestrator.
    pub stopped: Option<String>,
    /// Its last words then: a question, or why there is nothing to do.
    pub said: Option<String>,
    pub items: BTreeMap<String, usize>,
    pub invocations: u32,
    pub orchestrator_usage: Usage,
    pub worker_usage: Usage,
}

struct Live {
    item: String,
    touches: Vec<String>,
    /// Nothing else may start while it works.
    alone: bool,
    cancel: CancellationToken,
    abort: tokio::task::AbortHandle,
    deadline: chrono::DateTime<Utc>,
    /// The event it started with. A redirect from before is not for it.
    since: i64,
    /// Stopped by the supervisor: a timeout, redirect or cancellation.
    stopped: Option<&'static str>,
    stopped_at: Option<chrono::DateTime<Utc>>,
}

impl Live {
    fn stop(&mut self, why: &'static str) {
        if self.stopped.is_none() {
            self.stopped = Some(why);
            self.stopped_at = Some(Utc::now());
            self.cancel.cancel();
        }
    }
}

/// How often work that met other work is done again. The last time it runs
/// alone, so nothing of Octopus's can land before it.
const REDO: u32 = 2;
const REDO_MARK: &str = "[Other work landed first]";

/// How long a stopped worker has to wind down before it is aborted.
const GRACE: chrono::TimeDelta = chrono::TimeDelta::seconds(30);

/// How often the model is asked again when it cannot be reached. The first
/// wait is ten looks at the board, and each further one four times as long.
const TRIES: u32 = 3;

/// The Orchestrator at thought. Workers go on, end and are brought in
/// meanwhile.
struct Thinking {
    task: JoinHandle<(Turn, Vec<Message>)>,
    /// The last event it was told of.
    last: Option<i64>,
    inbox: Vec<board::Message>,
}

/// What an invocation needs, as its own: it runs beside the supervisor.
struct Thought {
    brain: Arc<dyn ModelProvider>,
    board: Board,
    repo: PathBuf,
    state_dir: PathBuf,
    settings: Settings,
    conversation: Vec<Message>,
    prompt: String,
    tokens_left: u64,
}

impl Thought {
    async fn think(mut self) -> (Turn, Vec<Message>) {
        let vcs = match Vcs::open(&octopus_core::versions::vcs_dir(&self.state_dir)) {
            Ok(v) => v,
            Err(e) => {
                let why = Some(format!("versions: {e}"));
                let turn = Turn {
                    stopped: why.clone(),
                    failed: why,
                    ..Turn::default()
                };
                return (turn, self.conversation);
            }
        };
        let env = AgentEnv {
            board: &self.board,
            repo: &self.repo,
            state_dir: &self.state_dir,
            vcs: &vcs,
            settings: &self.settings,
        };
        let turn = agent::invoke(
            self.brain.as_ref(),
            &mut self.conversation,
            &self.prompt,
            &env,
            self.tokens_left,
        )
        .await;
        (turn, self.conversation)
    }
}

pub struct Supervisor {
    pub repo: PathBuf,
    pub state_dir: PathBuf,
    pub board: Board,
    pub executor: Arc<dyn Executor>,
    /// The Orchestrator's model; without one, the supervisor runs the
    /// plan already on the board and stops when it is done.
    pub brain: Option<Arc<dyn ModelProvider>>,
    /// How often the loop looks at the board when nothing finishes.
    pub tick: Duration,
    /// Told each version of the project that holds integrated work and
    /// passed that work's checks.
    pub verified: Option<tokio::sync::mpsc::UnboundedSender<ObjectId>>,
    /// Secrets for the checks on the merged result.
    pub secrets: SecretEnv,
}

fn short(id: &ObjectId) -> String {
    id.to_string()
}

impl Supervisor {
    /// The project's version store, created with a baseline if missing:
    /// workers start from versions.
    fn versions(&self) -> Result<Vcs> {
        let dir = octopus_core::versions::vcs_dir(&self.state_dir);
        let vcs = if Vcs::exists(&dir) {
            Vcs::open(&dir)?
        } else {
            Vcs::init(&dir)?
        };
        let ws =
            Workspace::new(&self.repo).map_err(|e| OrchestratorError::Invalid(e.to_string()))?;
        if vcs.head()?.is_none() {
            let mut cp = Checkpoint::new(CheckpointKind::Baseline, "Before orchestration");
            cp.created_by = "octopus".into();
            vcs.checkpoint(&ws, cp)?;
        }
        Ok(vcs)
    }

    fn work_dir(&self, worker: &str) -> PathBuf {
        crate::dir(&self.state_dir).join("work").join(worker)
    }

    /// Items a previous supervisor left running are taken back (spec §52,
    /// recovery): their workers died with it.
    async fn recover(&self) -> Result<()> {
        for w in self.board.workers().await? {
            if w.status == "running" {
                self.board
                    .end_worker(&w.id, "lost", "the supervisor stopped while it ran", None)
                    .await?;
            }
        }
        for i in self.board.items().await? {
            if i.status == Status::Running
                && self
                    .board
                    .transition(
                        &i.id,
                        &[Status::Running],
                        Status::Pending,
                        Some("its worker was lost when the supervisor stopped"),
                    )
                    .await?
            {
                self.board
                    .event("recovered", Some(&i.id), json!({"worker": i.worker}))
                    .await?;
            }
        }
        Ok(())
    }

    async fn dispatch(
        &self,
        vcs: &Vcs,
        settings: &Settings,
        live: &mut BTreeMap<String, Live>,
        set: &mut JoinSet<(String, Outcome)>,
        ids: &mut BTreeMap<tokio::task::Id, String>,
        held: &mut BTreeSet<(String, String)>,
    ) -> Result<()> {
        let free = (settings.max_workers as usize).saturating_sub(live.len());
        if free == 0 {
            return Ok(());
        }
        let head = vcs
            .head()?
            .ok_or_else(|| OrchestratorError::Invalid("the project has no version".into()))?;
        let deny = worker::deny_commands(&self.repo);
        let protected = agent::protected(&self.repo, &self.state_dir);
        let mut started = 0;
        for item in self.board.ready().await? {
            if started == free || live.values().any(|l| l.alone) {
                break;
            }
            let alone = item.redone >= REDO;
            if alone && !live.is_empty() {
                // What came later waits as well, or its turn never comes.
                break;
            }
            // Items that change the same files take turns.
            if let Some((other, path)) = live.values().find_map(|l| {
                claims::overlap(&item.touches, &l.touches)
                    .map(|(p, _)| (l.item.clone(), p.to_owned()))
            }) {
                if held.insert((item.id.clone(), other.clone())) {
                    self.board
                        .event(
                            "held",
                            Some(&item.id),
                            json!({"until": other, "path": path}),
                        )
                        .await?;
                }
                continue;
            }
            // Checks run as commands. Work the user did not plan by hand
            // runs only checks the user allows now, whoever planned it and
            // however the settings changed since.
            if item.created_by != "user"
                && let Some(c) = item.checks.iter().find(|c| !settings.check_allowed(c))
            {
                let note = format!("check `{c}` is not one the user allows");
                if self
                    .board
                    .transition(&item.id, &[Status::Pending], Status::Rejected, Some(&note))
                    .await?
                {
                    self.board
                        .event(
                            "policy_violation",
                            Some(&item.id),
                            json!({"check": c, "created_by": item.created_by}),
                        )
                        .await?;
                }
                continue;
            }
            // Whoever the user no longer allows gets no more work, whatever
            // was planned before. The user's own plan stands.
            let who = item
                .who
                .as_deref()
                .filter(|w| item.created_by == "user" || settings.worker_allowed(w))
                .or(settings.worker_model())
                .map(str::to_owned);
            let lease =
                chrono::Duration::minutes(i64::try_from(settings.worker_minutes).unwrap_or(30));
            let Some(worker) = self.board.claim(&item.id, &short(&head), lease).await? else {
                continue;
            };
            started += 1;
            self.board.worker_is(&worker, who.as_deref()).await?;
            let dir = self.work_dir(&worker);
            if dir.exists() {
                std::fs::remove_dir_all(&dir)?;
            }
            let copy = dir.join("copy");
            std::fs::create_dir_all(&copy)?;
            let ws =
                Workspace::new(&copy).map_err(|e| OrchestratorError::Invalid(e.to_string()))?;
            vcs.materialize(&head, &ws)?;
            let item = self.board.item(&item.id).await?.unwrap_or(item);
            let since = self
                .board
                .event(
                    "task_started",
                    Some(&item.id),
                    json!({"worker": worker, "attempt": item.attempts, "base": short(&head),
                           "who": who}),
                )
                .await?;
            let bus = Arc::new(WorkerBus {
                board: self.board.clone(),
                item: item.id.clone(),
                worker: worker.clone(),
                depth: item.depth,
                settings: settings.clone(),
                protected: protected.clone(),
            });
            let cancel = CancellationToken::new();
            let job = Job {
                item: item.clone(),
                worker: worker.clone(),
                workspace: copy,
                repo: Some(self.repo.clone()),
                state_dir: dir.join("state"),
                bus,
                max_calls: settings.worker_max_calls,
                max_minutes: settings.worker_minutes,
                deny_commands: deny.clone(),
                who,
            };
            let exec = self.executor.clone();
            let c = cancel.clone();
            let w = worker.clone();
            let abort = set.spawn(async move { (w, exec.run(job, c).await) });
            ids.insert(abort.id(), worker.clone());
            live.insert(
                worker,
                Live {
                    item: item.id.clone(),
                    touches: item.touches.clone(),
                    alone,
                    cancel,
                    abort,
                    deadline: Utc::now() + lease,
                    since,
                    stopped: None,
                    stopped_at: None,
                },
            );
        }
        Ok(())
    }

    /// Puts `item`, whose work met other work, back in line: its next worker
    /// starts from the project as it is now, with what it did before at
    /// hand. Items that landed meanwhile in `paths` (anywhere, when there
    /// are none) must still pass their checks with it.
    async fn redo(
        &self,
        vcs: &Vcs,
        item: &Item,
        base: &ObjectId,
        paths: &[String],
        why: &str,
    ) -> Result<bool> {
        if item.redone >= REDO {
            return Ok(false);
        }
        let since = self
            .board
            .workers()
            .await?
            .into_iter()
            .find(|w| Some(&w.id) == item.worker.as_ref())
            .map(|w| w.started_at);
        let mut beside = item.beside.clone();
        for e in self.board.recent_events(1_000).await? {
            let Some(id) = e.item.filter(|_| e.kind == "task_completed") else {
                continue;
            };
            let files: Vec<String> =
                serde_json::from_value(e.detail["files_changed"].clone()).unwrap_or_default();
            if since.is_some_and(|t| e.at >= t)
                && !files.is_empty()
                && (paths.is_empty() || files.iter().any(|f| paths.contains(f)))
                && id != item.id
                && !beside.contains(&id)
            {
                beside.push(id);
            }
        }
        let mut say = format!(
            "{REDO_MARK} {why}. You start from the project as it is now, with that work in it. Do \
             your work again on top of it, and keep theirs."
        );
        for other in self.board.items().await? {
            if beside.contains(&other.id) {
                say.push_str(&format!(
                    "\nThis landed first and must keep passing: {} ({}): {}",
                    other.id,
                    other.title,
                    other.checks.join(" ; ")
                ));
            }
        }
        let copy = item
            .worker
            .as_ref()
            .and_then(|w| Workspace::new(self.work_dir(w).join("copy")).ok());
        let mut left = 9_000_usize;
        for p in paths {
            let Some(ws) = copy.as_ref().filter(|_| left > 0) else {
                break;
            };
            if octopus_tools::is_secret_path(p) {
                continue;
            }
            let d = vcs
                .file_diff(ws, Some(&short(base)), None, p)
                .unwrap_or_default();
            let d = octopus_core::prompt::clip(&d, left.min(3_000));
            left = left.saturating_sub(d.len());
            say.push_str(&format!("\n\nWhat you did in {p} last time:\n{d}"));
        }
        // Direction the user or the Orchestrator gave stays.
        let given = item.guidance.as_deref().unwrap_or_default();
        let given = given.split(REDO_MARK).next().unwrap_or_default();
        let given = given.split(crate::look::BACK_MARK).next();
        let given = given.unwrap_or_default().trim();
        let guidance = if given.is_empty() {
            say
        } else {
            format!("{given}\n\n{say}")
        };
        let mut touches = item.touches.clone();
        touches.extend(paths.iter().cloned());
        let touches = claims::clean(&touches).unwrap_or_else(|_| item.touches.clone());
        if !self
            .board
            .redo(&item.id, &guidance, why, &touches, &beside)
            .await?
        {
            return Ok(false);
        }
        self.board
            .event(
                "redone",
                Some(&item.id),
                json!({"paths": paths, "beside": beside, "alone": item.redone + 1 >= REDO}),
            )
            .await?;
        Ok(true)
    }

    /// Integrates a verified item, or records why it cannot be.
    async fn integrate_item(&self, vcs: &Vcs, settings: &Settings, item: &Item) -> Result<()> {
        let (Some(worker), Some(base)) = (&item.worker, &item.base_version) else {
            return Err(OrchestratorError::Invalid(format!(
                "{} has no worker",
                item.id
            )));
        };
        let base = vcs.resolve(base)?;
        let dir = self.work_dir(worker);
        let mut checks = item.checks.clone();
        checks.extend(settings.integration_checks.iter().cloned());
        // Work it met on the way must hold with it.
        let mut theirs: Vec<(String, String)> = Vec::new();
        for o in self.board.items().await? {
            if o.status == Status::Integrated && item.beside.contains(&o.id) {
                for c in o.checks {
                    if !checks.contains(&c) {
                        checks.push(c.clone());
                        theirs.push((c, o.id.clone()));
                    }
                }
            }
        }
        let mut cp = Checkpoint::new(
            CheckpointKind::Merge,
            format!("Integrated {}: {}", item.id, item.title),
        );
        cp.created_by = format!("agent:{worker}");
        let task = self
            .board
            .workers()
            .await?
            .into_iter()
            .find(|w| &w.id == worker)
            .and_then(|w| w.task_id);
        cp.tasks = task.into_iter().collect();
        let mut outside = None;
        let r = integrate::integrate(
            vcs,
            &self.repo,
            &dir.join("copy"),
            &dir.join("staging"),
            &base,
            &checks,
            Duration::from_secs(settings.check_seconds),
            &self.secrets,
            cp,
            &item.id,
            &mut outside,
        )
        .await;
        if let Some(rec) = outside {
            // The project changed while no integration was writing it: the
            // user, or a process outside Octopus's control. Kept, and
            // reported, so it can be told apart from integrated work.
            self.board
                .event(
                    "outside_change",
                    Some(&item.id),
                    json!({"recovery_version": short(&rec)}),
                )
                .await?;
        }
        let from = [Status::Running, Status::Approved];
        match r {
            Ok(Integration::Integrated {
                version,
                changed,
                auto_merged,
                ..
            }) => {
                // Without checks, nothing was shown about the merged result.
                if let Some(tell) = self.verified.as_ref().filter(|_| !checks.is_empty()) {
                    let _ = tell.send(version);
                }
                self.board
                    .update(&item.id, None, Some(&short(&version)))
                    .await?;
                self.board
                    .transition(&item.id, &from, Status::Integrated, Some("integrated"))
                    .await?;
                self.board
                    .event(
                        "task_completed",
                        Some(&item.id),
                        json!({"version": short(&version), "files_changed": changed,
                               "auto_merged": auto_merged}),
                    )
                    .await?;
            }
            Ok(Integration::Empty) => {
                self.board
                    .transition(
                        &item.id,
                        &from,
                        Status::Integrated,
                        Some("verified; it changed no files"),
                    )
                    .await?;
                self.board
                    .event(
                        "task_completed",
                        Some(&item.id),
                        json!({"files_changed": []}),
                    )
                    .await?;
            }
            Ok(Integration::Conflict { paths }) => {
                let why = format!("other work changed the same places in {}", paths.join(", "));
                if self.redo(vcs, item, &base, &paths, &why).await? {
                    return Ok(());
                }
                let note = format!(
                    "its changes conflict with changes the project made since it started, in {}",
                    paths.join(", ")
                );
                self.board
                    .transition(&item.id, &from, Status::Conflict, Some(&note))
                    .await?;
                self.board
                    .event("conflict", Some(&item.id), json!({"paths": paths}))
                    .await?;
            }
            Ok(Integration::Regression { failed }) => {
                let clash: BTreeSet<&str> = theirs
                    .iter()
                    .filter(|(c, _)| failed.iter().any(|(f, _)| f == c))
                    .map(|(_, id)| id.as_str())
                    .collect();
                if !clash.is_empty() {
                    let with = clash.into_iter().collect::<Vec<_>>();
                    let note = format!(
                        "it undoes what {} did: both cannot hold as they are",
                        with.join(" and ")
                    );
                    self.board
                        .transition(&item.id, &from, Status::Conflict, Some(&note))
                        .await?;
                    self.board
                        .event(
                            "conflict",
                            Some(&item.id),
                            json!({"with": with, "failed": failed.iter().map(|(c, _)| c).collect::<Vec<_>>()}),
                        )
                        .await?;
                    return self.report_back(item).await;
                }
                // It passes on its own, so it is the mix with work that
                // landed meanwhile that fails.
                let mut alone_ok = vcs.head()? != Some(base);
                for (c, _) in &failed {
                    alone_ok = alone_ok
                        && octopus_tools::run_check(
                            c,
                            &dir.join("copy"),
                            Duration::from_secs(settings.check_seconds),
                            &self.secrets,
                        )
                        .await
                        .is_ok_and(|o| !o.timed_out && o.exit_code == Some(0));
                }
                if alone_ok {
                    let why = format!(
                        "together with work that landed meanwhile it fails {}",
                        failed
                            .iter()
                            .map(|(c, out)| format!(
                                "`{c}`: {}",
                                octopus_core::prompt::clip(out, 600)
                            ))
                            .collect::<Vec<_>>()
                            .join("; ")
                    );
                    if self.redo(vcs, item, &base, &[], &why).await? {
                        return Ok(());
                    }
                }
                let note = format!(
                    "the merged result fails {}",
                    failed
                        .iter()
                        .map(|(c, out)| format!("`{c}`: {}", octopus_core::prompt::clip(out, 600)))
                        .collect::<Vec<_>>()
                        .join("; ")
                );
                self.board
                    .transition(&item.id, &from, Status::Rejected, Some(&note))
                    .await?;
                self.board
                    .event(
                        "integration_rejected",
                        Some(&item.id),
                        json!({"failed": failed.iter().map(|(c, _)| c).collect::<Vec<_>>()}),
                    )
                    .await?;
            }
            Err(e) => {
                let note = format!("integration failed: {e}");
                self.board
                    .transition(&item.id, &from, Status::Rejected, Some(&note))
                    .await?;
                self.board
                    .event("integration_rejected", Some(&item.id), json!({"error": e}))
                    .await?;
            }
        }
        self.report_back(item).await
    }

    /// A delegated item reports back to the item that delegated it.
    async fn report_back(&self, item: &Item) -> Result<()> {
        if let (Some(parent), Some(now)) = (&item.parent, self.board.item(&item.id).await?) {
            self.board
                .send(
                    &item.id,
                    parent,
                    "report",
                    &format!(
                        "{} ended {}{}",
                        item.id,
                        now.status,
                        now.note.map(|n| format!(": {n}")).unwrap_or_default()
                    ),
                    Some(&item.id),
                )
                .await?;
        }
        Ok(())
    }

    async fn finished_worker(
        &self,
        vcs: &Vcs,
        settings: &Settings,
        worker: &str,
        stopped: Option<&'static str>,
        out: Outcome,
    ) -> Result<()> {
        let Some(item) = self
            .board
            .items()
            .await?
            .into_iter()
            .find(|i| i.worker.as_deref() == Some(worker))
        else {
            return Ok(());
        };
        let status = match (stopped, out.verified) {
            (Some(s), _) => s,
            (None, true) => "verified",
            (None, false) if out.unchecked => "unchecked",
            (None, false) => "failed",
        };
        let summary = out
            .failure
            .clone()
            .map_or_else(|| out.summary.clone(), |f| format!("{f}. {}", out.summary));
        self.board
            .end_worker(worker, status, &summary, out.task_id.as_deref())
            .await?;
        if item.status != Status::Running {
            // Cancelled meanwhile: nothing of it reaches the project.
            return Ok(());
        }
        if stopped == Some("redirected") {
            self.board
                .transition(
                    &item.id,
                    &[Status::Running],
                    Status::Pending,
                    Some("redirected by the Orchestrator"),
                )
                .await?;
            return Ok(());
        }
        if (out.verified || out.unchecked) && stopped.is_none() {
            // What nothing checked never reaches the project unseen.
            if settings.require_approval || out.unchecked {
                let note = if out.unchecked {
                    "done, but no check proves it: look at the change"
                } else {
                    "verified; waiting for the user's approval"
                };
                self.board
                    .transition(
                        &item.id,
                        &[Status::Running],
                        Status::AwaitingApproval,
                        Some(note),
                    )
                    .await?;
                self.board
                    .event(
                        "approval_requested",
                        Some(&item.id),
                        json!({"worker": worker}),
                    )
                    .await?;
                return Ok(());
            }
            return self.integrate_item(vcs, settings, &item).await;
        }
        let why = match stopped {
            Some("timed_out") => format!(
                "its worker ran past the {}-minute lease",
                settings.worker_minutes
            ),
            _ => out.failure.unwrap_or_else(|| "it did not verify".into()),
        };
        self.board
            .event(
                if stopped == Some("timed_out") {
                    "timeout"
                } else {
                    "verification_failed"
                },
                Some(&item.id),
                json!({"worker": worker, "why": why}),
            )
            .await?;
        if item.attempts.saturating_sub(item.redone) < settings.max_attempts {
            // A replacement worker takes the next attempt (spec §52).
            self.board
                .transition(&item.id, &[Status::Running], Status::Pending, Some(&why))
                .await?;
            self.board
                .event("worker_replaced", Some(&item.id), json!({"after": worker}))
                .await?;
        } else {
            self.board
                .transition(&item.id, &[Status::Running], Status::Failed, Some(&why))
                .await?;
            self.board
                .event(
                    "task_failed",
                    Some(&item.id),
                    json!({"attempts": item.attempts, "why": why}),
                )
                .await?;
        }
        Ok(())
    }

    fn digest(
        goal: Option<&str>,
        settings: &Settings,
        events: &[Event],
        inbox: &[crate::board::Message],
    ) -> String {
        let mut out = String::new();
        if let Some(g) = goal {
            out.push_str(&format!("Goal: {g}\n"));
            out.push_str(&format!(
                "Checks you may give work items: {}\n",
                agent::allowed_list(settings)
            ));
            if !settings.other_workers.is_empty() {
                out.push_str(&format!("{}\n", agent::workers_list(settings)));
            }
            out.push('\n');
        }
        out.push_str("Since you were last called:\n");
        for e in events {
            out.push_str(&format!(
                "- {}{}: {}\n",
                e.kind,
                e.item
                    .as_deref()
                    .map(|i| format!(" {i}"))
                    .unwrap_or_default(),
                octopus_core::prompt::clip(&e.detail.to_string(), 600)
            ));
        }
        for m in inbox {
            out.push_str(&format!(
                "- message from {} [{}]: {}\n",
                m.from,
                m.kind,
                octopus_core::prompt::clip(&m.body, 2_000)
            ));
        }
        out.push_str("\nDecide what happens next. Call board for the full picture.");
        out
    }

    /// The conversation with the Orchestrator so far, also that of earlier
    /// orchestrations: an answer to its question is one after a restart too.
    fn talk(&self) -> PathBuf {
        crate::dir(&self.state_dir).join("conversation.json")
    }

    fn recall(&self) -> Vec<Message> {
        std::fs::read(self.talk())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn remember(&self, conversation: &[Message]) -> Result<()> {
        // Whole or not at all: it is read again after a crash.
        let to = self.talk();
        let new = to.with_extension("new");
        std::fs::write(&new, serde_json::to_vec(conversation)?)?;
        std::fs::rename(new, to)?;
        Ok(())
    }

    /// Runs the orchestration until the Orchestrator finishes it, the work
    /// on the board is done (without a model), the budget runs out,
    /// orchestration is disabled, or `cancel` fires. `goal`, when given,
    /// starts a new goal.
    pub async fn run(&self, goal: Option<&str>, cancel: &CancellationToken) -> Result<Report> {
        let mut settings = self.board.settings().await?;
        if !settings.enabled {
            return Err(OrchestratorError::Invalid(
                "the Orchestrator is disabled for this project; enable it first".into(),
            ));
        }
        let vcs = self.versions()?;
        self.recover().await?;
        if let Some(g) = goal {
            self.board.set_goal(g).await?;
            self.board.set_finished(None).await?;
            self.board.event("goal", None, json!({"goal": g})).await?;
        }
        let mut report = Report {
            finished: None,
            stopped: None,
            said: None,
            items: BTreeMap::new(),
            invocations: 0,
            orchestrator_usage: Usage::default(),
            worker_usage: Usage::default(),
        };
        let mut conversation = self.recall();
        let mut thinking: Option<Thinking> = None;
        let thought = Arc::new(Notify::new());
        // Why the model is asked no more, and how often it failed in a row.
        let mut down: Option<String> = None;
        let mut tries = 0u32;
        let mut wait_until = Utc::now();
        // It failed in the middle of a turn, which has to be gone on with.
        let mut cut_short: Option<String> = None;
        let mut live: BTreeMap<String, Live> = BTreeMap::new();
        let mut set: JoinSet<(String, Outcome)> = JoinSet::new();
        let mut ids: BTreeMap<tokio::task::Id, String> = BTreeMap::new();
        let mut held: BTreeSet<(String, String)> = BTreeSet::new();
        // Why its last call came to nothing, if it did.
        let mut fault: Option<String> = None;
        let mut idle_reported = false;
        // It asked the user, and nothing can happen before the answer.
        let mut asked = false;
        let mut deadlock_reported = false;
        loop {
            if cancel.is_cancelled() {
                report.stopped = Some("cancelled".into());
                break;
            }
            settings = self.board.settings().await?;
            if !settings.enabled {
                report.stopped = Some("the Orchestrator was disabled".into());
                break;
            }
            let cursor = self.board.cursor().await?;
            let events = self.board.events_since(cursor, 500).await?;
            // Cancellations, redirects and expired leases stop workers.
            let items = self.board.items().await?;
            let redirected = |item: &str, since: i64| {
                events.iter().any(|e| {
                    e.kind == "redirect" && e.seq > since && e.item.as_deref() == Some(item)
                })
            };
            for (w, l) in &mut live {
                let it = items.iter().find(|i| i.id == l.item);
                if it.is_some_and(|i| i.status == Status::Cancelled) {
                    l.stop("cancelled");
                } else if redirected(&l.item, l.since) {
                    l.stop("redirected");
                } else if it.is_some_and(|i| i.worker.as_deref() == Some(w.as_str()))
                    && Utc::now() > l.deadline
                {
                    l.stop("timed_out");
                }
            }
            // A worker that does not wind down is aborted.
            let stuck: Vec<String> = live
                .iter()
                .filter(|(_, l)| l.stopped_at.is_some_and(|t| Utc::now() > t + GRACE))
                .map(|(w, _)| w.clone())
                .collect();
            for w in stuck {
                if let Some(l) = live.remove(&w) {
                    l.abort.abort();
                    let out = Outcome {
                        state: "aborted".into(),
                        failure: Some("it did not stop when asked and was aborted".into()),
                        ..Outcome::default()
                    };
                    self.finished_worker(&vcs, &settings, &w, l.stopped, out)
                        .await?;
                }
            }
            // Approved work is integrated.
            for i in items.iter().filter(|i| i.status == Status::Approved) {
                self.integrate_item(&vcs, &settings, i).await?;
            }
            self.board.block_dependents().await?;
            if !settings.paused {
                self.dispatch(&vcs, &settings, &mut live, &mut set, &mut ids, &mut held)
                    .await?;
            }
            // What it thought of meanwhile.
            if let Some(t) = thinking.take_if(|t| t.task.is_finished()) {
                let (turn, talk) = t.task.await.unwrap_or_else(|e| {
                    let why = Some(format!("the Orchestrator crashed: {e}"));
                    let turn = Turn {
                        stopped: why.clone(),
                        failed: why,
                        ..Turn::default()
                    };
                    (turn, conversation.clone())
                });
                report.invocations += 1;
                report.orchestrator_usage.add(&turn.usage);
                let _ = std::fs::write(
                    crate::dir(&self.state_dir).join("last_turn.json"),
                    serde_json::to_vec_pretty(&json!({"invocation": report.invocations,
                        "text": turn.text, "refused": turn.refused, "stopped": turn.stopped}))?,
                );
                cut_short = None;
                if turn.failed.is_none() || turn.did {
                    conversation = talk;
                    self.remember(&conversation)?;
                    if let Some(last) = t.last {
                        self.board.set_cursor(last).await?;
                    }
                } else {
                    // It has not seen them.
                    self.board.put_back(&t.inbox).await?;
                }
                if let Some(why) = turn.failed {
                    tries += 1;
                    if !turn.again || tries > TRIES {
                        self.board
                            .event("model_failed", None, json!({"why": why}))
                            .await?;
                        down = Some(why);
                        continue;
                    }
                    let wait = self.tick * 10 * 4u32.pow(tries - 1);
                    self.board
                        .event(
                            "model_failed",
                            None,
                            json!({"why": why, "again_in_seconds": wait.as_secs()}),
                        )
                        .await?;
                    wait_until = Utc::now()
                        + chrono::TimeDelta::from_std(wait).unwrap_or(chrono::TimeDelta::zero());
                    if turn.did {
                        cut_short = Some(why);
                    }
                    continue;
                }
                tries = 0;
                fault = turn.stopped;
                let text = turn.text.trim();
                asked = text.contains(['?', '？', '؟'])
                    || self
                        .board
                        .events_since(t.last.unwrap_or(0), 500)
                        .await?
                        .iter()
                        .any(|e| e.kind == "escalation");
                if !text.is_empty() {
                    report.said = Some(text.to_owned());
                    self.board
                        .send("orchestrator", "user", "said", text, None)
                        .await?;
                }
                // What the user wrote while it finished is not lost.
                if let Some(f) = turn.finished
                    && !self.board.has_unread("orchestrator").await?
                {
                    self.board.set_finished(Some(&f)).await?;
                    self.board
                        .event("finished", None, json!({"summary": f}))
                        .await?;
                    report.finished = Some(f);
                    break;
                }
                continue;
            }
            // Judgement, when an event needs it.
            let events = self.board.events_since(cursor, 500).await?;
            let inbox_waiting = self.board.has_unread("orchestrator").await?;
            let needs = inbox_waiting
                || cut_short.is_some()
                || events.iter().any(|e| JUDGEMENT.contains(&e.kind.as_str()));
            let brain = self.brain.as_ref().filter(|_| down.is_none());
            if let Some(brain) = brain
                && needs
                && thinking.is_none()
                && Utc::now() >= wait_until
            {
                let spent =
                    report.orchestrator_usage.tokens_in + report.orchestrator_usage.tokens_out;
                // An agent works on its user's plan, which has limits of its
                // own; what it reads again at each call is not a cost here.
                let counted = !brain.model_ref().starts_with("agent/");
                if report.invocations >= settings.max_invocations
                    || (counted && spent >= settings.max_tokens)
                {
                    self.board
                        .event(
                            "resource_exhausted",
                            None,
                            json!({"invocations": report.invocations, "tokens": spent}),
                        )
                        .await?;
                    // Work under way still ends and is brought in.
                    down = Some("the Orchestrator's budget is spent".into());
                    continue;
                }
                let inbox = self.board.take_inbox("orchestrator").await?;
                let goal = self.board.goal().await?;
                let mut prompt = Self::digest(goal.as_deref(), &settings, &events, &inbox);
                if let Some(why) = &cut_short {
                    prompt = format!("Your last turn was cut short ({why}). Go on.\n\n{prompt}");
                }
                let job = Thought {
                    brain: brain.clone(),
                    board: self.board.clone(),
                    repo: self.repo.clone(),
                    state_dir: self.state_dir.clone(),
                    settings: settings.clone(),
                    conversation: conversation.clone(),
                    prompt,
                    tokens_left: if counted {
                        settings.max_tokens.saturating_sub(spent)
                    } else {
                        u64::MAX
                    },
                };
                let done = thought.clone();
                thinking = Some(Thinking {
                    task: tokio::spawn(async move {
                        let r = job.think().await;
                        done.notify_one();
                        r
                    }),
                    last: events.last().map(|e| e.seq),
                    inbox,
                });
            } else if brain.is_none()
                && down.is_none()
                && (needs || events.len() >= 400)
                && let Some(last) = events.last()
            {
                // Seen, with no one to judge it.
                self.board.set_cursor(last.seq).await?;
            } else if thinking.is_none()
                && !needs
                && events.len() >= 400
                && let Some(last) = events.last()
            {
                // Too many to keep, and none of them needs it.
                self.board.set_cursor(last.seq).await?;
            }
            let judging = thinking.is_some() || (needs && brain.is_some());
            let brainless = brain.is_none();
            let items = self.board.items().await?;
            let open = items.iter().any(|i| i.status == Status::Pending);
            if open || !live.is_empty() {
                (idle_reported, asked) = (false, false);
            }
            if live.is_empty() && !judging {
                let waiting_user = items.iter().any(|i| i.status == Status::AwaitingApproval);
                // Approved since it was last looked for: the next round brings
                // it in, and nothing has ended before that.
                let approved = items.iter().any(|i| i.status == Status::Approved);
                let ready = !self.board.ready().await?.is_empty();
                if settings.paused || waiting_user || approved {
                    // The user is next: wait for them.
                } else if open && !ready {
                    if brainless {
                        report.stopped = down
                            .take()
                            .or_else(|| Some("deadlock: pending work can never start".into()));
                        break;
                    }
                    if !deadlock_reported {
                        deadlock_reported = true;
                        let pending: Vec<&String> = items
                            .iter()
                            .filter(|i| i.status == Status::Pending)
                            .map(|i| &i.id)
                            .collect();
                        self.board
                            .event("deadlock", None, json!({"pending": pending}))
                            .await?;
                        continue;
                    }
                } else if !open {
                    if brainless {
                        report.stopped = down
                            .take()
                            .or_else(|| Some("all work on the board has ended".into()));
                        break;
                    }
                    if asked {
                        // Calling it again would only make it guess.
                        report.stopped = Some("the Orchestrator waits for your answer".into());
                        break;
                    }
                    if idle_reported {
                        report.stopped = fault
                            .take()
                            .or_else(|| Some("the Orchestrator planned nothing more".into()));
                        break;
                    }
                    idle_reported = true;
                    self.board
                        .event("idle", None, json!({"note": "all work has ended"}))
                        .await?;
                    continue;
                }
            } else {
                deadlock_reported = false;
            }
            // Wait for a worker to end, or the next look at the board.
            tokio::select! {
                Some(done) = set.join_next_with_id(), if !set.is_empty() => {
                    let (w, out) = match done {
                        Ok((id, (w, out))) => {
                            ids.remove(&id);
                            (w, out)
                        }
                        Err(e) => {
                            let Some(w) = ids.remove(&e.id()) else { continue };
                            if e.is_cancelled() {
                                // Aborted above, and already recorded.
                                continue;
                            }
                            (w, Outcome {
                                state: "crashed".into(),
                                failure: Some(format!("the worker crashed: {e}")),
                                ..Outcome::default()
                            })
                        }
                    };
                    report.worker_usage.add(&out.usage);
                    let stopped = live.remove(&w).and_then(|l| l.stopped);
                    self.finished_worker(&vcs, &settings, &w, stopped, out).await?;
                }
                () = thought.notified() => {}
                () = tokio::time::sleep(self.tick) => {}
                () = cancel.cancelled() => {}
            }
        }
        if let Some(t) = thinking {
            t.task.abort();
            self.board.put_back(&t.inbox).await?;
        }
        // Stopping leaves no worker running; their items go back to the
        // queue for the next orchestration.
        for l in live.values() {
            l.cancel.cancel();
        }
        while let Some(done) = set.join_next().await {
            if let Ok((w, out)) = done
                && live.contains_key(&w)
            {
                report.worker_usage.add(&out.usage);
                self.board
                    .end_worker(
                        &w,
                        "cancelled",
                        "stopped with the orchestration",
                        out.task_id.as_deref(),
                    )
                    .await?;
            }
        }
        for i in self.board.items().await? {
            if i.status == Status::Running {
                self.board
                    .transition(
                        &i.id,
                        &[Status::Running],
                        Status::Pending,
                        Some("stopped with the orchestration"),
                    )
                    .await?;
            }
        }
        for i in self.board.items().await? {
            *report.items.entry(i.status.to_string()).or_default() += 1;
        }
        if report.finished.is_none() {
            let clip =
                |s: &Option<String>| s.as_deref().map(|s| octopus_core::prompt::clip(s, 2_000));
            self.board
                .event(
                    "ended",
                    None,
                    json!({"why": clip(&report.stopped), "said": clip(&report.said)}),
                )
                .await?;
        }
        Ok(report)
    }
}
