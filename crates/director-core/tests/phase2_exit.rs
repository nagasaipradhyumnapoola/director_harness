//! Phase 2 exit tests (spec §119): deliberately incomplete work can never be
//! marked fully verified. One test per acceptance scenario of the spec,
//! named after its section.

use std::time::Duration;

use director_contracts::{AcceptanceCriterion, BudgetLimits, GoalContract, TaskState};
use director_core::{FinishReason, Journal, Kernel, KernelError};
use director_tools::{ToolLimits, Toolbox, Workspace};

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
