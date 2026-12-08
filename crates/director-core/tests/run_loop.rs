//! End-to-end run loop with a scripted model: edit, finish, verify.

use director_contracts::{AcceptanceCriterion, BudgetLimits, GoalContract, TaskState, Usage};
use director_core::{Backend, Journal, Kernel, Profile, RunConfig, run_task};
use director_providers::{ModelResponse, ProviderToolCall, StopReason, mock::ScriptedProvider};
use director_tools::{ToolLimits, Toolbox, Workspace};
use serde_json::json;
use tokio_util::sync::CancellationToken;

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

fn check_contains(word: &str, file: &str) -> String {
    if cfg!(windows) {
        format!("findstr /C:\"{word}\" {file}")
    } else {
        format!("grep -q {word} {file}")
    }
}

async fn setup(check: &str) -> (tempfile::TempDir, Kernel, Toolbox) {
    let dir = tempfile::tempdir().expect("tmp");
    let toolbox = Toolbox::new(
        Workspace::new(dir.path()).expect("ws"),
        ToolLimits::default(),
    );
    let goal = GoalContract::from_objective(
        "make out.txt say fixed",
        vec![AcceptanceCriterion::deterministic(
            "out.txt says fixed",
            check,
        )],
    );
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

#[tokio::test]
async fn edit_then_finish_is_verified_by_the_gate() {
    let (_dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
    let model = ScriptedProvider::new([
        call(
            "c1",
            "write_file",
            json!({"path": "out.txt", "content": "fixed\n"}),
        ),
        call("c2", "finish", json!({"summary": "wrote out.txt"})),
    ]);
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        &RunConfig::default(),
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    assert_eq!(r.state, TaskState::Verified);
    assert_eq!((r.gate.passed, r.attempts), (1, 1));
}

#[tokio::test]
async fn a_false_claim_of_done_is_never_verified() {
    let (_dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
    // The model claims success without doing the work, three times.
    let model = ScriptedProvider::new((0..3).map(|i| {
        call(
            &format!("f{i}"),
            "finish",
            json!({"summary": "all done, tests pass"}),
        )
    }));
    let cfg = RunConfig {
        max_repairs: 2,
        ..RunConfig::default()
    };
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        &cfg,
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    assert_ne!(r.state, TaskState::Verified);
    assert_eq!(r.attempts, 3);
    // The model saw the real check output when asked to repair.
    let last = model.requests().pop().expect("requests");
    let text = serde_json::to_string(&last.messages).expect("json");
    assert!(text.contains("some failed"));
}

#[tokio::test]
async fn bare_profile_offers_only_the_shell_and_never_repairs() {
    let (dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
    // write_file is not offered in the bare profile, so it must not run.
    let model = ScriptedProvider::new([
        call(
            "c1",
            "write_file",
            json!({"path": "out.txt", "content": "fixed\n"}),
        ),
        call("c2", "finish", json!({"summary": "done"})),
        call("c3", "finish", json!({"summary": "done again"})),
    ]);
    let cfg = RunConfig {
        profile: Profile::Bare,
        max_repairs: 2,
        ..RunConfig::default()
    };
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        &cfg,
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    assert!(!dir.path().join("out.txt").exists());
    assert_ne!(r.state, TaskState::Verified);
    assert_eq!(r.attempts, 1, "bare profile has no repair rounds");

    let reqs = model.requests();
    assert_eq!(reqs.len(), 2);
    let names: Vec<_> = reqs[0].tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["run_command", "finish"]);
    let second = serde_json::to_string(&reqs[1].messages).expect("json");
    assert!(second.contains("unknown tool `write_file`"));
}

#[tokio::test]
async fn work_done_before_the_budget_runs_out_is_still_verified() {
    let (_dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
    // Writes the file, then keeps reading until the 10-call budget is spent,
    // never calling `finish`.
    let mut script = vec![call(
        "w",
        "write_file",
        json!({"path": "out.txt", "content": "fixed\n"}),
    )];
    script.extend((0..9).map(|i| call(&format!("r{i}"), "read_file", json!({"path": "out.txt"}))));
    let model = ScriptedProvider::new(script);
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        &RunConfig::default(),
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    assert_eq!(r.state, TaskState::Verified);
    assert_eq!(r.gate.passed, 1);
}
