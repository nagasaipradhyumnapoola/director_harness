//! Phase 2 exit tests (spec §119): deliberately incomplete work can never be
//! marked fully verified. One test per acceptance scenario of the spec,
//! named after its section.

use std::time::Duration;

use director_contracts::{AcceptanceCriterion, BudgetLimits, GoalContract, TaskState, Usage};
use director_core::{
    Backend, FinishReason, Journal, Kernel, KernelError, ReviewMode, RunConfig, RunResult, run_task,
};
use director_providers::{ModelResponse, ProviderToolCall, StopReason, mock::ScriptedProvider};
use director_tools::{ToolLimits, Toolbox, Workspace};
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

    // A dependency changes outside Director's tools (a hand edit, another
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
        max_repairs,
        review: ReviewMode::Off,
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
