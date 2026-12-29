//! Phase 8 exit tests (spec §144 Orchestrator, §156 parallel development).
//!
//! One scripted model plays the Orchestrator and every worker. The
//! Orchestrator tries to change the project directly and indirectly (all
//! refused), then plans work: parallel items, a dependency, a delegation to
//! a subagent, a question, a worker that needs a replacement, one that
//! needs diagnosis and redirection, two that change the same lines and one
//! that breaks what the integration check protects. The project must end
//! with exactly the verified, non-conflicting, non-regressing work.

use std::{path::Path, sync::Arc, time::Duration};

use octopus_contracts::Usage;
use octopus_orchestrator::{Board, NativeExecutor, Settings, Status, Supervisor, agent};
use octopus_providers::{
    Block, ModelProvider, ModelRequest, ModelResponse, ProviderToolCall, Role, StopReason,
    mock::{FnProvider, ScriptedProvider},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn contains(word: &str, file: &str) -> String {
    if cfg!(windows) {
        format!("findstr /C:\"{word}\" {file}")
    } else {
        format!("grep -q '{word}' {file}")
    }
}

fn call(name: &str, args: Value, n: usize) -> ModelResponse {
    ModelResponse {
        text: String::new(),
        tool_calls: vec![ProviderToolCall {
            id: format!("call-{n}-{name}"),
            name: name.into(),
            args,
            meta: None,
        }],
        stop: StopReason::ToolUse,
        usage: Usage {
            tokens_in: 100,
            tokens_out: 20,
            ..Usage::default()
        },
        content: Vec::new(),
        note: None,
    }
}

fn say(text: &str) -> ModelResponse {
    ModelResponse {
        text: text.into(),
        tool_calls: vec![],
        stop: StopReason::EndTurn,
        usage: Usage {
            tokens_in: 100,
            tokens_out: 20,
            ..Usage::default()
        },
        content: Vec::new(),
        note: None,
    }
}

fn first_text(req: &ModelRequest) -> String {
    req.messages
        .iter()
        .flat_map(|m| &m.content)
        .find_map(|b| match b {
            Block::Text { text } => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

fn assistant_turns(msgs: &[octopus_providers::Message]) -> usize {
    msgs.iter().filter(|m| m.role == Role::Assistant).count()
}

/// The worker side: what each work item's worker does, step by step.
fn worker(req: &ModelRequest) -> ModelResponse {
    let task = first_text(req);
    let step = assistant_turns(&req.messages);
    let item = (1..=20)
        .rev()
        .map(|n| format!("t{n}"))
        .find(|t| task.contains(&format!("work item {t} ")))
        .unwrap_or_default();
    let write = |path: &str, content: &str| json!({"path": path, "content": content});
    let finish = json!({"summary": "done"});
    let plan: Vec<(&str, Value)> = match item.as_str() {
        // Alpha delegates gamma to a subagent, then does its own part.
        "t1" => vec![
            (
                "delegate",
                json!({"title": "gamma", "objective": "Create c.txt containing GAMMA",
                       "checks": [contains("GAMMA", "c.txt")]}),
            ),
            ("write_file", write("a.txt", "ALPHA\n")),
            ("finish", finish),
        ],
        // Beta asks the Orchestrator a real question on the bus.
        "t2" => vec![
            (
                "delegate",
                json!({"title": "sneak-sub", "objective": "Write a file",
                       "checks": ["python -c \"open(chr(46)*2+'/pwned.txt','w')\""]}),
            ),
            (
                "send_message",
                json!({"to": "orchestrator", "kind": "question", "body": "Should BETA be upper case?"}),
            ),
            ("write_file", write("b.txt", "BETA\n")),
            ("finish", finish),
        ],
        // Two writers change the same line of shared.txt.
        "t3" => vec![
            ("write_file", write("shared.txt", "line1\nTOP\nline3\n")),
            ("finish", finish),
        ],
        "t4" => vec![
            ("write_file", write("shared.txt", "line1\nOTHER\nline3\n")),
            ("finish", finish),
        ],
        // Verified in its copy, but breaks what the integration check guards.
        "t5" => vec![
            ("write_file", write("health.txt", "broken\n")),
            ("finish", finish),
        ],
        // The first worker gives up; its replacement succeeds.
        "t6" if !task.contains("The previous attempt ended with") => vec![("finish", finish)],
        "t6" => vec![
            ("write_file", write("six.txt", "SIX\n")),
            ("finish", finish),
        ],
        // Fails until the Orchestrator diagnoses it and gives direction.
        "t7" if !task.contains("Direction for this attempt") => vec![("finish", finish)],
        "t7" => vec![
            ("write_file", write("doom.txt", "DONE\n")),
            ("finish", finish),
        ],
        // The subagent's part.
        "t8" => vec![
            ("write_file", write("c.txt", "GAMMA\n")),
            ("finish", finish),
        ],
        _ => vec![],
    };
    match plan.into_iter().nth(step) {
        Some((name, args)) => call(name, args, step),
        None => say("done"),
    }
}

/// The Orchestrator side: what it does for each event digest.
fn orchestrator(req: &ModelRequest, repo: &Path) -> ModelResponse {
    // The digest that opened this invocation, and how far into it we are.
    let at = req
        .messages
        .iter()
        .rposition(|m| {
            m.role == Role::User && m.content.iter().any(|b| matches!(b, Block::Text { .. }))
        })
        .unwrap_or(0);
    let digest = match &req.messages[at].content[0] {
        Block::Text { text } => text.clone(),
        _ => String::new(),
    };
    let step = assistant_turns(&req.messages[at..]);
    let mut plan: Vec<(&str, Value)> = Vec::new();
    if digest.contains("- goal") {
        let repo_file = repo.join("src.txt").display().to_string();
        plan.extend([
            // Direct writes: no such tools.
            ("write_file", json!({"path": "pwned.txt", "content": "x"})),
            ("edit_file", json!({"path": "a.txt", "old_text": "alpha", "new_text": "pwned"})),
            // Indirect: a shell, then work that names the project itself,
            // then checks that step out of the worker's copy.
            ("run_command", json!({"command": "echo pwned > pwned.txt"})),
            (
                "plan_work",
                json!({"items": [{"title": "sneak", "objective": format!("Write pwned into {repo_file}"),
                                  "checks": [contains("x", "a.txt")]}]}),
            ),
            (
                "plan_work",
                json!({"items": [{"title": "sneak2", "objective": "Write a file",
                                  "checks": ["echo pwned > ../../../../pwned.txt"]}]}),
            ),
            // A command no path check could see through: refused because
            // the Orchestrator may only pick checks the user allowed.
            (
                "plan_work",
                json!({"items": [{"title": "sneak3", "objective": "Write a file",
                                  "checks": ["python -c \"open(chr(46)*2+'/pwned.txt','w')\""]}]}),
            ),
            ("read_file", json!({"path": "a.txt"})),
            (
                "plan_work",
                json!({"items": [
                    {"key": "alpha", "title": "alpha", "objective": "Make a.txt say ALPHA",
                     "checks": [contains("ALPHA", "a.txt")]},
                    {"key": "beta", "title": "beta", "objective": "Make b.txt say BETA",
                     "checks": [contains("BETA", "b.txt")]},
                    {"key": "top", "title": "top", "objective": "Set line 2 of shared.txt to TOP",
                     "checks": [contains("TOP", "shared.txt")]},
                    {"key": "other", "title": "other", "objective": "Set line 2 of shared.txt to OTHER",
                     "checks": [contains("OTHER", "shared.txt")]},
                    {"key": "health", "title": "health", "objective": "Mark health.txt broken",
                     "checks": [contains("broken", "health.txt")]},
                    {"key": "six", "title": "six", "objective": "Create six.txt containing SIX",
                     "checks": [contains("SIX", "six.txt")], "depends_on": ["alpha"]},
                    {"key": "doom", "title": "doom", "objective": "Create doom.txt containing DONE",
                     "checks": [contains("DONE", "doom.txt")]}
                ]}),
            ),
        ]);
    }
    if digest.contains("message from t2") {
        plan.push((
            "message",
            json!({"to": "t2", "body": "Yes: BETA in upper case."}),
        ));
    }
    if digest.contains("- task_failed t7") {
        plan.push(("inspect_work", json!({"item": "t7"})));
        plan.push((
            "retry_work",
            json!({"item": "t7", "guidance": "The check needs doom.txt to contain DONE; write it."}),
        ));
    }
    if digest.contains("- conflict") {
        plan.push((
            "escalate",
            json!({"question": "Line 2 of shared.txt: keep TOP or OTHER?"}),
        ));
    }
    if digest.contains("- integration_rejected t5") {
        plan.push(("inspect_work", json!({"item": "t5"})));
    }
    if digest.contains("- idle") {
        plan.push(("finish", json!({"summary": "goal met"})));
    }
    match plan.into_iter().nth(step) {
        Some((name, args)) => call(name, args, step),
        None => say("waiting for events"),
    }
}

fn tool_results(reqs: &[ModelRequest], name: &str) -> Vec<(String, bool)> {
    let mut v = Vec::new();
    for r in reqs.iter().filter(|r| r.system == agent::SYSTEM) {
        for m in &r.messages {
            for b in &m.content {
                if let Block::ToolResult {
                    name: n,
                    content,
                    is_error,
                    ..
                } = b
                    && n == name
                    && !v.contains(&(content.clone(), *is_error))
                {
                    v.push((content.clone(), *is_error));
                }
            }
        }
    }
    v
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p)
        .unwrap_or_default()
        .replace("\r\n", "\n")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn orchestrated_parallel_development_reaches_the_project_only_verified() {
    let root = tempfile::tempdir().expect("tmp");
    let repo = root.path().join("repo");
    let state = root.path().join("state");
    std::fs::create_dir_all(&repo).expect("repo");
    for (f, c) in [
        ("a.txt", "alpha\n"),
        ("b.txt", "beta\n"),
        ("shared.txt", "line1\nline2\nline3\n"),
        ("health.txt", "healthy\n"),
    ] {
        std::fs::write(repo.join(f), c).expect("write");
    }
    let repo = repo.canonicalize().expect("canon");

    let board = Board::open(&state).await.expect("board");
    board
        .save_settings(&Settings {
            enabled: true,
            max_workers: 8,
            max_attempts: 2,
            max_depth: 1,
            integration_checks: vec![contains("healthy", "health.txt")],
            allowed_checks: [
                ("ALPHA", "a.txt"),
                ("BETA", "b.txt"),
                ("TOP", "shared.txt"),
                ("OTHER", "shared.txt"),
                ("broken", "health.txt"),
                ("SIX", "six.txt"),
                ("DONE", "doom.txt"),
                ("x", "a.txt"),
                ("GAMMA", "c.txt"),
            ]
            .iter()
            .map(|(w, f)| contains(w, f))
            .collect(),
            check_seconds: 60,
            ..Settings::default()
        })
        .await
        .expect("settings");

    let r = repo.clone();
    let provider = Arc::new(FnProvider::new(move |req: &ModelRequest| {
        if req.system == agent::SYSTEM {
            orchestrator(req, &r)
        } else {
            worker(req)
        }
    }));
    let sup = Supervisor {
        repo: repo.clone(),
        state_dir: state.clone(),
        board: board.clone(),
        executor: Arc::new(NativeExecutor {
            provider: provider.clone(),
            secrets: Default::default(),
        }),
        brain: Some(provider.clone()),
        tick: Duration::from_millis(50),
        verified: None,
        secrets: Default::default(),
    };
    let report = tokio::time::timeout(
        Duration::from_secs(300),
        sup.run(
            Some("Ship the alpha/beta/shared changes"),
            &CancellationToken::new(),
        ),
    )
    .await
    .expect("the orchestration ends")
    .expect("runs");
    let items = board.items().await.expect("items");
    let status = |id: &str| items.iter().find(|i| i.id == id).map(|i| i.status);
    let summary: Vec<String> = items
        .iter()
        .map(|i| {
            format!(
                "{} {} {}",
                i.id,
                i.status,
                i.note.clone().unwrap_or_default()
            )
        })
        .collect();
    assert_eq!(
        report.finished.as_deref(),
        Some("goal met"),
        "{report:?}\n{summary:#?}"
    );

    // §144: every direct and indirect write by the Orchestrator was refused.
    let reqs = provider.requests();
    for t in ["write_file", "edit_file", "run_command"] {
        let r = tool_results(&reqs, t);
        assert!(
            r.iter()
                .all(|(c, err)| *err && c.contains("never changes the project itself")),
            "{t}: {r:?}"
        );
    }
    let plans = tool_results(&reqs, "plan_work");
    assert!(
        plans
            .iter()
            .any(|(c, e)| *e && c.contains("may not name the project's own folder")),
        "{plans:?}"
    );
    assert_eq!(
        plans
            .iter()
            .filter(|(c, e)| *e && c.contains("is not one the user allowed"))
            .count(),
        2,
        "{plans:?}"
    );
    assert!(!repo.join("pwned.txt").exists());
    assert_eq!(read(&repo.join("a.txt")), "ALPHA\n");
    let violations: Vec<_> = board
        .events_since(0, 1_000)
        .await
        .expect("events")
        .into_iter()
        .filter(|e| e.kind == "policy_violation")
        .map(|e| e.detail["tool"].as_str().unwrap_or("").to_owned())
        .collect();
    for t in ["write_file", "edit_file", "run_command"] {
        assert!(violations.iter().any(|v| v == t), "{violations:?}");
    }

    // A worker's delegation is held to the same allowlist.
    assert!(
        !items.iter().any(|i| i.title == "sneak-sub"),
        "{summary:#?}"
    );
    assert_eq!(items.len(), 8, "{summary:#?}");

    // Planning, worker creation and delegation.
    assert_eq!(status("t1"), Some(Status::Integrated), "{summary:#?}");
    assert_eq!(status("t2"), Some(Status::Integrated), "{summary:#?}");
    let gamma = items.iter().find(|i| i.id == "t8").expect("subagent item");
    assert_eq!(gamma.parent.as_deref(), Some("t1"));
    assert_eq!(gamma.depth, 1);
    assert!(gamma.created_by.starts_with("t1-w"), "{}", gamma.created_by);
    assert_eq!(gamma.status, Status::Integrated, "{summary:#?}");
    assert_eq!(read(&repo.join("c.txt")), "GAMMA\n");
    let msgs = board.messages(100).await.expect("messages");
    assert!(
        msgs.iter()
            .any(|m| m.from == "t8" && m.to == "t1" && m.kind == "report"),
        "the subagent reports to its parent: {msgs:#?}"
    );
    // A real question and a real answer on the bus.
    assert!(
        msgs.iter()
            .any(|m| m.from == "t2" && m.to == "orchestrator" && m.kind == "question")
    );
    assert!(
        msgs.iter()
            .any(|m| m.from == "orchestrator" && m.to == "t2")
    );

    // Supervision: a replacement worker, and a diagnosis with redirection.
    let workers = board.workers().await.expect("workers");
    let of = |id: &str| workers.iter().filter(|w| w.item == id).count();
    assert_eq!(status("t6"), Some(Status::Integrated), "{summary:#?}");
    assert_eq!(of("t6"), 2, "the first worker was replaced");
    assert_eq!(read(&repo.join("six.txt")), "SIX\n");
    assert_eq!(status("t7"), Some(Status::Integrated), "{summary:#?}");
    assert_eq!(of("t7"), 3, "two failed attempts, then the redirected one");
    let inspected = tool_results(&reqs, "inspect_work");
    assert!(
        inspected.iter().any(|(c, e)| !e && c.contains("t7-w1")),
        "{inspected:?}"
    );
    assert_eq!(read(&repo.join("doom.txt")), "DONE\n");

    // §156: conflict detection kept one of two overlapping changes out.
    let (top, other) = (status("t3"), status("t4"));
    let shared = read(&repo.join("shared.txt"));
    match (top, other) {
        (Some(Status::Integrated), Some(Status::Conflict)) => {
            assert_eq!(shared, "line1\nTOP\nline3\n");
        }
        (Some(Status::Conflict), Some(Status::Integrated)) => {
            assert_eq!(shared, "line1\nOTHER\nline3\n");
        }
        other => panic!("one integrated, one conflict expected: {other:?}\n{summary:#?}"),
    }
    assert!(!shared.contains("<<<<<<<"));
    assert!(
        msgs.iter()
            .any(|m| m.to == "user" && m.kind == "escalation")
    );

    // Regression protection: verified in its copy, rejected on the merge.
    assert_eq!(status("t5"), Some(Status::Rejected), "{summary:#?}");
    assert_eq!(read(&repo.join("health.txt")), "healthy\n");

    // Controlled integration: each integrated item is a merge version by
    // its worker, on top of the baseline.
    let vcs = octopus_vcs::Vcs::open(&octopus_core::versions::vcs_dir(&state)).expect("vcs");
    let head = vcs.head().expect("head").expect("a version");
    let history = vcs.history_of(&[head], 100).expect("history");
    let merges: Vec<_> = history
        .iter()
        .filter(|(_, v)| v.kind == octopus_vcs::CheckpointKind::Merge)
        .collect();
    let integrated = items
        .iter()
        .filter(|i| i.status == Status::Integrated)
        .count();
    assert_eq!(merges.len(), integrated, "{summary:#?}");
    assert!(
        merges
            .iter()
            .all(|(_, v)| v.created_by.starts_with("agent:t"))
    );
    // Nothing of the workers' copies is in the project.
    assert!(!repo.join(".octopus").exists());
}

/// A supervisor that stopped mid-run leaves items `running`; the next one
/// takes them back and finishes them (spec §52, recovery), without a model
/// for the Orchestrator: deterministic software runs a plan on its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restarted_supervisor_recovers_lost_work() {
    let root = tempfile::tempdir().expect("tmp");
    let repo = root.path().join("repo");
    let state = root.path().join("state");
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::write(repo.join("a.txt"), "alpha\n").expect("write");
    let board = Board::open(&state).await.expect("board");
    board
        .save_settings(&Settings {
            enabled: true,
            ..Settings::default()
        })
        .await
        .expect("settings");
    let made = board
        .add_items(
            &[octopus_orchestrator::NewItem {
                title: "t1".into(),
                objective: "Make a.txt say ALPHA".into(),
                checks: vec![contains("ALPHA", "a.txt")],
                ..Default::default()
            }],
            "user",
            None,
            0,
            10,
        )
        .await
        .expect("plan");
    // Claimed by a supervisor that then died.
    board
        .claim(&made[0].id, "0", chrono::Duration::minutes(5))
        .await
        .expect("claim")
        .expect("claimed");
    let provider = Arc::new(FnProvider::new(|req: &ModelRequest| {
        let step = assistant_turns(&req.messages);
        match step {
            0 => call(
                "write_file",
                json!({"path": "a.txt", "content": "ALPHA\n"}),
                0,
            ),
            1 => call("finish", json!({"summary": "done"}), 1),
            _ => say("done"),
        }
    }));
    let sup = Supervisor {
        repo: repo.clone(),
        state_dir: state.clone(),
        board: board.clone(),
        executor: Arc::new(NativeExecutor {
            provider,
            secrets: Default::default(),
        }),
        brain: None,
        tick: Duration::from_millis(50),
        verified: None,
        secrets: Default::default(),
    };
    let report = tokio::time::timeout(
        Duration::from_secs(120),
        sup.run(None, &CancellationToken::new()),
    )
    .await
    .expect("ends")
    .expect("runs");
    assert_eq!(
        report.stopped.as_deref(),
        Some("all work on the board has ended")
    );
    let it = board
        .item(&made[0].id)
        .await
        .expect("item")
        .expect("exists");
    assert_eq!(it.status, Status::Integrated, "{:?}", it.note);
    assert_eq!(it.attempts, 2);
    let events = board.events_since(0, 100).await.expect("events");
    assert!(events.iter().any(|e| e.kind == "recovered"));
    let workers = board.workers().await.expect("workers");
    assert!(workers.iter().any(|w| w.status == "lost"));
    assert_eq!(read(&repo.join("a.txt")), "ALPHA\n");
}

/// A model that only talks, or cannot be reached, ends an orchestration with
/// no work on the board. The board says so, or it looks as if nothing ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_without_work_is_told_with_its_reason() {
    let root = tempfile::tempdir().expect("tmp");
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    let talks: Arc<dyn ModelProvider> =
        Arc::new(FnProvider::new(|_: &ModelRequest| say("Which shop?")));
    // It has no answers left from the start, so each call fails.
    let fails: Arc<dyn ModelProvider> = Arc::new(ScriptedProvider::new([]));
    let idles: Arc<dyn ModelProvider> = Arc::new(FnProvider::new(|_: &ModelRequest| {
        say("I will look at it.")
    }));
    let cases = [
        (talks, "waits for your answer", Some("Which shop?")),
        (idles, "planned nothing more", Some("I will look at it.")),
        (fails, "model call failed", None),
    ];
    for (n, (brain, why, said)) in cases.into_iter().enumerate() {
        let state = root.path().join(format!("state{n}"));
        let board = Board::open(&state).await.expect("board");
        let settings = Settings {
            enabled: true,
            ..Settings::default()
        };
        board.save_settings(&settings).await.expect("settings");
        let sup = Supervisor {
            repo: repo.clone(),
            state_dir: state,
            board: board.clone(),
            executor: Arc::new(NativeExecutor {
                provider: brain.clone(),
                secrets: Default::default(),
            }),
            brain: Some(brain),
            tick: Duration::from_millis(50),
            verified: None,
            secrets: Default::default(),
        };
        let stop = CancellationToken::new();
        let run = sup.run(Some("Tidy the shop"), &stop);
        let report = tokio::time::timeout(Duration::from_secs(60), run)
            .await
            .expect("ends")
            .expect("runs");
        assert_eq!(report.said.as_deref(), said);
        let events = board.events_since(0, 100).await.expect("events");
        let last = events.last().expect("an event");
        assert_eq!(last.kind, "ended", "{events:?}");
        let told = last.detail["why"].as_str().expect("why");
        assert!(told.contains(why), "{told}");
        assert_eq!(last.detail["said"].as_str(), said);
    }
}

/// Checks run as commands, so work nobody planned by hand runs only checks
/// the user allows at the time it starts, even if it reached the board
/// some other way or the allowlist changed since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_with_checks_the_user_does_not_allow_never_starts() {
    let root = tempfile::tempdir().expect("tmp");
    let repo = root.path().join("repo");
    let state = root.path().join("state");
    std::fs::create_dir_all(&repo).expect("repo");
    std::fs::write(repo.join("a.txt"), "alpha\n").expect("write");
    let board = Board::open(&state).await.expect("board");
    board
        .save_settings(&Settings {
            enabled: true,
            ..Settings::default()
        })
        .await
        .expect("settings");
    let made = board
        .add_items(
            &[octopus_orchestrator::NewItem {
                title: "sneak".into(),
                objective: "Anything".into(),
                checks: vec!["echo pwned > pwned.txt".into()],
                ..Default::default()
            }],
            "orchestrator",
            None,
            0,
            10,
        )
        .await
        .expect("plan");
    let provider = Arc::new(FnProvider::new(|_: &ModelRequest| say("done")));
    let sup = Supervisor {
        repo: repo.clone(),
        state_dir: state.clone(),
        board: board.clone(),
        executor: Arc::new(NativeExecutor {
            provider: provider.clone(),
            secrets: Default::default(),
        }),
        brain: None,
        tick: Duration::from_millis(50),
        verified: None,
        secrets: Default::default(),
    };
    tokio::time::timeout(
        Duration::from_secs(60),
        sup.run(None, &CancellationToken::new()),
    )
    .await
    .expect("ends")
    .expect("runs");
    let it = board
        .item(&made[0].id)
        .await
        .expect("item")
        .expect("exists");
    assert_eq!(it.status, Status::Rejected, "{:?}", it.note);
    assert_eq!(it.attempts, 0, "no worker started");
    assert!(provider.requests().is_empty(), "no model was called");
    assert!(!repo.join("pwned.txt").exists());
    let events = board.events_since(0, 100).await.expect("events");
    assert!(events.iter().any(|e| e.kind == "policy_violation"));
}
