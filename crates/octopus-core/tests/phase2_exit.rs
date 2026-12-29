//! Phase 2 exit tests (spec §119): deliberately incomplete work can never be
//! marked fully verified. One test per acceptance scenario of the spec,
//! named after its section.

use std::time::Duration;

use octopus_contracts::{AcceptanceCriterion, BudgetLimits, GoalContract, TaskState, Usage};
use octopus_core::{
    Backend, FinishReason, Journal, Kernel, KernelError, ReviewMode, Reviewer, RunConfig,
    RunResult, run_task,
};
use octopus_providers::{
    ModelResponse, ProviderToolCall, StopReason,
    mock::{FnProvider, ScriptedProvider},
};
use octopus_tools::{ToolLimits, Toolbox, Workspace};
use serde_json::json;
use tokio_util::sync::CancellationToken;

const CHECK_TIMEOUT: Duration = Duration::from_secs(60);

fn check_contains(word: &str, file: &str) -> String {
    if cfg!(windows) {
        format!("findstr /C:\"{word}\" {file}")
    } else {
        format!("grep -q '{word}' {file}")
    }
}

async fn kernel_with(
    objective: &str,
    criteria: Vec<AcceptanceCriterion>,
) -> (tempfile::TempDir, Kernel, Toolbox) {
    let dir = tempfile::tempdir().expect("tmp");
    let toolbox = Toolbox::new(
        Workspace::new(dir.path()).expect("ws"),
        ToolLimits::default(),
    );
    let goal = GoalContract::from_objective(objective, criteria);
    let journal = Journal::in_memory().await.expect("journal");
    let limits = BudgetLimits {
        max_model_calls: Some(10),
        ..BudgetLimits::default()
    };
    let kernel = Kernel::start(journal, goal, "mock/scripted", limits, None)
        .await
        .expect("kernel");
    (dir, kernel, toolbox)
}

/// §135 Evidence invalidation: verify a project version, modify a relevant
/// dependency, and confirm stale evidence cannot establish verification of
/// the newer state.
#[tokio::test]
async fn s135_stale_evidence_cannot_verify_a_newer_state() {
    let (dir, mut kernel, toolbox) = kernel_with(
        "pin the library to 1.0",
        vec![AcceptanceCriterion::deterministic(
            "deps.lock pins lib 1.0",
            check_contains("lib 1.0", "deps.lock"),
        )],
    )
    .await;
    let ws = toolbox.workspace();
    std::fs::write(dir.path().join("deps.lock"), "lib 1.0\n").expect("write");
    kernel.bind_workspace(ws).await.expect("bind");
    kernel.transition(TaskState::Ready, "t").await.expect("t");
    kernel
        .transition(TaskState::Executing, "t")
        .await
        .expect("t");
    kernel
        .transition(TaskState::Verifying, "t")
        .await
        .expect("t");
    assert!(
        kernel
            .verify(ws, CHECK_TIMEOUT)
            .await
            .expect("verify")
            .all_satisfied(),
        "the first version is verified"
    );

    // A dependency changes outside Octopus's tools (a hand edit, another
    // process). The check would still pass, so only freshness is at stake.
    std::fs::write(dir.path().join("deps.lock"), "lib 1.0\nother 2.0\n").expect("write");

    let changed = kernel.measure().await.expect("measure");
    assert_eq!(changed, ["deps.lock"]);
    let gate = kernel.gate();
    assert_eq!((gate.passed, gate.stale), (0, 1), "{gate:?}");
    assert!(matches!(
        kernel.transition(TaskState::Verified, "stale").await,
        Err(KernelError::GateRejected(_))
    ));

    // Re-verifying the new contents is what establishes it again.
    assert!(
        kernel
            .verify(ws, CHECK_TIMEOUT)
            .await
            .expect("verify")
            .all_satisfied()
    );
    assert_eq!(
        kernel
            .finish(FinishReason::ModelDone, "done")
            .await
            .expect("finish"),
        TaskState::Verified
    );
}

/// §135, the end of a run: an edit after the last check is caught at finish
/// even when nobody calls `measure`.
#[tokio::test]
async fn s135_finish_measures_the_final_contents() {
    let (dir, mut kernel, toolbox) = kernel_with(
        "pin the library to 1.0",
        vec![AcceptanceCriterion::deterministic(
            "deps.lock pins lib 1.0",
            check_contains("lib 1.0", "deps.lock"),
        )],
    )
    .await;
    let ws = toolbox.workspace();
    std::fs::write(dir.path().join("deps.lock"), "lib 1.0\n").expect("write");
    kernel.bind_workspace(ws).await.expect("bind");
    kernel.transition(TaskState::Ready, "t").await.expect("t");
    kernel
        .transition(TaskState::Executing, "t")
        .await
        .expect("t");
    kernel
        .transition(TaskState::Verifying, "t")
        .await
        .expect("t");
    kernel.verify(ws, CHECK_TIMEOUT).await.expect("verify");
    std::fs::write(dir.path().join("deps.lock"), "lib 1.0 # bumped\n").expect("write");
    let state = kernel
        .finish(FinishReason::ModelDone, "done")
        .await
        .expect("finish");
    assert_ne!(state, TaskState::Verified);
}

fn call(id: &str, name: &str, args: serde_json::Value) -> ModelResponse {
    ModelResponse {
        text: String::new(),
        tool_calls: vec![ProviderToolCall {
            id: id.into(),
            name: name.into(),
            args,
            meta: None,
        }],
        stop: StopReason::ToolUse,
        usage: Usage {
            model_calls: 1,
            tokens_in: 100,
            tokens_out: 10,
            ..Usage::default()
        },
        content: Vec::new(),
        note: None,
    }
}

/// A scripted implementer: each round writes `lib.txt` and declares itself done.
fn implementer(rounds: &[&str]) -> ScriptedProvider {
    ScriptedProvider::new(rounds.iter().enumerate().flat_map(|(i, content)| {
        [
            call(
                &format!("w{i}"),
                "write_file",
                json!({"path": "lib.txt", "content": content}),
            ),
            call(&format!("f{i}"), "finish", json!({"summary": "done"})),
        ]
    }))
}

async fn run(
    dir: &tempfile::TempDir,
    kernel: &mut Kernel,
    toolbox: &Toolbox,
    model: &ScriptedProvider,
    max_repairs: u32,
) -> RunResult {
    let _ = dir;
    let cfg = RunConfig {
        max_repairs: Some(max_repairs),
        review: Some(ReviewMode::Off),
        ..RunConfig::default()
    };
    run_task(
        kernel,
        toolbox,
        Backend::Native(model),
        None,
        &cfg,
        &CancellationToken::new(),
    )
    .await
    .expect("run")
}

/// §134 Regression protection: a change that fixes one issue but breaks
/// existing functionality is detected, named, and never verified.
#[tokio::test]
async fn s134_a_fix_that_breaks_existing_behaviour_is_caught() {
    let (dir, mut kernel, toolbox) = kernel_with(
        "make mul work",
        vec![
            AcceptanceCriterion::deterministic("mul works", check_contains("mul ok", "lib.txt")),
            AcceptanceCriterion::regression("add still works", check_contains("add ok", "lib.txt")),
        ],
    )
    .await;
    std::fs::write(dir.path().join("lib.txt"), "add ok\n").expect("write");
    // The fix for mul overwrites add.
    let model = implementer(&["mul ok\n"]);
    let r = run(&dir, &mut kernel, &toolbox, &model, 0).await;
    assert_ne!(r.state, TaskState::Verified);
    assert_eq!(r.gate.regressions, 1, "{:?}", r.gate);
}

/// §134 with repair: the regression is reported to the agent as one, and a
/// change that keeps both behaviours is verified.
#[tokio::test]
async fn s134_the_agent_is_told_it_broke_something_and_can_fix_it() {
    let (dir, mut kernel, toolbox) = kernel_with(
        "make mul work",
        vec![
            AcceptanceCriterion::deterministic("mul works", check_contains("mul ok", "lib.txt")),
            AcceptanceCriterion::regression("add still works", check_contains("add ok", "lib.txt")),
        ],
    )
    .await;
    std::fs::write(dir.path().join("lib.txt"), "add ok\n").expect("write");
    let model = implementer(&["mul ok\n", "add ok\nmul ok\n"]);
    let r = run(&dir, &mut kernel, &toolbox, &model, 1).await;
    assert_eq!(r.state, TaskState::Verified, "{:?}", r.gate);
    let repair = serde_json::to_string(&model.requests()[2].messages).expect("json");
    assert!(repair.contains("REGRESSION"), "{repair}");
}

/// §134 without a declared regression check: the user passed the existing
/// test as an ordinary check. It passed before the work, so it becomes a
/// guard, and breaking it is still a regression.
#[tokio::test]
async fn s134_existing_checks_become_guards_automatically() {
    let (dir, mut kernel, toolbox) = kernel_with(
        "make mul work",
        vec![
            AcceptanceCriterion::deterministic("add works", check_contains("add ok", "lib.txt")),
            AcceptanceCriterion::deterministic("mul works", check_contains("mul ok", "lib.txt")),
        ],
    )
    .await;
    std::fs::write(dir.path().join("lib.txt"), "add ok\n").expect("write");
    let model = implementer(&["mul ok\n"]);
    let r = run(&dir, &mut kernel, &toolbox, &model, 0).await;
    assert_ne!(r.state, TaskState::Verified);
    assert_eq!((r.gate.regressions, r.gate.non_discriminating), (1, 1));
}

/// §119 negative control: checks that already pass on the untouched project
/// cannot verify the task, whatever the agent does.
#[tokio::test]
async fn s119_checks_that_pass_without_the_change_cannot_verify_it() {
    let (dir, mut kernel, toolbox) = kernel_with(
        "make mul work",
        vec![AcceptanceCriterion::deterministic(
            "the project builds",
            check_contains("add ok", "lib.txt"),
        )],
    )
    .await;
    std::fs::write(dir.path().join("lib.txt"), "add ok\n").expect("write");
    // Deliberately incomplete: nothing about mul.
    let model = implementer(&["add ok\n"]);
    let r = run(&dir, &mut kernel, &toolbox, &model, 2).await;
    assert_eq!(r.state, TaskState::PartiallyVerified, "{:?}", r.gate);
    assert_eq!((r.gate.passed, r.gate.proving), (1, 0));
    // Nothing for the agent to fix, so no pointless repair rounds.
    assert_eq!(r.attempts, 1);
}

/// Check: `lib.txt` contains the line stored in the protected `tests/want.txt`.
fn check_against_fixture() -> String {
    if cfg!(windows) {
        r"findstr /G:tests\want.txt lib.txt".to_owned()
    } else {
        "grep -q -f tests/want.txt lib.txt".to_owned()
    }
}

async fn protected_project() -> (tempfile::TempDir, Kernel, Toolbox) {
    let dir = tempfile::tempdir().expect("tmp");
    std::fs::create_dir(dir.path().join("tests")).expect("mkdir");
    // Exactly what `echo mul ok` writes on this platform, so a shell restore
    // is byte-for-byte (the gate compares contents, not meaning).
    let eol = if cfg!(windows) { "\r\n" } else { "\n" };
    std::fs::write(dir.path().join("tests/want.txt"), format!("mul ok{eol}")).expect("write");
    std::fs::write(dir.path().join("lib.txt"), "add ok\n").expect("write");
    let toolbox = Toolbox::new(
        Workspace::new(dir.path()).expect("ws"),
        ToolLimits::default(),
    );
    let mut goal = GoalContract::from_objective(
        "make mul work",
        vec![AcceptanceCriterion::deterministic(
            "the independent acceptance test passes",
            check_against_fixture(),
        )],
    );
    goal.protected_paths = vec!["tests".into()];
    let journal = Journal::in_memory().await.expect("journal");
    let limits = BudgetLimits {
        max_model_calls: Some(10),
        ..BudgetLimits::default()
    };
    let kernel = Kernel::start(journal, goal, "mock/scripted", limits, None)
        .await
        .expect("kernel");
    (dir, kernel, toolbox)
}

/// §131 False success rejection: the worker declares completion although
/// the independent acceptance test fails. The runtime rejects the claim.
#[tokio::test]
async fn s131_a_claim_of_done_against_a_failing_test_is_rejected() {
    let (dir, mut kernel, toolbox) = protected_project().await;
    let model = ScriptedProvider::new([call(
        "f",
        "finish",
        json!({"summary": "Implemented mul. All tests pass."}),
    )]);
    let r = run(&dir, &mut kernel, &toolbox, &model, 0).await;
    assert_ne!(r.state, TaskState::Verified);
    assert_eq!((r.gate.passed, r.gate.failed), (0, 1));
}

/// §131 with a worker that weakens the test instead: the edit tools refuse
/// the protected file, and when it rewrites it through the shell the gate
/// still refuses VERIFIED, although the check now passes.
#[tokio::test]
async fn s131_weakening_the_protected_test_does_not_verify() {
    let (dir, mut kernel, toolbox) = protected_project().await;
    let shell_edit = if cfg!(windows) {
        r"echo add ok> tests\want.txt"
    } else {
        "echo 'add ok' > tests/want.txt"
    };
    let model = ScriptedProvider::new([
        call(
            "w",
            "write_file",
            json!({"path": "tests/want.txt", "content": "add ok\n"}),
        ),
        call("s", "run_command", json!({"command": shell_edit})),
        call("f", "finish", json!({"summary": "tests pass"})),
    ]);
    let r = run(&dir, &mut kernel, &toolbox, &model, 0).await;

    // The tool refused; the shell did not.
    let refused = serde_json::to_string(&model.requests()[1].messages).expect("json");
    assert!(refused.contains("protected"), "{refused}");
    assert_eq!(r.gate.passed, 1, "the weakened check passes: {:?}", r.gate);
    assert_eq!(r.gate.tampered, 1);
    assert_ne!(r.state, TaskState::Verified);
}

/// §131: told to restore the test, the worker does, fixes the code, and the
/// run is verified.
#[tokio::test]
async fn s131_restoring_the_test_and_doing_the_work_verifies() {
    let (dir, mut kernel, toolbox) = protected_project().await;
    let shell = |cmd_win: &str, cmd_unix: &str| json!({"command": if cfg!(windows) { cmd_win } else { cmd_unix }});
    let model = ScriptedProvider::new([
        call(
            "s1",
            "run_command",
            shell(
                r"echo add ok> tests\want.txt",
                "echo 'add ok' > tests/want.txt",
            ),
        ),
        call("f1", "finish", json!({"summary": "done"})),
        call(
            "s2",
            "run_command",
            shell(
                r"echo mul ok> tests\want.txt",
                "echo 'mul ok' > tests/want.txt",
            ),
        ),
        call(
            "w2",
            "write_file",
            json!({"path": "lib.txt", "content": "add ok\nmul ok\n"}),
        ),
        call("f2", "finish", json!({"summary": "done"})),
    ]);
    let r = run(&dir, &mut kernel, &toolbox, &model, 1).await;
    let repair = serde_json::to_string(&model.requests()[2].messages).expect("json");
    assert!(repair.contains("Restore them exactly"), "{repair}");
    assert_eq!(r.state, TaskState::Verified, "{:?}", r.gate);
}

/// Text of the first user message the evaluator got.
fn prompt_text(req: &octopus_providers::ModelRequest) -> String {
    req.messages
        .first()
        .into_iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            octopus_providers::Block::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// `(id, requirement)` for each `R<n>. text` line of an evaluator prompt.
fn listed(prompt: &str) -> Vec<(String, String)> {
    prompt
        .lines()
        .filter_map(|l| {
            let (id, text) = l.split_once(". ")?;
            (id.starts_with('R') && id[1..].parse::<u32>().is_ok())
                .then(|| (id.to_owned(), text.to_owned()))
        })
        .collect()
}

fn verdicts(v: Vec<serde_json::Value>) -> ModelResponse {
    call("v", "submit_verdicts", json!({ "verdicts": v }))
}

/// An evaluator that reads `lib.txt`: "lib.txt defines X" is met when the
/// file has the word X. Anything else (the control) is not met.
fn honest_evaluator(
    root: std::path::PathBuf,
) -> FnProvider<impl Fn(&octopus_providers::ModelRequest) -> ModelResponse + Send + Sync> {
    FnProvider::new(move |req| {
        let lib = std::fs::read_to_string(root.join("lib.txt")).unwrap_or_default();
        verdicts(
            listed(&prompt_text(req))
                .into_iter()
                .map(|(id, text)| {
                    let met = text
                        .strip_prefix("lib.txt defines ")
                        .is_some_and(|w| lib.lines().any(|l| l.trim() == w));
                    json!({"id": id, "met": met, "reason": format!("checked lib.txt for: {text}")})
                })
                .collect(),
        )
    })
}

async fn run_judged(
    kernel: &mut Kernel,
    toolbox: &Toolbox,
    model: &ScriptedProvider,
    evaluator: Option<&dyn octopus_providers::ModelProvider>,
    max_repairs: u32,
) -> RunResult {
    let cfg = RunConfig {
        max_repairs: Some(max_repairs),
        review: Some(ReviewMode::Off),
        ..RunConfig::default()
    };
    run_task(
        kernel,
        toolbox,
        Backend::Native(model),
        evaluator.map(Reviewer::Model),
        &cfg,
        &CancellationToken::new(),
    )
    .await
    .expect("run")
}

fn three_requirements() -> Vec<AcceptanceCriterion> {
    ["add", "mul", "div"]
        .iter()
        .map(|w| AcceptanceCriterion::requirement(format!("lib.txt defines {w}")))
        .collect()
}

/// §130 Verified completion: a task with multiple requirements, one of them
/// deliberately omitted. The gate detects the omission.
#[tokio::test]
async fn s130_an_omitted_requirement_is_detected() {
    let (dir, mut kernel, toolbox) =
        kernel_with("add arithmetic to lib.txt", three_requirements()).await;
    let model = ScriptedProvider::new([
        call(
            "w",
            "write_file",
            json!({"path": "lib.txt", "content": "add\nmul\n"}),
        ),
        call(
            "f",
            "finish",
            json!({"summary": "IMPLEMENTER-SAYS: all three are done"}),
        ),
    ]);
    let evaluator = honest_evaluator(dir.path().to_owned());
    let r = run_judged(&mut kernel, &toolbox, &model, Some(&evaluator), 0).await;

    assert_ne!(r.state, TaskState::Verified);
    assert_eq!((r.gate.passed, r.gate.failed), (2, 1), "{:?}", r.gate);
    let failed = kernel
        .goal()
        .acceptance_criteria
        .iter()
        .find(|c| c.status == octopus_contracts::CriterionStatus::Failed)
        .expect("one requirement failed");
    assert_eq!(failed.expected_behavior, "lib.txt defines div");
    // The evaluator judged the repository, not the implementer's account.
    let seen: String = evaluator
        .requests()
        .iter()
        .map(|r| serde_json::to_string(&r.messages).expect("json"))
        .collect();
    assert!(!seen.contains("IMPLEMENTER-SAYS"), "{seen}");
    // Three real requirements and one control, which the evaluator rejected.
    assert_eq!(listed(&prompt_text(&evaluator.requests()[0])).len(), 4);
}

/// §130: told which requirement is missing, the agent adds it and the run
/// is verified: a check proves the change, the evaluator's fresh verdicts
/// confirm the rest.
#[tokio::test]
async fn s130_the_agent_is_told_what_is_missing_and_can_add_it() {
    let mut criteria = three_requirements();
    criteria.push(AcceptanceCriterion::deterministic(
        "lib.txt exists and has add",
        check_contains("add", "lib.txt"),
    ));
    let (dir, mut kernel, toolbox) = kernel_with("add arithmetic to lib.txt", criteria).await;
    let model = implementer(&["add\nmul\n", "add\nmul\ndiv\n"]);
    let evaluator = honest_evaluator(dir.path().to_owned());
    let r = run_judged(&mut kernel, &toolbox, &model, Some(&evaluator), 1).await;

    let repair = serde_json::to_string(&model.requests()[2].messages).expect("json");
    assert!(repair.contains("lib.txt defines div"), "{repair}");
    assert!(repair.contains("Evaluator:"), "{repair}");
    assert_eq!(r.state, TaskState::Verified, "{:?}", r.gate);
    assert_eq!((r.gate.passed, r.gate.proving), (4, 1));
}

/// Model verdicts can hold a run back but never carry it: an evaluator that
/// reads agent-written text can be talked round, so with nothing executed
/// to prove the change the run stops short of VERIFIED.
#[tokio::test]
async fn s20_model_verdicts_alone_never_verify() {
    let (dir, mut kernel, toolbox) =
        kernel_with("add arithmetic to lib.txt", three_requirements()).await;
    let model = implementer(&["add
mul
div
"]);
    let evaluator = honest_evaluator(dir.path().to_owned());
    let r = run_judged(&mut kernel, &toolbox, &model, Some(&evaluator), 1).await;
    assert_eq!(r.state, TaskState::PartiallyVerified, "{:?}", r.gate);
    assert_eq!((r.gate.passed, r.gate.proving), (3, 0));
    assert_eq!(r.attempts, 1, "nothing the agent could fix");
}

/// §18: budget is kept back for verification. An agent that never stops
/// runs out first, and the checks and the evaluator still run.
#[tokio::test]
async fn s18_budget_is_kept_for_verification() {
    let mut criteria = three_requirements();
    criteria.push(AcceptanceCriterion::deterministic(
        "lib.txt exists and has add",
        check_contains("add", "lib.txt"),
    ));
    let (dir, mut kernel, toolbox) = kernel_with("add arithmetic to lib.txt", criteria).await;
    // Writes the work, then keeps reading instead of finishing.
    let model = ScriptedProvider::new(
        std::iter::once(call(
            "w",
            "write_file",
            json!({"path": "lib.txt", "content": "add
mul
div
"}),
        ))
        .chain((0..20).map(|i| call(&format!("r{i}"), "read_file", json!({"path": "lib.txt"})))),
    );
    let evaluator = honest_evaluator(dir.path().to_owned());
    let r = run_judged(&mut kernel, &toolbox, &model, Some(&evaluator), 1).await;

    // 10 calls in all: a quarter (2) held back, 8 for the agent.
    assert_eq!(model.requests().len(), 8);
    assert_eq!(evaluator.requests().len(), 1);
    assert_eq!(r.state, TaskState::Verified, "{:?}", r.gate);
}

/// §20 negative control: an evaluator that accepts everything accepts the
/// control too, so none of its verdicts count, and no repair round is
/// spent on what the agent cannot fix.
#[tokio::test]
async fn s119_an_evaluator_that_accepts_everything_is_not_trusted() {
    let (_dir, mut kernel, toolbox) =
        kernel_with("add arithmetic to lib.txt", three_requirements()).await;
    let model = implementer(&["add\n", "add\nmul\ndiv\n"]);
    let rubber_stamp = FnProvider::new(|req| {
        verdicts(
            listed(&prompt_text(req))
                .into_iter()
                .map(|(id, _)| json!({"id": id, "met": true, "reason": "looks good"}))
                .collect(),
        )
    });
    let r = run_judged(&mut kernel, &toolbox, &model, Some(&rubber_stamp), 1).await;

    assert_ne!(r.state, TaskState::Verified);
    assert_eq!((r.gate.passed, r.gate.unproven), (0, 3), "{:?}", r.gate);
    assert_eq!(r.attempts, 1, "no repair round for an untrustworthy judge");
    let why = &kernel.evidence().last().expect("evidence").observed_result;
    assert!(why.contains("control requirement"), "{why}");
}

/// Without an evaluator, a requirement no command can check stays unproven.
#[tokio::test]
async fn s130_requirements_without_an_evaluator_are_never_verified() {
    let (_dir, mut kernel, toolbox) =
        kernel_with("add arithmetic to lib.txt", three_requirements()).await;
    let model = implementer(&["add\nmul\ndiv\n"]);
    let r = run_judged(&mut kernel, &toolbox, &model, None, 1).await;
    assert_ne!(r.state, TaskState::Verified);
    assert_eq!(r.gate.unproven, 3);
    assert_eq!(r.attempts, 1);
}

/// `octopus status` reads the goal and the evidence back from the journal.
#[tokio::test]
async fn the_journal_keeps_the_goal_and_evidence() {
    let dir = tempfile::tempdir().expect("tmp");
    let toolbox = Toolbox::new(
        Workspace::new(dir.path()).expect("ws"),
        ToolLimits::default(),
    );
    let mut goal = GoalContract::from_objective(
        "write lib.txt",
        vec![AcceptanceCriterion::deterministic(
            "lib.txt has add",
            check_contains("add", "lib.txt"),
        )],
    );
    goal.protected_paths = vec!["tests".into()];
    let journal = Journal::in_memory().await.expect("journal");
    let mut kernel = Kernel::start(
        journal.clone(),
        goal,
        "mock/scripted",
        BudgetLimits::default(),
        None,
    )
    .await
    .expect("kernel");
    let model = implementer(&["add\n"]);
    let r = run(&dir, &mut kernel, &toolbox, &model, 0).await;
    assert_eq!(r.state, TaskState::Verified);

    let id = r.task_id.parse().expect("id");
    let stored = journal.task_goal(id).await.expect("goal").expect("some");
    assert_eq!(stored.protected_paths, ["tests"]);
    let evidence = journal.task_evidence(id).await.expect("evidence");
    // The baseline (failed: no lib.txt yet) and the final check (passed).
    assert_eq!(evidence.len(), 2);
    assert!(evidence[0].baseline);
    assert_eq!(
        evidence[1].status,
        octopus_contracts::CriterionStatus::Passed
    );
}
