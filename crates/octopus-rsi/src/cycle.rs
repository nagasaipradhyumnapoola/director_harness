//! The controlled improvement cycle (spec §49): understand the goal,
//! research, take a baseline, propose, prioritise, experiment in isolation,
//! evaluate independently, compare, keep or reject, learn, repeat within
//! the limits.
//!
//! Without the Orchestrator, RSI runs its experiments itself and keeps the
//! better candidates for the user to promote. With it, RSI also sends each
//! kept candidate to the Orchestrator as an evidence-backed
//! recommendation; the Orchestrator decides what the project does. RSI
//! never changes the project: experiments run in copies, and their results
//! reach it only through `promote`, which the user runs.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use futures_util::stream::{self, StreamExt};
use octopus_contracts::Usage;
use octopus_core::context::HostTools;
use octopus_orchestrator::board::{Board, Item, Status};
use octopus_orchestrator::integrate;
use octopus_orchestrator::worker::{Executor, Job};
use octopus_tools::Workspace;
use octopus_vcs::{Checkpoint, CheckpointKind, Flat, ObjectId, Vcs};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::archive::{Archive, Kind};
use crate::budget::{self, Spent, Stop};
use crate::config::{Config, Direction, MetricKind};
use crate::evaluate::{self, Measurement};
use crate::evolve::{self, HeldOutRunner, Variant};
use crate::strategist::{Brief, Hypothesis, Strategist};
use crate::verdict::{self, Verdict};
use crate::{Goal, RsiError, scratch};

/// The operating mode (spec §50).
pub enum Mode {
    /// Goal-oriented improvement: RSI alone.
    Independent,
    /// With the Orchestrator, which keeps operational authority.
    WithOrchestrator(Board),
}

impl Mode {
    fn name(&self) -> &'static str {
        match self {
            Self::Independent => "independent",
            Self::WithOrchestrator(_) => "orchestrated",
        }
    }
}

/// Everything one cycle needs.
pub struct Plan<'a> {
    pub repo: &'a Path,
    pub state_dir: &'a Path,
    pub cfg: &'a Config,
    pub strategist: &'a dyn Strategist,
    pub executor: Arc<dyn Executor>,
    pub mode: Mode,
    pub cancel: CancellationToken,
    /// The project's protected policy paths.
    pub policy_protected: Vec<String>,
    /// Commands the project forbids its workers.
    pub deny_commands: Vec<String>,
    /// Runs the held-out tasks skill and profile changes are judged on;
    /// without it those changes are not tried.
    pub held_out: Option<Arc<dyn HeldOutRunner>>,
    /// The goal it works for in persistent mode: the cycle begins with the
    /// best candidate of the goal and starts nothing after its end.
    pub goal: Option<&'a Goal>,
}

impl Plan<'_> {
    /// Whether nothing more may be started.
    fn over(&self) -> bool {
        self.cancel.is_cancelled() || self.goal.is_some_and(|g| Utc::now() >= g.until)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub cycle: String,
    pub mode: String,
    pub stop: Stop,
    pub spent: Spent,
    /// Candidates and how each ended.
    pub candidates: Vec<(String, String)>,
    /// The best candidate kept, with its gain over its base.
    pub best: Option<(String, f64)>,
    /// Candidates sent to the Orchestrator.
    pub recommended: Vec<String>,
    /// Strategies proposed, recorded for the user.
    pub strategies: Vec<String>,
    /// What became of a strategy on trial, if its trial ended.
    pub strategy: Option<String>,
    /// The candidate the next cycle would build on; none for the project.
    #[serde(default)]
    pub last: Option<String>,
    /// Why there were no ideas, when its model could not be asked.
    #[serde(default)]
    pub trouble: Option<String>,
}

/// What an experiment starts from: the baseline or a kept candidate.
#[derive(Clone)]
struct Base {
    /// A version id, or the candidate's id.
    label: String,
    /// The candidate it is, for the lineage of what is built on it.
    candidate: Option<String>,
    files: Flat,
    measurements: Vec<Measurement>,
}

/// A worker's tools beyond the project: none. An experiment's worker has
/// nobody to message; it reports through its result.
#[derive(Debug)]
struct NoBus;

#[octopus_providers::async_trait]
impl HostTools for NoBus {
    fn specs(&self) -> Vec<octopus_contracts::ToolSpec> {
        Vec::new()
    }
    async fn call(&self, name: &str, _args: &serde_json::Value) -> (String, bool) {
        (format!("{name} is not a tool of this run"), true)
    }
}

/// Where a candidate's files are kept: its full file list, the contents in
/// the project's version store.
pub fn files_path(state_dir: &Path, candidate: &str) -> PathBuf {
    crate::config::dir(state_dir)
        .join("candidates")
        .join(format!("{candidate}.json"))
}

pub fn load_files(state_dir: &Path, candidate: &str) -> Result<Flat, RsiError> {
    let b = std::fs::read(files_path(state_dir, candidate))?;
    serde_json::from_slice(&b).map_err(|e| RsiError::Other(format!("{candidate}: {e}")))
}

fn tokens(u: &Usage) -> u64 {
    u.tokens_in + u.tokens_out
}

/// Whether the primary metric has reached its target.
pub fn target_reached(cfg: &Config, m: &[Measurement]) -> bool {
    let Some(p) = cfg.primary() else { return false };
    let Some(t) = p.target else { return false };
    let Some(v) = m
        .iter()
        .find(|x| x.metric == p.name)
        .filter(|x| x.held())
        .and_then(Measurement::mean)
    else {
        return false;
    };
    match p.direction {
        Direction::Higher => v >= t,
        Direction::Lower => v <= t,
    }
}

fn describe(cfg: &Config) -> String {
    cfg.metrics
        .iter()
        .map(|m| {
            let what = match &m.kind {
                MetricKind::Pass => "passes when `{}` exits 0".replace("{}", &m.command),
                MetricKind::Number { .. } => format!(
                    "the number `{}` prints, {} is better",
                    m.command,
                    if m.direction == Direction::Higher {
                        "higher"
                    } else {
                        "lower"
                    }
                ),
            };
            let role = if m.primary {
                " (primary: the objective's measure)"
            } else if m.mandatory {
                " (must hold)"
            } else {
                ""
            };
            format!("- {}: {what}{role}", m.name)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn measured(m: &[Measurement]) -> String {
    m.iter()
        .map(|x| match x.mean() {
            Some(v) if x.held() => format!("- {}: {v}", x.metric),
            Some(v) => format!("- {}: {v} (not every run was clean)", x.metric),
            None => format!(
                "- {}: no reading ({})",
                x.metric,
                x.tail.lines().last().unwrap_or("").trim()
            ),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn key(title: &str) -> String {
    title
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The hypotheses worth trying, best value first: new, complete, and no
/// more than `n`. Strategy changes are left out: they are recorded for the
/// user and change RSI's way of working only through a trial (`strategy`).
pub fn prioritize(
    mut hyps: Vec<Hypothesis>,
    tried: &BTreeSet<String>,
    n: usize,
) -> Vec<Hypothesis> {
    let mut seen = tried.clone();
    hyps.retain(|h| {
        let complete = match h.kind {
            Kind::Project => !h.change.trim().is_empty(),
            Kind::Skill => {
                h.skill
                    .as_deref()
                    .is_some_and(octopus_core::skills::valid_name)
                    && h.text.as_deref().is_some_and(|t| !t.trim().is_empty())
            }
            Kind::Profile => h.profile.as_deref().is_some_and(|p| {
                p != "bare"
                    && octopus_core::profile::Profile::ALL
                        .iter()
                        .any(|x| x.as_str() == p)
            }),
            Kind::Strategy => false,
        };
        complete && h.expected_gain.is_finite() && seen.insert(key(&h.title))
    });
    let value = |h: &Hypothesis| h.expected_gain / h.cost.clamp(0.5, 5.0);
    hyps.sort_by(|a, b| value(b).total_cmp(&value(a)));
    hyps.truncate(n);
    hyps
}

struct Shared<'a> {
    plan: &'a Plan<'a>,
    vcs: &'a Vcs,
    archive: &'a Archive,
    cycle: &'a str,
    generation: u32,
    base: &'a Base,
    spent: &'a Mutex<Spent>,
}

/// One skill or profile change, judged on the held-out tasks: each runs in
/// a fresh copy of the base with the current harness and with the change.
/// Nothing of the project changes, and the strategist never sees the tasks.
async fn harness_experiment(
    s: &Shared<'_>,
    h: Hypothesis,
    runner: &dyn HeldOutRunner,
) -> Result<(String, Verdict), RsiError> {
    let plan = s.plan;
    let variant = match h.kind {
        Kind::Skill => Variant::Skill {
            name: h.skill.clone().unwrap_or_default(),
            text: h.text.clone().unwrap_or_default(),
        },
        _ => Variant::Profile {
            name: h.profile.clone().unwrap_or_default(),
        },
    };
    let text = format!("{}\n\n{}", h.title, h.change);
    let id = s
        .archive
        .add_candidate(
            s.cycle,
            s.generation,
            s.base.candidate.as_deref(),
            h.kind,
            &text,
            &s.base.label,
        )
        .await?;
    let (files, vcs, state) = (&s.base.files, s.vcs, plan.state_dir);
    let compared = evolve::compare(&plan.cfg.held_out, runner, &variant, |i, which| {
        let dir = scratch(state, &format!("held-{id}-{i}-{which}"))?;
        let ws = Workspace::new(&dir).map_err(|e| RsiError::Other(e.to_string()))?;
        vcs.materialize_files(files, &ws)?;
        Ok(dir)
    })
    .await;
    let cmp = match compared {
        Ok(c) => c,
        Err(e) => {
            s.archive.failed(&id, &e.to_string(), &json!(null)).await?;
            return Err(e);
        }
    };
    let verdict = match cmp.decision.as_str() {
        "accepted" => Verdict::Preserve {
            gain: cmp.gain,
            notes: vec![cmp.reason.clone()],
        },
        "escalated" => Verdict::Escalate {
            reason: cmp.reason.clone(),
            gain: cmp.gain,
        },
        _ => Verdict::Reject {
            reason: cmp.reason.clone(),
        },
    };
    s.spent.lock().await.tokens += cmp
        .current
        .iter()
        .chain(&cmp.variant)
        .map(|r| r.tokens)
        .sum::<u64>();
    s.archive
        .judged(
            &id,
            "",
            &[],
            &plan.cfg.fingerprint(),
            &[],
            &verdict,
            &json!({"variant": variant, "comparison": cmp}),
        )
        .await?;
    s.archive
        .learn(
            Some(&id),
            matches!(verdict, Verdict::Preserve { .. }),
            &format!("{} ({} change): {}", h.title, h.kind.as_str(), cmp.reason),
        )
        .await?;
    Ok((id, verdict))
}

/// One experiment: a worker makes the change in a copy of the base, then
/// Octopus measures the result in another copy and judges it.
async fn experiment(s: &Shared<'_>, h: Hypothesis) -> Result<(String, Verdict), RsiError> {
    let plan = s.plan;
    let cfg = plan.cfg;
    let text = format!("{}\n\n{}", h.title, h.change);
    let id = s
        .archive
        .add_candidate(
            s.cycle,
            s.generation,
            s.base.candidate.as_deref(),
            h.kind,
            &text,
            &s.base.label,
        )
        .await?;
    let dir = scratch(plan.state_dir, &format!("exp-{id}"))?;
    let copy = dir.join("copy");
    std::fs::create_dir_all(&copy)?;
    let ws = Workspace::new(&copy).map_err(|e| RsiError::Other(e.to_string()))?;
    s.vcs.materialize_files(&s.base.files, &ws)?;

    let protected = cfg.protected_paths(&plan.policy_protected);
    let objective = format!(
        "{}\n\nWhy: {}\n\nYou are running an experiment for Octopus's improvement strategist, in an \
         isolated copy of the project. Make the change above and nothing else. Do not change these \
         paths: {}. Octopus measures the result itself afterwards.",
        h.change,
        if h.rationale.is_empty() {
            "it should improve the objective"
        } else {
            &h.rationale
        },
        protected.join(", ")
    );
    let now = Utc::now();
    let item = Item {
        id: id.clone(),
        parent: None,
        created_by: "rsi".into(),
        title: h.title.clone(),
        objective,
        // The worker aims to keep what must hold; Octopus checks again.
        checks: cfg
            .metrics
            .iter()
            .filter(|m| m.mandatory && m.kind == MetricKind::Pass)
            .map(|m| m.command.clone())
            .collect(),
        depends_on: Vec::new(),
        status: Status::Running,
        attempts: 1,
        touches: Vec::new(),
        redone: 0,
        beside: Vec::new(),
        depth: 0,
        worker: Some(id.clone()),
        base_version: Some(s.base.label.clone()),
        version: None,
        note: None,
        guidance: None,
        who: None,
        created_at: now,
        updated_at: now,
    };
    let job = Job {
        item,
        worker: id.clone(),
        workspace: copy.clone(),
        repo: Some(plan.repo.to_path_buf()),
        state_dir: dir.join("state"),
        bus: Arc::new(NoBus),
        max_calls: cfg.budget.worker_calls,
        max_minutes: cfg.budget.worker_minutes,
        deny_commands: plan.deny_commands.clone(),
        who: None,
    };
    let outcome = plan.executor.run(job, plan.cancel.child_token()).await;
    s.spent.lock().await.tokens += tokens(&outcome.usage);

    let cand = integrate::files_of(s.vcs, &ws, &copy).map_err(RsiError::Other)?;
    let ch = octopus_vcs::tree::changes(&s.base.files, &cand);
    let changed: Vec<String> = ch
        .added
        .iter()
        .chain(&ch.modified)
        .chain(&ch.removed)
        .cloned()
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    if plan.cancel.is_cancelled() {
        // Half a change says nothing about the idea.
        s.archive.cut_off(&id).await?;
        let reason = "interrupted".to_owned();
        return Ok((id, Verdict::Reject { reason }));
    }
    if changed.is_empty() {
        let why = format!(
            "it changed nothing{}",
            outcome
                .failure
                .as_deref()
                .map(|f| format!(" ({f})"))
                .unwrap_or_default()
        );
        s.archive.failed(&id, &why, &outcome.usage).await?;
        s.archive
            .learn(Some(&id), false, &format!("{}: {why}", h.title))
            .await?;
        return Ok((id, Verdict::Reject { reason: why }));
    }
    let list = serde_json::to_vec(&cand).map_err(|e| RsiError::Other(e.to_string()))?;
    let path = files_path(plan.state_dir, &id);
    std::fs::create_dir_all(path.parent().unwrap_or(plan.state_dir))?;
    std::fs::write(&path, &list)?;
    let digest = octopus_tools::sha256_bytes(&list);

    // Measured where nothing of the experiment ran.
    let eval = scratch(plan.state_dir, &format!("eval-{id}"))?;
    let ews = Workspace::new(&eval).map_err(|e| RsiError::Other(e.to_string()))?;
    s.vcs.materialize_files(&cand, &ews)?;
    crate::equip(plan.repo, &eval).await;
    let m = evaluate::measure(cfg, &eval).await;
    let _ = std::fs::remove_dir_all(&eval);

    let fp = cfg.fingerprint();
    let v = verdict::judge(
        cfg,
        &fp,
        &s.base.measurements,
        &fp,
        &m,
        &changed,
        &plan.policy_protected,
    );
    s.archive
        .judged(&id, &digest, &changed, &fp, &m, &v, &outcome.usage)
        .await?;
    let lesson = match &v {
        Verdict::Preserve { notes, .. } => format!("{}: kept, {}", h.title, notes.join("; ")),
        Verdict::Reject { reason } => format!("{}: rejected, {reason}", h.title),
        Verdict::Escalate { reason, .. } => format!("{}: escalated, {reason}", h.title),
    };
    s.archive
        .learn(Some(&id), matches!(v, Verdict::Preserve { .. }), &lesson)
        .await?;
    Ok((id, v))
}

/// What a goal has reached, to go on from there: its candidate, as long as
/// the project is still the one it was made for and it is measured alike.
async fn reached(
    archive: &Archive,
    state_dir: &Path,
    goal: &Goal,
    version: &str,
    fingerprint: &str,
) -> Result<Option<Base>, RsiError> {
    let Some(id) = &goal.best else {
        return Ok(None);
    };
    let line = archive.lineage(id).await?;
    let same = line.first().is_some_and(|r| r.base_version == version);
    let Some(c) = archive.candidate(id).await?.filter(|c| {
        same && c.fingerprint.as_deref() == Some(fingerprint)
            && files_path(state_dir, &c.id).is_file()
    }) else {
        return Ok(None);
    };
    Ok(Some(Base {
        label: c.id.clone(),
        files: load_files(state_dir, &c.id)?,
        candidate: Some(c.id),
        measurements: c.measurements,
    }))
}

/// Runs one cycle to its end.
pub async fn run(plan: Plan<'_>) -> Result<Report, RsiError> {
    let cfg = plan.cfg;
    cfg.check()?;
    let vcs = crate::versions(plan.repo, plan.state_dir)?;
    let archive = Archive::open(plan.state_dir).await?;
    // A cycle cannot outlive its time budget and one experiment's limit.
    let stale = chrono::Duration::minutes(
        i64::try_from(
            cfg.budget
                .max_minutes
                .saturating_add(cfg.budget.worker_minutes)
                .saturating_add(10),
        )
        .unwrap_or(1_000_000)
        .min(1_000_000),
    );
    if let Some(live) = archive.recover(stale).await? {
        archive.close().await;
        return Err(RsiError::Other(format!(
            "cycle {} is still running (started {})",
            live.id,
            live.started_at.format("%Y-%m-%d %H:%M UTC")
        )));
    }
    let fp = cfg.fingerprint();
    let baseline = match archive.latest_baseline().await? {
        // The user has worked since: improving what was there before would
        // end in changes that no longer fit.
        Some(b) if b.fingerprint == fp && crate::unchanged(plan.repo, &vcs, &b.version)? => b,
        _ => crate::take_baseline(plan.repo, plan.state_dir, cfg).await?,
    };
    let base_id = baseline
        .version
        .parse::<ObjectId>()
        .map_err(|e| RsiError::Other(format!("baseline {}: {e}", baseline.version)))?;
    // The Orchestrator's decisions on earlier recommendations are lessons.
    if let Mode::WithOrchestrator(board) = &plan.mode {
        let said = board
            .take_inbox("rsi")
            .await
            .map_err(|e| RsiError::Other(e.to_string()))?;
        for m in said {
            archive
                .learn(None, true, &format!("The Orchestrator decided: {}", m.body))
                .await?;
        }
    }
    // RSI's own way of looking, kept by the user or on trial.
    let active = crate::strategy::load(plan.state_dir)?.active().cloned();
    let cycle = archive
        .start_cycle(
            &cfg.objective,
            plan.mode.name(),
            &baseline.id,
            active.as_ref().map(|s| s.id.as_str()),
        )
        .await?;
    let mut base = Base {
        label: baseline.version.clone(),
        candidate: None,
        files: vcs.files(&base_id)?,
        measurements: baseline.measurements.clone(),
    };
    if let Some(g) = plan.goal {
        archive.works_for(&g.id, &cycle).await?;
        if let Some(b) = reached(&archive, plan.state_dir, g, &baseline.version, &fp).await? {
            base = b;
        }
    }
    let spent = Mutex::new(Spent::new(Utc::now()));
    let protected = cfg.protected_paths(&plan.policy_protected);
    let mut report = Report {
        cycle: cycle.clone(),
        mode: plan.mode.name().into(),
        stop: Stop::Stopped,
        spent: Spent::new(Utc::now()),
        candidates: Vec::new(),
        best: None,
        recommended: Vec::new(),
        strategies: Vec::new(),
        strategy: None,
        last: None,
        trouble: None,
    };

    let brief =
        |base: &Base, tried: String, lessons: String, research, generation, wanted, said| Brief {
            objective: cfg.objective.clone(),
            metrics: describe(cfg),
            measured: measured(&base.measurements),
            protected: protected.clone(),
            tried,
            lessons,
            research,
            generation,
            wanted,
            strategy: active.as_ref().map(|s| s.text.clone()),
            said,
        };
    let heard = async || match plan.goal {
        Some(g) => archive.hear(&g.id).await.map(Some),
        None => Ok(None),
    };

    // Understand the goal and research it.
    let first = brief(
        &base,
        String::new(),
        String::new(),
        None,
        0,
        0,
        heard().await?,
    );
    let research = match plan.strategist.research(&first).await {
        Ok((r, u)) => {
            spent.lock().await.tokens += tokens(&u);
            archive
                .learn(
                    None,
                    true,
                    &format!(
                        "Research: requires {}; gaps: {}",
                        r.requires,
                        r.gaps.join("; ")
                    ),
                )
                .await?;
            Some(r)
        }
        Err(e) => {
            archive
                .learn(None, false, &format!("Research failed: {e}"))
                .await?;
            None
        }
    };

    let mut generation = 0u32;
    let stop = loop {
        if plan.cancel.is_cancelled() {
            break Stop::Stopped;
        }
        let reached = target_reached(cfg, &base.measurements);
        if let Some(s) = budget::stop(&cfg.budget, &*spent.lock().await, Utc::now(), reached) {
            break s;
        }
        if plan.over() {
            break Stop::Deadline;
        }
        generation += 1;
        let all = archive.candidates(None).await?;
        let tried: BTreeSet<String> = all
            .iter()
            .filter(|c| c.status != "interrupted")
            .map(|c| key(c.hypothesis.lines().next().unwrap_or("")))
            .collect();
        let tried_text = archive.tried(30).await?;
        let lessons = archive.lessons(20).await?;
        let left = {
            let s = spent.lock().await;
            cfg.budget.max_iterations.saturating_sub(s.iterations)
        };
        let wanted = cfg.budget.per_generation.min(left);
        let proposed = plan
            .strategist
            .propose(&brief(
                &base,
                tried_text,
                lessons,
                research.clone(),
                generation,
                wanted,
                heard().await?,
            ))
            .await;
        let hyps = match proposed {
            Ok((h, u)) => {
                spent.lock().await.tokens += tokens(&u);
                // Strategies are recorded for the user, never run.
                let mut fresh = tried.clone();
                for st in h.iter().filter(|h| h.kind == Kind::Strategy) {
                    if !st.change.trim().is_empty() && fresh.insert(key(&st.title)) {
                        let text = format!("{}\n\n{}", st.title, st.change);
                        let id = archive
                            .propose_strategy(&cycle, generation, &text, &base.label)
                            .await?;
                        report.strategies.push(id);
                    }
                }
                prioritize(h, &tried, wanted as usize)
            }
            Err(e) => {
                archive
                    .learn(
                        None,
                        false,
                        &format!("Generation {generation}: no proposals ({e})"),
                    )
                    .await?;
                report.trouble = Some(e);
                Vec::new()
            }
        };
        // Skill and profile changes are judged on held-out tasks, project
        // changes by the metrics.
        let (harness, hyps): (Vec<_>, Vec<_>) = hyps
            .into_iter()
            .partition(|h| matches!(h.kind, Kind::Skill | Kind::Profile));
        let runner = plan.held_out.clone().filter(|_| !cfg.held_out.is_empty());
        let harness = if runner.is_some() {
            harness
        } else {
            for h in &harness {
                archive
                    .learn(
                        None,
                        false,
                        &format!(
                            "{} was not tried: a {} change is judged on held-out tasks, and there are none",
                            h.title,
                            h.kind.as_str()
                        ),
                    )
                    .await?;
            }
            Vec::new()
        };
        if hyps.is_empty() && harness.is_empty() {
            break Stop::DiminishingReturns;
        }
        spent.lock().await.iterations +=
            u32::try_from(hyps.len() + harness.len()).unwrap_or(u32::MAX);

        let shared = Shared {
            plan: &plan,
            vcs: &vcs,
            archive: &archive,
            cycle: &cycle,
            generation,
            base: &base,
            spent: &spent,
        };
        let results: Vec<Result<(String, Verdict), RsiError>> = stream::iter(hyps)
            // One under way may end; the next is not begun once it is over.
            .take_while(|_| std::future::ready(!plan.over()))
            .map(|h| experiment(&shared, h))
            .buffer_unordered(cfg.budget.concurrency.max(1) as usize)
            .collect()
            .await;
        // Each runs every held-out task twice: one at a time.
        let mut judged_harness = Vec::new();
        if let Some(r) = &runner {
            for h in harness.into_iter().take_while(|_| !plan.over()) {
                judged_harness.push(harness_experiment(&shared, h, r.as_ref()).await);
            }
        }

        let mut best: Option<(String, f64)> = None;
        let judged = results
            .into_iter()
            .map(|r| (r, true))
            .chain(judged_harness.into_iter().map(|r| (r, false)));
        for (r, project) in judged {
            // One experiment that could not run is a lesson, not the end of
            // the cycle.
            let (id, v) = match r {
                Ok(x) => x,
                Err(e) => {
                    archive
                        .learn(
                            None,
                            false,
                            &format!("Generation {generation}: an experiment could not run: {e}"),
                        )
                        .await?;
                    continue;
                }
            };
            report.candidates.push((id.clone(), v.name().into()));
            // Only a project candidate is built on.
            if let Verdict::Preserve { gain, .. } = &v
                && project
                && best.as_ref().is_none_or(|(_, g)| gain > g)
            {
                best = Some((id.clone(), *gain));
            }
            // With the Orchestrator, kept and escalated candidates become
            // its decisions, with their evidence.
            if let Mode::WithOrchestrator(board) = &plan.mode
                && !matches!(v, Verdict::Reject { .. })
            {
                let c = archive.candidate(&id).await?;
                let body = json!({
                    "candidate": id,
                    "verdict": v,
                    "hypothesis": c.as_ref().map(|c| c.hypothesis.clone()),
                    "changed": c.as_ref().map(|c| c.changed.clone()),
                    "baseline": base.measurements,
                    "measured": c.as_ref().map(|c| c.measurements.clone()),
                    "evidence": c.as_ref().and_then(|c| c.usage.clone()),
                    "promote": format!("octopus rsi promote {id}"),
                });
                board
                    .send(
                        "rsi",
                        "orchestrator",
                        "recommendation",
                        &body.to_string(),
                        None,
                    )
                    .await
                    .map_err(|e| RsiError::Other(e.to_string()))?;
                archive.set_status(&id, "recommended").await?;
                report.recommended.push(id.clone());
            }
        }
        {
            let mut s = spent.lock().await;
            s.generations += 1;
            s.gains.push(best.as_ref().map_or(0.0, |(_, g)| *g));
        }
        // The next generation builds on the best kept candidate.
        if let Some((id, gain)) = best {
            if report.best.as_ref().is_none_or(|(_, g)| gain > *g) {
                report.best = Some((id.clone(), gain));
            }
            if let Some(c) = archive.candidate(&id).await? {
                base = Base {
                    label: id.clone(),
                    candidate: Some(id.clone()),
                    files: load_files(plan.state_dir, &id)?,
                    measurements: c.measurements,
                };
            }
        }
    };
    report.stop = stop;
    report.last.clone_from(&base.candidate);
    report.spent = spent.into_inner();
    archive
        .end_cycle(&cycle, stop.says(), &report.spent)
        .await?;
    report.strategy = crate::strategy::settle(plan.state_dir, &archive).await?;
    archive.close().await;
    Ok(report)
}

/// Applies a kept skill or profile change: the skill becomes the
/// project's (`.octopus/skills/<name>/SKILL.md`), the profile the
/// project's default for runs that choose one automatically. Only the user
/// runs this.
pub async fn promote_harness(
    repo: &Path,
    state_dir: &Path,
    candidate: &str,
    accept_escalated: bool,
) -> Result<String, RsiError> {
    let archive = Archive::open(state_dir).await?;
    let result = apply_harness(&archive, repo, state_dir, candidate, accept_escalated).await;
    archive.close().await;
    result
}

async fn apply_harness(
    archive: &Archive,
    repo: &Path,
    state_dir: &Path,
    candidate: &str,
    accept_escalated: bool,
) -> Result<String, RsiError> {
    let c = archive
        .candidate(candidate)
        .await?
        .ok_or_else(|| RsiError::Other(format!("no candidate {candidate}")))?;
    let ok = match c.status.as_str() {
        "preserved" | "recommended" => true,
        "escalated" => accept_escalated,
        _ => false,
    };
    if !ok {
        return Err(RsiError::Other(format!(
            "{candidate} is {}: only a kept candidate is promoted (an escalated one with --accept-escalated)",
            c.status
        )));
    }
    let variant: Variant = c
        .usage
        .as_ref()
        .and_then(|u| serde_json::from_value(u["variant"].clone()).ok())
        .ok_or_else(|| RsiError::Other(format!("{candidate} records no change to apply")))?;
    let said = match variant {
        Variant::Skill { name, text } => {
            if !octopus_core::skills::valid_name(&name) {
                return Err(RsiError::Other(format!("{name} is not a skill name")));
            }
            let dir = octopus_core::skills::project_root(repo).join(&name);
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join(octopus_core::skills::SKILL_FILE), text)?;
            format!(
                "skill {name} written to {}; project skills are used once you trust them",
                dir.display()
            )
        }
        Variant::Profile { name } => {
            let p = octopus_core::profile::Profile::ALL
                .into_iter()
                .find(|p| p.as_str() == name)
                .ok_or_else(|| RsiError::Other(format!("{name} is not a profile")))?;
            octopus_core::profile::save_default(
                state_dir,
                p,
                &format!("RSI candidate {candidate}"),
            )?;
            format!("runs that choose their profile automatically now use {name}")
        }
        Variant::Current => return Err(RsiError::Other("nothing to apply".into())),
    };
    archive.set_status(candidate, "promoted").await?;
    Ok(said)
}

/// Applies a kept candidate to the project, after its whole lineage is
/// merged with the project as it is now and measured again: every
/// mandatory property must hold on the merged result. Only the user runs
/// this (or the Orchestrator's verified work does the same through its
/// workers); an escalated candidate needs `accept_escalated`.
pub async fn promote(
    repo: &Path,
    state_dir: &Path,
    cfg: &Config,
    candidate: &str,
    accept_escalated: bool,
) -> Result<ObjectId, RsiError> {
    let archive = Archive::open(state_dir).await?;
    let c = archive
        .candidate(candidate)
        .await?
        .ok_or_else(|| RsiError::Other(format!("no candidate {candidate}")))?;
    if c.kind != Kind::Project {
        archive.close().await;
        return Err(RsiError::Other(format!(
            "{candidate} is a {} change, applied with promote_harness",
            c.kind.as_str()
        )));
    }
    let ok = match c.status.as_str() {
        "preserved" | "recommended" => {
            !matches!(c.verdict, Some(Verdict::Escalate { .. })) || accept_escalated
        }
        "escalated" => accept_escalated,
        _ => false,
    };
    if !ok {
        archive.close().await;
        return Err(RsiError::Other(format!(
            "{candidate} is {}: only a kept candidate is promoted (an escalated one with --accept-escalated)",
            c.status
        )));
    }
    let line = archive.lineage(candidate).await?;
    let root = line
        .first()
        .map_or(c.base_version.clone(), |r| r.base_version.clone());
    let base = root
        .parse::<ObjectId>()
        .map_err(|e| RsiError::Other(format!("{root}: {e}")))?;
    let files = load_files(state_dir, candidate)?;
    let vcs = crate::versions(repo, state_dir)?;
    let ws = Workspace::new(repo).map_err(|e| RsiError::Other(e.to_string()))?;
    let plan = vcs.plan_integration(&ws, &base, &files, &format!("RSI candidate {candidate}"))?;
    if !plan.conflicts.is_empty() {
        archive.close().await;
        return Err(RsiError::Other(format!(
            "it conflicts with changes the project made since: {}",
            plan.conflicts.join(", ")
        )));
    }
    let eval = scratch(state_dir, &format!("promote-{candidate}"))?;
    let ews = Workspace::new(&eval).map_err(|e| RsiError::Other(e.to_string()))?;
    vcs.materialize_files(&plan.result, &ews)?;
    crate::equip(repo, &eval).await;
    let m = evaluate::measure(cfg, &eval).await;
    let _ = std::fs::remove_dir_all(&eval);
    if let Some(broken) = cfg
        .metrics
        .iter()
        .filter(|x| x.mandatory)
        .find(|x| !m.iter().any(|y| y.metric == x.name && y.held()))
    {
        archive.close().await;
        return Err(RsiError::Other(format!(
            "{} does not hold on the project with the candidate merged in; nothing was changed",
            broken.name
        )));
    }
    let mut cp = Checkpoint::new(
        CheckpointKind::Verified,
        format!("RSI: {}", c.hypothesis.lines().next().unwrap_or(candidate)),
    );
    cp.created_by = "rsi".into();
    let v = vcs.apply_integration(&ws, &plan, cp)?;
    archive.set_status(candidate, "promoted").await?;
    // It was measured on just these files: that is what the project is worth
    // now, and what the next cycle has to beat.
    archive
        .add_baseline(&v.to_string(), &cfg.fingerprint(), &m)
        .await?;
    archive.close().await;
    Ok(v)
}

/// What the user sees of a candidate before it is applied.
#[derive(Debug, Serialize)]
pub struct CandidateLook {
    pub candidate: crate::archive::Candidate,
    /// What the project measured when it was tried.
    pub before: Vec<Measurement>,
    /// All it would change in the project, in git's form.
    pub diff: String,
    pub cut: bool,
}

pub async fn look(
    repo: &Path,
    state_dir: &Path,
    id: &str,
) -> Result<Option<CandidateLook>, RsiError> {
    let archive = Archive::open(state_dir).await?;
    let found = async {
        let Some(c) = archive.candidate(id).await? else {
            return Ok(None);
        };
        let cycles = archive.cycles().await?;
        let before = match cycles.iter().find(|x| x.id == c.cycle) {
            Some(x) => archive.baseline(&x.baseline).await?,
            None => None,
        };
        // It is applied with those it was built on.
        let line = archive.lineage(id).await?;
        let root = line
            .first()
            .map_or(c.base_version.clone(), |r| r.base_version.clone());
        Ok::<_, RsiError>(Some((c, before, root)))
    }
    .await;
    archive.close().await;
    let Some((candidate, before, root)) = found? else {
        return Ok(None);
    };
    let (mut diff, mut cut) = (String::new(), false);
    if candidate.kind == Kind::Project && files_path(state_dir, id).is_file() {
        let vcs = crate::versions(repo, state_dir)?;
        let files = load_files(state_dir, id)?;
        let base = vcs.files(&vcs.resolve(&root)?)?;
        let ch = octopus_vcs::tree::changes(&base, &files);
        let some: Flat = files
            .iter()
            .filter(|(p, _)| ch.added.contains(p) || ch.modified.contains(p))
            .map(|(p, f)| (p.clone(), f.clone()))
            .collect();
        // Two may look at the same time.
        let nonce = Utc::now().timestamp_nanos_opt().unwrap_or_default();
        let dir = scratch(state_dir, &format!("look-{id}-{nonce}"))?;
        let text = (|| {
            let ws = Workspace::new(&dir).map_err(|e| RsiError::Other(e.to_string()))?;
            vcs.materialize_files(&some, &ws)?;
            octopus_orchestrator::look::in_git_form(
                &vcs,
                &ws,
                &root,
                &files,
                octopus_orchestrator::look::DIFF,
            )
            .map_err(|e| RsiError::Other(e.to_string()))
        })();
        let _ = std::fs::remove_dir_all(&dir);
        (diff, cut) = text?;
    }
    Ok(Some(CandidateLook {
        candidate,
        before: before.map(|b| b.measurements).unwrap_or_default(),
        diff,
        cut,
    }))
}
