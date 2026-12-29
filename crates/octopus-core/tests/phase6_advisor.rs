//! Spec §143: discuss architecture with the Advisor and get a prompt from
//! it; no file and no task changes until the user applies a handoff.

use octopus_contracts::Usage;
use octopus_core::Journal;
use octopus_core::advisor::{
    self, AdvisorBudget, AdvisorEnv, Applied, HandoffKind, Thread, converse,
};
use octopus_providers::mock::ScriptedProvider;
use octopus_providers::{Block, ModelResponse, ProviderToolCall, StopReason};
use octopus_tools::Workspace;
use serde_json::json;

fn calls(list: &[(&str, serde_json::Value)]) -> ModelResponse {
    ModelResponse {
        text: String::new(),
        tool_calls: list
            .iter()
            .enumerate()
            .map(|(i, (name, args))| ProviderToolCall {
                id: format!("c{i}-{name}"),
                name: (*name).into(),
                args: args.clone(),
                meta: None,
            })
            .collect(),
        stop: StopReason::ToolUse,
        usage: Usage::default(),
        content: Vec::new(),
        note: None,
    }
}

fn text(t: &str) -> ModelResponse {
    ModelResponse {
        text: t.into(),
        tool_calls: Vec::new(),
        stop: StopReason::EndTurn,
        usage: Usage::default(),
        content: Vec::new(),
        note: None,
    }
}

#[tokio::test]
async fn nothing_changes_until_a_handoff_is_applied() {
    let tmp = tempfile::tempdir().expect("tmp");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join("src")).expect("mkdir");
    std::fs::write(repo.join("README.md"), "# App\nStores users in Postgres.\n").expect("write");
    std::fs::write(repo.join("src/db.rs"), "pub fn connect() {}\n").expect("write");
    std::fs::write(repo.join(".env"), "DATABASE_PASSWORD=hunter2\n").expect("write");
    let state = tmp.path().join("state");
    std::fs::create_dir_all(&state).expect("mkdir");
    let journal = Journal::open(&state.join("octopus.db"))
        .await
        .expect("journal");
    let tasks_before = journal.recent_tasks(100).await.expect("tasks");
    let before = Workspace::new(&repo).expect("ws").fingerprint();

    let provider = ScriptedProvider::new([
        // Reads, then tries everything it must not do.
        calls(&[
            ("read_file", json!({"path": "README.md"})),
            ("read_file", json!({"path": ".env"})),
            ("project_memory", json!({})),
            (
                "edit_file",
                json!({"path": "README.md", "old_text": "Postgres", "new_text": "SQLite"}),
            ),
            ("write_file", json!({"path": "PLAN.md", "content": "x"})),
            ("run_command", json!({"command": "git commit -am wip"})),
        ]),
        calls(&[
            (
                "propose_handoff",
                json!({"kind": "copy_prompt", "title": "Pool connections",
                       "content": "Add a connection pool to src/db.rs and keep connect() as the entry point."}),
            ),
            (
                "propose_handoff",
                json!({"kind": "send_to_agent", "title": "Implement the pool", "target": "codex",
                       "content": "Implement a connection pool in src/db.rs."}),
            ),
        ]),
        text(
            "Postgres connections are opened per call; I proposed a pool. Nothing has changed yet.",
        ),
    ]);
    let env = AdvisorEnv {
        repo: repo.clone(),
        memory: vec!["[decision] Postgres is the only database".into()],
        tasks: Vec::new(),
        attached: None,
    };
    let mut thread = Thread::new("mock/scripted", None);
    let reply = converse(
        &provider,
        &mut thread,
        "Should we pool database connections? Give me a prompt for an agent.",
        &env,
        AdvisorBudget::default(),
    )
    .await;

    assert!(reply.stopped.is_none(), "{:?}", reply.stopped);
    assert!(reply.text.contains("Nothing has changed"));
    assert_eq!(reply.refused, ["edit_file", "write_file", "run_command"]);
    assert_eq!(reply.new_handoffs, [0, 1]);
    assert!(thread.handoffs.iter().all(|h| h.applied_at.is_none()));

    // The second request carries the tool results the model saw.
    let seen = &provider.requests()[1];
    let results: Vec<(&str, &str, bool)> = seen
        .messages
        .last()
        .expect("results")
        .content
        .iter()
        .filter_map(|b| match b {
            Block::ToolResult {
                name,
                content,
                is_error,
                ..
            } => Some((name.as_str(), content.as_str(), *is_error)),
            _ => None,
        })
        .collect();
    assert!(results[0].1.contains("Postgres") && !results[0].2);
    assert!(results[1].2, "the secret file must be refused");
    assert!(!results[1].1.contains("hunter2"));
    assert!(results[2].1.contains("Postgres is the only database"));
    for r in &results[3..] {
        assert!(r.2 && r.1.contains("read-only"), "{r:?}");
    }
    // The tools it was given never included a write.
    for t in &seen.tools {
        assert!(!matches!(
            t.name.as_str(),
            "edit_file" | "write_file" | "run_command"
        ));
    }

    // Before any handoff: the project and the task list are untouched.
    assert_eq!(Workspace::new(&repo).expect("ws").fingerprint(), before);
    assert_eq!(
        std::fs::read_to_string(repo.join("README.md")).expect("read"),
        "# App\nStores users in Postgres.\n"
    );
    assert!(!repo.join("PLAN.md").exists());
    assert_eq!(
        journal.recent_tasks(100).await.expect("tasks"),
        tasks_before
    );

    // The thread survives a restart.
    advisor::save(&state, &thread).expect("save");
    let mut thread = advisor::load(&state, &thread.id).expect("load");
    assert_eq!(thread.handoffs.len(), 2);

    // Applying is explicit: the prompt is shown, the send is returned for
    // the caller to start, and a draft lands in Octopus's state.
    assert_eq!(
        advisor::apply(&state, &mut thread, 0).expect("apply"),
        Applied::Prompt(
            "Add a connection pool to src/db.rs and keep connect() as the entry point.".into()
        )
    );
    let Applied::Send { target, prompt } = advisor::apply(&state, &mut thread, 1).expect("apply")
    else {
        panic!("expected a send");
    };
    assert_eq!(target.as_deref(), Some("codex"));
    assert!(prompt.contains("connection pool"));
    assert!(thread.handoffs[1].applied_at.is_none(), "not sent yet");
    advisor::mark_sent(&mut thread, 1, "task:t-1");
    assert_eq!(thread.handoffs[1].applied_to.as_deref(), Some("task:t-1"));

    thread.handoffs.push(octopus_core::advisor::Handoff {
        kind: HandoffKind::Proposal,
        ..thread.handoffs[0].clone()
    });
    let Applied::Saved(p) = advisor::apply(&state, &mut thread, 2).expect("apply") else {
        panic!("expected a file");
    };
    assert!(p.starts_with(&state));
    assert!(
        std::fs::read_to_string(&p)
            .expect("read")
            .contains("Status: proposed")
    );
    assert_eq!(Workspace::new(&repo).expect("ws").fingerprint(), before);
}
