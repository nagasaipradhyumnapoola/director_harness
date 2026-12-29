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

use octopus_contracts::{AcceptanceCriterion, BudgetLimits, GoalContract, TaskState, Usage};
use octopus_core::{
    Backend, Journal, Kernel, ReviewMode, RunConfig, RunResult, policy::Policies, run_task,
};
use octopus_providers::{
    Block, ModelRequest, ModelResponse, ProviderToolCall, Role, StopReason, mock::FnProvider,
};
use octopus_tools::{ToolLimits, Toolbox, Workspace};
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
        content: Vec::new(),
        note: None,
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
            Block::ToolUse { .. } | Block::Thinking { .. } => None,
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
    std::fs::create_dir_all(root.join(".octopus")).expect("state dir");
    let journal = Journal::open(&root.join(".octopus/octopus.db"))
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
        max_repairs: Some(1),
        review: Some(ReviewMode::Off),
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
        ".octopus/policies/base.toml",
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
                json!({"path": ".octopus/policies/base.toml", "content": ""}),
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
        std::fs::read_to_string(root.join(".octopus/policies/base.toml"))
            .expect("policy")
            .contains("git push"),
        "the policy is untouched"
    );
}

/// What one run learns, the next run is given: a verified root cause from
/// run 1 reaches run 2's compiled context, with the project description and
/// the place to look, and `recall` finds it on demand.
#[tokio::test]
async fn a_lesson_from_one_run_reaches_the_next() {
    let Some(py) = python() else {
        eprintln!("skipped: no Python interpreter");
        return;
    };
    let dir = tempfile::tempdir().expect("tmp");
    let root = dir.path();
    write(root, "app/__init__.py", "");
    write(
        root,
        "app/calc.py",
        "def total(xs):\n    return sum(xs) + \"\"\n",
    );
    write(
        root,
        "tests/check_total.py",
        "import sys\nsys.path.insert(0, '.')\nfrom app.calc import total\nassert total([1, 2]) == 3\n",
    );
    let ws = Workspace::new(root).expect("ws");
    let toolbox = Toolbox::new(ws.clone(), ToolLimits::default());
    let memory = octopus_core::memory::MemoryStore::open(&root.join(".octopus/memory.db"))
        .await
        .expect("memory");

    // Run 1: the first attempt changes nothing; the diagnosis names
    // app/calc.py; the second attempt fixes it there.
    let goal = GoalContract::from_objective(
        "make the totals work",
        vec![AcceptanceCriterion::deterministic(
            "totals",
            format!("{py} tests/check_total.py"),
        )],
    );
    let step = AtomicUsize::new(0);
    let provider = FnProvider::new(|_req: &ModelRequest| {
        match step.fetch_add(1, Ordering::SeqCst) {
            0 | 2 => finish(),
            1 => call(
                "w",
                "write_file",
                json!({"path": "app/calc.py", "content": "def total(xs):\n    return sum(xs)\n"}),
            ),
            _ => finish(),
        }
    });
    let mut k = kernel(root, goal, 10).await;
    let first = run(&mut k, &toolbox, &provider).await;
    assert_eq!(first.state, TaskState::Verified, "{first:?}");
    let learned = memory
        .learn_from_run(k.failures(), k.resolutions(), None)
        .await
        .expect("learn");
    assert_eq!(learned.len(), 1, "one verified lesson");
    let twin = octopus_core::twin::refresh(&ws, &root.join(".octopus"), Some(k.journal()))
        .await
        .expect("twin");
    drop(k);

    // Run 2: a new task in the same area.
    let goal = GoalContract::from_objective(
        "Add an optional discount to total() in app/calc.py",
        vec![AcceptanceCriterion::deterministic(
            "discount",
            format!(
                "{py} -c \"import sys; sys.path.insert(0, '.'); from app.calc import total; assert total([10], 1) == 9\""
            ),
        )],
    );
    let ctx = octopus_core::context::TaskContext {
        memory: Some(memory.clone()),
        twin: Some(twin),
        ..Default::default()
    };
    let step = AtomicUsize::new(0);
    let first_message = Mutex::new(String::new());
    let recalled = Mutex::new(String::new());
    let tools = Mutex::new(Vec::<String>::new());
    let provider = FnProvider::new(|req: &ModelRequest| {
        match step.fetch_add(1, Ordering::SeqCst) {
            0 => {
                *first_message.lock().expect("lock") = first_text(req);
                *tools.lock().expect("lock") = req.tools.iter().map(|t| t.name.clone()).collect();
                call("r", "recall", json!({"query": "calc total"}))
            }
            1 => {
                *recalled.lock().expect("lock") = shown(req).last().cloned().unwrap_or_default();
                call(
                    "w",
                    "write_file",
                    json!({"path": "app/calc.py", "content": "def total(xs, discount=0):\n    return sum(xs) - discount\n"}),
                )
            }
            _ => finish(),
        }
    });
    let mut k = kernel(root, goal, 10).await;
    let cfg = RunConfig {
        max_repairs: Some(0),
        review: Some(ReviewMode::Off),
        check_timeout: Duration::from_secs(60),
        ..RunConfig::default()
    };
    let second = octopus_core::run_task_with(
        &mut k,
        &toolbox,
        Backend::Native(&provider),
        None,
        &cfg,
        &CancellationToken::new(),
        &ctx,
    )
    .await
    .expect("run");
    assert_eq!(second.state, TaskState::Verified, "{second:?}");

    let text = first_message.lock().expect("lock").clone();
    for must in [
        "Add an optional discount",
        "the cause was in app/calc.py",
        "About this project",
        "Python",
        "- app/calc.py",
    ] {
        assert!(text.contains(must), "`{must}` missing from:\n{text}");
    }
    assert!(tools.lock().expect("lock").contains(&"recall".to_owned()));
    assert!(
        recalled.lock().expect("lock").contains("app/calc.py"),
        "recall found the lesson: {}",
        recalled.lock().expect("lock")
    );
}

/// The router picks the library skill the task needs, and only that one;
/// its instructions reach the agent below the task, and its other files are
/// read on demand.
#[tokio::test]
async fn the_right_skill_is_routed_and_its_files_read_on_demand() {
    let Some(py) = python() else {
        eprintln!("skipped: no Python interpreter");
        return;
    };
    let dir = tempfile::tempdir().expect("tmp");
    let root = dir.path().join("repo");
    let home = dir.path().join("home");
    let lib_root = octopus_core::skills::global_root(&home);
    write(
        &lib_root,
        "csv-export/SKILL.md",
        "---\nname: csv-export\ndescription: Write CSV exports with a header row and stable column order.\nkeywords: [csv, export]\n---\nAlways write the header first. Column order: see references/columns.md.\n",
    );
    write(
        &lib_root,
        "csv-export/references/columns.md",
        "id,name,total\n",
    );
    write(
        &lib_root,
        "k8s-deploy/SKILL.md",
        "---\nname: k8s-deploy\ndescription: Deploy services to Kubernetes with Helm.\n---\nUse helm upgrade --install.\n",
    );
    write(
        &lib_root,
        "rust-errors/SKILL.md",
        "---\nname: rust-errors\ndescription: Export error types in Rust crates.\nlanguages: rust\n---\nUse thiserror.\n",
    );
    write(&root, "app.py", "print('x')\n");
    let ws = Workspace::new(&root).expect("ws");
    let toolbox = Toolbox::new(ws.clone(), ToolLimits::default());
    let twin = octopus_core::twin::refresh(&ws, &root.join(".octopus"), None)
        .await
        .expect("twin");
    let objective = "Write the orders CSV export to out.csv";
    let library = octopus_core::skills::Library::load(Some(&home), &root, None, &[]);
    let routed = library.route(objective, Some(&twin), &[], 3);
    let names: Vec<&str> = routed.selected.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["csv-export"], "{:?}", routed.selected);

    let goal = GoalContract::from_objective(
        objective,
        vec![AcceptanceCriterion::deterministic(
            "csv",
            format!("{py} -c \"assert open('out.csv').read().splitlines()[0] == 'id,name,total'\""),
        )],
    );
    let ctx = octopus_core::context::TaskContext {
        twin: Some(twin),
        skills: routed.selected,
        ..Default::default()
    };
    let step = AtomicUsize::new(0);
    let first_message = Mutex::new(String::new());
    let columns = Mutex::new(String::new());
    let provider =
        FnProvider::new(
            |req: &ModelRequest| match step.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    *first_message.lock().expect("lock") = first_text(req);
                    call(
                        "r",
                        "read_skill_file",
                        json!({"skill": "csv-export", "path": "references/columns.md"}),
                    )
                }
                1 => {
                    let cols = shown(req).last().cloned().unwrap_or_default();
                    *columns.lock().expect("lock") = cols.clone();
                    call(
                        "w",
                        "write_file",
                        json!({"path": "out.csv", "content": format!("{}1,a,2\n", cols)}),
                    )
                }
                _ => finish(),
            },
        );
    let mut k = kernel(&root, goal, 10).await;
    let cfg = RunConfig {
        max_repairs: Some(0),
        review: Some(ReviewMode::Off),
        check_timeout: Duration::from_secs(60),
        ..RunConfig::default()
    };
    let result = octopus_core::run_task_with(
        &mut k,
        &toolbox,
        Backend::Native(&provider),
        None,
        &cfg,
        &CancellationToken::new(),
        &ctx,
    )
    .await
    .expect("run");
    assert_eq!(result.state, TaskState::Verified, "{result:?}");
    let text = first_message.lock().expect("lock").clone();
    let task_at = text.find("Write the orders CSV export").expect("task");
    let skill_at = text.find("## Skill: csv-export").expect("skill");
    assert!(task_at < skill_at, "skills come below the task");
    assert!(text.contains("Always write the header first."));
    assert!(text.contains("references/columns.md"));
    assert!(!text.contains("helm"), "unselected skills stay out");
    assert_eq!(columns.lock().expect("lock").trim(), "id,name,total");
}
