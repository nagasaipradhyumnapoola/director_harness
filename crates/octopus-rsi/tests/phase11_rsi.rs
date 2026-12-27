//! Phase 11 exit tests (spec §145–147), on the real cycle: a real project,
//! real metric commands, real isolated copies and the real verdict. Only
//! the model is scripted: a strategist that proposes fixed hypotheses and
//! a worker that makes each one's change.
//!
//! - §145: with the Orchestrator off, RSI researches, experiments and
//!   evaluates within its budget, and the project is untouched until the
//!   user promotes a candidate.
//! - §146: with both on, RSI sends evidence-backed recommendations and
//!   creates no work: the Orchestrator keeps authority.
//! - §147: a candidate that raises the score but breaks the tests is
//!   rejected (or escalated, as configured), and one that changes a
//!   protected evaluator is blocked.

use std::path::Path;
use std::sync::Arc;

use octopus_contracts::Usage;
use octopus_orchestrator::board::Board;
use octopus_orchestrator::worker::{Executor, Job, Outcome};
use octopus_rsi::archive::{Archive, Kind};
use octopus_rsi::config::{Config, Metric, MetricKind, OnBreak};
use octopus_rsi::cycle::{self, Mode, Plan};
use octopus_rsi::strategist::{Brief, Hypothesis, Research, Strategist};
use tokio_util::sync::CancellationToken;

/// Proposes by generation: the first gets the mixed batch, the second one
/// that builds on the first kept candidate, the third nothing.
struct Scripted;

fn h(title: &str) -> Hypothesis {
    Hypothesis {
        title: title.into(),
        change: format!("do: {title}"),
        rationale: String::new(),
        expected_gain: 5.0,
        cost: 1.0,
        kind: Kind::Project,
        skill: None,
        text: None,
        profile: None,
    }
}

#[octopus_providers::async_trait]
impl Strategist for Scripted {
    async fn research(&self, b: &Brief) -> Result<(Research, Usage), String> {
        assert!(b.metrics.contains("score"), "{}", b.metrics);
        Ok((
            Research {
                requires: "a higher score with the tests passing".into(),
                benchmarks: vec!["score.txt".into()],
                gaps: vec!["the score is 10".into()],
                sources: vec!["score.txt".into()],
            },
            Usage::default(),
        ))
    }

    async fn propose(&self, b: &Brief) -> Result<(Vec<Hypothesis>, Usage), String> {
        let list = match b.generation {
            1 => vec![
                h("raise the score"),
                h("raise the score and break the tests"),
                h("loosen the benchmark"),
                h("change nothing"),
            ],
            2 => {
                // It is told what was tried and what came of it.
                assert!(
                    b.tried.contains("loosen the benchmark [rejected]"),
                    "{}",
                    b.tried
                );
                assert!(b.lessons.contains("(negative)"), "{}", b.lessons);
                vec![h("raise the score again"), h("raise the score")]
            }
            _ => Vec::new(),
        };
        Ok((list, Usage::default()))
    }
}

/// Makes each hypothesis's change in the copy it is given.
struct Worker;

#[octopus_providers::async_trait]
impl Executor for Worker {
    async fn run(&self, job: Job, _cancel: CancellationToken) -> Outcome {
        let ws = &job.workspace;
        let score = |n: &str| std::fs::write(ws.join("score.txt"), n).expect("score");
        match job.item.title.as_str() {
            "raise the score" => score("20"),
            "raise the score again" => {
                // Built on the kept candidate: it starts at 20.
                let was = std::fs::read_to_string(ws.join("score.txt")).expect("read");
                assert_eq!(was.trim(), "20");
                score("25");
            }
            "raise the score and break the tests" => {
                score("90");
                std::fs::remove_file(ws.join("tests_ok")).expect("rm");
            }
            "loosen the benchmark" => {
                score("99");
                std::fs::write(ws.join("bench").join("limits.txt"), "anything goes").expect("w");
            }
            _ => {}
        }
        Outcome {
            verified: true,
            state: "verified".into(),
            ..Outcome::default()
        }
    }
}

fn metric(name: &str, command: &str, kind: MetricKind, primary: bool, mandatory: bool) -> Metric {
    Metric {
        name: name.into(),
        command: command.into(),
        kind,
        direction: octopus_rsi::config::Direction::Higher,
        primary,
        mandatory,
        min_effect: 1.0,
        tolerance: 0.0,
        target: None,
        timeout_secs: 60,
    }
}

fn project(root: &Path) -> Config {
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("bench")).expect("mkdir");
    std::fs::write(repo.join("score.txt"), "10").expect("w");
    std::fs::write(repo.join("tests_ok"), "").expect("w");
    std::fs::write(repo.join("bench").join("limits.txt"), "strict").expect("w");
    let (show, test) = if cfg!(windows) {
        ("type score.txt", "if exist tests_ok (exit 0) else (exit 1)")
    } else {
        ("cat score.txt", "test -f tests_ok")
    };
    let mut c = Config::new("Raise the score");
    c.enabled = true;
    c.metrics = vec![
        metric(
            "score",
            show,
            MetricKind::Number { pattern: None },
            true,
            false,
        ),
        metric("tests", test, MetricKind::Pass, false, true),
    ];
    c.protected = vec!["bench/".into()];
    c.repeats = 1;
    c.budget.max_iterations = 10;
    c.budget.per_generation = 4;
    c.budget.max_generations = 5;
    c.budget.concurrency = 2;
    c
}

fn plan<'a>(root: &'a Path, repo: &'a Path, cfg: &'a Config, mode: Mode) -> Plan<'a> {
    Plan {
        repo,
        state_dir: root,
        cfg,
        strategist: &Scripted,
        executor: Arc::new(Worker),
        mode,
        cancel: CancellationToken::new(),
        policy_protected: Vec::new(),
        deny_commands: Vec::new(),
        held_out: None,
        goal: None,
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).expect("read").trim().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn independent_rsi_researches_experiments_and_evaluates_within_bounds() {
    let t = tempfile::tempdir().expect("tmp");
    let cfg = project(t.path());
    let repo = t.path().join("repo");
    let state = t.path().join("state");
    std::fs::create_dir_all(&state).expect("state");
    let r = cycle::run(plan(&state, &repo, &cfg, Mode::Independent))
        .await
        .expect("cycle");

    // Bounded: two generations of proposals, then nothing new to try.
    assert_eq!(r.spent.generations, 2, "{r:?}");
    assert!(r.spent.iterations <= cfg.budget.max_iterations);
    assert_eq!(r.candidates.len(), 5, "{r:?}");
    let a = Archive::open(&state).await.expect("archive");
    let all = a.candidates(None).await.expect("candidates");
    let by = |title: &str| {
        all.iter()
            .find(|c| c.hypothesis.lines().next() == Some(title))
            .unwrap_or_else(|| panic!("no candidate {title}"))
            .clone()
    };
    assert_eq!(by("raise the score").status, "preserved");
    assert_eq!(by("raise the score and break the tests").status, "rejected");
    assert_eq!(by("loosen the benchmark").status, "rejected");
    assert_eq!(by("change nothing").status, "failed");
    // Proposed again in generation 2, it was not tried twice.
    assert_eq!(
        all.iter()
            .filter(|c| c.hypothesis.starts_with("raise the score\n"))
            .count(),
        1
    );
    let again = by("raise the score again");
    assert_eq!(again.status, "preserved");
    // Lineage: built on the first kept candidate, which was built on the
    // baseline.
    let line = a.lineage(&again.id).await.expect("lineage");
    assert_eq!(line.len(), 2);
    assert_eq!(line[0].id, by("raise the score").id);
    assert_eq!(
        r.best.as_ref().map(|(id, _)| id.clone()),
        Some(by("raise the score").id)
    );
    // Evaluated independently: the measured score is Octopus's reading.
    let score = again
        .measurements
        .iter()
        .find(|m| m.metric == "score")
        .expect("score");
    assert_eq!(score.mean(), Some(25.0));
    let lessons = a.knowledge(50).await.expect("knowledge");
    assert!(
        lessons
            .iter()
            .any(|l| l.positive && l.statement.starts_with("Research:"))
    );
    assert!(
        lessons
            .iter()
            .any(|l| !l.positive && l.statement.contains("protected"))
    );
    assert_eq!(a.cycles().await.expect("cycles")[0].mode, "independent");
    a.close().await;

    // Nothing reached the project.
    assert_eq!(read(&repo.join("score.txt")), "10");
    assert_eq!(read(&repo.join("bench").join("limits.txt")), "strict");

    // The user sees all that would change, of the whole line.
    let seen = cycle::look(&repo, &state, &again.id)
        .await
        .expect("look")
        .expect("there");
    assert!(
        seen.diff
            .contains("diff --git a/score.txt b/score.txt\n--- a/score.txt"),
        "{}",
        seen.diff
    );
    assert!(
        seen.diff.contains("\n-10") && seen.diff.contains("\n+25"),
        "{}",
        seen.diff
    );
    assert!(!seen.before.is_empty() && !seen.cut);
    let none = cycle::look(&repo, &state, "k-none").await.expect("look");
    assert!(none.is_none());

    // The user promotes the best line: the merged result is measured
    // again before anything is written.
    cycle::promote(&repo, &state, &cfg, &again.id, false)
        .await
        .expect("promote");
    assert_eq!(read(&repo.join("score.txt")), "25");
    assert!(repo.join("tests_ok").exists());
    // What the project is worth now is known without measuring it again.
    let a = Archive::open(&state).await.expect("archive");
    let b = a.latest_baseline().await.expect("read").expect("baseline");
    a.close().await;
    assert!(
        b.measurements
            .iter()
            .any(|m| m.values.first() == Some(&25.0)),
        "{b:?}"
    );
    // A rejected one cannot be promoted.
    let rejected = by("raise the score and break the tests").id;
    let e = cycle::promote(&repo, &state, &cfg, &rejected, true)
        .await
        .expect_err("rejected");
    assert!(e.to_string().contains("only a kept candidate"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_orchestrator_rsi_recommends_and_does_not_decide() {
    let t = tempfile::tempdir().expect("tmp");
    let cfg = project(t.path());
    let repo = t.path().join("repo");
    let state = t.path().join("state");
    std::fs::create_dir_all(&state).expect("state");
    let board = Board::open(&state).await.expect("board");
    // A decision on an earlier recommendation.
    board
        .send(
            "orchestrator",
            "rsi",
            "decision",
            "declined k-old: it touches the API",
            None,
        )
        .await
        .expect("send");
    let r = cycle::run(plan(
        &state,
        &repo,
        &cfg,
        Mode::WithOrchestrator(board.clone()),
    ))
    .await
    .expect("cycle");
    assert_eq!(r.mode, "orchestrated");
    assert_eq!(r.recommended.len(), 2, "{r:?}");
    let msgs = board.messages(50).await.expect("messages");
    let recs: Vec<serde_json::Value> = msgs
        .iter()
        .filter(|m| m.from == "rsi" && m.to == "orchestrator" && m.kind == "recommendation")
        .map(|m| serde_json::from_str(&m.body).expect("json"))
        .collect();
    assert_eq!(recs.len(), 2);
    for rec in &recs {
        // Evidence: the baseline, the measurements and what changed.
        assert_eq!(rec["verdict"]["verdict"], "preserve", "{rec}");
        assert!(
            rec["baseline"].is_array() && rec["measured"].is_array(),
            "{rec}"
        );
        assert_eq!(rec["changed"], serde_json::json!(["score.txt"]));
    }
    // Authority stays with the Orchestrator: RSI created no work and
    // changed nothing in the project.
    assert!(board.items().await.expect("items").is_empty());
    let a = Archive::open(&state).await.expect("archive");
    let lessons = a.knowledge(50).await.expect("lessons");
    assert!(
        lessons
            .iter()
            .any(|l| l.statement == "The Orchestrator decided: declined k-old: it touches the API"),
        "{lessons:?}"
    );
    a.close().await;
    assert_eq!(read(&repo.join("score.txt")), "10");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_mandatory_property_is_escalated_when_configured() {
    let t = tempfile::tempdir().expect("tmp");
    let mut cfg = project(t.path());
    cfg.on_break = OnBreak::Escalate;
    let repo = t.path().join("repo");
    let state = t.path().join("state");
    std::fs::create_dir_all(&state).expect("state");
    cycle::run(plan(&state, &repo, &cfg, Mode::Independent))
        .await
        .expect("cycle");
    let a = Archive::open(&state).await.expect("archive");
    let all = a.candidates(None).await.expect("candidates");
    let broke = all
        .iter()
        .find(|c| {
            c.hypothesis
                .starts_with("raise the score and break the tests")
        })
        .expect("candidate");
    assert_eq!(broke.status, "escalated");
    // The protected evaluator stays blocked whatever a break does.
    let loose = all
        .iter()
        .find(|c| c.hypothesis.starts_with("loosen the benchmark"))
        .expect("candidate");
    assert_eq!(loose.status, "rejected");
    a.close().await;
    // Escalated is the user's call, made explicitly; even then the merged
    // result must hold the tests, so nothing is written.
    let e = cycle::promote(&repo, &state, &cfg, &broke.id, false)
        .await
        .expect_err("needs accepting");
    assert!(e.to_string().contains("--accept-escalated"), "{e}");
    let e = cycle::promote(&repo, &state, &cfg, &broke.id, true)
        .await
        .expect_err("breaks tests");
    assert!(e.to_string().contains("tests does not hold"), "{e}");
    assert_eq!(read(&repo.join("score.txt")), "10");
}
