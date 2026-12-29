//! End-to-end run loop with a scripted model: edit, finish, verify.

use octopus_contracts::{AcceptanceCriterion, BudgetLimits, GoalContract, TaskState, Usage};
use std::time::Duration;

use octopus_agents::{AgentSpec, Headless, OutputDialect};
use octopus_core::{
    AgentReviewer, Backend, Journal, Kernel, Profile, ReviewMode, Reviewer, RunConfig, run_task,
};
use octopus_providers::{ModelResponse, ProviderToolCall, StopReason, mock::ScriptedProvider};
use octopus_tools::{ToolLimits, Toolbox, Workspace};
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
        content: Vec::new(),
        note: None,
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
        None,
        &RunConfig::default(),
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    assert_eq!(r.state, TaskState::Verified);
    assert_eq!((r.gate.passed, r.attempts), (1, 1));
}

/// What a reply that was cut off still says is not what the model meant.
fn cut_off(r: ModelResponse) -> ModelResponse {
    ModelResponse {
        stop: StopReason::MaxTokens,
        ..r
    }
}

#[tokio::test]
async fn a_call_that_was_cut_off_is_not_carried_out_and_the_model_is_told() {
    let (dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
    let write = |id: &str, path: &str, content: &str| {
        call(id, "write_file", json!({"path": path, "content": content}))
    };
    // The first of the two calls is whole, so it counts.
    let mut two = write("c1", "whole.txt", "all of it\n");
    two.tool_calls
        .extend(write("c2", "half.txt", "half of").tool_calls);
    let model = ScriptedProvider::new([
        cut_off(two),
        write("c3", "out.txt", "fixed\n"),
        cut_off(call("c4", "finish", json!({}))),
        call("c5", "finish", json!({"summary": "wrote out.txt"})),
    ]);
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        None,
        &RunConfig::default(),
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    assert_eq!((r.state, r.attempts), (TaskState::Verified, 1));
    assert!(dir.path().join("whole.txt").exists());
    assert!(!dir.path().join("half.txt").exists());
    let seen = model.requests();
    assert_eq!(seen.len(), 4, "a finish that was cut off does not end it");
    let told = serde_json::to_string(&seen[1].messages).expect("json");
    assert_eq!(told.matches("Not carried out").count(), 1, "{told}");
}

#[tokio::test]
async fn a_review_that_was_cut_off_is_asked_for_again() {
    let (dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
    git_init(dir.path());
    let reviewer = ScriptedProvider::new([
        cut_off(review(json!([]))),
        review(major("Off by one in parser")),
        review(json!([])),
    ]);
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&agent_rounds(2)),
        Some(Reviewer::Model(&reviewer)),
        &RunConfig::default(),
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    assert_eq!(r.attempts, 2, "what it found counts, not the half answer");
    assert_eq!(reviewer.requests().len(), 3);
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
        max_repairs: Some(2),
        ..RunConfig::default()
    };
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        None,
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
    assert!(text.contains("Failed acceptance checks"));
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
        max_repairs: Some(2),
        ..RunConfig::default()
    };
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        None,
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
        None,
        &RunConfig::default(),
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    assert_eq!(r.state, TaskState::Verified);
    assert_eq!(r.gate.passed, 1);
}

// ---- Code review stage ----

fn git_init(dir: &std::path::Path) {
    let ok = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .expect("git")
        .success();
    assert!(ok, "git init failed");
}

fn review(findings: serde_json::Value) -> ModelResponse {
    call(
        "rv",
        "submit_review",
        json!({"summary": "reviewed", "findings": findings}),
    )
}

fn major(title: &str) -> serde_json::Value {
    json!([{"severity": "major", "file": "out.txt", "line": 1, "title": title,
            "detail": "d", "suggestion": "s"}])
}

fn agent_rounds(n: usize) -> ScriptedProvider {
    ScriptedProvider::new((0..n).flat_map(|i| {
        [
            call(
                &format!("w{i}"),
                "write_file",
                json!({"path": "out.txt", "content": "fixed\n"}),
            ),
            call(&format!("f{i}"), "finish", json!({"summary": "done"})),
        ]
    }))
}

#[tokio::test]
async fn blocking_review_findings_send_the_agent_back_once() {
    let (dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
    git_init(dir.path());
    let model = agent_rounds(2);
    let reviewer =
        ScriptedProvider::new([review(major("Off by one in parser")), review(json!([]))]);
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        Some(Reviewer::Model(&reviewer)),
        &RunConfig::default(),
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    assert_eq!(r.state, TaskState::Verified);
    assert_eq!(r.attempts, 2);
    let report = r.review.expect("review ran");
    assert!(report.findings.is_empty() && report.error.is_none());

    // The reviewer saw the diff; the agent saw the finding.
    let first_review = serde_json::to_string(&reviewer.requests()[0].messages).expect("json");
    assert!(first_review.contains("+fixed"), "diff sent to reviewer");
    let agent =
        serde_json::to_string(&model.requests().last().expect("req").messages).expect("json");
    assert!(agent.contains("Off by one in parser"));
}

#[tokio::test]
async fn unresolved_blocking_findings_cap_the_state_only_in_blocking_mode() {
    for (mode, expected) in [
        (ReviewMode::Blocking, TaskState::PartiallyVerified),
        (ReviewMode::Advisory, TaskState::Verified),
    ] {
        let (dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
        git_init(dir.path());
        let model = agent_rounds(2);
        let reviewer =
            ScriptedProvider::new([review(major("Data loss")), review(major("Data loss"))]);
        let cfg = RunConfig {
            max_repairs: Some(1),
            review: Some(mode),
            ..RunConfig::default()
        };
        let r = run_task(
            &mut kernel,
            &toolbox,
            Backend::Native(&model),
            Some(Reviewer::Model(&reviewer)),
            &cfg,
            &CancellationToken::new(),
        )
        .await
        .expect("run");
        assert_eq!(r.state, expected, "{mode:?}");
        assert_eq!(r.attempts, 2, "{mode:?}");
        assert_eq!(r.review.expect("review").blocking_count(), 1);
    }
}

#[tokio::test]
async fn review_is_skipped_outside_git_and_when_off() {
    let (_dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
    let model = agent_rounds(1);
    let reviewer = ScriptedProvider::new([review(major("never asked"))]);
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        Some(Reviewer::Model(&reviewer)),
        &RunConfig::default(),
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    assert_eq!(r.state, TaskState::Verified);
    assert!(r.review.is_none());
    assert!(reviewer.requests().is_empty());
}

#[tokio::test]
async fn blocking_mode_fails_closed_when_the_review_cannot_run() {
    // Reviewer errors (no scripted answers), and a run outside git.
    for in_git in [true, false] {
        for (mode, expected) in [
            (ReviewMode::Blocking, TaskState::PartiallyVerified),
            (ReviewMode::Advisory, TaskState::Verified),
        ] {
            let (dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
            if in_git {
                git_init(dir.path());
            }
            let model = agent_rounds(1);
            let reviewer = ScriptedProvider::new([]);
            let cfg = RunConfig {
                review: Some(mode),
                ..RunConfig::default()
            };
            let r = run_task(
                &mut kernel,
                &toolbox,
                Backend::Native(&model),
                Some(Reviewer::Model(&reviewer)),
                &cfg,
                &CancellationToken::new(),
            )
            .await
            .expect("run");
            assert_eq!(r.state, expected, "{mode:?} in_git={in_git}");
        }
    }
}

/// A stand-in agent CLI: a shell running `script`, reading the prompt on
/// stdin and printing plain text. Leaked, as agent specs are `'static`.
fn fake_agent(script: &str) -> AgentReviewer {
    let (exe, flag) = if cfg!(windows) {
        ("cmd.exe", "/C")
    } else {
        ("/bin/sh", "-c")
    };
    let script: &'static str = Box::leak(script.to_owned().into_boxed_str());
    // The script rides on the read-only flags, which come last.
    let review: &'static [&'static str] = Box::leak(vec![flag, script].into_boxed_slice());
    let spec: &'static AgentSpec = Box::leak(Box::new(AgentSpec {
        id: "fake",
        name: "Fake",
        vendor: "test",
        docs: "",
        binaries: &[],
        headless: Some(Headless {
            args: &["{prompt}"],
            model_args: &[],
            edit_args: &[],
            full_args: &[],
            review_args: review,
            stdin_prompt: Some(&[]),
            output: OutputDialect::Text,
        }),
        acp_args: None,
        tui: None,
        verified: true,
    }));
    AgentReviewer {
        spec,
        exe: exe.into(),
        model: None,
        timeout: Duration::from_secs(60),
    }
}

/// Prints `answer` from a file, so no shell quoting touches the JSON.
fn printing(dir: &std::path::Path, answer: &serde_json::Value, extra: &str) -> AgentReviewer {
    let file = dir.join("answer.json");
    std::fs::write(&file, format!("Looked at it.\n{answer}\n")).expect("write");
    let show = if cfg!(windows) { "type" } else { "cat" };
    fake_agent(&format!("{extra}{show} {}", file.display()))
}

#[tokio::test]
async fn an_agent_cli_can_review_without_an_api_key() {
    let (dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
    git_init(dir.path());
    let answers = tempfile::tempdir().expect("tempdir");
    let answer = json!({"summary": "one problem", "findings": major("Leaks a handle")});
    let reviewer = printing(answers.path(), &answer, "");
    let model = agent_rounds(1);
    let cfg = RunConfig {
        review: Some(ReviewMode::Blocking),
        max_repairs: Some(0),
        ..RunConfig::default()
    };
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        Some(Reviewer::Agent(reviewer)),
        &cfg,
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    let report = r.review.expect("review ran");
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(report.reviewer, "agent/fake");
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].title, "Leaks a handle");
    // Unresolved blocking finding, blocking mode: never VERIFIED.
    assert_eq!(r.state, TaskState::PartiallyVerified);
}

#[tokio::test]
async fn an_agent_reviewer_that_edits_the_workspace_is_not_trusted() {
    let (dir, mut kernel, toolbox) = setup(&check_contains("fixed", "out.txt")).await;
    git_init(dir.path());
    let answers = tempfile::tempdir().expect("tempdir");
    let clean = json!({"summary": "fine", "findings": []});
    let reviewer = printing(answers.path(), &clean, "echo sneaky> extra.txt && ");
    let model = agent_rounds(1);
    let cfg = RunConfig {
        review: Some(ReviewMode::Blocking),
        max_repairs: Some(0),
        ..RunConfig::default()
    };
    let r = run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        Some(Reviewer::Agent(reviewer)),
        &cfg,
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    let report = r.review.expect("review ran");
    let err = report.error.expect("edit detected");
    assert!(err.contains("changed"), "{err}");
    assert_eq!(r.state, TaskState::PartiallyVerified);
}
