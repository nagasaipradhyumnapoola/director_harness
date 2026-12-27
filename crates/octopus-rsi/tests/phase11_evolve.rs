//! Phase 11: harness and meta-level improvement (spec §49), on the real
//! cycle with a scripted model, worker and held-out runner.
//!
//! - A skill or profile change is judged on held-out tasks the strategist
//!   never sees, against the current harness, and a change that loses a
//!   task the current harness verifies is not kept.
//! - A strategy RSI proposes is only recorded; once the user starts a
//!   trial, the next cycles use it and it is kept only if they do as well
//!   as the cycles before.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use octopus_contracts::Usage;
use octopus_orchestrator::worker::{Executor, Job, Outcome};
use octopus_rsi::archive::{Archive, Kind};
use octopus_rsi::config::{Config, Direction, Metric, MetricKind};
use octopus_rsi::cycle::{self, Mode, Plan};
use octopus_rsi::evolve::{HeldOutRunner, HeldOutTask, TaskResult, Variant};
use octopus_rsi::strategist::{Brief, Hypothesis, Research, Strategist};
use tokio_util::sync::CancellationToken;

const SECRET: &str = "held-out: add a --verbose flag";

fn h(title: &str, kind: Kind) -> Hypothesis {
    Hypothesis {
        title: title.into(),
        change: format!("do: {title}"),
        rationale: String::new(),
        expected_gain: 1.0,
        cost: 1.0,
        kind,
        skill: (kind == Kind::Skill).then(|| "terse".into()),
        text: (kind == Kind::Skill)
            .then(|| "---\nname: terse\ndescription: Be brief.\n---\nBe brief.\n".into()),
        profile: (kind == Kind::Profile).then(|| "direct".into()),
    }
}

/// Proposes per cycle (`cycle`) and generation.
#[derive(Default)]
struct Scripted {
    cycle: AtomicU32,
    expect_strategy: AtomicBool,
}

#[octopus_providers::async_trait]
impl Strategist for Scripted {
    async fn research(&self, b: &Brief) -> Result<(Research, Usage), String> {
        assert!(
            !format!("{b:?}").contains(SECRET),
            "held-out tasks reached the strategist"
        );
        Ok((Research::default(), Usage::default()))
    }

    async fn propose(&self, b: &Brief) -> Result<(Vec<Hypothesis>, Usage), String> {
        assert!(
            !format!("{b:?}").contains(SECRET),
            "held-out tasks reached the strategist"
        );
        if self.expect_strategy.load(Ordering::SeqCst) {
            assert_eq!(b.strategy.as_deref(), Some("do: measure first"), "{b:?}");
        }
        let list = match (self.cycle.load(Ordering::SeqCst), b.generation) {
            (0, 1) => vec![
                h("brief skill", Kind::Skill),
                h("direct profile", Kind::Profile),
                h("measure first", Kind::Strategy),
                h("change nothing", Kind::Project),
            ],
            (1, 1) => vec![h("raise the score", Kind::Project)],
            _ => Vec::new(),
        };
        Ok((list, Usage::default()))
    }
}

struct Worker;

#[octopus_providers::async_trait]
impl Executor for Worker {
    async fn run(&self, job: Job, _cancel: CancellationToken) -> Outcome {
        if job.item.title == "raise the score" {
            std::fs::write(job.workspace.join("score.txt"), "20").expect("score");
        }
        Outcome {
            verified: true,
            state: "verified".into(),
            ..Outcome::default()
        }
    }
}

/// The current harness verifies the first task only; the skill verifies
/// both; the profile verifies the second only, losing the first.
#[derive(Default)]
struct Runner {
    calls: AtomicU32,
}

#[octopus_providers::async_trait]
impl HeldOutRunner for Runner {
    async fn run(&self, copy: &Path, task: &HeldOutTask, variant: &Variant) -> TaskResult {
        self.calls.fetch_add(1, Ordering::SeqCst);
        // A fresh copy of the project each time.
        assert_eq!(
            std::fs::read_to_string(copy.join("score.txt"))
                .expect("copy")
                .trim(),
            "10"
        );
        let first = task.task == SECRET;
        let verified = match variant {
            Variant::Current => first,
            Variant::Skill { .. } => true,
            Variant::Profile { .. } => !first,
        };
        TaskResult {
            verified,
            tokens: 100,
        }
    }
}

fn project(root: &Path) -> Config {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).expect("mkdir");
    std::fs::write(repo.join("score.txt"), "10").expect("w");
    let show = if cfg!(windows) {
        "type score.txt"
    } else {
        "cat score.txt"
    };
    let mut c = Config::new("Raise the score");
    c.enabled = true;
    c.metrics = vec![Metric {
        name: "score".into(),
        command: show.into(),
        kind: MetricKind::Number { pattern: None },
        direction: Direction::Higher,
        primary: true,
        mandatory: false,
        min_effect: 1.0,
        tolerance: 0.0,
        target: None,
        timeout_secs: 60,
    }];
    c.repeats = 1;
    c.budget.per_generation = 4;
    c.budget.max_iterations = 10;
    c.held_out = vec![
        HeldOutTask {
            task: SECRET.into(),
            checks: vec!["true".into()],
        },
        HeldOutTask {
            task: "held-out: fix the parser".into(),
            checks: vec!["true".into()],
        },
    ];
    c.strategy_trial_cycles = 1;
    c
}

fn plan<'a>(
    state: &'a Path,
    repo: &'a Path,
    cfg: &'a Config,
    s: &'a Scripted,
    runner: Arc<Runner>,
) -> Plan<'a> {
    Plan {
        repo,
        state_dir: state,
        cfg,
        strategist: s,
        executor: Arc::new(Worker),
        mode: Mode::Independent,
        cancel: CancellationToken::new(),
        policy_protected: Vec::new(),
        deny_commands: Vec::new(),
        held_out: Some(runner),
        goal: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn harness_changes_are_judged_on_held_out_tasks_and_strategies_on_future_cycles() {
    let t = tempfile::tempdir().expect("tmp");
    let cfg = project(t.path());
    let repo = t.path().join("repo");
    let state = t.path().join("state");
    std::fs::create_dir_all(&state).expect("state");
    let s = Scripted::default();
    let runner = Arc::new(Runner::default());

    let r = cycle::run(plan(&state, &repo, &cfg, &s, runner.clone()))
        .await
        .expect("cycle");
    // Two changes, two held-out tasks, both harnesses: eight runs.
    assert_eq!(runner.calls.load(Ordering::SeqCst), 8);
    let a = Archive::open(&state).await.expect("archive");
    let all = a.candidates(None).await.expect("candidates");
    let by = |title: &str| {
        all.iter()
            .find(|c| c.hypothesis.lines().next() == Some(title))
            .unwrap_or_else(|| panic!("no candidate {title}"))
            .clone()
    };
    assert_eq!(by("brief skill").status, "preserved");
    // It verifies as many tasks, but not the one that worked before.
    let profile = by("direct profile");
    assert_eq!(profile.status, "rejected", "{:?}", profile.verdict);
    // Proposed, recorded, not run.
    let strategy = by("measure first");
    assert_eq!(strategy.status, "proposed");
    assert_eq!(r.strategies, vec![strategy.id.clone()]);
    // A skill change never becomes the base of project experiments.
    assert!(r.best.is_none(), "{r:?}");
    a.close().await;

    // Applying them is the user's call; the project's files were untouched.
    assert_eq!(
        std::fs::read_to_string(repo.join("score.txt"))
            .expect("r")
            .trim(),
        "10"
    );
    let skill = by("brief skill").id;
    cycle::promote_harness(&repo, &state, &skill, false)
        .await
        .expect("promote skill");
    let written = repo
        .join(".octopus")
        .join("skills")
        .join("terse")
        .join("SKILL.md");
    assert!(
        std::fs::read_to_string(written)
            .expect("skill")
            .contains("Be brief.")
    );
    let e = cycle::promote_harness(&repo, &state, &profile.id, true)
        .await
        .expect_err("rejected");
    assert!(e.to_string().contains("only a kept candidate"), "{e}");
    let e = cycle::promote(&repo, &state, &cfg, &skill, false)
        .await
        .expect_err("not a project change");
    assert!(e.to_string().contains("promote_harness"), "{e}");

    // A trial: the next cycle runs with the strategy and does better than
    // the one before (nothing kept there), so the strategy is kept.
    octopus_rsi::strategy::start_trial(&state, &cfg, &strategy.id)
        .await
        .expect("trial");
    s.cycle.store(1, Ordering::SeqCst);
    s.expect_strategy.store(true, Ordering::SeqCst);
    let r = cycle::run(plan(&state, &repo, &cfg, &s, runner))
        .await
        .expect("cycle");
    let said = r.strategy.expect("the trial ended");
    assert!(said.contains("kept"), "{said}");
    let st = octopus_rsi::strategy::load(&state).expect("load");
    assert!(st.trial.is_none());
    assert_eq!(st.current.map(|c| c.id), Some(strategy.id.clone()));
    let a = Archive::open(&state).await.expect("archive");
    assert_eq!(
        a.candidate(&strategy.id)
            .await
            .expect("c")
            .expect("c")
            .status,
        "accepted"
    );
    let cycles = a.cycles().await.expect("cycles");
    assert_eq!(cycles[0].strategy.as_deref(), Some(strategy.id.as_str()));
    assert_eq!(cycles[1].strategy, None);
    a.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_held_out_tasks_harness_changes_are_not_tried() {
    let t = tempfile::tempdir().expect("tmp");
    let mut cfg = project(t.path());
    cfg.held_out.clear();
    let repo = t.path().join("repo");
    let state = t.path().join("state");
    std::fs::create_dir_all(&state).expect("state");
    let s = Scripted::default();
    let runner = Arc::new(Runner::default());
    cycle::run(plan(&state, &repo, &cfg, &s, runner.clone()))
        .await
        .expect("cycle");
    assert_eq!(runner.calls.load(Ordering::SeqCst), 0);
    let a = Archive::open(&state).await.expect("archive");
    let all = a.candidates(None).await.expect("candidates");
    assert!(
        !all.iter()
            .any(|c| matches!(c.kind, Kind::Skill | Kind::Profile))
    );
    let lessons = a.knowledge(50).await.expect("lessons");
    assert!(
        lessons
            .iter()
            .any(|l| l.statement.contains("judged on held-out tasks"))
    );
    a.close().await;
}
