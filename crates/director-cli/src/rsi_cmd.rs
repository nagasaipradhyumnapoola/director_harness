//! `director rsi`: the goal-oriented improvement strategist (spec §47–50,
//! ADR-048). The user sets the objective, the metrics and the budget; RSI
//! researches, experiments in isolated copies and keeps what independent
//! evaluation shows is better. Only `promote` changes the project.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use director_core::secrets::Place;
use director_core::spending::By;
use director_orchestrator::board::Board;
use director_orchestrator::{AnyExecutor, Executor, Job, NativeExecutor, Outcome, Settings, Who};
use director_rsi::archive::{Archive, Kind};
use director_rsi::config::{self, Config, Direction, Metric, MetricKind, OnBreak};
use director_rsi::cycle::{self, Mode, Plan};
use director_rsi::evolve::{HeldOutRunner, HeldOutTask, TaskResult, Variant};
use director_rsi::strategist::ModelStrategist;
use tokio_util::sync::CancellationToken;

use crate::orchestrate_cmd::Mine;

#[derive(Args)]
pub struct RsiArgs {
    #[command(subcommand)]
    command: RsiCommand,
    #[arg(long, default_value = ".", global = true)]
    repo: PathBuf,
    #[arg(long, global = true)]
    state_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Args, Default)]
struct SetArgs {
    /// The objective, in your words: "Reduce token consumption".
    #[arg(long)]
    objective: Option<String>,
    /// Who thinks and tries: `preset/model`, `account@preset/model`, or an
    /// agent CLI of this computer (`agent/claude`, `agent/codex`).
    #[arg(long)]
    model: Option<String>,
    /// Let research read public web pages.
    #[arg(long, conflicts_with = "no_web")]
    web: bool,
    #[arg(long)]
    no_web: bool,
    /// What a candidate that breaks a mandatory metric gets.
    #[arg(long, value_parser = ["reject", "escalate"])]
    on_break: Option<String>,
    /// Measurements per metric and version, for noise.
    #[arg(long)]
    repeats: Option<u32>,
    /// A path no candidate may change (repeatable): the tests and
    /// benchmarks the metrics run, for instance.
    #[arg(long = "protect")]
    protect: Vec<String>,
    #[arg(long)]
    iterations: Option<u32>,
    #[arg(long)]
    generations: Option<u32>,
    #[arg(long)]
    per_generation: Option<u32>,
    #[arg(long)]
    concurrency: Option<u32>,
    #[arg(long)]
    worker_calls: Option<u32>,
    #[arg(long)]
    worker_minutes: Option<u64>,
    /// Minutes of a whole cycle.
    #[arg(long)]
    minutes: Option<u64>,
    #[arg(long)]
    tokens: Option<u64>,
    /// Generations in a row without a gain of --min-gain before stopping.
    #[arg(long)]
    patience: Option<u32>,
    #[arg(long)]
    min_gain: Option<f64>,
}

#[derive(Subcommand)]
enum MetricCommand {
    /// Adds a metric, or changes the one of that name.
    Add {
        name: String,
        /// Run by Director in a fresh copy of each version.
        #[arg(long)]
        command: String,
        /// A number the command prints, instead of pass or fail.
        #[arg(long)]
        number: bool,
        /// Where the number is: a regular expression, its first capture.
        #[arg(long, requires = "number")]
        pattern: Option<String>,
        /// Lower is better.
        #[arg(long)]
        lower: bool,
        /// The objective's own measure.
        #[arg(long)]
        primary: bool,
        /// Must never get worse.
        #[arg(long)]
        mandatory: bool,
        #[arg(long, default_value_t = 0.0)]
        min_effect: f64,
        #[arg(long, default_value_t = 0.0)]
        tolerance: f64,
        /// Reaching it ends the cycle.
        #[arg(long)]
        target: Option<f64>,
        #[arg(long, default_value_t = 600)]
        timeout: u64,
    },
    Remove {
        name: String,
    },
}

#[derive(Subcommand)]
enum RsiCommand {
    /// Sets the objective, model, protected paths and budget.
    Set(SetArgs),
    /// The metrics progress is measured by.
    Metric {
        #[command(subcommand)]
        command: MetricCommand,
    },
    Enable,
    Disable,
    /// The configuration and the current baseline.
    Show,
    /// Measures the project as it is now and keeps it as the baseline.
    Baseline,
    /// Runs one cycle: research, experiments, evaluation, within the budget.
    Run,
    /// Candidates, the latest cycle's or every one.
    Archive {
        #[arg(long)]
        all: bool,
    },
    /// A candidate and every one it was built on.
    Lineage {
        candidate: String,
    },
    /// What cycles learned, positive and negative.
    Lessons {
        #[arg(long, default_value_t = 30)]
        limit: u32,
    },
    /// Applies a kept candidate: a project change after measuring it again
    /// merged with the project as it is now; a skill or profile change to
    /// the project's skills or default profile.
    Promote {
        candidate: String,
        /// Promote a candidate whose gain came with a regression.
        #[arg(long)]
        accept_escalated: bool,
    },
    /// Tasks held out from research: skill and profile changes are judged
    /// on them, and the strategist never sees them.
    HeldOut {
        #[command(subcommand)]
        command: HeldOutCommand,
    },
    /// RSI's own way of looking for improvements: proposals and trials.
    Strategy {
        #[command(subcommand)]
        command: StrategyCommand,
    },
}

#[derive(Subcommand)]
enum HeldOutCommand {
    /// Adds a task; it counts as done only when every check passes.
    Add {
        task: String,
        #[arg(long = "check", required = true)]
        checks: Vec<String>,
    },
    /// Removes a task by its number in `list`.
    Remove {
        number: usize,
    },
    List,
}

#[derive(Subcommand)]
enum StrategyCommand {
    /// The kept strategy, the one on trial and those proposed.
    Show,
    /// Runs a proposed strategy for the next cycles. It is kept only if
    /// they do as well as the kept strategy's latest cycles.
    Trial { candidate: String },
    /// Ends a trial; the kept strategy stays.
    Stop,
}

/// Runs a held-out task as `director run` would, in the copy it is given,
/// with its own state folder.
struct CliRunner {
    who: Who,
    repo: PathBuf,
    /// The project's state, for the profile it runs with now.
    state: PathBuf,
    minutes: u64,
    calls: u32,
}

#[director_providers::async_trait]
impl HeldOutRunner for CliRunner {
    async fn run(&self, copy: &Path, task: &HeldOutTask, variant: &Variant) -> TaskResult {
        let Ok(exe) = std::env::current_exe() else {
            return TaskResult::default();
        };
        let state = copy.with_extension("state");
        let skills = copy.with_extension("skill");
        let mut cmd = tokio::process::Command::new(exe);
        cmd.arg("run")
            .arg("--repo")
            .arg(copy)
            .arg("--state-dir")
            .arg(&state)
            .arg("--task")
            .arg(&task.task)
            .arg("--json")
            .arg("--no-sync")
            .arg("--max-minutes")
            .arg(self.minutes.to_string())
            .arg("--max-calls")
            .arg(self.calls.to_string());
        match &self.who {
            Who::Model(m) => {
                cmd.arg("--model").arg(m);
            }
            Who::Agent(a) => {
                cmd.arg("--agent").arg(a.id);
                for (flag, v) in [("--agent-model", &a.model), ("--agent-effort", &a.effort)] {
                    if let Some(v) = v {
                        cmd.arg(flag).arg(v);
                    }
                }
            }
        }
        director_rsi::equip(&self.repo, copy).await;
        for c in &task.checks {
            cmd.arg("--check").arg(c);
        }
        // The current harness runs with the profile the project uses now.
        let saved = director_core::profile::saved_default(&self.state).map(|(p, _)| p.as_str());
        match variant {
            Variant::Profile { name } => {
                cmd.arg("--profile").arg(name);
            }
            Variant::Skill { name, text } => {
                let dir = skills.join(name);
                let wrote = std::fs::create_dir_all(&dir).and_then(|()| {
                    std::fs::write(dir.join(director_core::skills::SKILL_FILE), text)
                });
                if wrote.is_err() {
                    return TaskResult::default();
                }
                cmd.arg("--skill").arg(&dir);
                if let Some(p) = saved {
                    cmd.arg("--profile").arg(p);
                }
            }
            Variant::Current => {
                if let Some(p) = saved {
                    cmd.arg("--profile").arg(p);
                }
            }
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let limit = Duration::from_secs(self.minutes.saturating_mul(60).saturating_add(120));
        let out = tokio::time::timeout(limit, cmd.output()).await;
        let _ = std::fs::remove_dir_all(&state);
        let _ = std::fs::remove_dir_all(&skills);
        match out {
            Ok(Ok(o)) => result_of(&String::from_utf8_lossy(&o.stdout)),
            _ => TaskResult::default(),
        }
    }
}

/// An agent CLI makes RSI's experiments, as it does the Orchestrator's work.
struct ByAgent {
    who: String,
    inner: AnyExecutor,
}

#[director_providers::async_trait]
impl Executor for ByAgent {
    async fn run(&self, mut job: Job, cancel: CancellationToken) -> Outcome {
        job.who = Some(self.who.clone());
        self.inner.run(job, cancel).await
    }
}

/// The result line `director run --json` prints last.
fn result_of(stdout: &str) -> TaskResult {
    stdout
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|v| v["type"] == "result")
        .map(|v| {
            let r = &v["result"];
            let n = |k: &str| r["usage"][k].as_u64().unwrap_or(0);
            TaskResult {
                verified: r["state"] == "VERIFIED",
                tokens: n("tokens_in") + n("tokens_out"),
            }
        })
        .unwrap_or_default()
}

fn apply(c: &mut Config, a: SetArgs) {
    let b = &mut c.budget;
    if let Some(o) = a.objective {
        c.objective = o;
    }
    if let Some(m) = a.model {
        c.model = Some(m);
    }
    if a.web {
        c.web_research = true;
    }
    if a.no_web {
        c.web_research = false;
    }
    if let Some(o) = a.on_break {
        c.on_break = if o == "escalate" {
            OnBreak::Escalate
        } else {
            OnBreak::Reject
        };
    }
    if let Some(r) = a.repeats {
        c.repeats = r;
    }
    for p in a.protect {
        if !c.protected.contains(&p) {
            c.protected.push(p);
        }
    }
    macro_rules! set {
        ($($f:ident => $t:ident),*) => { $(if let Some(v) = a.$f { b.$t = v; })* };
    }
    set!(iterations => max_iterations, generations => max_generations, per_generation => per_generation,
         concurrency => concurrency, worker_calls => worker_calls, worker_minutes => worker_minutes,
         minutes => max_minutes, patience => patience, min_gain => min_gain);
    if a.tokens.is_some() {
        b.max_tokens = a.tokens;
    }
}

fn load(state: &std::path::Path) -> Result<Config> {
    config::load(state)?.ok_or_else(|| {
        anyhow!("RSI is not set up here: start with `director rsi set --objective \"...\"`")
    })
}

fn print<T: serde::Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

pub async fn run(args: RsiArgs) -> Result<std::process::ExitCode> {
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("repo {}", args.repo.display()))?;
    let state = crate::state_dir(&repo, args.state_dir.clone())?;
    let json = args.json;
    match args.command {
        RsiCommand::Set(a) => {
            let mut c = config::load(&state)?.unwrap_or_else(|| Config::new(""));
            apply(&mut c, a);
            if c.objective.trim().is_empty() {
                bail!("an objective is needed: --objective \"...\"");
            }
            config::save(&state, &c)?;
            director_core::home::record_repo(&state, &repo)?;
            if json {
                print(&c)?;
            } else {
                println!(
                    "Saved. Add metrics with `director rsi metric add`, then `director rsi enable`."
                );
            }
        }
        RsiCommand::Metric { command } => {
            let mut c = load(&state)?;
            match command {
                MetricCommand::Add {
                    name,
                    command,
                    number,
                    pattern,
                    lower,
                    primary,
                    mandatory,
                    min_effect,
                    tolerance,
                    target,
                    timeout,
                } => {
                    if primary {
                        for m in &mut c.metrics {
                            m.primary = false;
                        }
                    }
                    let m = Metric {
                        name: name.clone(),
                        command,
                        kind: if number {
                            MetricKind::Number { pattern }
                        } else {
                            MetricKind::Pass
                        },
                        direction: if lower {
                            Direction::Lower
                        } else {
                            Direction::Higher
                        },
                        primary,
                        mandatory,
                        min_effect,
                        tolerance,
                        target,
                        timeout_secs: timeout,
                    };
                    match c.metrics.iter_mut().find(|x| x.name == name) {
                        Some(x) => *x = m,
                        None => c.metrics.push(m),
                    }
                }
                MetricCommand::Remove { name } => {
                    let before = c.metrics.len();
                    c.metrics.retain(|m| m.name != name);
                    if c.metrics.len() == before {
                        bail!("there is no metric called {name}");
                    }
                }
            }
            config::save(&state, &c)?;
            println!(
                "Saved. A baseline measured under other metrics is not compared with new candidates; \
                 the next run takes a new one."
            );
        }
        RsiCommand::Enable | RsiCommand::Disable => {
            let mut c = load(&state)?;
            c.enabled = matches!(args.command, RsiCommand::Enable);
            if c.enabled {
                c.check()?;
            }
            config::save(&state, &c)?;
            println!("RSI is {}.", if c.enabled { "on" } else { "off" });
        }
        RsiCommand::Show => {
            let c = load(&state)?;
            let a = Archive::open(&state).await?;
            let b = a.latest_baseline().await?;
            a.close().await;
            if json {
                print(
                    &serde_json::json!({ "config": c, "baseline": b, "valid": c.check().err().map(|e| e.to_string()) }),
                )?;
            } else {
                println!("Objective: {}", c.objective);
                println!(
                    "RSI is {}{}",
                    if c.enabled { "on" } else { "off" },
                    match c.check() {
                        Ok(()) => String::new(),
                        Err(e) => format!(" (not ready: {e})"),
                    }
                );
                for m in &c.metrics {
                    let role = if m.primary {
                        " primary"
                    } else if m.mandatory {
                        " mandatory"
                    } else {
                        ""
                    };
                    println!("  {}{role}: {}", m.name, m.command);
                }
                if let Some(b) = b {
                    let fresh = if b.fingerprint == c.fingerprint() {
                        ""
                    } else {
                        " (taken under other metrics)"
                    };
                    println!(
                        "Baseline {} at {}{fresh}:",
                        &b.version[..12.min(b.version.len())],
                        b.at.format("%Y-%m-%d %H:%M")
                    );
                    for m in &b.measurements {
                        println!(
                            "  {}: {}",
                            m.metric,
                            m.mean().map_or("no reading".into(), |v| v.to_string())
                        );
                    }
                }
            }
        }
        RsiCommand::Baseline => {
            let c = load(&state)?;
            let b = director_rsi::take_baseline(&repo, &state, &c).await?;
            if json {
                print(&b)?;
            } else {
                for m in &b.measurements {
                    let ok = if m.held() { "" } else { " (did not hold)" };
                    println!(
                        "{}: {}{ok}",
                        m.metric,
                        m.mean().map_or("no reading".into(), |v| v.to_string())
                    );
                }
            }
        }
        RsiCommand::Run => {
            let c = load(&state)?;
            if !c.enabled {
                bail!("RSI is off: `director rsi enable`");
            }
            let model = c.model.clone().ok_or_else(|| {
                anyhow!(
                    "RSI needs a model: `director rsi set --model <preset/model or agent/claude>`"
                )
            })?;
            let provider = crate::costs_cmd::thinker(&model, None, By::Rsi, &repo, &state)?;
            let who = Who::parse(&model).map_err(anyhow::Error::msg)?;
            let strategist = ModelStrategist {
                provider: provider.clone(),
                repo: repo.clone(),
                web: c.web_research,
                max_turns: 30,
                max_output_tokens: 8192,
            };
            let secrets = crate::secrets_cmd::for_checks(&state, Place::Here)?;
            let executor: Arc<dyn Executor> = match &who {
                Who::Model(_) => Arc::new(NativeExecutor { provider, secrets }),
                Who::Agent(_) => {
                    let hands = Mine::new(&repo, &state, Settings::default());
                    let hands = Arc::new(hands);
                    Arc::new(ByAgent {
                        who: model.clone(),
                        inner: AnyExecutor { hands, secrets },
                    })
                }
            };
            // With the Orchestrator on, it decides (spec §50).
            let board = Board::open(&state).await?;
            let mode = if board.settings().await?.enabled {
                Mode::WithOrchestrator(board)
            } else {
                Mode::Independent
            };
            let cancel = CancellationToken::new();
            let on_signal = cancel.clone();
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    eprintln!("\nstopping after the experiments under way...");
                    on_signal.cancel();
                }
            });
            let policies = director_core::policy::Policies::load(&repo).unwrap_or_default();
            let r = cycle::run(Plan {
                repo: &repo,
                state_dir: &state,
                cfg: &c,
                strategist: &strategist,
                executor,
                mode,
                cancel,
                policy_protected: policies.protect.clone(),
                deny_commands: policies.deny_commands.clone(),
                held_out: Some(Arc::new(CliRunner {
                    who,
                    repo: repo.clone(),
                    state: state.clone(),
                    minutes: c.budget.worker_minutes,
                    calls: c.budget.worker_calls,
                })),
            })
            .await?;
            if json {
                print(&r)?;
            } else {
                println!("Cycle {} ({}) stopped: {}.", r.cycle, r.mode, r.stop.says());
                for (id, s) in &r.candidates {
                    println!("  {id} {s}");
                }
                match &r.best {
                    Some((id, g)) if r.mode == "independent" => {
                        println!("Best: {id}, +{g:.4}. `director rsi promote {id}` applies it.");
                    }
                    Some((id, g)) => println!("Best: {id}, +{g:.4}, sent to the Orchestrator."),
                    None => println!("Nothing was better than the baseline."),
                }
                for id in &r.strategies {
                    println!(
                        "Strategy proposed: {id}. `director rsi strategy trial {id}` tries it."
                    );
                }
                if let Some(s) = &r.strategy {
                    println!("Strategy trial ended: {s}.");
                }
            }
        }
        RsiCommand::Archive { all } => {
            let a = Archive::open(&state).await?;
            let cycle = if all {
                None
            } else {
                a.cycles().await?.first().map(|c| c.id.clone())
            };
            let list = a.candidates(cycle.as_deref()).await?;
            a.close().await;
            if json {
                print(&list)?;
            } else if list.is_empty() {
                println!("(none)");
            } else {
                for k in &list {
                    println!(
                        "{} g{} [{}] {}",
                        k.id,
                        k.generation,
                        k.status,
                        k.hypothesis.lines().next().unwrap_or("")
                    );
                }
            }
        }
        RsiCommand::Lineage { candidate } => {
            let a = Archive::open(&state).await?;
            let line = a.lineage(&candidate).await?;
            a.close().await;
            if line.is_empty() {
                bail!("no candidate {candidate}");
            }
            if json {
                print(&line)?;
            } else {
                println!(
                    "baseline {}",
                    &line[0].base_version[..12.min(line[0].base_version.len())]
                );
                for k in &line {
                    println!(
                        "  -> {} [{}] {}",
                        k.id,
                        k.status,
                        k.hypothesis.lines().next().unwrap_or("")
                    );
                }
            }
        }
        RsiCommand::Lessons { limit } => {
            let a = Archive::open(&state).await?;
            let l = a.knowledge(limit).await?;
            a.close().await;
            if json {
                print(&l)?;
            } else {
                for x in &l {
                    println!("{} {}", if x.positive { "+" } else { "-" }, x.statement);
                }
            }
        }
        RsiCommand::Promote {
            candidate,
            accept_escalated,
        } => {
            let a = Archive::open(&state).await?;
            let kind = a.candidate(&candidate).await?.map(|k| k.kind);
            a.close().await;
            match kind {
                Some(Kind::Skill | Kind::Profile) => {
                    let said =
                        cycle::promote_harness(&repo, &state, &candidate, accept_escalated).await?;
                    println!("Applied: {said}.");
                }
                Some(Kind::Strategy) => bail!(
                    "a strategy is tried, not promoted: `director rsi strategy trial {candidate}`"
                ),
                _ => {
                    let c = load(&state)?;
                    let v = cycle::promote(&repo, &state, &c, &candidate, accept_escalated).await?;
                    println!("Applied as version {}.", v.short());
                }
            }
        }
        RsiCommand::HeldOut { command } => {
            let mut c = load(&state)?;
            match command {
                HeldOutCommand::Add { task, checks } => {
                    c.held_out.push(HeldOutTask { task, checks });
                    config::save(&state, &c)?;
                    println!(
                        "{} held-out task(s). The strategist never sees them.",
                        c.held_out.len()
                    );
                }
                HeldOutCommand::Remove { number } => {
                    if number == 0 || number > c.held_out.len() {
                        bail!("there is no held-out task {number}");
                    }
                    c.held_out.remove(number - 1);
                    config::save(&state, &c)?;
                    println!("Removed.");
                }
                HeldOutCommand::List => {
                    if json {
                        print(&c.held_out)?;
                    } else if c.held_out.is_empty() {
                        println!("(none)");
                    } else {
                        for (i, t) in c.held_out.iter().enumerate() {
                            println!("{}. {} ({})", i + 1, t.task, t.checks.join("; "));
                        }
                    }
                }
            }
        }
        RsiCommand::Strategy { command } => match command {
            StrategyCommand::Show => {
                let s = director_rsi::strategy::load(&state)?;
                let a = Archive::open(&state).await?;
                let proposed: Vec<_> = a
                    .candidates(None)
                    .await?
                    .into_iter()
                    .filter(|k| k.kind == Kind::Strategy)
                    .collect();
                a.close().await;
                if json {
                    print(&serde_json::json!({ "state": s, "proposed": proposed }))?;
                } else {
                    match &s.current {
                        Some(k) => println!(
                            "Kept: {} since {}\n  {}",
                            k.id,
                            k.since.format("%Y-%m-%d"),
                            k.text
                        ),
                        None => println!("Kept: none (the model's own judgement)"),
                    }
                    if let Some(t) = &s.trial {
                        println!(
                            "On trial for {} cycles: {}\n  {}",
                            t.cycles, t.strategy.id, t.strategy.text
                        );
                    }
                    for k in &proposed {
                        println!(
                            "{} [{}] {}",
                            k.id,
                            k.status,
                            k.hypothesis.lines().next().unwrap_or("")
                        );
                    }
                }
            }
            StrategyCommand::Trial { candidate } => {
                let c = load(&state)?;
                let t = director_rsi::strategy::start_trial(&state, &c, &candidate).await?;
                println!(
                    "{} runs for the next {} cycles, then is kept or rolled back.",
                    t.strategy.id, t.cycles
                );
            }
            StrategyCommand::Stop => {
                if director_rsi::strategy::stop_trial(&state).await? {
                    println!("Trial ended; the kept strategy stays.");
                } else {
                    println!("No strategy is on trial.");
                }
            }
        },
    }
    Ok(std::process::ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_out_run_is_read_from_its_result_line() {
        let out = "{\"type\":\"event\",\"event\":{}}\n\
                   {\"type\":\"result\",\"result\":{\"state\":\"VERIFIED\",\"usage\":{\"tokens_in\":30,\"tokens_out\":12}}}\n";
        assert_eq!(
            result_of(out),
            TaskResult {
                verified: true,
                tokens: 42
            }
        );
        let failed = "{\"type\":\"result\",\"result\":{\"state\":\"FAILED\",\"usage\":{}}}";
        assert!(!result_of(failed).verified);
        assert_eq!(result_of("not json"), TaskResult::default());
    }
}
