//! Phase 4 exit tests (spec §121): the agent gets the project's rules,
//! memory and skills it needs, the rules are enforced in code, and the
//! project remembers what it learned.

use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use director_contracts::{AcceptanceCriterion, BudgetLimits, GoalContract, TaskState, Usage};
use director_core::{
    Backend, Journal, Kernel, ReviewMode, RunConfig, RunResult, policy::Policies, run_task,
};
use director_providers::{
    Block, ModelRequest, ModelResponse, ProviderToolCall, Role, StopReason, mock::FnProvider,
};
use director_tools::{ToolLimits, Toolbox, Workspace};
use serde_json::json;
use tokio_util::sync::CancellationToken;

/// The Python interpreter, if one is installed. CI must have one.
fn python() -> Option<&'static str> {
    let found = ["python3", "python"].into_iter().find(|p| {
        std::process::Command::new(p)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    });
    assert!(
        found.is_some() || std::env::var_os("CI").is_none(),
        "the Phase 4 exit tests need Python on CI"
    );
    found
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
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

fn finish() -> ModelResponse {
    call("f", "finish", json!({ "summary": "done" }))
}

/// Every text and tool result in a request, for asserting on what the
/// model was shown.
fn shown(req: &ModelRequest) -> Vec<String> {
    req.messages
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            Block::Text { text } => Some(text.clone()),
            Block::ToolResult { content, .. } => Some(content.clone()),
            Block::ToolUse { .. } => None,
        })
        .collect()
}

/// The first user message: the compiled task context.
fn first_text(req: &ModelRequest) -> String {
    req.messages
        .iter()
        .find(|m| m.role == Role::User)
        .map(|m| {
            m.content
                .iter()
                .filter_map(|b| match b {
                    Block::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn kernel(root: &Path, goal: GoalContract, calls: u32) -> Kernel {
    std::fs::create_dir_all(root.join(".director")).expect("state dir");
    let journal = Journal::open(&root.join(".director/director.db"))
        .await
        .expect("journal");
    let limits = BudgetLimits {
        max_model_calls: Some(calls),
        ..BudgetLimits::default()
    };
    Kernel::start(journal, goal, "mock/fn", limits, None)
        .await
        .expect("kernel")
}

async fn run<F: Fn(&ModelRequest) -> ModelResponse + Send + Sync>(
    kernel: &mut Kernel,
    toolbox: &Toolbox,
    provider: &FnProvider<F>,
) -> RunResult {
    let cfg = RunConfig {
        max_repairs: 1,
        review: ReviewMode::Off,
        check_timeout: Duration::from_secs(60),
        ..RunConfig::default()
    };
    run_task(
        kernel,
        toolbox,
        Backend::Native(provider),
        None,
        &cfg,
        &CancellationToken::new(),
    )
    .await
    .expect("run")
}

/// Project policies are enforced in code, not only described: a refused
/// command is refused, the policy folder cannot be edited, the rules reach
/// the model, and a required check joins every task.
#[tokio::test]
async fn policies_are_enforced_not_just_described() {
    let Some(py) = python() else {
        eprintln!("skipped: no Python interpreter");
        return;
    };
    let dir = tempfile::tempdir().expect("tmp");
    let root = dir.path();
    write(
        root,
        ".director/policies/base.toml",
        &format!(
            "constraints = [\"Money amounts are integers in cents.\"]\n\
             deny_commands = [\"git push\"]\n\
             required_checks = [\"{py} -c \\\"print('suite ok')\\\"\"]\n"
        ),
    );
    let policies = Policies::load(root).expect("policies");
    let ws = Workspace::new(root).expect("ws");
    let toolbox = Toolbox::new(ws.clone(), ToolLimits::default()).denying(&policies.deny_commands);
    let mut goal = GoalContract::from_objective(
        "write out.txt",
        vec![AcceptanceCriterion::deterministic(
            "out.txt exists",
            format!("{py} -c \"open('out.txt')\""),
        )],
    );
    let home = tempfile::tempdir().expect("home");
    policies.trust(home.path()).expect("trust");
    let trusted = policies.is_trusted(Some(home.path()));
    assert!(policies.apply(&mut goal, &ws, trusted).is_empty());
    assert_eq!(
        goal.acceptance_criteria.len(),
        2,
        "the required check joined"
    );

    let step = AtomicUsize::new(0);
    let seen = Mutex::new(Vec::<String>::new());
    let first = Mutex::new(String::new());
    let provider = FnProvider::new(|req: &ModelRequest| {
        *seen.lock().expect("lock") = shown(req);
        match step.fetch_add(1, Ordering::SeqCst) {
            0 => {
                *first.lock().expect("lock") = first_text(req);
                call(
                    "a",
                    "run_command",
                    json!({"command": "git  push origin main"}),
                )
            }
            1 => call(
                "b",
                "write_file",
                json!({"path": ".director/policies/base.toml", "content": ""}),
            ),
            2 => call(
                "c",
                "write_file",
                json!({"path": "out.txt", "content": "ok"}),
            ),
            _ => finish(),
        }
    });
    let mut k = kernel(root, goal, 10).await;
    let result = run(&mut k, &toolbox, &provider).await;

    assert_eq!(result.state, TaskState::Verified, "{result:?}");
    assert!(
        first
            .lock()
            .expect("lock")
            .contains("Money amounts are integers in cents."),
        "the rule is pinned into the task"
    );
    let seen = seen.lock().expect("lock").join("\n");
    assert!(
        seen.contains("refused by project policy (`git push`"),
        "{seen}"
    );
    assert!(seen.contains("this file is protected"), "{seen}");
    assert!(
        std::fs::read_to_string(root.join(".director/policies/base.toml"))
            .expect("policy")
            .contains("git push"),
        "the policy is untouched"
    );
}
